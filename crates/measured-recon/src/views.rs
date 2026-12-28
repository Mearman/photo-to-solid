//! What the dispatcher asks about cameras: where the photographs were taken from, which of them is the primary view, and how a shape stands and fits in them (`A-008`, `A-066`, `A-093`).

use std::rc::Rc;

use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::choices::{MarkedRegion, Placement};
use core_contracts::component::{ComponentFuture, ReconstructionViews};
use core_contracts::names::StageKind;
use core_contracts::schema::{
    ArrayRef, BooleanOperation, CameraPose, CameraPoses, FeatureOperation, Mask as MaskArtefact,
    ParametricRepresentation, Sketch, SketchCurve, SketchLoop,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, StageContext, StageError, read_all, read_artefact,
    write_artefact,
};
use orchestrator::reconstruction::{Agreement, Placed, PosedBy, Registered, ViewGeometry};
use orchestrator::routing::Coverage;
use solid_engine::extraction::extract;
use solid_engine::mesh::Mesh;
use solid_engine::stage::{Attempt, read_shape, stage_error};

use crate::camera::{Camera, triangulate};
use crate::components::{Host, Kept, Matched, ReconLimits, Shot, shot, working_side};
use crate::hull::{Posed, spread};
use crate::linear::{Vector, add, angle, cross, scale, unit};
use crate::placing::{Surface, agreement, middle, moved, place};
use crate::priors::{points_of, poses_agree};
use crate::registration::{errors, median, register, shares};
use crate::silhouette::{Candidate, distances, primary_view};
use crate::work::{ReconError, StageWork};

/// The largest error in pixels of a feature that supports a point under given poses.
const ERROR_MAX: f64 = 4.0;

/// How far the outline of the organic part of a hybrid reaches into the marked region, as a share of the side of a square as large as that outline. What of it lies in the part's envelope is cut away again, and the rest of the seam joins both parts. It is narrow, since the outline that hides a part of the marked region is the organic part's own.
const SEAM: f64 = 0.03;

/// The least sine of the angle between two lines of sight that fix a depth.
const SLANT: f64 = 0.2;

/// The camera geometry of one stage.
#[derive(Clone)]
pub struct Cameras {
    /// The thresholds.
    pub limits: ReconLimits,
    /// The host.
    pub host: Rc<dyn Host>,
    /// What registration found out, which the models of the same stage share.
    pub kept: Kept,
}

fn failed(error: ReconError) -> StageError {
    error.of_stage(StageKind::Reconstruction)
}

/// One view of the set at working size, with its camera where the poses hold one.
async fn seen(
    context: &dyn StageContext,
    views: &ReconstructionViews,
    view: usize,
) -> Result<(Shot, Option<Camera>), StageError> {
    let (Some(image), Some(mask)) = (views.images.get(view), views.masks.get(view)) else {
        return Err(StageError::Artefact("there is no such view".to_owned()));
    };
    let shot = {
        let tier = context.configuration().memory_tier;
        shot(
            context,
            *image,
            *mask,
            working_side(tier, views.images.len()),
        )
        .await?
    };
    let camera = match views.poses {
        Some(poses) => {
            let poses = read_artefact(context, poses).await?;
            let own = poses.views.iter().find(|pose| pose.image == shot.raw.image);
            own.map(|pose| shot.camera(pose))
        }
        None => None,
    };
    Ok((shot, camera))
}

/// The surface of an organic shape in its own frame.
async fn mesh(
    context: &dyn StageContext,
    shape: &ReconstructionOutput,
) -> Result<Mesh, StageError> {
    let field = read_shape(context, shape.shape).await?;
    extract(&field, &Attempt(context)).map_err(stage_error)
}

