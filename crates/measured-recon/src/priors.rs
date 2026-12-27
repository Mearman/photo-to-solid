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

/// The depth of a feature, and what the sensor reads there.
struct Compared {
    depth: f64,
    /// Between the pixels around the feature.
    reading: f64,
    /// The least and the most of the nine pixels around it. Where a surface is steep, or ends before another one, the feature lies anywhere between.
    range: [f64; 2],
}

impl Compared {
    /// How far the feature is from what the sensor reads around it, at a scale.
    fn off(&self, scale: f64) -> f64 {
        let [least, most] = self.range.map(|reading| reading * scale);
        (least - self.depth).max(self.depth - most).max(0.0)
    }
}

/// Compares a prior with the features that its view sees.
fn compared(depth: &SensorDepth, tracks: &Tracks) -> Vec<Compared> {
    let camera = &depth.map.camera;
    let seen = tracks
        .iter()
        .filter(|(_, track)| track.seen.contains_key(&depth.view));
    let pairs = seen.filter_map(|(_, track)| {
        let [x, y] = camera.project(&track.point)?;
        let around = (0..9).filter_map(|at| {
            let (dx, dy) = (f64::from(at % 3 - 1), f64::from(at / 3 - 1));
            depth.map.nearest([x + dx, y + dy])
        });
        let range = around.fold([f64::INFINITY, 0.0f64], |[least, most], reading| {
            [least.min(reading), most.max(reading)]
        });
        Some(Compared {
            depth: camera.place(&track.point)[2],
            reading: depth.map.at([x, y], f64::INFINITY)?,
            range,
        })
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
        .map(|own| own.depth / own.reading)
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
            } else if pairs.iter().any(|own| own.off(scale) > bound) {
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
