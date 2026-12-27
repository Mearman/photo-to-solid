//! Finds the poses of views from their matched features alone.
//!
//! The order of the steps is that of `src/core/sfm/initPair.js`, `register.js`, and `refinePipeline.js` of WebSfM 1.2.0. What those do for lenses, camera rigs, moving shutters, control points, and models in several pieces is left out, because a photo here is one pinhole view of one object. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`.

use std::collections::{BTreeMap, BTreeSet};

use crate::bundle::{Adjustment, adjust};
use crate::camera::{Camera, parallax};
use crate::linear::{IDENTITY, Matrix, scale};
use crate::resection::resect;
use crate::tracks::{Matches, Scene, Tracks};
use crate::two_view::{Pair, essential, fundamental, place_second};
use crate::work::{ReconError, Work, finish_unit};

/// The largest error in pixels of a feature that a model keeps, the `reprjThreshold` of upstream.
pub const ERROR_MAX: f64 = 4.0;
/// The largest error in pixels of a match against its epipolar geometry.
pub const EPIPOLAR_MAX: f64 = 2.0;
/// The fewest matches that make two views neighbours, and the fewest points from which a view is placed.
pub const MATCHES_MIN: usize = 15;
/// The error in pixels up to which matches agree on the first pair's geometry.
const FIRST_ERROR: f64 = 1.5;
/// The smallest median angle in degrees between the first two views.
const FIRST_ANGLE: f64 = 2.0;
/// The smallest angle in degrees at which two views see a kept point.
const ANGLE_MIN: f64 = 1.5;
/// How many pairs are tried as the first one.
const CANDIDATES: usize = 24;

/// What is known of a view before its pose.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The width and height in pixels.
    pub size: [u32; 2],
    /// The focal length in pixels.
    pub focal: f64,
    /// The principal point in pixels.
    pub centre: [f64; 2],
    /// The places of its features in pixels.
    pub features: Vec<[f64; 2]>,
}

impl View {
    /// The camera of the view at the origin.
    #[must_use]
    pub const fn camera(&self) -> Camera {
        Camera {
            rotation: IDENTITY,
            translation: [0.0; 3],
            focal: self.focal,
            centre: self.centre,
        }
    }
}

/// The poses that the features gave.
#[derive(Clone, Debug, PartialEq)]
pub struct Registration {
    /// The camera of each view, or `None` for one that could not be placed.
    pub cameras: Vec<Option<Camera>>,
    /// The mean distance in pixels between each placed view's features and the points that they show.
    pub errors: Vec<Option<f64>>,
    /// The share of each view's matched features that its best neighbour also sees (`A-008`).
    pub shares: Vec<f64>,
    /// The points.
    pub tracks: Tracks,
}

impl Registration {
    /// The number of placed views.
    #[must_use]
    pub fn placed(&self) -> usize {
        self.cameras.iter().flatten().count()
    }
}

/// Keeps the matches that agree on one epipolar geometry, or `None` where too few do.
#[must_use]
pub fn verify(views: &[View], matches: &Matches) -> Option<Matches> {
    let places = pairs(views, matches);
    let agreed = fundamental(&places, EPIPOLAR_MAX, 2000)?;
    let kept = matches
        .pairs
        .iter()
        .zip(&agreed.inliers)
        .filter(|(_, inlier)| **inlier);
    let pairs: Vec<_> = kept.map(|(pair, _)| *pair).collect();
    (pairs.len() >= MATCHES_MIN).then_some(Matches {
        views: matches.views,
        pairs,
    })
}

fn pairs(views: &[View], matches: &Matches) -> Vec<Pair> {
    let [a, b] = matches.views;
    let place = |[i, j]: &[u32; 2]| {
        [
            views[a].features[*i as usize],
            views[b].features[*j as usize],
        ]
    };
    matches.pairs.iter().map(place).collect()
}

/// The share of each view's matched features that its best neighbour also sees: the most features matched in one other view, divided by those matched in any. A view without matches has none.
#[must_use]
pub fn shares(views: usize, matches: &[Matches]) -> Vec<f64> {
    let mut by_view: Vec<BTreeMap<usize, BTreeSet<u32>>> = vec![BTreeMap::new(); views];
    for found in matches {
        let [a, b] = found.views;
        for [i, j] in &found.pairs {
            by_view[a].entry(b).or_default().insert(*i);
            by_view[b].entry(a).or_default().insert(*j);
        }
    }
    let share = |neighbours: &BTreeMap<usize, BTreeSet<u32>>| {
        let any: BTreeSet<_> = neighbours.values().flatten().collect();
        let best = neighbours
            .values()
            .map(BTreeSet::len)
            .max()
            .unwrap_or_default();
        if any.is_empty() {
            0.0
        } else {
            best as f64 / any.len() as f64
        }
    };
    by_view.iter().map(share).collect()
}

