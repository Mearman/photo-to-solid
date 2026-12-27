//! The measured route: registration, depth maps, fusion, and a closed solid from the depths and the silhouettes (`A-150`).
//!
//! Upstream closes its cloud with a Poisson surface. Here the masks of the object are known, so the solid is what the silhouettes allow less what the fused depths show to be empty. A place that no photo shows keeps the silhouettes' shape and the tag `inferred`.

use core_contracts::names::StageKind;
use core_contracts::stage::StageError;
use orchestrator::compute::Run;

use crate::camera::Camera;
use crate::depth_maps::{Depths, Photo, depths, narrowed, range, sources};
use crate::fusion::{Agreement, Fused, filter, fuse};
use crate::hull::{Carving, DepthMap, Field, Sight, bounds, carve, diagonal};
use crate::linear::Vector;
use crate::priors::{DepthVerdict, SensorDepth, check_depth};
use crate::registration::{Registration, View, register};
use crate::silhouette::Mask;
use crate::support::{Evidence, SupportLimits};
use crate::tracks::Matches;
use crate::work::{ReconError, Work};

/// What the route works on.
#[derive(Clone, Debug)]
pub struct DenseSet<'a> {
    /// The views with their features.
    pub views: &'a [View],
    /// The verified matches between them.
    pub matches: &'a [Matches],
    /// By which share the focal lengths may be wrong, or `None` where metadata gives them.
    pub focal_error: Option<f64>,
    /// The photos in grey, each of the size of its view.
    pub greys: &'a [Vec<u8>],
    /// The mask of each view.
    pub masks: &'a [Mask],
    /// The depth priors, as in [`crate::small_set::SmallSet`].
    pub depths: &'a [SensorDepth],
    /// The thresholds of the support test, with `depth_max` as a share of the object's diagonal.
    pub support: SupportLimits,
    /// The steps along the longest side of the object.
    pub steps: usize,
    /// The registration of the same views and matches, where it has run already.
    pub registration: Option<Registration>,
}

/// What the route gives.
#[derive(Clone, Debug, PartialEq)]
pub struct Dense {
    /// The solid.
    pub field: Field,
    /// Whether the photographs measured the surface at each sample of the field.
    pub measured: Vec<bool>,
    /// The poses.
    pub registration: Registration,
    /// The fused cloud.
    pub cloud: Vec<Fused>,
    /// The depths that were searched in each placed view.
    pub ranges: Vec<[f64; 2]>,
    /// What became of each depth prior.
    pub depths: Vec<DepthVerdict>,
}

/// Puts the depth images of the placed views at the cameras that registration found.
#[must_use]
pub fn placed(depths: &[SensorDepth], cameras: &[Option<Camera>]) -> Vec<SensorDepth> {
    let own = depths.iter().filter_map(|depth| {
        let camera = cameras[depth.view]?;
        let camera = Camera {
            rotation: camera.rotation,
            translation: camera.translation,
            ..depth.map.camera
        };
        Some(SensorDepth {
            view: depth.view,
            map: DepthMap {
                camera,
                ..depth.map.clone()
            },
        })
    });
    own.collect()
}

/// The range of depths to search in a view: that of its points, narrowed by a checked prior.
#[must_use]
pub fn searched(
    camera: &Camera,
    size: [usize; 2],
    points: &[Vector],
    prior: Option<&DepthMap>,
    reach: f64,
) -> Option<[f64; 2]> {
    let own = range(camera, size, points)?;
    Some(prior.map_or(own, |prior| narrowed(own, prior, reach)))
}

