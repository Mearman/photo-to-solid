//! The depth of every pixel of a view, from how well other views agree with planes at it. The kernel [`orchestrator::stereo::PLANE_COST`] scores the planes on whichever backend is enabled.
//!
//! The search is ported from `compute_depth_map` in `crates/reconstruction/src/mvs.rs` of WebSfM 1.2.0, and the choice of views, the depth range, the pyramid, and the speckle filter from `src/core/dense/depthMap.js`. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`. One thing differs: the three trials that refine a pixel are scored together and start from the same plane, where upstream starts each from the best one so far, because one dispatch scores many planes at once.

use std::ops::Range;

use core_contracts::LocalFuture;
use core_contracts::stage::{StageContext, StageError};
use orchestrator::compute::{Layer, Network, Run};
use orchestrator::stereo::{GreyView, Patch, Pixels, UNSEEN, ViewPair};

use crate::camera::{Camera, parallax};
use crate::hull::DepthMap;
use crate::linear::{Vector, add, apply, cross, dot, multiply, scale, subtract, transpose, unit};
use crate::tracks::Tracks;

/// The most views that judge one.
const SOURCES_MAX: usize = 10;
/// The angles in degrees at which another view sees the same points usefully.
const ANGLES: [f64; 2] = [3.0, 60.0];
/// The half-width of a patch.
const RADIUS: u32 = 3;
/// The difference in grey at which a sample of a patch counts for much less.
const GREY_SPREAD: f32 = 25.0;
/// The sweeps over an image of the finest size. Each coarser size has one more.
const SWEEPS: usize = 5;
/// The longest side of the coarsest image.
const COARSEST: usize = 600;
/// The cost of a plane that no view can judge.
const NO_COST: f32 = 2.0;
/// The share of its median by which a depth may differ before it counts as a speckle.
const SPECKLE: f32 = 0.1;

/// A photo in grey with its camera.
#[derive(Clone, Debug, PartialEq)]
pub struct Photo {
    /// The camera.
    pub camera: Camera,
    /// The width in pixels.
    pub width: usize,
    /// The height in pixels.
    pub height: usize,
    /// One byte for each pixel.
    pub grey: Vec<u8>,
}

impl Photo {
    /// The photo at half the size. An odd last row or column is dropped.
    fn halved(&self) -> Self {
        let (width, height) = (self.width / 2, self.height / 2);
        let pixel = |at: usize| {
            let first = (at / width) * 2 * self.width + at % width * 2;
            let four = [first, first + 1, first + self.width, first + self.width + 1];
            let sum: u32 = four.iter().map(|at| u32::from(self.grey[*at])).sum();
            ((sum + 2) / 4) as u8
        };
        Self {
            camera: Camera {
                focal: self.camera.focal / 2.0,
                centre: self.camera.centre.map(|part| part / 2.0),
                ..self.camera
            },
            width,
            height,
            grey: (0..width * height).map(pixel).collect(),
        }
    }

    fn view(&self) -> GreyView<'_> {
        let focal = self.camera.focal as f32;
        // The kernel counts from the centre of the first pixel.
        let [x, y] = self.camera.centre.map(|part| (part - 0.5) as f32);
        GreyView {
            width: self.width as u32,
            height: self.height as u32,
            intrinsics: [focal, focal, x, y],
            grey: &self.grey,
        }
    }

    /// The ray through the middle of a pixel, at a depth of one.
    fn ray(&self, column: usize, row: usize) -> Vector {
        let [x, y] = self
            .camera
            .normalise(&[column as f64 + 0.5, row as f64 + 0.5]);
        [x, y, 1.0]
    }
}

/// The depths of one view with the plane and the cost of each.
#[derive(Clone, Debug, PartialEq)]
pub struct Depths {
    /// The depths. Zero marks a pixel without one.
    pub map: DepthMap,
    /// The normal of the surface at each pixel in the frame of the camera.
    pub normals: Vec<[f32; 3]>,
    /// One less the correlation with the views that agree best.
    pub costs: Vec<f32>,
    /// The least and the most depth that was searched.
    pub range: [f64; 2],
}

