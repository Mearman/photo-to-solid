//! Joins the organic solid and the parametric part of a hybrid by solid Booleans (`A-152`), and holds the result against the photographs that carry a marking (`A-093`).

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::choices::UserChoices;
use core_contracts::component::{ParametricCompiler, SolidKernel};
use core_contracts::names::StageKind;
use core_contracts::schema::{
    BooleanOperation, Diagnostic, Feature, FeatureOperation, ParametricRepresentation,
};
use core_contracts::stage::{
    SolidificationInput, StageContext, StageError, read_all, read_artefact, write_artefact,
};
use measured_recon::camera::Camera;
use measured_recon::placing::Surface;
use orchestrator::routing::RouteLimits;
use solid_engine::gate::Shells;
use solid_engine::mesh::{Mesh, Solid};
use solid_engine::provenance::carry;
use solid_engine::settings::SolidLimits;
use solid_engine::slivers::tidy;
use solid_engine::stage::{Attempt, Composer, read_mesh, stage_error, write_mesh};
use solid_engine::vector::Vector;

/// The longest side in pixels at which a composition is held against a photograph.
const LONGEST: usize = 800;

/// Cuts the organic solid by the part's envelope, and joins the finished part to what is left.
#[derive(Clone)]
pub struct Joiner {
    /// The thresholds by which outlines are judged.
    pub route: RouteLimits,
    /// The tolerances with which tags are carried.
    pub solid: SolidLimits,
    /// What compiles the envelope.
    pub compiler: Rc<dyn ParametricCompiler>,
    /// What computes the Booleans.
    pub kernel: Rc<dyn SolidKernel>,
}

fn failed(reason: impl Into<String>) -> StageError {
    StageError::Diagnosed(Diagnostic {
        stage: StageKind::Solidification,
        reason: format!(
            "The organic solid and the parametric part could not be joined: {}",
            reason.into()
        ),
        subject: Some("composition".to_owned()),
    })
}

/// The part without what is cut out of it: no subtraction and no inner loop of a profile, but with its intersections. Blends go too, since they only trim the edges that the part has.
#[must_use]
pub fn envelope(part: &ParametricRepresentation) -> ParametricRepresentation {
    let kept = |feature: &Feature| {
        let mut feature = feature.clone();
        match &mut feature.operation {
            FeatureOperation::Extrusion {
                sketch, boolean, ..
            }
            | FeatureOperation::Revolution {
                sketch, boolean, ..
            } => {
                sketch.inner.clear();
                (*boolean != BooleanOperation::Difference).then_some(feature)
            }
            FeatureOperation::Fillet { .. } | FeatureOperation::Chamfer { .. } => None,
        }
    };
    ParametricRepresentation {
        features: part.features.iter().filter_map(kept).collect(),
    }
}

/// How near each pixel's surface is, or infinity where there is none.
struct Depths {
    size: [usize; 2],
    nearest: Vec<f64>,
}

impl Depths {
    /// Draws a surface at the centres of the pixels.
    fn of(surface: Surface<'_>, camera: &Camera, [width, height]: [usize; 2]) -> Self {
        let mut nearest = vec![f64::INFINITY; width * height];
        let seen: Vec<Option<([f64; 2], f64)>> = surface
            .corners
            .iter()
            .map(|corner| Some((camera.project(corner)?, camera.place(corner)[2])))
            .collect();
        for face in surface.faces {
            let [Some((a, da)), Some((b, db)), Some((c, dc))] =
                face.map(|corner| seen[corner as usize])
            else {
                continue;
            };
            let edge = |from: [f64; 2], to: [f64; 2], x: f64, y: f64| {
                (to[0] - from[0]) * (y - from[1]) - (to[1] - from[1]) * (x - from[0])
            };
            let whole = edge(a, b, c[0], c[1]);
            if whole == 0.0 {
                continue;
            }
            let low =
                |axis: usize| (a[axis].min(b[axis]).min(c[axis]) - 0.5).max(0.0).ceil() as usize;
            let high = |axis: usize, side: usize| {
                let most = (a[axis].max(b[axis]).max(c[axis]) - 0.5).floor();
                if most < 0.0 {
                    0
                } else {
                    (most as usize + 1).min(side)
                }
            };
            for row in low(1)..high(1, height) {
                for column in low(0)..high(0, width) {
                    let (x, y) = (column as f64 + 0.5, row as f64 + 0.5);
                    let shares = [edge(b, c, x, y), edge(c, a, x, y), edge(a, b, x, y)]
                        .map(|part| part / whole);
                    if shares.iter().any(|share| *share < 0.0) {
                        continue;
                    }
                    // The inverse of depth is linear across a face.
                    let depth = 1.0 / (shares[0] / da + shares[1] / db + shares[2] / dc);
                    let cell = &mut nearest[row * width + column];
                    *cell = cell.min(depth);
                }
            }
        }
        Self {
            size: [width, height],
            nearest,
        }
    }