/// The mean error of each placed view over the features that show a point.
#[must_use]
pub fn errors(
    cameras: &[Option<Camera>],
    features: &[Vec<[f64; 2]>],
    tracks: &Tracks,
) -> Vec<Option<f64>> {
    let mut sums = vec![(0.0, 0u32); cameras.len()];
    for (_, track) in tracks.iter() {
        for (view, feature) in &track.seen {
            if let Some(camera) = &cameras[*view] {
                sums[*view].0 += camera.error(&track.point, &features[*view][*feature as usize]);
                sums[*view].1 += 1;
            }
        }
    }
    sums.into_iter()
        .map(|(sum, count)| (count > 0).then(|| sum / f64::from(count)))
        .collect()
}

/// The first two cameras with how good a start they are.
struct Start {
    matches: usize,
    cameras: [Camera; 2],
    score: f64,
}

struct Builder<'a> {
    views: &'a [View],
    matches: &'a [Matches],
    features: Vec<Vec<[f64; 2]>>,
    groups: Vec<Option<usize>>,
    expected: Vec<f64>,
    focal_error: Option<f64>,
    cameras: Vec<Option<Camera>>,
    tracks: Tracks,
    work: &'a dyn Work,
}

/// Places as many views as their verified matches allow, or gives `None` where no pair can start. Views of one size and focal length share a camera, whose focal length is held where `focal_error` is `None`, as upstream holds one that metadata gives, and else may be wrong by about that share. A pair that was tried, a pass that builds tracks, a view that was placed or refused, and a step of an adjustment are one work unit each.
///
/// # Errors
/// Returns that the work was stopped.
pub fn register(
    views: &[View],
    matches: &[Matches],
    focal_error: Option<f64>,
    work: &dyn Work,
) -> Result<Option<Registration>, ReconError> {
    let mut kinds: Vec<([u32; 2], u64)> = Vec::new();
    let mut groups = Vec::new();
    for view in views {
        let kind = (view.size, view.focal.to_bits());
        let known = kinds.iter().position(|other| *other == kind);
        groups.push(Some(known.unwrap_or(kinds.len())));
        if known.is_none() {
            kinds.push(kind);
        }
    }
    let mut builder = Builder {
        views,
        matches,
        features: views.iter().map(|view| view.features.clone()).collect(),
        groups,
        expected: kinds
            .iter()
            .map(|(_, focal)| f64::from_bits(*focal))
            .collect(),
        focal_error,
        cameras: vec![None; views.len()],
        tracks: Tracks::default(),
        work,
    };
    let Some(start) = builder.start()? else {
        return Ok(None);
    };
    let first = &matches[start.matches];
    for (view, camera) in first.views.iter().zip(start.cameras) {
        builder.cameras[*view] = Some(camera);
    }
    builder.grow(ERROR_MAX)?;
    builder.adjust(20)?;
    builder.settle(ERROR_MAX);
    let mut refused: BTreeSet<usize> = BTreeSet::new();
    while let Some(view) = builder.next(&refused) {
        if builder.place(view) {
            // A new view can hold what an earlier one lacked.
            refused.clear();
            builder.grow(ERROR_MAX)?;
            builder.adjust(8)?;
            builder.settle(ERROR_MAX);
        } else {
            refused.insert(view);
        }
        finish_unit(work)?;
    }
    // Each round lets the better poses find more points, and drops what still does not fit.
    for bound in [ERROR_MAX, ERROR_MAX / 2.0, ERROR_MAX / 2.0] {
        builder.grow(bound)?;
        builder.adjust(30)?;
        builder.settle(bound);
    }
    builder.adjust(30)?;
    let Builder {
        cameras,
        tracks,
        features,
        ..
    } = builder;
    Ok(Some(Registration {
        errors: errors(&cameras, &features, &tracks),
        shares: shares(views.len(), matches),
        cameras,
        tracks,
    }))
}

