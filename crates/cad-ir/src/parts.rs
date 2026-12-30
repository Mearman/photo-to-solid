//! The parametric component of Phase 1: one photograph's outline is extruded to the depth that the user gives (`A-065`, `A-095`), and several photographs' outlines are intersected as prisms (`A-151`).

use std::rc::Rc;

use core_contracts::artefact::ContentAddress;
use core_contracts::choices::{Question, RouteReport, UserChoices, ViewAxis, ViewUse};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ParametricCompiler, ReconstructionModel,
    ReconstructionViews, contract_version,
};
use core_contracts::limits::{LimitError, Limits};
use core_contracts::names::{ComponentKind, Route, StageKind, ViewStatus};
use core_contracts::schema::{
    BooleanOperation, CalibrationResult, CameraPose, CameraPoses, Diagnostic, Feature,
    FeatureOperation, MeasurementEndpoints, ParametricRepresentation, ProvenanceTags, RawInput,
    SignalDecision, SignalReading,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, StageContext, StageError, read_all, read_artefact,
    write_artefact,
};
use measured_recon::camera::{Camera, triangulate};
use measured_recon::linear::{IDENTITY, Vector, angle, cross, norm, scale, subtract, unit};
use measured_recon::placing::{Surface, agreement};
use measured_recon::silhouette::{Candidate, Mask, primary_view};
use orchestrator::routing::RouteLimits;
use solid_engine::mesh::Mesh;
use solid_engine::stage::{Attempt, read_mesh, stage_error};

use crate::outline::{Flat, Outline, Plane, Rectified, outline_of};

/// What the user is told about a photograph that was traced as it was taken (`A-065`).
pub const AS_TAKEN: &str = "The part was traced as the photo shows it, so its shape is right only if the photo was taken squarely over the part and shows none of its side walls.";
/// What the user is told while the depth has no scale to be drawn in.
pub const NO_SCALE: &str = "The part's depth is not drawn to scale until a scale is known. Measure between two points of its front face.";
/// Why another photograph with a camera is not held against a part whose depth is not to scale: a wrong depth would count against a photograph that agrees.
const NOT_TO_SCALE: &str = "This photo is compared with the part once a scale is known, since the part's depth is not to scale before.";
/// Why another photograph is not held against a part that stands in a frame of its own.
const NOT_PLACED: &str = "It is not known where the part stands for this photo, so the two are not compared. Take the photos from directions that cross.";
/// How many times farther away than its photograph says a view with an assigned axis is taken to be, since a prism has no perspective.
const FAR: f64 = 64.0;
/// The focal length that is assumed for a photograph without one, as a multiple of its longer side.
const FOCAL_GUESS: f64 = 1.2;
/// How far beyond the outlines a prism reaches, as a multiple of the largest one.
const BEYOND: f64 = 1.5;

/// The thresholds of the component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartLimits {
    /// Those of the dispatcher, by which secondary views are judged.
    pub route: RouteLimits,
    /// `view_angle_min` in degrees.
    pub view_angle: f64,
    /// `support_depth_max` as a share of the diagonal.
    pub shift: f64,
    /// `scale_error_max` as a share.
    pub scale_error: f64,
}

impl PartLimits {
    /// Reads the thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one is missing or has another unit.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        Ok(Self {
            route: RouteLimits::read(limits)?,
            view_angle: limits.scalar("view_angle_min", "degrees")?,
            shift: limits.scalar("support_depth_max", "D")?,
            scale_error: limits.scalar("scale_error_max", "ratio")?,
        })
    }
}

/// Traces outlines and extrudes them.
#[derive(Clone)]
pub struct ContourParts {
    /// The thresholds.
    pub limits: PartLimits,
    /// What builds a part of several views, so that it can be held against them.
    pub compiler: Rc<dyn ParametricCompiler>,
}

/// One accepted photograph.
pub(crate) struct Photo {
    pub(crate) raw: RawInput,
    pub(crate) coverage: Vec<u8>,
    outline: Option<Outline>,
    /// Its camera in the frame of the job's poses.
    pub(crate) camera: Option<Camera>,
    axis: Option<ViewAxis>,
}

impl Photo {
    pub(crate) fn size(&self) -> [usize; 2] {
        [self.raw.width as usize, self.raw.height as usize]
    }

