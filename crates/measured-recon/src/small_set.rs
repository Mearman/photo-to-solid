//! The route of small photo sets: poses from a prior or from registration, then silhouette carving, opened by depth where a prior shows it (`A-066`, `A-038`).

use crate::camera::Camera;
use crate::hull::{
    Bounds, Carving, DepthMap, Eligibility, Field, Posed, Sight, bounds, carve, diagonal,
};
use crate::priors::{DepthVerdict, SensorDepth, check_depth, points_of, poses_agree};
use crate::registration::{View, errors, register};
use crate::silhouette::Mask;
use crate::support::{Evidence, SupportLimits};
use crate::tracks::{Matches, Tracks};
use crate::work::{ReconError, Work};

/// The largest error in pixels of a feature that supports a point under given poses.
const ERROR_MAX: f64 = 4.0;

/// What a small set is reconstructed from.
#[derive(Clone, Copy, Debug)]
pub struct SmallSet<'a> {
    /// The views with their features.
    pub views: &'a [View],
    /// The verified matches between them.
    pub matches: &'a [Matches],
    /// The mask of each view.
    pub masks: &'a [Mask],
    /// By which share the focal lengths may be wrong, or `None` where metadata gives them.
    pub focal_error: Option<f64>,
    /// The cameras of a pose prior.
    pub poses: Option<&'a [Option<Camera>]>,
    /// The depth priors. Each map's camera has the intrinsics of the depth image, and its pose is not read.
    pub depths: &'a [SensorDepth],
    /// What one unit of a reading measures in the frame of the pose prior, where `A-090` accepts the sensor's scale.
    pub accepted_scale: Option<f64>,
    /// The thresholds of carving. `reprojection_max` also decides about the pose prior.
    pub eligibility: Eligibility,
    /// The thresholds of the support test, with `depth_max` as a share of the object's diagonal.
    pub support: SupportLimits,
    /// The steps along the longest side of the object.
    pub steps: usize,
}

/// Where the poses came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoseSource {
    /// The prior, which agreed with the features.
    Prior,
    /// Registration, since there was no prior.
    Registration,
    /// Registration, since the prior disagreed with the features and was discarded.
    PriorReplaced,
}

/// The poses of a set.
#[derive(Clone, Debug, PartialEq)]
pub struct Posing {
    /// The camera of each view that has one.
    pub cameras: Vec<Option<Camera>>,
    /// The mean error of each view in pixels.
    pub errors: Vec<Option<f64>>,
    /// The points that the features show.
    pub tracks: Tracks,
    /// Where the poses came from.
    pub source: PoseSource,
}

/// What the route gives.
#[derive(Clone, Debug, PartialEq)]
pub struct Carved {
    /// The solid.
    pub field: Field,
    /// Whether the photographs measured the surface at each sample of the field.
    pub measured: Vec<bool>,
    /// The poses.
    pub posing: Posing,
    /// The views that were carved with.
    pub used: Vec<usize>,
    /// What became of each depth prior.
    pub depths: Vec<DepthVerdict>,
    /// The bounds of the object.
    pub bounds: Bounds,
}