/// The views that judge `view`: those that see the most of its points at a useful angle, the best first.
#[must_use]
pub fn sources(cameras: &[Option<Camera>], tracks: &Tracks, view: usize) -> Vec<usize> {
    let places: Vec<_> = cameras
        .iter()
        .map(|camera| camera.map(|camera| camera.position()))
        .collect();
    let mut shared = vec![0usize; cameras.len()];
    let Some(own) = places[view] else {
        return Vec::new();
    };
    for (_, track) in tracks
        .iter()
        .filter(|(_, track)| track.seen.contains_key(&view))
    {
        for other in track.seen.keys().filter(|other| **other != view) {
            let angle =
                places[*other].map(|place| parallax(&own, &place, &track.point).to_degrees());
            shared[*other] +=
                usize::from(angle.is_some_and(|angle| (ANGLES[0]..=ANGLES[1]).contains(&angle)));
        }
    }
    let mut order: Vec<usize> = (0..cameras.len())
        .filter(|other| shared[*other] > 0)
        .collect();
    order.sort_by_key(|other| std::cmp::Reverse(shared[*other]));
    order.truncate(SOURCES_MAX);
    order
}

/// The depths at which a view's points lie, less a few strays, with some room, or `None` where it shows fewer than two.
#[must_use]
pub fn range(camera: &Camera, size: [usize; 2], points: &[Vector]) -> Option<[f64; 2]> {
    let shown = points.iter().filter(|point| {
        camera
            .project(point)
            .is_some_and(|[x, y]| x >= 0.0 && y >= 0.0 && x < size[0] as f64 && y < size[1] as f64)
    });
    let mut depths: Vec<f64> = shown.map(|point| camera.place(point)[2]).collect();
    depths.sort_unstable_by(f64::total_cmp);
    let last = depths.len().checked_sub(1).filter(|last| *last > 0)?;
    let at = |share: f64| depths[(share * last as f64).round() as usize];
    let (low, high) = (at(0.05), at(0.95));
    let room = if high > low {
        (high - low) / 4.0
    } else {
        high / 10.0
    };
    Some([(low - room).max(1e-4), high + room])
}

/// Narrows a range to the depths that a checked prior shows, with `reach` to either side.
#[must_use]
pub fn narrowed(range: [f64; 2], prior: &DepthMap, reach: f64) -> [f64; 2] {
    let mut own = prior
        .depths
        .iter()
        .filter(|depth| **depth > 0.0)
        .map(|depth| f64::from(*depth));
    let Some(first) = own.next() else {
        return range;
    };
    let (low, high) = own.fold((first, first), |(low, high), depth| {
        (low.min(depth), high.max(depth))
    });
    let narrow = [range[0].max(low - reach), range[1].min(high + reach)];
    // A prior that shows none of the points' depths cannot have passed its check.
    if narrow[0] < narrow[1] { narrow } else { range }
}

/// Planes for the pixels of one parity against one view, as the runner of kernels takes them.
struct Trial {
    layers: [Layer; 1],
    pair: Vec<u8>,
    planes: Vec<u8>,
}

impl Network for Trial {
    fn layers(&self) -> &[Layer] {
        &self.layers
    }

    fn input(&self) -> &[u8] {
        &self.pair
    }

    fn weights<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: usize,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let row = self.layers[0].row_bytes as usize;
        target.copy_from_slice(&self.planes[rows.start as usize * row..rows.end as usize * row]);
        Box::pin(std::future::ready(Ok(())))
    }
}

/// A plane at a pixel: its depth there and its normal.
type Plane = [f32; 4];

/// Numbers for one pixel in one sweep, the same whatever is computed first.
struct Chance(u32);

impl Chance {
    const fn new(pixel: usize, sweep: usize, seed: usize) -> Self {
        let mut state = (pixel as u32).wrapping_mul(747_796_405)
            ^ (sweep as u32).wrapping_mul(2_654_435_761)
            ^ (seed as u32).wrapping_mul(40_503);
        state = (state ^ (state >> 16)).wrapping_mul(2_246_822_519);
        Self(state ^ (state >> 13))
    }