    pub(crate) fn mask(&self) -> Mask {
        let [width, height] = self.size();
        Mask {
            width,
            height,
            inside: self.coverage.iter().map(|held| *held >= 128).collect(),
        }
    }

    pub(crate) fn centre(&self) -> [f64; 2] {
        [self.raw.width, self.raw.height].map(|side| f64::from(side) / 2.0)
    }

    fn stated_focal(&self) -> Option<f64> {
        let stated = self.raw.focal_length_px;
        stated
            .filter(|focal| focal.is_finite() && *focal > 0.0)
            .or(self.camera.map(|camera| camera.focal))
    }

    pub(crate) fn focal(&self) -> f64 {
        let longer = f64::from(self.raw.width.max(self.raw.height));
        self.stated_focal().unwrap_or(FOCAL_GUESS * longer)
    }

    fn outline(&self) -> Result<&Outline, StageError> {
        self.outline.as_ref().ok_or_else(|| {
            refused(format!(
                "Nothing is marked as the part in {}.",
                self.raw.display_name
            ))
        })
    }
}

pub(crate) fn refused(reason: impl Into<String>) -> StageError {
    StageError::Diagnosed(diagnostic(reason))
}

fn diagnostic(reason: impl Into<String>) -> Diagnostic {
    Diagnostic {
        stage: StageKind::Reconstruction,
        reason: reason.into(),
        subject: None,
    }
}

/// A part with the cameras in whose frame it stands.
struct Made {
    part: ParametricRepresentation,
    cameras: Vec<(ContentAddress, Camera)>,
    views: Vec<ViewUse>,
    notices: Vec<String>,
}

fn extrusion(
    name: &str,
    flat: &Flat,
    plane: &Plane,
    depth: f64,
    boolean: BooleanOperation,
) -> Feature {
    Feature {
        name: name.to_owned(),
        operation: FeatureOperation::Extrusion {
            sketch: flat.sketch(plane),
            depth,
            boolean,
        },
    }
}

pub(crate) fn used(photo: &Photo, status: ViewStatus, diagnostic: Option<String>) -> ViewUse {
    ViewUse {
        image: photo.raw.image,
        status,
        diagnostic,
    }
}

/// The angle in degrees between the lines of two directions, opposite ones included.
fn between(one: &Vector, two: &Vector) -> f64 {
    let apart = angle(one, two).to_degrees();
    apart.min(180.0 - apart)
}

/// Whether an assigned axis is one: two unit vectors along different axes of the object.
fn is_sound(axis: &ViewAxis) -> bool {
    let along = |vector: &Vector| {
        let ones = vector.iter().filter(|part| part.abs() == 1.0).count();
        let zeros = vector.iter().filter(|part| **part == 0.0).count();
        ones == 1 && zeros == 2
    };
    let square = axis.towards.iter().zip(&axis.up).all(|(a, b)| a * b == 0.0);
    along(&axis.towards) && along(&axis.up) && square
}

impl ContourParts {
    pub(crate) async fn photos(
        context: &dyn StageContext,
        views: &ReconstructionViews,
        choices: &UserChoices,
    ) -> Result<Vec<Photo>, StageError> {
        let poses = match views.poses {
            Some(poses) => read_artefact(context, poses).await?.views,
            None => Vec::new(),
        };
        let mut photos = Vec::with_capacity(views.images.len());
        for (image, mask) in views.images.iter().zip(&views.masks) {
            let raw = read_artefact(context, *image).await?;
            let mask = read_artefact(context, *mask).await?;
            let coverage = read_all(context, mask.coverage.address).await?;
            if mask.image != raw.image
                || coverage.len() as u64 != u64::from(raw.width) * u64::from(raw.height)
            {
                return Err(StageError::Artefact(
                    "a mask belongs to another image".to_owned(),
                ));
            }
            let size = [raw.width as usize, raw.height as usize];
            let outline = outline_of(&coverage, size, &Attempt(context)).map_err(stage_error)?;
            let pose = poses.iter().find(|pose| pose.image == raw.image);
            let axis = choices.axes.iter().find(|axis| axis.image == raw.image);
            if axis.is_some_and(|axis| !is_sound(axis)) {
                return Err(refused(format!(
                    "The axis assigned to {} is none: choose the side of the object that faces the camera, and the one that points up.",
                    raw.display_name
                )));
            }
            photos.push(Photo {
                camera: pose.map(|pose| Camera {
                    rotation: pose.rotation,
                    translation: pose.translation,
                    focal: pose.focal_length_px,
                    centre: pose.principal_point,
                }),
                axis: axis.copied(),
                raw,
                coverage,
                outline,
            });
            context.work_unit_done();
        }
        Ok(photos)
    }