/// The box round what a part's sketches sweep, cut down by its intersections.
fn bounds_of(part: &ParametricRepresentation) -> Option<[Vector; 2]> {
    let swept = |sketch: &Sketch, depth: f64| {
        let normal = unit(&sketch.normal);
        let x = unit(&sketch.x_axis);
        let y = cross(&normal, &x);
        let mut points: Vec<[f64; 2]> = Vec::new();
        match &sketch.outer {
            SketchLoop::Path { start, curves } => {
                points.push(*start);
                points.extend(curves.iter().map(|curve| match curve {
                    SketchCurve::Line { to } | SketchCurve::Arc { to, .. } => *to,
                }));
            }
            SketchLoop::Circle { centre, radius } => {
                points
                    .extend([[-1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0]].map(
                        |[across, up]| [centre[0] + across * radius, centre[1] + up * radius],
                    ));
            }
        }
        let mut corners = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for [across, up] in points {
            let flat = add(&sketch.origin, &add(&scale(&x, across), &scale(&y, up)));
            for end in [flat, add(&flat, &scale(&normal, depth))] {
                for axis in 0..3 {
                    corners[0][axis] = corners[0][axis].min(end[axis]);
                    corners[1][axis] = corners[1][axis].max(end[axis]);
                }
            }
        }
        corners
    };
    let mut whole: Option<[Vector; 2]> = None;
    for feature in &part.features {
        let FeatureOperation::Extrusion {
            sketch,
            depth,
            boolean,
        } = &feature.operation
        else {
            continue;
        };
        let own = swept(sketch, *depth);
        whole = match (whole, boolean) {
            (None, _) => Some(own),
            (Some(held), BooleanOperation::Difference) => Some(held),
            (Some(held), BooleanOperation::Union) => Some([
                std::array::from_fn(|axis| held[0][axis].min(own[0][axis])),
                std::array::from_fn(|axis| held[1][axis].max(own[1][axis])),
            ]),
            (Some(held), BooleanOperation::Intersection) => Some([
                std::array::from_fn(|axis| held[0][axis].max(own[0][axis])),
                std::array::from_fn(|axis| held[1][axis].min(own[1][axis])),
            ]),
        };
    }
    whole
}

/// A mask with its own pixels and those of a region of the same photograph.
async fn both(
    context: &dyn StageContext,
    object: ArtefactRef<MaskArtefact>,
    region: &MarkedRegion,
) -> Result<(MaskArtefact, Vec<u8>, Vec<u8>), StageError> {
    let object = read_artefact(context, object).await?;
    let marked = read_all(context, region.coverage.address).await?;
    let covered = read_all(context, object.coverage.address).await?;
    let pixels: u64 = object.coverage.shape.iter().product();
    if object.image != region.image
        || object.coverage.shape.len() != 2
        || marked.len() as u64 != pixels
        || covered.len() as u64 != pixels
    {
        return Err(StageError::Artefact(
            "a marked region belongs to another photo".to_owned(),
        ));
    }
    Ok((object, covered, marked))
}

/// Stores the pixels of a mask of the same photograph as another one.
async fn store(
    context: &dyn StageContext,
    like: &MaskArtefact,
    pixels: &[u8],
) -> Result<ArtefactRef<MaskArtefact>, StageError> {
    let mut writer = context.create().await?;
    writer.append(pixels).await?;
    let coverage = ArrayRef {
        address: writer.finish().await?,
        ..like.coverage.clone()
    };
    context.work_unit_done();
    let image = like.image;
    write_artefact(context, &MaskArtefact { image, coverage }).await
}

/// The pixels outside a region from which no way outside it leads to the border.
fn enclosed(region: &[u8], [width, height]: [usize; 2]) -> Vec<usize> {
    let mut open = vec![false; region.len()];
    let border = (0..region.len()).filter(|at| {
        let (x, y) = (at % width, at / width);
        x == 0 || y == 0 || x + 1 == width || y + 1 == height
    });
    let mut next: Vec<usize> = border.filter(|at| region[*at] < 128).collect();
    for at in &next {
        open[*at] = true;
    }
    while let Some(at) = next.pop() {
        let (x, y) = (at % width, at / width);
        let beside = [
            (x > 0).then(|| at - 1),
            (x + 1 < width).then(|| at + 1),
            (y > 0).then(|| at - width),
            (y + 1 < height).then(|| at + width),
        ];
        for other in beside.into_iter().flatten() {
            if region[other] < 128 && !open[other] {
                open[other] = true;
                next.push(other);
            }
        }
    }
    (0..region.len())
        .filter(|at| region[*at] < 128 && !open[*at])
        .collect()
}