    /// The next number from 0 up to but not including 1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let word = ((self.0 >> ((self.0 >> 28) + 4)) ^ self.0).wrapping_mul(277_803_737);
        f64::from((word >> 22) ^ word) / 4_294_967_296.0
    }

    /// A direction that faces the camera, more often straight than at a slant.
    fn facing(&mut self, ray: &Vector) -> Vector {
        let (across, turn) = (self.next().sqrt(), self.next() * std::f64::consts::TAU);
        let away = (1.0 - across * across).max(0.0).sqrt();
        let helper = if ray[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let one = unit(&cross(&helper, ray));
        let two = cross(ray, &one);
        let side = add(
            &scale(&one, across * turn.cos()),
            &scale(&two, across * turn.sin()),
        );
        subtract(&side, &scale(ray, away))
    }

    /// A direction near another one.
    fn near(&mut self, normal: &Vector, ray: &Vector, size: f64) -> Vector {
        let (x, y) = ((self.next() - 0.5) * size, (self.next() - 0.5) * size);
        let pull = self.next() * 0.3 * size;
        let moved = unit(&subtract(
            &[normal[0] + x, normal[1] + y, normal[2]],
            &scale(ray, pull),
        ));
        if dot(&moved, ray) < -0.1 {
            moved
        } else {
            *normal
        }
    }
}

/// The search over one image size.
struct Search<'a> {
    run: &'a Run<'a>,
    photo: &'a Photo,
    others: &'a [Photo],
    range: [f64; 2],
    seed: usize,
    planes: Vec<Plane>,
    costs: Vec<f32>,
}

/// The views whose costs are averaged.
fn judges(sources: usize) -> usize {
    (sources.div_ceil(2)).clamp(1, 5)
}