    /// Millimetres for one unit of the frame, from a signal that is accepted or that waits only for the object. The depth axis in which a pick on the object may not run, since a part without a scale is not drawn to its depth, is `normal`.
    async fn scale(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        normal: &Vector,
    ) -> Result<Option<f64>, StageError> {
        let Some(calibration) = views.calibration else {
            return Ok(None);
        };
        let result = read_artefact(context, calibration).await?;
        if let Some(scale) = result.scale() {
            return Ok(Some(scale));
        }
        if matches!(result, CalibrationResult::Conflicting { .. }) {
            return Ok(None);
        }
        for verdict in result.verdicts() {
            let SignalDecision::Provisional {
                millimetres_per_unit: Some(scale),
            } = verdict.decision
            else {
                continue;
            };
            let signal = read_artefact(context, verdict.signal).await?;
            if let SignalReading::Measurement {
                endpoints: MeasurementEndpoints::Object { points, .. },
                ..
            } = signal.reading
            {
                let along = subtract(&points[1], &points[0]);
                let depth = (0..3).map(|axis| along[axis] * normal[axis]).sum::<f64>();
                if depth.abs() > self.limits.scale_error * norm(&along) {
                    return Err(refused(
                        "Measure between two points of the part's front face: until a scale is known, its depth is not drawn to scale.",
                    ));
                }
            }
            return Ok(Some(scale));
        }
        Ok(None)
    }

    /// The depth in units of the frame, which only the user can give (`A-095`).
    pub(crate) async fn depth(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        choices: &UserChoices,
        normal: &Vector,
        notices: &mut Vec<String>,
    ) -> Result<(f64, bool), StageError> {
        let ask = |reason: &str| {
            Err(StageError::Question(
                Question::ExtrusionDepth,
                diagnostic(reason),
            ))
        };
        let Some(millimetres) = choices.extrusion_depth else {
            return ask(
                "One photo does not show how deep the part is. Enter its depth in millimetres, measured square to the face that the photo shows.",
            );
        };
        if !(millimetres.is_finite() && millimetres > 0.0) {
            return ask("The part's depth has to be a positive number of millimetres.");
        }
        Ok(match self.scale(context, views, normal).await? {
            Some(scale) => (millimetres / scale, true),
            None => {
                notices.push(NO_SCALE.to_owned());
                (millimetres, false)
            }
        })
    }

    pub(crate) fn primary(photos: &[Photo]) -> Result<usize, StageError> {
        let candidates: Vec<Candidate> = photos
            .iter()
            .map(|photo| {
                let mask = photo.mask();
                Candidate {
                    image: photo.raw.image,
                    posed: photo.camera.is_some(),
                    has_axis: photo.axis.is_some(),
                    closed: mask.is_closed(),
                    share: mask.share(),
                }
            })
            .collect();
        primary_view(&candidates).ok_or_else(|| StageError::Artefact("the set is empty".to_owned()))
    }

    /// Whether two of the directions cross at an angle that fixes a place.
    fn crossing(&self, directions: &[Vector]) -> bool {
        directions.iter().enumerate().any(|(at, one)| {
            let mut later = directions[at + 1..].iter();
            later.any(|two| between(one, two) >= self.limits.view_angle)
        })
    }

    /// Whether the directions of the posed photographs cross.
    fn is_crossed(&self, photos: &[Photo]) -> bool {
        let seen = |photo: &Photo| photo.camera.map(|camera| camera.direction());
        self.crossing(&photos.iter().filter_map(seen).collect::<Vec<_>>())
    }

    /// Where the middle of the object stands, from the middles of its outlines in posed photographs whose directions cross. Along one line of sight, any distance fits.
    pub(crate) fn middle(&self, photos: &[Photo]) -> Option<Vector> {
        if !self.is_crossed(photos) {
            return None;
        }
        let seen: Vec<(&Camera, [f64; 2])> = photos
            .iter()
            .filter_map(|photo| {
                let flat = Flat::of(photo.outline.as_ref()?, |place| Some(*place))?;
                let [low, high] = flat.bounds();
                let middle = [0, 1].map(|axis| f64::midpoint(low[axis], high[axis]));
                Some((photo.camera.as_ref()?, middle))
            })
            .collect();
        triangulate(seen)
    }