impl DenseSet<'_> {
    /// Reconstructs the set. A pose prior has no part in it, because the many matches of a dense set fix the poses more tightly than a sensor does (`A-038`).
    ///
    /// # Errors
    /// Returns why the set gives no solid, in words for the user, what the runner of kernels does, or that the work was stopped.
    pub async fn reconstruct(&self, run: &Run<'_>, work: &dyn Work) -> Result<Dense, StageError> {
        let told = |error: ReconError| error.of_stage(StageKind::Reconstruction);
        let unfit = |reason: &str| told(ReconError::Unfit(reason.to_owned()));
        let registration = match self.registration.clone() {
            Some(found) => Some(found),
            None => register(self.views, self.matches, self.focal_error, work).map_err(told)?,
        };
        let registration = registration.ok_or_else(|| unfit("The photos show too little of the same places to find where they were taken from. Take more, with smaller steps between them."))?;
        let cameras = &registration.cameras;
        let views = || (0..self.views.len()).filter_map(|view| Some((view, cameras[view]?)));
        let sights = views().filter(|(view, _)| self.masks[*view].is_closed());
        let sights = sights
            .map(|(view, camera)| Sight::new(camera, &self.masks[view], work))
            .collect::<Result<Vec<_>, _>>()
            .map_err(told)?;
        if sights.len() < 2 {
            return Err(unfit(
                "At least two photos have to show the whole object, clear of the border.",
            ));
        }
        let bounds = bounds(&sights, work).map_err(told)?;
        let reach = self.support.depth_max * diagonal(&bounds);
        let placed = placed(self.depths, cameras);
        let checked = check_depth(&placed, &registration.tracks, None, reach);
        let used = placed
            .iter()
            .zip(&checked.verdicts)
            .filter(|(_, verdict)| matches!(verdict, DepthVerdict::Used { .. }));
        let priors: Vec<(usize, &DepthMap)> = used
            .map(|(depth, _)| depth.view)
            .zip(&checked.maps)
            .collect();
        let points: Vec<Vector> = registration
            .tracks
            .iter()
            .map(|(_, track)| track.point)
            .collect();
        let photos: Vec<Option<Photo>> = (0..self.views.len())
            .map(|view| {
                let [width, height] = self.views[view].size.map(|side| side as usize);
                cameras[view].map(|camera| Photo {
                    camera,
                    width,
                    height,
                    grey: self.greys[view].clone(),
                })
            })
            .collect();
        let mut maps: Vec<Option<Depths>> = Vec::new();
        let mut ranges = Vec::new();
        for (view, photo) in photos.iter().enumerate() {
            let prior = priors
                .iter()
                .find(|(own, _)| *own == view)
                .map(|(_, map)| *map);
            let range = photo.as_ref().and_then(|photo| {
                searched(
                    &photo.camera,
                    [photo.width, photo.height],
                    &points,
                    prior,
                    reach,
                )
            });
            let (Some(photo), Some(range)) = (photo, range) else {
                maps.push(None);
                continue;
            };
            let others: Vec<Photo> = sources(cameras, &registration.tracks, view)
                .iter()
                .filter_map(|other| photos[*other].clone())
                .collect();
            ranges.push(range);
            maps.push(Some(
                depths(run, photo, &others, &points, range, view).await?,
            ));
        }
        filter(&mut maps, &Agreement::MEASURED, work).map_err(told)?;
        let greys: Vec<&[u8]> = self.greys.iter().map(Vec::as_slice).collect();
        let cloud = fuse(&maps, &greys, &Agreement::MEASURED, work).map_err(told)?;
        let seen: Vec<DepthMap> = maps.into_iter().flatten().map(|maps| maps.map).collect();
        let carving = Carving {
            sights: &sights,
            depths: &seen,
            bounds,
            steps: self.steps,
        };
        let field = carve(&carving, work).map_err(told)?;
        let features: Vec<_> = self
            .views
            .iter()
            .map(|view| view.features.clone())
            .collect();
        let limits = SupportLimits {
            depth_max: reach,
            ..self.support
        };
        let mut evidence = Evidence::new(cameras, &features, &registration.tracks, &[], limits);
        evidence.extend(cloud.iter().map(|fused| (fused.point, fused.views.clone())));
        let measured = evidence.samples(&field, work).map_err(told)?;
        let mut verdicts = vec![DepthVerdict::Unchecked; self.depths.len()];
        let kept = (0..self.depths.len()).filter(|at| cameras[self.depths[*at].view].is_some());
        for (at, verdict) in kept.zip(&checked.verdicts) {
            verdicts[at] = *verdict;
        }
        Ok(Dense {
            field,
            measured,
            cloud,
            ranges,
            depths: verdicts,
            registration,
        })
    }
}