impl Search<'_> {
    /// The cost of some planes at each pixel of one parity, row by row of `trials`.
    async fn score(
        &self,
        pixels: Pixels,
        trials: &[Vec<Plane>],
    ) -> Result<Vec<Vec<f32>>, StageError> {
        let planes: Vec<u8> = trials
            .iter()
            .flatten()
            .flatten()
            .flat_map(|number| number.to_le_bytes())
            .collect();
        let places = trials.first().map_or(0, Vec::len);
        let best = judges(self.others.len());
        // The lowest costs of each plane so far, in order.
        let mut lowest = vec![Vec::with_capacity(best + 1); places * trials.len()];
        for other in self.others {
            let rotation = multiply(
                &other.camera.rotation,
                &transpose(&self.photo.camera.rotation),
            );
            let translation = subtract(
                &other.camera.translation,
                &apply(&rotation, &self.photo.camera.translation),
            );
            let pair = ViewPair {
                first: self.photo.view(),
                second: other.view(),
                rotation: std::array::from_fn(|at| rotation[at / 3][at % 3] as f32),
                translation: translation.map(|part| part as f32),
                patch: Patch {
                    radius: RADIUS,
                    step: 1,
                    by_distance: 0.5 / (RADIUS * RADIUS) as f32,
                    by_grey: 0.5 / (GREY_SPREAD * GREY_SPREAD),
                },
            };
            let trial = Trial {
                layers: [pair.layer(trials.len() as u32, pixels)],
                pair: pair.encode(),
                planes: planes.clone(),
            };
            let output = self.run.compute(&trial).await?;
            for (word, lowest) in output.as_chunks::<4>().0.iter().zip(&mut lowest) {
                let cost = f32::from_le_bytes(*word);
                if cost < UNSEEN {
                    let at = lowest.partition_point(|own| *own <= cost);
                    lowest.insert(at, cost);
                    lowest.truncate(best);
                }
            }
        }
        let mean = |costs: &Vec<f32>| {
            if costs.is_empty() {
                NO_COST
            } else {
                costs.iter().sum::<f32>() / costs.len() as f32
            }
        };
        Ok(lowest
            .chunks_exact(places.max(1))
            .map(|row| row.iter().map(mean).collect())
            .collect())
    }

    /// The pixels of one parity: their places in a row of planes, and their numbers in the image.
    fn pixels(&self, pixels: Pixels) -> Vec<Option<usize>> {
        let (width, height) = (self.photo.width as u32, self.photo.height as u32);
        let at = |place| {
            pixels
                .at(width, place)
                .map(|[column, row]| (row * width + column) as usize)
        };
        (0..Pixels::places(width, height)).map(at).collect()
    }

    /// Keeps each trial that is better than what its pixel has.
    async fn improve(&mut self, pixels: Pixels, trials: &[Vec<Plane>]) -> Result<(), StageError> {
        let scored = self.score(pixels, trials).await?;
        for (trial, costs) in trials.iter().zip(&scored) {
            for ((pixel, plane), cost) in self.pixels(pixels).iter().zip(trial).zip(costs) {
                if let Some(pixel) = pixel
                    && *cost < self.costs[*pixel]
                {
                    self.costs[*pixel] = *cost;
                    self.planes[*pixel] = *plane;
                }
            }
        }
        Ok(())
    }

    fn ray(&self, pixel: usize) -> Vector {
        self.photo
            .ray(pixel % self.photo.width, pixel / self.photo.width)
    }

    /// The plane of a neighbour where the ray of this pixel meets it.
    fn from_neighbour(&self, pixel: usize, step: [i32; 2]) -> Option<Plane> {
        let (width, height) = (self.photo.width as i32, self.photo.height as i32);
        let (x, y) = (
            pixel as i32 % width + step[0],
            pixel as i32 / width + step[1],
        );
        if x < 0 || y < 0 || x >= width || y >= height {
            return None;
        }
        let other = (y * width + x) as usize;
        let [depth, a, b, c] = self.planes[other].map(f64::from);
        let normal = [a, b, c];
        let own = depth * dot(&normal, &self.ray(other)) / dot(&normal, &self.ray(pixel));
        (own > self.range[0] && own < self.range[1])
            .then_some([own as f32, a as f32, b as f32, c as f32])
    }

    /// Finds the planes, starting from `seeds` where they have a depth.
    async fn solve(&mut self, seeds: &[f32], sweeps: usize, start: f64) -> Result<(), StageError> {
        let [low, high] = self.range;
        let seed = self.seed;
        for (pixel, plane) in self.planes.iter_mut().enumerate() {
            let mut chance = Chance::new(pixel, 0, seed);
            let any = low + chance.next() * (high - low);
            let depth = if seeds[pixel] > 0.0 {
                f64::from(seeds[pixel]).clamp(low, high)
            } else {
                any
            };
            let ray = self
                .photo
                .ray(pixel % self.photo.width, pixel / self.photo.width);
            let [a, b, c] = chance.facing(&unit(&ray)).map(|part| part as f32);
            *plane = [depth as f32, a, b, c];
        }
        const NOTHING: Plane = [0.0, 0.0, 0.0, -1.0];
        for pixels in [Pixels::Even, Pixels::Odd] {
            let first = self
                .pixels(pixels)
                .iter()
                .map(|pixel| pixel.map_or(NOTHING, |pixel| self.planes[pixel]))
                .collect();
            // Every plane costs less than what the pixels start with.
            self.improve(pixels, &[first]).await?;
        }
        for sweep in 0..sweeps {
            let size = start * 0.5f64.powi(sweep as i32);
            for pixels in [Pixels::Even, Pixels::Odd] {
                let own = self.pixels(pixels);
                let steps = [[-1, 0], [1, 0], [0, -1], [0, 1]];
                let around = steps.map(|step| {
                    let plane = |pixel: &Option<usize>| {
                        pixel
                            .and_then(|pixel| self.from_neighbour(pixel, step))
                            .unwrap_or(NOTHING)
                    };
                    own.iter().map(plane).collect::<Vec<_>>()
                });
                self.improve(pixels, &around).await?;
                let mut trials = [Vec::new(), Vec::new(), Vec::new()];
                for pixel in &own {
                    let Some(pixel) = pixel else {
                        trials.iter_mut().for_each(|trial| trial.push(NOTHING));
                        continue;
                    };
                    let mut chance = Chance::new(*pixel, sweep + 1, self.seed);
                    let ray = unit(&self.ray(*pixel));
                    let [depth, a, b, c] = self.planes[*pixel].map(f64::from);
                    let normal = [a, b, c];
                    let span = depth.min(high - low) * 0.5 * size;
                    let fresh = chance.facing(&ray);
                    let mut moved =
                        || (depth + (chance.next() * 2.0 - 1.0) * span).clamp(low, high);
                    let (one, two) = (moved(), moved());
                    let near = chance.near(&normal, &ray, size);
                    for (trial, (depth, normal)) in
                        trials
                            .iter_mut()
                            .zip([(depth, fresh), (one, normal), (two, near)])
                    {
                        trial
                            .push([depth, normal[0], normal[1], normal[2]].map(|part| part as f32));
                    }
                }
                self.improve(pixels, &trials).await?;
            }
        }
        Ok(())
    }
}