impl SmallSet<'_> {
    /// Decides where the poses come from, and finds them (`A-038`).
    ///
    /// # Errors
    /// Returns that the photos could not be placed.
    pub fn pose(&self, work: &dyn Work) -> Result<Posing, ReconError> {
        let features: Vec<_> = self
            .views
            .iter()
            .map(|view| view.features.clone())
            .collect();
        if let Some(cameras) = self.poses
            && poses_agree(
                cameras,
                self.views,
                self.matches,
                self.eligibility.reprojection_max,
            )
        {
            let tracks = points_of(cameras, self.views, self.matches, ERROR_MAX);
            return Ok(Posing {
                errors: errors(cameras, &features, &tracks),
                cameras: cameras.to_vec(),
                tracks,
                source: PoseSource::Prior,
            });
        }
        let found = register(self.views, self.matches, self.focal_error, &|| work.unit());
        let found = found.ok_or_else(|| {
            ReconError::Unfit("The photos show too little of the same places to find where they were taken from. Take more, with smaller steps between them.".to_owned())
        })?;
        let source = if self.poses.is_some() {
            PoseSource::PriorReplaced
        } else {
            PoseSource::Registration
        };
        Ok(Posing {
            cameras: found.cameras,
            errors: found.errors,
            tracks: found.tracks,
            source,
        })
    }

    /// Reconstructs the set. No dense stage runs.
    ///
    /// # Errors
    /// Returns why the set cannot be carved, in words for the user, a refusal of memory, or that the work was stopped.
    pub fn reconstruct(&self, work: &dyn Work) -> Result<Carved, ReconError> {
        let posing = self.pose(work)?;
        let views: Vec<usize> = (0..self.views.len())
            .filter(|view| posing.cameras[*view].is_some())
            .collect();
        let posed: Vec<Posed> = views
            .iter()
            .filter_map(|view| {
                Some(Posed {
                    camera: posing.cameras[*view]?,
                    error: posing.errors[*view],
                    closed: self.masks[*view].is_closed(),
                })
            })
            .collect();
        let used = self.eligibility.check(&posed).map_err(ReconError::Unfit)?;
        let sights = used
            .iter()
            .map(|at| Sight::new(posed[*at].camera, &self.masks[views[*at]], work));
        let sights = sights.collect::<Result<Vec<_>, _>>()?;
        let bounds = bounds(&sights, work)?;
        let used: Vec<usize> = used.into_iter().map(|at| views[at]).collect();
        let reach = self.support.depth_max * diagonal(&bounds);
        // A depth image belongs to the camera of its view, whatever pose the sensor itself reported.
        let (mut placed, mut kept) = (Vec::new(), Vec::new());
        for (at, depth) in self
            .depths
            .iter()
            .enumerate()
            .filter(|(_, depth)| used.contains(&depth.view))
        {
            if let Some(camera) = posing.cameras[depth.view] {
                let camera = Camera {
                    rotation: camera.rotation,
                    translation: camera.translation,
                    ..depth.map.camera
                };
                placed.push(SensorDepth {
                    view: depth.view,
                    map: DepthMap {
                        camera,
                        ..depth.map.clone()
                    },
                });
                kept.push(at);
            }
        }
        // Registration has a unit of its own, so a scale in the prior's frame says nothing there.
        let accepted = self
            .accepted_scale
            .filter(|_| posing.source == PoseSource::Prior);
        let checked = check_depth(&placed, &posing.tracks, accepted, reach);
        let mut depths = vec![DepthVerdict::Unchecked; self.depths.len()];
        for (at, verdict) in kept.into_iter().zip(&checked.verdicts) {
            depths[at] = *verdict;
        }
        let carving = Carving {
            sights: &sights,
            depths: &checked.maps,
            bounds,
            steps: self.steps,
        };
        let field = carve(&carving, work)?;
        let features: Vec<_> = self
            .views
            .iter()
            .map(|view| view.features.clone())
            .collect();
        let calibrated = accepted.map_or(&[][..], |_| &checked.maps);
        let holders = placed.iter().zip(&checked.verdicts);
        let holders = holders.filter(|(_, verdict)| matches!(verdict, DepthVerdict::Used { .. }));
        let readings: Vec<_> = holders
            .map(|(depth, _)| depth.view)
            .zip(calibrated)
            .collect();
        let limits = SupportLimits {
            depth_max: reach,
            ..self.support
        };
        let evidence = Evidence::new(
            &posing.cameras,
            &features,
            &posing.tracks,
            &readings,
            limits,
        );
        let measured = evidence.samples(&field, work)?;
        Ok(Carved {
            field,
            measured,
            posing,
            used,
            depths,
            bounds,
        })
    }
}