impl Cameras {
    async fn matched(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<Matched, StageError> {
        Matched::new(context, self.host.as_ref(), views, &self.kept).await
    }

    async fn poses(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        by: PosedBy,
    ) -> Result<Option<Registered>, StageError> {
        let own = self.matched(context, views).await?;
        let work = StageWork(context);
        let mut notices = Vec::new();
        let agreed = own.poses.as_ref().filter(|cameras| {
            let most = self.limits.eligibility.reprojection_max;
            by != PosedBy::Registration && poses_agree(cameras, &own.views, &own.matches, most)
        });
        let features: Vec<_> = own.views.iter().map(|view| view.features.clone()).collect();
        let (cameras, errors) = if let Some(cameras) = agreed {
            let tracks = points_of(cameras, &own.views, &own.matches, ERROR_MAX);
            (cameras.clone(), errors(cameras, &features, &tracks))
        } else {
            if by == PosedBy::Prior {
                return Ok(None);
            }
            let found = register(&own.views, &own.matches, own.focal_error, &work);
            let Some(found) = found.map_err(failed)? else {
                return Ok(None);
            };
            own.log_registration(self.host.as_ref(), &found.cameras);
            if own.poses.is_some() && by == PosedBy::PriorOrRegistration {
                notices.push("The camera poses that the sensor gave were not used, because they disagree with the photos.".to_owned());
            }
            self.kept.register(&found);
            (found.cameras, found.errors)
        };
        let placed: Vec<usize> = (0..cameras.len())
            .filter(|view| cameras[*view].is_some())
            .collect();
        let shares = shares(own.views.len(), &own.matches);
        let mut own_shares: Vec<f64> = placed.iter().map(|view| shares[*view]).collect();
        let only: Vec<Camera> = cameras.iter().flatten().copied().collect();
        let coverage = Coverage {
            views: placed.len(),
            spread: spread(&only),
            overlap: if own_shares.is_empty() {
                0.0
            } else {
                median(&mut own_shares)
            },
        };
        let mut poses = CameraPoses {
            views: Vec::new(),
            unregistered: Vec::new(),
        };
        for (view, shot) in own.shots.iter().enumerate() {
            let step = shot.step as f64;
            match cameras[view] {
                Some(camera) => poses.views.push(CameraPose {
                    image: shot.raw.image,
                    rotation: camera.rotation,
                    translation: camera.translation,
                    focal_length_px: camera.focal * step,
                    principal_point: camera.centre.map(|part| part * step),
                    reprojection_error_px: errors[view].map(|error| error * step),
                }),
                None => poses.unregistered.push(shot.raw.image),
            }
        }
        if poses.views.is_empty() {
            return Ok(None);
        }
        Ok(Some(Registered {
            poses: write_artefact(context, &poses).await?,
            coverage,
            notices,
        }))
    }

    async fn candidates(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        axes: &[ContentAddress],
    ) -> Result<usize, StageError> {
        let mut photos = Vec::with_capacity(views.images.len());
        for view in 0..views.images.len() {
            let (shot, camera) = seen(context, views, view).await?;
            photos.push(Candidate {
                image: shot.raw.image,
                posed: camera.is_some(),
                has_axis: axes.contains(&shot.raw.image),
                closed: shot.mask.is_closed(),
                share: shot.mask.share(),
            });
        }
        primary_view(&photos).ok_or_else(|| StageError::Artefact("the set is empty".to_owned()))
    }

    async fn check(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<Result<Vec<usize>, String>, StageError> {
        let own = self.matched(context, views).await?;
        let Some(cameras) = &own.poses else {
            return Ok(Err("No photo has a camera.".to_owned()));
        };
        let features: Vec<_> = own.views.iter().map(|view| view.features.clone()).collect();
        let tracks = points_of(cameras, &own.views, &own.matches, ERROR_MAX);
        let errors = errors(cameras, &features, &tracks);
        let views: Vec<usize> = (0..cameras.len())
            .filter(|view| cameras[*view].is_some())
            .collect();
        let posed: Vec<Posed> = views
            .iter()
            .filter_map(|view| {
                Some(Posed {
                    camera: cameras[*view]?,
                    error: errors[*view],
                    closed: own.shots[*view].mask.is_closed(),
                })
            })
            .collect();
        let used = self.limits.eligibility.check(&posed);
        Ok(used.map(|used| used.into_iter().map(|at| views[at]).collect()))
    }

    /// How far in front of the primary camera the middle of a generated shape stands: at the median of the registered points inside the mask, or else, beside a part, where the lines of sight through the outlines in several photos pass each other, or else at the middle of the part beside it, or else, for a lone photo whose camera a printed target gave, where its line of sight meets the target's plane.
    async fn depth(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        primary: usize,
        camera: &Camera,
        beside: Option<&ReconstructionOutput>,
    ) -> Result<Option<f64>, StageError> {
        let (shot, _) = seen(context, views, primary).await?;
        let mask = &shot.mask;
        let mut posed = 0;
        if let Some(poses) = views.poses {
            posed = read_artefact(context, poses).await?.views.len();
        }
        if posed > 1 {
            let own = self.matched(context, views).await?;
            if let Some(cameras) = &own.poses {
                let tracks = points_of(cameras, &own.views, &own.matches, ERROR_MAX);
                let inside = |point: &Vector| {
                    let [x, y] = camera.project(point)?;
                    let (column, row) = (x.floor(), y.floor());
                    let held = column >= 0.0
                        && row >= 0.0
                        && (column as usize) < mask.width
                        && (row as usize) < mask.height;
                    (held && mask.inside[row as usize * mask.width + column as usize])
                        .then(|| camera.place(point)[2])
                };
                let mut depths: Vec<f64> = tracks
                    .iter()
                    .filter_map(|(_, track)| inside(&track.point))
                    .collect();
                if !depths.is_empty() {
                    return Ok(Some(median(&mut depths)));
                }
            }
        }
        if beside.is_some() && posed > 1 {
            // Other marked photos show the organic part too, and the lines of sight through its outlines fix its place.
            let mut lines = Vec::new();
            for view in 0..views.images.len() {
                let (shot, camera) = seen(context, views, view).await?;
                lines.extend(camera.zip(middle(&shot.mask)));
            }
            let crossing = lines.iter().any(|(own, _)| {
                let apart = angle(&own.direction(), &camera.direction());
                apart.sin() > SLANT
            });
            if crossing && let Some(place) = triangulate(lines.iter().map(|(own, at)| (own, *at))) {
                let depth = camera.place(&place)[2];
                if depth > 0.0 {
                    return Ok(Some(depth));
                }
            }
        }
        if let Some(ReconstructedShape::Parametric(part)) = beside.map(|part| part.shape) {
            let part = read_artefact(context, part).await?;
            let middle = bounds_of(&part).map(|[low, high]| scale(&add(&low, &high), 0.5));
            return Ok(middle
                .map(|middle| camera.place(&middle)[2])
                .filter(|depth| *depth > 0.0));
        }
        if posed != 1 || views.images.len() != 1 {
            return Ok(None);
        }
        let Some(at) = middle(mask) else {
            return Ok(None);
        };
        let from = camera.position();
        let ahead = camera.unproject(&at, 1.0);
        let along = [0, 1, 2].map(|axis| ahead[axis] - from[axis]);
        // The target lies in the plane where the third coordinate is zero.
        let share = -from[2] / along[2];
        let meets = add(&from, &scale(&along, share));
        let depth = camera.place(&meets)[2];
        Ok((share.is_finite() && share > 0.0 && depth > 0.0).then_some(depth))
    }

    async fn stand(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        primary: usize,
        shape: &ReconstructionOutput,
        beside: Option<&ReconstructionOutput>,
    ) -> Result<Result<Placed, String>, StageError> {
        let (shot, camera) = seen(context, views, primary).await?;
        let Some(camera) = camera else {
            return Ok(Err("Where the photo that the solid was made from was taken could not be found, so this one cannot be compared with it.".to_owned()));
        };
        let depth = self.depth(context, views, primary, &camera, beside).await?;
        let Some(depth) = depth else {
            return Ok(Err("No point of the object is recognised in several photos, so this one cannot be compared with the solid.".to_owned()));
        };
        let mesh = mesh(context, shape).await?;
        let surface = Surface {
            corners: &mesh.positions,
            faces: &mesh.triangles,
        };
        let found = place(surface, &camera, &shot.mask, depth, &StageWork(context));
        let (placement, overlap) = found.map_err(failed)?;
        Ok(Ok(Placed { placement, overlap }))
    }

    async fn agree(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        view: usize,
        shape: &ReconstructionOutput,
        placement: &Placement,
    ) -> Result<Option<Agreement>, StageError> {
        let (shot, camera) = seen(context, views, view).await?;
        let Some(camera) = camera else {
            return Ok(None);
        };
        let mesh = mesh(context, shape).await?;
        let corners: Vec<Vector> = mesh
            .positions
            .iter()
            .map(|corner| moved(placement, corner))
            .collect();
        let surface = Surface {
            corners: &corners,
            faces: &mesh.triangles,
        };
        context.work_unit_done();
        Ok(Some(agreement(surface, &camera, &shot.mask)))
    }
}

impl ViewGeometry for Cameras {
    fn register<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        by: PosedBy,
    ) -> ComponentFuture<'a, Option<Registered>> {
        Box::pin(self.poses(context, views, by))
    }