/// Computes the depths of `photo` from the photos of other views, given points of the scene and the range of depths to search. `None` where no point bounds the range.
///
/// # Errors
/// Returns what [`Run::compute`] does.
pub async fn depths(
    run: &Run<'_>,
    photo: &Photo,
    others: &[Photo],
    points: &[Vector],
    range: [f64; 2],
    seed: usize,
) -> Result<Depths, StageError> {
    let mut levels = vec![(photo.clone(), others.to_vec())];
    while levels
        .last()
        .is_some_and(|(own, _)| own.width.max(own.height) > COARSEST)
    {
        let next = levels
            .last()
            .map(|(own, others)| (own.halved(), others.iter().map(Photo::halved).collect()));
        levels.extend(next);
    }
    let mut start = 1.0;
    let mut before: Option<(Vec<Plane>, usize)> = None;
    let count = levels.len();
    let mut found = (Vec::new(), Vec::new());
    for (level, (own, others)) in levels.iter().rev().enumerate() {
        let sweeps = SWEEPS + count - 1 - level;
        let seeds = match &before {
            None => seeds(own, points),
            // A coarser size gives each of its pixels' depth to the four within.
            Some((planes, width)) => (0..own.width * own.height)
                .map(|at| {
                    let (x, y) = (
                        (at % own.width / 2).min(width - 1),
                        (at / own.width / 2).min(planes.len() / width - 1),
                    );
                    planes[y * width + x][0]
                })
                .collect(),
        };
        let size = own.width * own.height;
        let mut search = Search {
            run,
            photo: own,
            others,
            range,
            seed: seed * 8 + level,
            planes: vec![[0.0; 4]; size],
            costs: vec![f32::INFINITY; size],
        };
        search.solve(&seeds, sweeps, start).await?;
        start = f64::min(1.0, 2.0 * start * 0.5f64.powi(sweeps as i32 - 1));
        before = Some((search.planes.clone(), own.width));
        found = (search.planes, search.costs);
    }
    let (planes, costs) = found;
    // A pixel that no view could judge has no depth.
    let raw: Vec<f32> = planes
        .iter()
        .zip(&costs)
        .map(|(plane, cost)| {
            if *cost < NO_COST - 1e-3 {
                plane[0]
            } else {
                0.0
            }
        })
        .collect();
    let map = DepthMap {
        camera: photo.camera,
        width: photo.width,
        height: photo.height,
        depths: despeckled(&raw, photo.width),
    };
    Ok(Depths {
        map,
        normals: planes
            .iter()
            .map(|plane| [plane[1], plane[2], plane[3]])
            .collect(),
        costs,
        range,
    })
}

/// The depth of the nearest point at each pixel that shows one.
fn seeds(photo: &Photo, points: &[Vector]) -> Vec<f32> {
    let mut seeds = vec![0.0f32; photo.width * photo.height];
    for point in points {
        let Some([x, y]) = photo.camera.project(point) else {
            continue;
        };
        if x >= 0.0 && y >= 0.0 && x < photo.width as f64 && y < photo.height as f64 {
            let cell = &mut seeds[y as usize * photo.width + x as usize];
            let depth = photo.camera.place(point)[2] as f32;
            if *cell == 0.0 || depth < *cell {
                *cell = depth;
            }
        }
    }
    seeds
}

/// Each depth as the median of those around it, or none where it differs much from them or stands nearly alone.
fn despeckled(depths: &[f32], width: usize) -> Vec<f32> {
    let height = depths.len() / width;
    let own = |at: usize| {
        let depth = depths[at];
        if depth <= 0.0 {
            return 0.0;
        }
        let (x, y) = (at % width, at / width);
        let mut around: Vec<f32> = Vec::with_capacity(9);
        for v in y.saturating_sub(1)..=(y + 1).min(height - 1) {
            for u in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                around.extend(Some(depths[v * width + u]).filter(|depth| *depth > 0.0));
            }
        }
        around.sort_unstable_by(f32::total_cmp);
        let middle = around[around.len() / 2];
        if around.len() < 4 || (depth - middle).abs() > SPECKLE * middle {
            0.0
        } else {
            middle
        }
    };
    (0..depths.len()).map(own).collect()
}