    /// Extrudes the outline of one photograph (`A-065`).
    async fn extruded(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        choices: &UserChoices,
        photos: &[Photo],
    ) -> Result<Made, StageError> {
        let primary = Self::primary(photos)?;
        let photo = &photos[primary];
        let outline = photo.outline()?;
        let mut notices = Vec::new();
        let marked = choices.rectangle.as_ref().filter(|marked| {
            let mut corners = marked.corners.iter();
            corners.all(|corner| corner.image == photo.raw.image)
        });
        let level = match photo.camera.filter(|_| choices.target_is_level) {
            Some(camera) if self.has_target(context, views, photo).await? => Some(camera),
            _ => None,
        };
        let (plane, camera, flat) = if let Some(camera) = level {
            // The target gives the frame, in whose third coordinate zero is its plane.
            let away = if camera.position()[2] > 0.0 {
                -1.0
            } else {
                1.0
            };
            let plane = Plane {
                origin: [0.0; 3],
                x: [1.0, 0.0, 0.0],
                y: [0.0, away, 0.0],
            };
            let flat = Flat::of(outline, |pixel| plane.meets(&camera, pixel));
            (plane, camera, flat)
        } else if let Some(marked) = marked {
            let found = Rectified::of(marked).map_err(refused)?;
            let camera = found.camera(photo.focal(), photo.centre()).ok_or_else(|| {
                refused("The marked corners do not fit a rectangle that a camera could see so.")
            })?;
            let plane = Plane {
                origin: [0.0; 3],
                x: IDENTITY[0],
                y: IDENTITY[1],
            };
            (plane, camera, Flat::of(outline, |pixel| found.flat(pixel)))
        } else {
            notices.push(AS_TAKEN.to_owned());
            // At a depth of one focal length, one unit is one pixel.
            let own = Camera {
                rotation: IDENTITY,
                translation: [0.0; 3],
                focal: photo.focal(),
                centre: photo.centre(),
            };
            let (camera, distance) = self.stand(photos, photo, &own);
            let plane = Plane::across(&camera, distance);
            let flat = Flat::of(outline, |pixel| plane.meets(&camera, pixel));
            (plane, camera, flat)
        };
        context.work_unit_done();
        let flat = flat.ok_or_else(|| {
            refused("The part reaches beyond the horizon of the plane that was marked.")
        })?;
        if outline.divided {
            notices.push(format!(
                "The mask of {} holds separate regions, and only the largest one became the part.",
                photo.raw.display_name
            ));
        }
        let normal = plane.normal();
        let (depth, scaled) = self
            .depth(context, views, choices, &normal, &mut notices)
            .await?;
        let as_taken = level.is_none() && marked.is_none();
        // The middle of the object is known for a set, and its front face stands half a depth nearer.
        let plane = if as_taken && self.is_centred(photos, photo) {
            plane.shifted(-depth / 2.0)
        } else {
            plane
        };
        if photo.stated_focal().is_some() && scaled {
            let [low, high] = flat.bounds();
            let diagonal = norm(&[high[0] - low[0], high[1] - low[1], depth]);
            let from = subtract(&camera.position(), &plane.origin);
            let along = |axis: &Vector| (0..3).map(|at| from[at] * axis[at]).sum::<f64>();
            let (mut foot, mut height) = ([along(&plane.x), along(&plane.y)], along(&normal).abs());
            if camera.focal > photo.focal() {
                // An assigned axis takes the photo for one from far away, which it was not.
                let centre = photo.centre();
                foot = [0, 1].map(|at| centre[at] - camera.centre[at]);
                height = photo.focal();
            }
            let shift = flat.shift(foot, height, depth);
            if shift > self.limits.shift * diagonal {
                return Err(refused(
                    "The photo shows side walls of the part, which spoil its outline. Take one squarely over the part, from farther away.",
                ));
            }
        }
        let part = ParametricRepresentation {
            features: vec![extrusion(
                "profile",
                &flat,
                &plane,
                depth,
                BooleanOperation::Union,
            )],
        };
        let mut uses = vec![used(photo, ViewStatus::Conditioned, None)];
        let mut cameras = self.cameras(
            photos,
            photo,
            camera,
            level.is_some() || photo.camera.is_some(),
        );
        cameras.sort_by_key(|(image, _)| *image);
        let others: Vec<&Photo> = photos
            .iter()
            .filter(|other| other.raw.image != photo.raw.image)
            .collect();
        // The cameras of the others hold in the frame of the poses or of the axes, so the part has to stand at a known place in the same frame.
        let apart = if photo.camera.is_none() {
            (!as_taken).then_some(NOT_PLACED)
        } else if photo.camera != Some(camera)
            || !(self.is_centred(photos, photo) || self.has_target(context, views, photo).await?)
        {
            Some(NOT_PLACED)
        } else {
            (!scaled).then_some(NOT_TO_SCALE)
        };
        if !others.is_empty() {
            let mesh = match apart {
                Some(reason) => Err(reason.to_owned()),
                None => self.built(context, &part).await?,
            };
            for other in others {
                let own = cameras.iter().find(|(image, _)| *image == other.raw.image);
                uses.push(match (own, &mesh) {
                    (Some((_, camera)), Ok(mesh)) => {
                        let compared = compare(mesh, camera, other);
                        context.work_unit_done();
                        used(
                            other,
                            ViewStatus::Checked,
                            compared.mismatch(&self.limits.route),
                        )
                    }
                    (Some(_), Err(reason)) => {
                        used(other, ViewStatus::Unused, Some(reason.clone()))
                    }
                    (None, _) => used(
                        other,
                        ViewStatus::Unused,
                        Some("It is not known from where this photo shows the part. Assign an axis to it.".to_owned()),
                    ),
                });
            }
        }
        Ok(Made {
            part,
            cameras,
            views: uses,
            notices,
        })
    }