    fn len(&self) -> usize {
        self.size[0] * self.size[1]
    }
}

/// The intersection of two sets of pixels divided by their union, or 1 where both are empty.
fn overlap(pairs: impl Iterator<Item = (bool, bool)>) -> f64 {
    let (mut both, mut any) = (0_u64, 0_u64);
    for (one, two) in pairs {
        both += u64::from(one && two);
        any += u64::from(one || two);
    }
    if any == 0 {
        1.0
    } else {
        both as f64 / any as f64
    }
}

/// One photograph that carries a marking, averaged down.
struct Marked {
    name: String,
    camera: Camera,
    size: [usize; 2],
    object: Vec<bool>,
    region: Vec<bool>,
}

impl Joiner {
    async fn marked(
        context: &dyn StageContext,
        input: &SolidificationInput,
    ) -> Result<Vec<Marked>, StageError> {
        let choices = match input.choices {
            Some(choices) => read_artefact(context, choices).await?,
            None => UserChoices::default(),
        };
        let poses = match input.poses {
            Some(poses) => read_artefact(context, poses).await?.views,
            None => Vec::new(),
        };
        let mut all = Vec::new();
        for (image, mask) in input.images.iter().zip(&input.masks) {
            let raw = read_artefact(context, *image).await?;
            let region = choices
                .regions
                .iter()
                .find(|region| region.image == raw.image);
            let pose = poses.iter().find(|pose| pose.image == raw.image);
            // A marked view without a camera has no place in the frame, and the part was not made from it either.
            let (Some(region), Some(pose)) = (region, pose) else {
                continue;
            };
            let mask = read_artefact(context, *mask).await?;
            let object = read_all(context, mask.coverage.address).await?;
            let region = read_all(context, region.coverage.address).await?;
            let [width, height] = [raw.width as usize, raw.height as usize];
            if object.len() != width * height || region.len() != width * height {
                return Err(StageError::Artefact(
                    "a mask has another size than its photo".to_owned(),
                ));
            }
            let step = width.max(height).div_ceil(LONGEST).max(1);
            let size = [width / step, height / step];
            let smaller = |values: &[u8]| -> Vec<bool> {
                (0..size[0] * size[1])
                    .map(|at| {
                        let (x, y) = (at % size[0] * step, at / size[0] * step);
                        let cells = (0..step * step).filter(|cell| {
                            values[(y + cell / step) * width + x + cell % step] >= 128
                        });
                        2 * cells.count() >= step * step
                    })
                    .collect()
            };
            let share = 1.0 / step as f64;
            all.push(Marked {
                name: raw.display_name,
                camera: Camera {
                    rotation: pose.rotation,
                    translation: pose.translation,
                    focal: pose.focal_length_px * share,
                    centre: pose.principal_point.map(|part| part * share),
                },
                size,
                object: smaller(&object),
                region: smaller(&region),
            });
        }
        Ok(all)
    }

