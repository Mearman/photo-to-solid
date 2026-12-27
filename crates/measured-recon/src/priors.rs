//! Which pose and depth priors reconstruction may use (`A-038`).

use crate::camera::{Camera, triangulate};
use crate::hull::DepthMap;
use crate::linear::Vector;
use crate::registration::{View, median};
use crate::tracks::{Matches, Tracks};

/// Whether the cameras of a pose prior agree with the matched features: the mean error of the points that they triangulate stays within `error_max` in every view. A view without a prior, or no match at all, leaves nothing that agrees.
#[must_use]
pub fn poses_agree(
    cameras: &[Option<Camera>],
    views: &[View],
    matches: &[Matches],
    error_max: f64,
) -> bool {
    let mut sums = vec![(0.0, 0u32); views.len()];
    for found in matches {
        let [a, b] = found.views;
        let (Some(one), Some(two)) = (&cameras[a], &cameras[b]) else {
            return false;
        };
        for [i, j] in &found.pairs {
            let seen = [
                views[a].features[*i as usize],
                views[b].features[*j as usize],
            ];
            let point = triangulate([(one, seen[0]), (two, seen[1])]);
            let errors =
                point.map(|point| [one.error(&point, &seen[0]), two.error(&point, &seen[1])]);
            // A point behind a camera is as wrong as any.
            for (view, error) in [a, b].into_iter().zip(errors.unwrap_or([f64::INFINITY; 2])) {
                sums[view].0 += error.min(100.0 * error_max);
                sums[view].1 += 1;
            }
        }
    }
    let agrees = |(sum, count): &(f64, u32)| *count > 0 && sum / f64::from(*count) <= error_max;
    cameras.iter().all(Option::is_some) && sums.iter().all(agrees)
}

/// The points that the given cameras see at the matched features, for a set whose poses did not come from registration.
#[must_use]
pub fn points_of(
    cameras: &[Option<Camera>],
    views: &[View],
    matches: &[Matches],
    error_max: f64,
) -> Tracks {
    let features: Vec<_> = views.iter().map(|view| view.features.clone()).collect();
    let scene = crate::tracks::Scene {
        cameras,
        features: &features,
        error_max,
        angle_min: 1.5f64.to_radians(),
    };
    let mut tracks = Tracks::default();
    for found in matches {
        tracks.complete(found, &scene);
        tracks.triangulate(found, &scene);
    }
    for found in matches {
        tracks.merge(found, &scene);
    }
    tracks.filter(&scene);
    tracks
}

/// A depth image of a sensor for one view.
#[derive(Clone, Debug, PartialEq)]
pub struct SensorDepth {
    /// The view that it belongs to.
    pub view: usize,
    /// The readings, with the camera of the view scaled to their image.
    pub map: DepthMap,
}

/// Why a depth prior is not used, or how much of it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthVerdict {
    /// No feature that the view sees can check it.
    Unchecked,
    /// It disagrees with a feature.
    Disagrees,
    /// It is used, less this many readings that no other view confirms.
    Used {
        /// The readings that were discarded.
        discarded: usize,
    },
}

/// The depths that may be used, with a verdict for each prior in order.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckedDepth {
    /// The readings that passed both checks, in the reconstruction frame's unit. Those of a prior that failed are absent.
    pub maps: Vec<DepthMap>,
    /// The verdicts.
    pub verdicts: Vec<DepthVerdict>,
    /// What one unit of a reading measures in the reconstruction frame.
    pub scale: Option<f64>,
}

/// The depths of the features that a view sees, each with the reading there.
fn compared(depth: &SensorDepth, tracks: &Tracks) -> Vec<[f64; 2]> {
    let camera = &depth.map.camera;
    let seen = tracks
        .iter()
        .filter(|(_, track)| track.seen.contains_key(&depth.view));
    let pairs = seen.filter_map(|(_, track)| {
        let shown = camera.project(&track.point)?;
        // Across an edge the four readings around a feature belong to two surfaces, and either may be the feature's.
        Some([
            camera.place(&track.point)[2],
            depth.map.at(shown, f64::INFINITY)?,
        ])
    });
    pairs.collect()
}

/// Checks depth priors against the features that registration or a pose prior placed in `tracks`, and against each other. `accepted` is the size of one unit of a reading in the reconstruction frame where `A-090` accepts the sensor's own scale; without it the readings are scaled to the poses. `bound` is `support_depth_max` in the reconstruction frame's unit.
#[must_use]
pub fn check_depth(
    priors: &[SensorDepth],
    tracks: &Tracks,
    accepted: Option<f64>,
    bound: f64,
) -> CheckedDepth {
    let compared: Vec<_> = priors.iter().map(|prior| compared(prior, tracks)).collect();
    let mut ratios: Vec<f64> = compared
        .iter()
        .flatten()
        .map(|[depth, reading]| depth / reading)
        .collect();
    let fitted = (!ratios.is_empty()).then(|| median(&mut ratios));
    let Some(scale) = accepted.or(fitted) else {
        return CheckedDepth {
            maps: Vec::new(),
            verdicts: vec![DepthVerdict::Unchecked; priors.len()],
            scale: None,
        };
    };
    let judged: Vec<Option<DepthVerdict>> = compared
        .iter()
        .map(|pairs| {
            if pairs.is_empty() {
                Some(DepthVerdict::Unchecked)
            } else if pairs
                .iter()
                .any(|[depth, reading]| (reading * scale - depth).abs() > bound)
            {
                Some(DepthVerdict::Disagrees)
            } else {
                None
            }
        })
        .collect();
    let scaled: Vec<Option<DepthMap>> = priors
        .iter()
        .zip(&judged)
        .map(|(prior, verdict)| {
            verdict.is_none().then(|| {
                let depths = prior
                    .map
                    .depths
                    .iter()
                    .map(|depth| (f64::from(*depth) * scale) as f32);
                DepthMap {
                    depths: depths.collect(),
                    ..prior.map.clone()
                }
            })
        })
        .collect();
    let mut maps = Vec::new();
    let mut verdicts = Vec::new();
    for (at, (map, verdict)) in scaled.iter().zip(judged).enumerate() {
        let (Some(map), None) = (map, verdict) else {
            verdicts.push(verdict.unwrap_or(DepthVerdict::Unchecked));
            continue;
        };
        let others: Vec<&DepthMap> = scaled
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != at)
            .filter_map(|(_, map)| map.as_ref())
            .collect();
        let mut kept = map.clone();
        let mut discarded = 0;
        for (index, depth) in kept
            .depths
            .iter_mut()
            .enumerate()
            .filter(|(_, depth)| **depth > 0.0)
        {
            let pixel = [
                (index % map.width) as f64 + 0.5,
                (index / map.width) as f64 + 0.5,
            ];
            let point = map.camera.unproject(&pixel, f64::from(*depth));
            if !others.iter().any(|other| confirms(other, &point, bound)) {
                *depth = 0.0;
                discarded += 1;
            }
        }
        maps.push(kept);
        verdicts.push(DepthVerdict::Used { discarded });
    }
    CheckedDepth {
        maps,
        verdicts,
        scale: Some(scale),
    }
}

/// Whether the depth of another view shows a surface within `bound` of a point.
fn confirms(other: &DepthMap, point: &Vector, bound: f64) -> bool {
    let depth = other.camera.place(point)[2];
    let shown = other.camera.project(point);
    let reading = shown.and_then(|shown| other.at(shown, bound));
    reading.is_some_and(|reading| (reading - depth).abs() <= bound)
}