    fn primary<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        axes: &'a [ContentAddress],
    ) -> ComponentFuture<'a, usize> {
        Box::pin(self.candidates(context, views, axes))
    }

    fn eligible<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
    ) -> ComponentFuture<'a, Result<Vec<usize>, String>> {
        Box::pin(self.check(context, views))
    }

    fn region<'a>(
        &'a self,
        context: &'a dyn StageContext,
        object: ArtefactRef<MaskArtefact>,
        region: &'a MarkedRegion,
    ) -> ComponentFuture<'a, ArtefactRef<MaskArtefact>> {
        Box::pin(async move {
            let (object, covered, mut held) = both(context, object, region).await?;
            let [height, width] = [0, 1].map(|axis| object.coverage.shape[axis] as usize);
            for at in enclosed(&held, [width, height]) {
                if covered[at] >= 128 {
                    held[at] = 255;
                }
            }
            store(context, &object, &held).await
        })
    }

    fn rest<'a>(
        &'a self,
        context: &'a dyn StageContext,
        object: ArtefactRef<MaskArtefact>,
        region: &'a MarkedRegion,
    ) -> ComponentFuture<'a, ArtefactRef<MaskArtefact>> {
        Box::pin(async move {
            let (object, covered, marked) = both(context, object, region).await?;
            let [height, width] = [0, 1].map(|axis| object.coverage.shape[axis] as usize);
            let own = |at: usize| covered[at] >= 128 && marked[at] < 128;
            let area = (0..covered.len()).filter(|at| own(*at)).count();
            let seam = (SEAM * (area as f64).sqrt()).max(2.0);
            let far = distances(width, height, own).map_err(failed)?;
            let kept = far.iter().zip(&covered).map(|(far, held)| {
                if area > 0 && *held >= 128 && *far <= seam {
                    255
                } else {
                    0
                }
            });
            let kept: Vec<u8> = kept.collect();
            store(context, &object, &kept).await
        })
    }

    fn place<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        primary: usize,
        shape: &'a ReconstructionOutput,
        beside: Option<&'a ReconstructionOutput>,
    ) -> ComponentFuture<'a, Result<Placed, String>> {
        Box::pin(self.stand(context, views, primary, shape, beside))
    }

    fn compare<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        view: usize,
        shape: &'a ReconstructionOutput,
        placement: &'a Placement,
    ) -> ComponentFuture<'a, Option<Agreement>> {
        Box::pin(self.agree(context, views, view, shape, placement))
    }
}