    /// Holds the visible part of either solid against its own region in every marked view (`A-093`).
    fn check(
        &self,
        views: &[Marked],
        organic: &Mesh,
        part: &Mesh,
        context: &dyn StageContext,
    ) -> Result<(), StageError> {
        for view in views {
            let draw = |mesh: &Mesh| {
                let surface = Surface {
                    corners: &mesh.positions,
                    faces: &mesh.triangles,
                };
                Depths::of(surface, &view.camera, view.size)
            };
            let (organic, part) = (draw(organic), draw(part));
            let pixels = 0..organic.len();
            let nearer = |at: usize| part.nearest[at] <= organic.nearest[at];
            let of_part = pixels
                .clone()
                .map(|at| (part.nearest[at].is_finite() && nearer(at), view.region[at]));
            let of_organic = pixels.map(|at| {
                let own = view.object[at] && !view.region[at];
                (organic.nearest[at].is_finite() && !nearer(at), own)
            });
            for (what, fit) in [
                ("parametric part", overlap(of_part)),
                ("organic solid", overlap(of_organic)),
            ] {
                if fit < self.route.secondary_overlap {
                    return Err(failed(format!(
                        "in {} the visible {what} covers its own region by only {:.0}%.",
                        view.name,
                        fit * 100.0
                    )));
                }
            }
            context.work_unit_done();
        }
        Ok(())
    }

    async fn join(
        &self,
        context: &dyn StageContext,
        input: &SolidificationInput,
        organic: Mesh,
        part: Mesh,
    ) -> Result<Mesh, StageError> {
        let work = &Attempt(context);
        let views = Self::marked(context, input).await?;
        if views.is_empty() {
            return Err(failed(
                "no marked photo has a known camera. Assign an axis to the marked photos.",
            ));
        }
        let representation = input
            .part
            .ok_or_else(|| StageError::Artefact("the hybrid has no parametric part".to_owned()))?;
        let representation = read_artefact(context, representation).await?;
        let hull = write_artefact(context, &envelope(&representation)).await?;
        let report = self.compiler.compile(context, hull).await?;
        let report = read_artefact(context, report).await?;
        let hull = report
            .solid
            .ok_or_else(|| failed("the part has no envelope."))?;
        let own = write_mesh(context, &organic).await?;
        let cut = self
            .kernel
            .boolean(context, BooleanOperation::Difference, own, hull)
            .await?;
        context.work_unit_done();
        let finished = write_mesh(context, &part).await?;
        let joined = self
            .kernel
            .boolean(context, BooleanOperation::Union, cut, finished)
            .await?;
        context.work_unit_done();
        let cut = read_mesh(context, cut).await?;
        let joined = read_mesh(context, joined).await?;
        let mut joined = tidy(&joined, &self.solid.gate, work).map_err(stage_error)?;
        self.check(&views, &cut, &part, context)?;
        let bodies = {
            let solid = Solid::round(
                &joined
                    .placed([1.0, 0.0, 0.0, 0.0], 1.0)
                    .map_err(stage_error)?,
                work,
            )
            .map_err(stage_error)?;
            let shells = Shells::of(&solid).map_err(stage_error)?;
            shells
                .volumes
                .iter()
                .filter(|volume| **volume > 0.0)
                .count()
        };
        if bodies != 1 {
            return Err(failed(format!(
                "the result is {bodies} separate bodies and not one."
            )));
        }
        // Each region keeps the tag that it had in the solid it came from.
        let shift = organic.positions.len() as u32;
        let count = |mesh: &Mesh| mesh.triangles.len();
        let flags = |mesh: &Mesh| {
            if mesh.measured.is_empty() {
                vec![false; count(mesh)]
            } else {
                mesh.measured.clone()
            }
        };
        let positions: Vec<Vector> = [organic.positions.as_slice(), &part.positions].concat();
        let faces = part
            .triangles
            .iter()
            .map(|face| face.map(|corner| corner + shift));
        let mut old = Mesh::inferred(
            positions,
            organic.triangles.iter().copied().chain(faces).collect(),
        );
        old.measured = [flags(&organic), flags(&part)].concat();
        let size = joined.diagonal();
        carry(
            &old,
            &mut joined,
            self.solid.support_depth_max * size,
            self.solid.repair_deviation_max * size,
            work,
        )
        .map_err(stage_error)?;
        Ok(joined)
    }
}

impl Composer for Joiner {
    fn compose<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
        organic: Mesh,
        part: Mesh,
    ) -> LocalFuture<'a, Result<Mesh, StageError>> {
        Box::pin(self.join(context, input, organic, part))
    }
}
