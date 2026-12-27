//! Points with the features that show them.
//!
//! Ported from `src/core/sfm/tracks.js` and `src/core/sfm/trackStore.js` of WebSfM 1.2.0. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`.

use std::collections::BTreeMap;

use crate::camera::{Camera, parallax, triangulate};
use crate::linear::Vector;

/// The verified matches of two views, as pairs of feature numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    /// The two views.
    pub views: [usize; 2],
    /// The feature of each view, for every match.
    pub pairs: Vec<[u32; 2]>,
}

/// A point with the feature of each view that shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The point.
    pub point: Vector,
    /// The feature by view. No view shows a point twice.
    pub seen: BTreeMap<usize, u32>,
}

/// All points, and which one each feature shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracks {
    /// The points. A point that was dropped is `None`.
    all: Vec<Option<Track>>,
    owners: BTreeMap<(usize, u32), usize>,
}

/// What the tracks are judged against.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    /// The camera of each view that has one.
    pub cameras: &'a [Option<Camera>],
    /// The places of each view's features.
    pub features: &'a [Vec<[f64; 2]>],
    /// The largest error of a feature in pixels.
    pub error_max: f64,
    /// The smallest angle in radians at which two views see a point.
    pub angle_min: f64,
}

impl Scene<'_> {
    fn error(&self, view: usize, feature: u32, point: &Vector) -> f64 {
        let camera = self.cameras[view].as_ref();
        camera.map_or(f64::INFINITY, |camera| {
            camera.error(point, &self.features[view][feature as usize])
        })
    }
}

impl Tracks {
    /// Every point with its number.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &Track)> {
        let all = self.all.iter().enumerate();
        all.filter_map(|(index, track)| Some((index, track.as_ref()?)))
    }

    /// The number of points.
    #[must_use]
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    /// Whether there is no point.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The point that a feature shows.
    #[must_use]
    pub fn owner(&self, view: usize, feature: u32) -> Option<usize> {
        self.owners.get(&(view, feature)).copied()
    }

    /// The point with this number.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&Track> {
        self.all.get(index)?.as_ref()
    }

    /// Moves a point.
    pub fn place(&mut self, index: usize, point: Vector) {
        if let Some(Some(track)) = self.all.get_mut(index) {
            track.point = point;
        }
    }

    /// Adds a point with the features that show it.
    pub fn insert(&mut self, point: Vector, seen: impl IntoIterator<Item = (usize, u32)>) {
        let index = self.all.len();
        self.all.push(Some(Track {
            point,
            seen: BTreeMap::new(),
        }));
        for (view, feature) in seen {
            self.show(index, view, feature);
        }
    }

    fn show(&mut self, index: usize, view: usize, feature: u32) {
        if let Some(Some(track)) = self.all.get_mut(index) {
            track.seen.insert(view, feature);
            self.owners.insert((view, feature), index);
        }
    }

    fn hide(&mut self, index: usize, view: usize) {
        if let Some(Some(track)) = self.all.get_mut(index)
            && let Some(feature) = track.seen.remove(&view)
        {
            self.owners.remove(&(view, feature));
        }
    }

    fn remove(&mut self, index: usize) {
        if let Some(track) = self.all[index].take() {
            for seen in track.seen {
                self.owners.remove(&seen);
            }
        }
    }

    /// Adds a point for each match of two placed views whose features show none yet, if both see it well and far enough apart.
    pub fn triangulate(&mut self, matches: &Matches, scene: &Scene<'_>) {
        let [a, b] = matches.views;
        let (Some(one), Some(two)) = (&scene.cameras[a], &scene.cameras[b]) else {
            return;
        };
        let places = [one.position(), two.position()];
        for [i, j] in &matches.pairs {
            if self.owner(a, *i).or_else(|| self.owner(b, *j)).is_some() {
                continue;
            }
            let seen = [
                scene.features[a][*i as usize],
                scene.features[b][*j as usize],
            ];
            let Some(point) = triangulate([(one, seen[0]), (two, seen[1])]) else {
                continue;
            };
            let far = one.error(&point, &seen[0]).max(two.error(&point, &seen[1]));
            if far <= scene.error_max && parallax(&places[0], &places[1], &point) >= scene.angle_min
            {
                self.insert(point, [(a, *i), (b, *j)]);
            }
        }
    }

    /// Shows a point in a view more where a match leads there from one that shows it.
    pub fn complete(&mut self, matches: &Matches, scene: &Scene<'_>) {
        let [a, b] = matches.views;
        for [i, j] in &matches.pairs {
            let (index, view, feature) = match (self.owner(a, *i), self.owner(b, *j)) {
                (Some(index), None) => (index, b, *j),
                (None, Some(index)) => (index, a, *i),
                _ => continue,
            };
            let fits = self.get(index).is_some_and(|track| {
                !track.seen.contains_key(&view)
                    && scene.error(view, feature, &track.point) <= scene.error_max
            });
            if fits {
                self.show(index, view, feature);
            }
        }
    }

    /// Joins two points that a match shows to be one, unless some view shows both at different features.
    pub fn merge(&mut self, matches: &Matches, scene: &Scene<'_>) {
        let [a, b] = matches.views;
        for [i, j] in &matches.pairs {
            let (Some(one), Some(two)) = (self.owner(a, *i), self.owner(b, *j)) else {
                continue;
            };
            if one == two {
                continue;
            }
            let (Some(kept), Some(gone)) = (self.get(one), self.get(two)) else {
                continue;
            };
            let fits = gone.seen.iter().all(|(view, feature)| {
                kept.seen.get(view).is_none_or(|own| own == feature)
                    && scene.error(*view, *feature, &kept.point) <= scene.error_max
            });
            if fits {
                let moved = gone.seen.clone();
                self.remove(two);
                for (view, feature) in moved {
                    self.show(one, view, feature);
                }
            }
        }
    }

    /// Drops every feature whose error is too large, and every point that two views no longer see far enough apart.
    pub fn filter(&mut self, scene: &Scene<'_>) {
        let places: Vec<_> = scene
            .cameras
            .iter()
            .map(|camera| camera.as_ref().map(Camera::position))
            .collect();
        for index in 0..self.all.len() {
            let Some(track) = &self.all[index] else {
                continue;
            };
            let point = track.point;
            let wrong = track
                .seen
                .iter()
                .filter(|(view, feature)| scene.error(**view, **feature, &point) > scene.error_max);
            let wrong: Vec<usize> = wrong.map(|(view, _)| *view).collect();
            for view in wrong {
                self.hide(index, view);
            }
            let Some(track) = &self.all[index] else {
                continue;
            };
            let seen: Vec<_> = track.seen.keys().filter_map(|view| places[*view]).collect();
            let apart = seen.iter().enumerate().any(|(first, one)| {
                let others = &seen[first + 1..];
                others
                    .iter()
                    .any(|two| parallax(one, two, &point) >= scene.angle_min)
            });
            if !apart {
                self.remove(index);
            }
        }
    }
}