impl Builder<'_> {
    fn scene(&self, error_max: f64) -> Scene<'_> {
        Scene {
            cameras: &self.cameras,
            features: &self.features,
            error_max,
            angle_min: ANGLE_MIN.to_radians(),
        }
    }

    /// Tries the pairs with the most matches as the first one. A good one has many points, seen at a healthy angle, that other views see too.
    fn start(&self) -> Result<Option<Start>, ReconError> {
        let mut order: Vec<usize> = (0..self.matches.len()).collect();
        order.retain(|index| self.matches[*index].pairs.len() >= MATCHES_MIN);
        order.sort_by_key(|index| std::cmp::Reverse(self.matches[*index].pairs.len()));
        let mut best: Option<Start> = None;
        for batch in order.chunks(CANDIDATES) {
            for index in batch {
                let start = self.try_pair(*index);
                finish_unit(self.work)?;
                if let Some(start) = start
                    && best.as_ref().is_none_or(|best| start.score > best.score)
                {
                    best = Some(start);
                }
            }
            if best.is_some() {
                break;
            }
        }
        Ok(best)
    }

    fn try_pair(&self, index: usize) -> Option<Start> {
        let matches = &self.matches[index];
        let views = matches.views.map(|view| &self.views[view]);
        let cameras = views.map(View::camera);
        let places = pairs(self.views, matches);
        let normal = |[one, two]: &Pair| [cameras[0].normalise(one), cameras[1].normalise(two)];
        let normal: Vec<Pair> = places.iter().map(normal).collect();
        let focal = f64::midpoint(cameras[0].focal, cameras[1].focal);
        // The geometry of the eight-point method has no part here: on a flat scene it is one of many, and elsewhere the five-point method finds it too.
        let geometries: Vec<Matrix> = essential(&normal, FIRST_ERROR / focal)
            .into_iter()
            .map(|found| found.geometry)
            .collect();
        let mut candidates = Vec::new();
        for geometry in geometries {
            let (second, points) = place_second(&geometry, cameras, &places);
            if points.len() < 10 {
                continue;
            }
            let position = second.position();
            let mut angles: Vec<f64> = points
                .iter()
                .map(|(_, point)| parallax(&[0.0; 3], &position, point))
                .collect();
            let mut errors: Vec<f64> = points
                .iter()
                .map(|(pair, point)| {
                    cameras[0]
                        .error(point, &places[*pair][0])
                        .max(second.error(point, &places[*pair][1]))
                })
                .collect();
            candidates.push((
                second,
                points.len(),
                median(&mut angles).to_degrees(),
                median(&mut errors),
            ));
        }
        let most = candidates.iter().map(|candidate| candidate.1).max()?;
        candidates.retain(|candidate| 10 * candidate.1 >= 9 * most);
        let (second, points, angle, error) = candidates
            .into_iter()
            .min_by(|one, two| one.3.total_cmp(&two.3))?;
        if angle < FIRST_ANGLE || error > ERROR_MAX {
            return None;
        }
        let health = if angle < 1.25 * FIRST_ANGLE {
            0.5 + (angle - FIRST_ANGLE) / FIRST_ANGLE
        } else {
            (32.0 / angle).clamp(0.4, 1.0)
        };
        let growth = self.reachable(index).max(1) as f64;
        Some(Start {
            matches: index,
            cameras: [cameras[0], second],
            score: (points as f64).sqrt() * health * growth / (1.0 + error / 4.0),
        })
    }

    /// The other views that see enough features of a pair to be placed next.
    fn reachable(&self, index: usize) -> usize {
        let first = &self.matches[index];
        let mut seen: BTreeMap<usize, BTreeSet<(usize, u32)>> = BTreeMap::new();
        let of_pair: [BTreeSet<u32>; 2] =
            [0, 1].map(|side| first.pairs.iter().map(|pair| pair[side]).collect());
        for matches in self.matches {
            for (side, other) in [(0, 1), (1, 0)] {
                let Some(place) = first
                    .views
                    .iter()
                    .position(|view| *view == matches.views[side])
                else {
                    continue;
                };
                if first.views.contains(&matches.views[other]) {
                    continue;
                }
                let shared = matches.pairs.iter().map(|pair| pair[side]);
                let shared = shared.filter(|feature| of_pair[place].contains(feature));
                seen.entry(matches.views[other])
                    .or_default()
                    .extend(shared.map(|feature| (place, feature)));
            }
        }
        seen.values()
            .filter(|shared| shared.len() >= MATCHES_MIN)
            .count()
    }

    /// The known points that an unplaced view shows, by its features. One that two features claim, or that claims two points, is left out.
    fn known(&self, view: usize) -> Vec<(usize, u32)> {
        let mut by_point: BTreeMap<usize, BTreeSet<u32>> = BTreeMap::new();
        let mut by_feature: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();
        for matches in self.matches {
            for (side, other) in [(0, 1), (1, 0)] {
                if matches.views[side] != view || self.cameras[matches.views[other]].is_none() {
                    continue;
                }
                for pair in &matches.pairs {
                    if let Some(point) = self.tracks.owner(matches.views[other], pair[other]) {
                        by_point.entry(point).or_default().insert(pair[side]);
                        by_feature.entry(pair[side]).or_default().insert(point);
                    }
                }
            }
        }
        let single = by_point.into_iter().filter_map(|(point, features)| {
            let feature = *features.first()?;
            (features.len() == 1 && by_feature[&feature].len() == 1).then_some((point, feature))
        });
        single.collect()
    }

    /// The unplaced view that shows the most known points, weighed by how much of it they cover.
    fn next(&self, refused: &BTreeSet<usize>) -> Option<usize> {
        let mut best = None;
        for view in (0..self.views.len())
            .filter(|view| self.cameras[*view].is_none() && !refused.contains(view))
        {
            let known = self.known(view);
            if known.len() < MATCHES_MIN {
                continue;
            }
            let own = &self.views[view];
            let cells: BTreeSet<[u32; 2]> = known
                .iter()
                .map(|(_, feature)| {
                    let place = own.features[*feature as usize];
                    [0, 1].map(|axis| {
                        (place[axis] / f64::from(own.size[axis]) * 4.0).clamp(0.0, 3.0) as u32
                    })
                })
                .collect();
            let score = known.len() * cells.len();
            if best.is_none_or(|(other, _)| score > other) {
                best = Some((score, view));
            }
        }
        best.map(|(_, view)| view)
    }

    fn place(&mut self, view: usize) -> bool {
        let known = self.known(view);
        let own = &self.views[view];
        // The focal length may have moved since the first pair.
        let sibling = self
            .cameras
            .iter()
            .zip(&self.groups)
            .find_map(|(camera, group)| camera.filter(|_| *group == self.groups[view]));
        let camera = Camera {
            focal: sibling.map_or(own.focal, |camera| camera.focal),
            ..own.camera()
        };
        let points: Vec<_> = known
            .iter()
            .filter_map(|(point, feature)| {
                Some((
                    self.tracks.get(*point)?.point,
                    own.features[*feature as usize],
                ))
            })
            .collect();
        let Some(placed) = resect(camera, &points, ERROR_MAX, 300) else {
            return false;
        };
        if placed.count < MATCHES_MIN || 4 * placed.count < points.len() {
            return false;
        }
        self.cameras[view] = Some(placed.camera);
        true
    }

    /// Finds more points, and more views of the known ones.
    fn grow(&mut self, error_max: f64) -> Result<(), ReconError> {
        let mut tracks = std::mem::take(&mut self.tracks);
        let scene = self.scene(error_max);
        for matches in self.matches {
            tracks.complete(matches, &scene);
        }
        for matches in self.matches {
            tracks.triangulate(matches, &scene);
        }
        for matches in self.matches {
            tracks.merge(matches, &scene);
        }
        self.tracks = tracks;
        finish_unit(self.work)
    }

    fn settle(&mut self, error_max: f64) {
        let mut tracks = std::mem::take(&mut self.tracks);
        tracks.filter(&self.scene(error_max));
        self.tracks = tracks;
    }

    fn adjust(&mut self, steps: usize) -> Result<(), ReconError> {
        // Two or three views say little about the focal length.
        let settled = self.focal_error.is_some() && self.cameras.iter().flatten().count() >= 4;
        let held = vec![None; self.views.len()];
        let adjustment = Adjustment {
            features: &self.features,
            groups: if settled { &self.groups } else { &held },
            expected: if settled { &self.expected } else { &[] },
            focal_error: self.focal_error.unwrap_or(1.0),
            steps,
        };
        adjust(&mut self.cameras, &mut self.tracks, &adjustment, self.work)?;
        if settled {
            // A view that is placed later starts with the focal length found so far, which its group shares.
            let shared = self.cameras.iter().zip(&self.groups);
            let shared: BTreeMap<_, _> = shared
                .filter_map(|(camera, group)| Some((*group, camera.as_ref()?.focal)))
                .collect();
            for (camera, group) in self.cameras.iter_mut().zip(&self.groups) {
                if let (Some(camera), Some(focal)) = (camera, shared.get(group)) {
                    camera.focal = *focal;
                }
            }
        }
        self.normalise();
        Ok(())
    }

    /// Keeps the first two placed cameras one unit apart, since features fix no scale.
    fn normalise(&mut self) {
        let mut placed = self.cameras.iter().flatten().map(Camera::position);
        let (Some(one), Some(two)) = (placed.next(), placed.next()) else {
            return;
        };
        let apart = crate::linear::norm(&crate::linear::subtract(&two, &one));
        if !(apart > 0.0) {
            return;
        }
        let factor = 1.0 / apart;
        for camera in self.cameras.iter_mut().flatten() {
            camera.translation = scale(&camera.translation, factor);
        }
        let moved: Vec<_> = self
            .tracks
            .iter()
            .map(|(index, track)| (index, scale(&track.point, factor)))
            .collect();
        for (index, point) in moved {
            self.tracks.place(index, point);
        }
    }
}

/// The middle one of some numbers, or infinity where there is none. It sorts them.
#[must_use]
pub fn median(numbers: &mut [f64]) -> f64 {
    numbers.sort_unstable_by(f64::total_cmp);
    numbers
        .get(numbers.len() / 2)
        .copied()
        .unwrap_or(f64::INFINITY)
}