    /// Whether a printed target that this photograph shows set its camera.
    async fn has_target(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        photo: &Photo,
    ) -> Result<bool, StageError> {
        let Some(calibration) = views.calibration else {
            return Ok(false);
        };
        let result = read_artefact(context, calibration).await?;
        for verdict in result.verdicts() {
            if matches!(verdict.decision, SignalDecision::Refused { .. }) {
                continue;
            }
            let signal = read_artefact(context, verdict.signal).await?;
            if let SignalReading::Target { corners, .. } = &signal.reading
                && corners.iter().all(|corner| corner.image == photo.raw.image)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the frame puts the middle of the object at a known place.
    fn is_centred(&self, photos: &[Photo], primary: &Photo) -> bool {
        match primary.camera {
            Some(_) => self.middle(photos).is_some(),
            None => primary.axis.is_some() && photos.len() > 1,
        }
    }

    /// The camera of a photograph that nothing rectifies, and how far in front of it the part stands: in the frame of the poses, in that of the assigned axes, or in its own.
    fn stand(&self, photos: &[Photo], photo: &Photo, own: &Camera) -> (Camera, f64) {
        if let Some(camera) = photo.camera {
            let middle = self.middle(photos).map(|middle| camera.place(&middle)[2]);
            // Without a second view the line of sight meets the plane of the target that gave the pose.
            let plane = Plane {
                origin: [0.0; 3],
                x: IDENTITY[0],
                y: IDENTITY[1],
            };
            let depth = middle.or_else(|| {
                let place = plane.meets(&camera, &camera.centre)?;
                Some(camera.place(&[place[0], place[1], 0.0])[2])
            });
            if let Some(depth) = depth.filter(|depth| *depth > 0.0) {
                return (camera, depth);
            }
        }
        if let Some(axis) = photo.axis.filter(|_| photos.len() > 1)
            && let Some(flat) = photo
                .outline
                .as_ref()
                .and_then(|outline| Flat::of(outline, |place| Some(*place)))
        {
            return (assigned(photo, &axis, &flat, 1.0), photo.focal() * FAR);
        }
        let camera = Camera {
            translation: [0.0, 0.0, own.focal],
            ..*own
        };
        (camera, own.focal)
    }

    /// The cameras of all views in the frame in which the primary one has `camera`. Without poses, the views with an axis get theirs from the outlines.
    fn cameras(
        &self,
        photos: &[Photo],
        primary: &Photo,
        camera: Camera,
        posed: bool,
    ) -> Vec<(ContentAddress, Camera)> {
        let mut cameras = vec![(primary.raw.image, camera)];
        for other in photos {
            if other.raw.image == primary.raw.image {
                continue;
            }
            let own = if posed && primary.camera.is_some() {
                other.camera
            } else {
                None
            };
            cameras.extend(own.map(|camera| (other.raw.image, camera)));
        }
        if !posed && primary.axis.is_some() {
            let flats = aligned(photos, primary, self.limits.view_angle);
            for (other, flat, size) in flats {
                if other.raw.image != primary.raw.image
                    && let Some(axis) = other.axis
                {
                    cameras.push((other.raw.image, assigned(other, &axis, &flat, size)));
                }
            }
        }
        cameras
    }

    /// Compiles a part, or gives the reason for which it has no solid.
    pub(crate) async fn built(
        &self,
        context: &dyn StageContext,
        part: &ParametricRepresentation,
    ) -> Result<Result<Mesh, String>, StageError> {
        let stored = write_artefact(context, part).await?;
        let report = self.compiler.compile(context, stored).await?;
        let report = read_artefact(context, report).await?;
        match report.solid {
            Some(solid) => read_mesh(context, solid).await.map(Ok),
            None => {
                let last = report.attempts.into_iter().next_back();
                let error = last.and_then(|attempt| attempt.error);
                Ok(Err(error.map_or_else(
                    || "it has no solid".to_owned(),
                    |error| error.reason,
                )))
            }
        }
    }

    /// Intersects the outlines of the views that have a direction (`A-151`), or says why that gives no part.
    async fn intersected(
        &self,
        context: &dyn StageContext,
        photos: &[Photo],
    ) -> Result<Result<Made, String>, StageError> {
        let posed: Vec<&Photo> = photos
            .iter()
            .filter(|photo| photo.camera.is_some())
            .collect();
        let by_pose = self.is_crossed(photos);
        let axes: Vec<&Photo> = photos.iter().filter(|photo| photo.axis.is_some()).collect();
        let towards = |photo: &&Photo| photo.axis.map(|axis| axis.towards);
        let by_axis = self.crossing(&axes.iter().filter_map(towards).collect::<Vec<_>>());
        // Each prism: its photograph, its camera, and its outline on a plane through the middle.
        let mut prisms: Vec<(&Photo, Camera, Flat, Plane)> = Vec::new();
        if by_pose {
            let Some(middle) = self.middle(photos) else {
                return Ok(Err(
                    "The outlines of the photos have no common place.".to_owned()
                ));
            };
            for photo in posed {
                let (Some(camera), outline) = (photo.camera, photo.outline()?) else {
                    continue;
                };
                let depth = camera.place(&middle)[2];
                let plane = Plane::across(&camera, depth);
                let flat = Flat::of(outline, |pixel| plane.meets(&camera, pixel));
                let Some(flat) = flat.filter(|_| depth > 0.0) else {
                    return Ok(Err("A photo was taken from inside the object.".to_owned()));
                };
                prisms.push((photo, camera, flat, plane));
            }
        } else if by_axis {
            for photo in &axes {
                photo.outline()?;
            }
            let first = axes[0];
            for (photo, flat, size) in aligned(photos, first, self.limits.view_angle) {
                let Some(axis) = photo.axis else { continue };
                let camera = assigned(photo, &axis, &flat, size);
                let depth = photo.focal() * FAR * size;
                let plane = Plane::across(&camera, depth);
                let Some(flat) = photo.outline.as_ref().and_then(|outline| {
                    Flat::of(outline, |pixel| {
                        let [u, v] = camera.normalise(pixel);
                        Some([u * depth, v * depth])
                    })
                }) else {
                    continue;
                };
                prisms.push((photo, camera, flat, plane));
            }
        } else {
            return Ok(Err(
                "No two photos have known viewing directions that cross.".to_owned(),
            ));
        }
        let largest = prisms
            .iter()
            .map(|(_, _, flat, _)| {
                let [low, high] = flat.bounds();
                (high[0] - low[0]).hypot(high[1] - low[1])
            })
            .fold(0.0, f64::max);
        let reach = BEYOND * largest;
        let feature = |at: usize, first: bool| {
            let (photo, _, flat, plane) = &prisms[at];
            let boolean = if first {
                BooleanOperation::Union
            } else {
                BooleanOperation::Intersection
            };
            let name = format!("outline of {}", photo.raw.display_name);
            extrusion(&name, flat, &plane.shifted(-reach), 2.0 * reach, boolean)
        };
        // An outline that cuts nothing away, such as that of the back beside the front, is no feature of the part (`A-023`). It is held against the part like the others.
        let mut features: Vec<Feature> = Vec::new();
        let mut cutting = Vec::new();
        let mut mesh = None;
        for (at, (photo, camera, ..)) in prisms.iter().enumerate() {
            features.push(feature(at, features.is_empty()));
            let part = ParametricRepresentation {
                features: features.clone(),
            };
            match self.built(context, &part).await? {
                Ok(solid) => {
                    mesh = Some(solid);
                    cutting.push(at);
                }
                Err(reason) => {
                    let fits = |mesh: &Mesh| {
                        let compared = compare(mesh, camera, photo);
                        compared.mismatch(&self.limits.route).is_none()
                    };
                    if !mesh.as_ref().is_some_and(fits) {
                        return Ok(Err(format!(
                            "The outlines of the photos do not intersect in a solid: {reason}."
                        )));
                    }
                    features.pop();
                }
            }
            context.work_unit_done();
        }
        let Some(mesh) = mesh else {
            return Ok(Err("The photos show no outline.".to_owned()));
        };
        let part = ParametricRepresentation { features };
        for (photo, camera, ..) in &prisms {
            let compared = compare(&mesh, camera, photo);
            context.work_unit_done();
            if let Some(reason) = compared.mismatch(&self.limits.route) {
                return Ok(Err(format!(
                    "The intersection of the outlines does not fit {}. {reason}",
                    photo.raw.display_name
                )));
            }
        }
        let conditioned: Vec<_> = cutting.iter().map(|at| prisms[*at].0.raw.image).collect();
        let checked: Vec<_> = prisms.iter().map(|(photo, ..)| photo.raw.image).collect();
        let views = photos.iter().map(|photo| {
            if conditioned.contains(&photo.raw.image) {
                used(photo, ViewStatus::Conditioned, None)
            } else if checked.contains(&photo.raw.image) {
                used(photo, ViewStatus::Checked, None)
            } else {
                let reason = if by_pose {
                    "Where this photo was taken from could not be found, and an assigned axis is not mixed with found cameras."
                } else {
                    "No axis is assigned to this photo."
                };
                used(photo, ViewStatus::Unused, Some(reason.to_owned()))
            }
        });
        Ok(Ok(Made {
            part,
            views: views.collect(),
            cameras: prisms
                .iter()
                .map(|(photo, camera, ..)| (photo.raw.image, *camera))
                .collect(),
            notices: Vec::new(),
        }))
    }

    async fn make(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<ReconstructionOutput, StageError> {
        let choices = match views.choices {
            Some(choices) => read_artefact(context, choices).await?,
            None => UserChoices::default(),
        };
        let photos = Self::photos(context, views, &choices).await?;
        let made = if photos.len() < 2 {
            self.extruded(context, views, &choices, &photos).await?
        } else {
            match self.intersected(context, &photos).await? {
                Ok(made) => made,
                Err(reason) => {
                    let made = self.extruded(context, views, &choices, &photos).await;
                    let mut made = made.map_err(|error| match error {
                        // The user is asked for a depth only because the photos did not give the part together.
                        StageError::Question(question, mut asked) => {
                            asked.reason = format!("{reason} {}", asked.reason);
                            StageError::Question(question, asked)
                        }
                        error => error,
                    })?;
                    made.notices.insert(
                        0,
                        format!("{reason} The part was made from one photo instead."),
                    );
                    made
                }
            }
        };
        let part = write_artefact(context, &made.part).await?;
        // No three views fix a point of these surfaces, so nothing passes the support test.
        let tags = ProvenanceTags {
            solid: part.address(),
            regions: Vec::new(),
        };
        let unregistered = photos
            .iter()
            .map(|photo| photo.raw.image)
            .filter(|image| !made.cameras.iter().any(|(own, _)| own == image));
        let poses = CameraPoses {
            unregistered: unregistered.collect(),
            views: made
                .cameras
                .iter()
                .map(|(image, camera)| CameraPose {
                    image: *image,
                    rotation: camera.rotation,
                    translation: camera.translation,
                    focal_length_px: camera.focal,
                    principal_point: camera.centre,
                    reprojection_error_px: None,
                })
                .collect(),
        };
        let report = RouteReport {
            route: None,
            manual: false,
            components: Vec::new(),
            views: made.views,
            notices: made.notices,
        };
        let provenance = write_artefact(context, &tags).await?;
        Ok(ReconstructionOutput {
            poses: Some(write_artefact(context, &poses).await?),
            report: Some(write_artefact(context, &report).await?),
            ..ReconstructionOutput::of(ReconstructedShape::Parametric(part), provenance)
        })
    }
}

pub(crate) fn compare(
    mesh: &Mesh,
    camera: &Camera,
    photo: &Photo,
) -> orchestrator::reconstruction::Agreement {
    let surface = Surface {
        corners: &mesh.positions,
        faces: &mesh.triangles,
    };
    agreement(surface, camera, &photo.mask())
}

/// The camera of a view with an assigned axis, seen as if from far away, with one unit of the frame as `1 / size` pixels at the origin, where the middle of its outline lies.
fn assigned(photo: &Photo, axis: &ViewAxis, flat: &Flat, size: f64) -> Camera {
    let [low, high] = flat.bounds();
    let focal = photo.focal() * FAR;
    let down = scale(&axis.up, -1.0);
    let away = scale(&axis.towards, -1.0);
    Camera {
        rotation: [cross(&down, &away), down, away],
        translation: [0.0, 0.0, focal * size],
        focal,
        centre: [0, 1].map(|at| f64::midpoint(low[at], high[at])),
    }
}

/// The photographs with an axis, each with its outline in pixels and the units of the frame for one of its pixels, from the extent that it shares with one whose size is known. The first is `first`, whose pixels are the units.
fn aligned<'a>(photos: &'a [Photo], first: &'a Photo, apart: f64) -> Vec<(&'a Photo, Flat, f64)> {
    let flat = |photo: &Photo| Flat::of(photo.outline.as_ref()?, |place| Some(*place));
    let mut rest: Vec<(&Photo, ViewAxis, Flat)> = photos
        .iter()
        .filter(|photo| photo.raw.image != first.raw.image)
        .filter_map(|photo| Some((photo, photo.axis?, flat(photo)?)))
        .collect();
    let (Some(axis), Some(own)) = (first.axis, flat(first)) else {
        return Vec::new();
    };
    let extent = |axis: &ViewAxis, flat: &Flat, along: &Vector| {
        let [low, high] = flat.bounds();
        // Either of the photograph's own axes runs along the shared one.
        let up = (0..3).map(|at| axis.up[at] * along[at]).sum::<f64>().abs();
        if up > 0.5 {
            high[1] - low[1]
        } else {
            high[0] - low[0]
        }
    };
    let mut known: Vec<(&Photo, ViewAxis, Flat, f64)> = vec![(first, axis, own, 1.0)];
    loop {
        let found = rest.iter().enumerate().find_map(|(at, (_, axis, flat))| {
            let crosses = |other: &ViewAxis| between(&other.towards, &axis.towards) >= apart;
            let beside = known.iter().find(|(_, other, ..)| crosses(other));
            // Two photographs along one line share both extents of the outline, of which the upright one decides.
            let (_, other, own, size) = beside.or_else(|| known.first())?;
            let shared = if crosses(other) {
                unit(&cross(&axis.towards, &other.towards))
            } else {
                other.up
            };
            let whole = extent(other, own, &shared) * size;
            Some((at, whole / extent(axis, flat, &shared)))
        });
        let Some((at, size)) = found else { break };
        let (photo, axis, flat) = rest.remove(at);
        known.push((photo, axis, flat, size));
    }
    known
        .into_iter()
        .map(|(photo, _, flat, size)| (photo, flat, size))
        .collect()
}

impl Component for ContourParts {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "contour-extrusion".to_owned(),
            contract: contract_version(ComponentKind::ReconstructionModel),
        }
    }
}

impl ReconstructionModel for ContourParts {
    fn routes(&self) -> &[Route] {
        &[]
    }

    // Nothing here draws random numbers that a seed could change.
    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(self.make(context, views))
    }
}
