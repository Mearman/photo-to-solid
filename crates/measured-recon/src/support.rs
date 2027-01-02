//! Which parts of a surface the photographs measured (`A-040`).

use std::collections::BTreeMap;

use crate::camera::Camera;
use crate::hull::{DepthMap, Field, facing, gradient};
use crate::linear::{Vector, add, cross, dot, norm, scale, subtract, unit};
use crate::tracks::Tracks;
use crate::work::{ReconError, Work, filled, finish_unit};

/// The thresholds of the test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportLimits {
    /// `support_views_min`.
    pub views_min: usize,
    /// `support_reprojection_max` in pixels.
    pub reprojection_max: f64,
    /// `support_depth_max` in the unit of the surface.
    pub depth_max: f64,
}

/// A point that may support a surface, with the views that vouch for it.
#[derive(Clone, Debug, PartialEq)]
struct Witness {
    point: Vector,
    views: Vec<usize>,
}

/// The points in cells as wide as the reach, so that all within reach of a place lie in the 27 cells around it.
#[derive(Clone, Debug, Default)]
struct Cells(BTreeMap<[i64; 3], Vec<usize>>);

fn cell(point: &Vector, side: f64) -> [i64; 3] {
    point.map(|part| (part / side).floor() as i64)
}

/// Something that can hide its own parts from a camera.
pub trait Visible {
    /// Whether a camera sees a place of the surface: its face turns towards the camera, it lies in front of it, and nothing else on the surface hides it.
    fn shows(&self, camera: &Camera, place: &Vector, normal: &Vector) -> bool;
}

/// Whether a face that turns to `normal` can be seen from the camera, as far as the face itself decides.
fn faces(camera: &Camera, place: &Vector, normal: &Vector) -> bool {
    dot(normal, &subtract(&camera.position(), place)) > 0.0 && camera.place(place)[2] > 0.0
}

impl Visible for Field {
    fn shows(&self, camera: &Camera, place: &Vector, normal: &Vector) -> bool {
        let way = subtract(&camera.position(), place);
        let (along, far) = (unit(&way), norm(&way));
        if !faces(camera, place, normal) {
            return false;
        }
        // The field is known only at its samples, so the way starts clear of the place's own surface, and steps that are finer show no more.
        let mut gone = 1.5 * self.spacing;
        while gone < far {
            let Some(value) = self.at(&add(place, &scale(&along, gone))) else {
                return true;
            };
            if value < 0.0 {
                return false;
            }
            gone += 0.5 * self.spacing;
        }
        true
    }
}

/// What the photographs measured.
#[derive(Clone, Debug)]
pub struct Evidence<'a> {
    cameras: &'a [Option<Camera>],
    witnesses: Vec<Witness>,
    cells: Cells,
    limits: SupportLimits,
}

impl<'a> Evidence<'a> {
    /// Collects the triangulated points that enough accepted photos agree on, and the readings of depth priors whose own scale was accepted (`A-090`), each with the view that it belongs to.
    #[must_use]
    pub fn new(
        cameras: &'a [Option<Camera>],
        features: &[Vec<[f64; 2]>],
        tracks: &Tracks,
        readings: &[(usize, &DepthMap)],
        limits: SupportLimits,
    ) -> Self {
        let mut evidence = Self {
            cameras,
            witnesses: Vec::new(),
            cells: Cells::default(),
            limits,
        };
        for (_, track) in tracks.iter() {
            let agreeing = track.seen.iter().filter(|(view, feature)| {
                let place = &features[**view][**feature as usize];
                cameras[**view].is_some_and(|camera| {
                    camera.error(&track.point, place) <= limits.reprojection_max
                })
            });
            let views: Vec<usize> = agreeing.map(|(view, _)| *view).collect();
            evidence.add(track.point, views, limits.views_min);
        }
        for (view, map) in readings {
            for (at, depth) in map
                .depths
                .iter()
                .enumerate()
                .filter(|(_, depth)| **depth > 0.0)
            {
                let pixel = [(at % map.width) as f64 + 0.5, (at / map.width) as f64 + 0.5];
                evidence.add(
                    map.camera.unproject(&pixel, f64::from(*depth)),
                    vec![*view],
                    1,
                );
            }
        }
        evidence
    }

    /// Adds points of a dense reconstruction, each with the views that agree on it.
    pub fn extend(&mut self, points: impl IntoIterator<Item = (Vector, Vec<usize>)>) {
        for (point, views) in points {
            self.add(point, views, self.limits.views_min);
        }
    }

    fn add(&mut self, point: Vector, views: Vec<usize>, least: usize) {
        if views.len() >= least {
            let place = cell(&point, self.limits.depth_max);
            self.cells
                .0
                .entry(place)
                .or_default()
                .push(self.witnesses.len());
            self.witnesses.push(Witness { point, views });
        }
    }

    /// Tags each sample of a field: `true` where the photographs measured the surface next to it. A sample that is no neighbour of the surface has no place to test and is not measured. Each layer is one work unit.
    ///
    /// # Errors
    /// Returns a refusal of memory, or that the work was stopped.
    pub fn samples(&self, field: &Field, work: &dyn Work) -> Result<Vec<bool>, ReconError> {
        let mut tags = filled(field.values.len(), false)?;
        let layer = field.size[0] * field.size[1];
        for (k, tags) in tags.chunks_exact_mut(layer).enumerate() {
            for (at, tag) in tags.iter_mut().enumerate() {
                let value = f64::from(field.values[k * layer + at]);
                // A cell that the surface crosses has corners up to its diagonal away.
                if value.abs() > 2.0 * field.spacing {
                    continue;
                }
                let sample = field.point([at % field.size[0], at / field.size[0], k]);
                if let Some(normal) = gradient(field, &sample) {
                    let place = subtract(&sample, &scale(&normal, value));
                    *tag = self.supports(&place, &normal, field);
                }
            }
            finish_unit(work)?;
        }
        Ok(tags)
    }

    /// Whether a place with an outward normal is supported by a witness within reach, all of whose needed views see the place on `surface`.
    fn supports(&self, place: &Vector, normal: &Vector, surface: &dyn Visible) -> bool {
        let [x, y, z] = cell(place, self.limits.depth_max);
        let mut seen: BTreeMap<usize, bool> = BTreeMap::new();
        let mut sees = |view: usize| {
            *seen.entry(view).or_insert_with(|| {
                let camera = self.cameras.get(view).copied().flatten();
                camera.is_some_and(|camera| surface.shows(&camera, place, normal))
            })
        };
        for at in 0..27 {
            let near = [x + at / 9 - 1, y + at / 3 % 3 - 1, z + at % 3 - 1];
            for index in self.cells.0.get(&near).into_iter().flatten() {
                let witness = &self.witnesses[*index];
                if norm(&subtract(&witness.point, place)) > self.limits.depth_max {
                    continue;
                }
                let needed = self.limits.views_min.min(witness.views.len());
                if witness.views.iter().filter(|view| sees(**view)).count() >= needed {
                    return true;
                }
            }
        }
        false
    }
}

/// A closed surface that can hide its own parts.
#[derive(Clone, Debug)]
pub struct Surface<'a> {
    corners: &'a [Vector],
    triangles: &'a [[u32; 3]],
    low: Vector,
    side: f64,
    size: [usize; 3],
    cells: Vec<Vec<u32>>,
}

impl<'a> Surface<'a> {
    /// Sorts the triangles of a surface into cells.
    #[must_use]
    pub fn new(corners: &'a [Vector], triangles: &'a [[u32; 3]]) -> Self {
        let bounds = corners.iter().fold(
            ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
            |(low, high), corner| {
                (
                    std::array::from_fn(|axis| low[axis].min(corner[axis])),
                    std::array::from_fn(|axis| high[axis].max(corner[axis])),
                )
            },
        );
        let (low, high) = if corners.is_empty() {
            ([0.0; 3], [0.0; 3])
        } else {
            bounds
        };
        let sides = subtract(&high, &low);
        let longest = sides.into_iter().fold(f64::MIN_POSITIVE, f64::max);
        // About as many cells along a side as triangles, so that few share one.
        let steps = ((triangles.len() as f64).sqrt() / 2.0).clamp(1.0, 96.0);
        let side = longest / steps * (1.0 + 1e-9);
        let size = sides.map(|own| (own / side) as usize + 1);
        let mut surface = Self {
            corners,
            triangles,
            low,
            side,
            size,
            cells: vec![Vec::new(); size.iter().product()],
        };
        for (index, triangle) in (0u32..).zip(triangles) {
            let corners = surface.of(triangle);
            let span = |pick: fn(f64, f64) -> f64| -> [usize; 3] {
                std::array::from_fn(|axis| {
                    let edge = pick(pick(corners[0][axis], corners[1][axis]), corners[2][axis]);
                    (((edge - low[axis]) / side) as usize).min(size[axis] - 1)
                })
            };
            let (from, to) = (span(f64::min), span(f64::max));
            for z in from[2]..=to[2] {
                for y in from[1]..=to[1] {
                    for x in from[0]..=to[0] {
                        surface.cells[(z * size[1] + y) * size[0] + x].push(index);
                    }
                }
            }
        }
        surface
    }

    fn of(&self, triangle: &[u32; 3]) -> [Vector; 3] {
        triangle.map(|corner| self.corners[corner as usize])
    }

    /// Whether the surface crosses the way from one of its own places along `way`.
    fn hides(&self, place: &Vector, way: &Vector) -> bool {
        // What lies closer than rounding is the face of the place itself.
        let least = 1e-9 * (norm(way) + norm(place));
        let start = least / norm(way);
        let mut from = add(place, &scale(way, start));
        let mut at: [i64; 3] =
            std::array::from_fn(|axis| ((from[axis] - self.low[axis]) / self.side).floor() as i64);
        let outside =
            |at: &[i64; 3]| (0..3).any(|axis| at[axis] < 0 || at[axis] >= self.size[axis] as i64);
        // A place on the border of the box may fall into the next cell by rounding.
        for axis in 0..3 {
            at[axis] = at[axis].clamp(0, self.size[axis] as i64 - 1);
            from[axis] = from[axis].max(self.low[axis]);
        }
        let step = way.map(|part| if part < 0.0 { -1i64 } else { 1 });
        let next = |axis: usize, at: i64| {
            if way[axis] == 0.0 {
                return f64::INFINITY;
            }
            let edge = self.low[axis] + (at + i64::from(step[axis] > 0)) as f64 * self.side;
            (edge - place[axis]) / way[axis]
        };
        while !outside(&at) {
            let index =
                (at[2] as usize * self.size[1] + at[1] as usize) * self.size[0] + at[0] as usize;
            let crossed = self.cells[index].iter().any(|triangle| {
                let corners = self.of(&self.triangles[*triangle as usize]);
                meets(place, way, &corners).is_some_and(|share| share > start && share < 1.0)
            });
            if crossed {
                return true;
            }
            let ways: [f64; 3] = std::array::from_fn(|axis| next(axis, at[axis]));
            let axis = (0..3).fold(
                0,
                |best, axis| if ways[axis] < ways[best] { axis } else { best },
            );
            if ways[axis] > 1.0 {
                return false;
            }
            at[axis] += step[axis];
        }
        false
    }

    /// Tags each triangle: `true` where the photographs measured it. Every corner has to pass, and points inside it no farther apart than `support_depth_max`. Each run of 256 triangles is one work unit.
    ///
    /// # Errors
    /// Returns that the work was stopped.
    pub fn measured(
        &self,
        evidence: &Evidence<'_>,
        work: &dyn Work,
    ) -> Result<Vec<bool>, ReconError> {
        let mut tags = Vec::with_capacity(self.triangles.len());
        for run in self.triangles.chunks(256) {
            for triangle in run {
                let corners = self.of(triangle);
                let normal = facing(&corners);
                let mut places = spread(corners, evidence.limits.depth_max);
                tags.push(
                    norm(&normal) > 0.0
                        && places.all(|place| evidence.supports(&place, &normal, self)),
                );
            }
            finish_unit(work)?;
        }
        Ok(tags)
    }
}

impl Visible for Surface<'_> {
    fn shows(&self, camera: &Camera, place: &Vector, normal: &Vector) -> bool {
        faces(camera, place, normal) && !self.hides(place, &subtract(&camera.position(), place))
    }
}

/// How far along `way` the ray from `place` meets a triangle, as a share of its length.
fn meets(place: &Vector, way: &Vector, [a, b, c]: &[Vector; 3]) -> Option<f64> {
    let (one, two) = (subtract(b, a), subtract(c, a));
    let across = cross(way, &two);
    let size = dot(&one, &across);
    if size == 0.0 {
        return None;
    }
    let from = subtract(place, a);
    let u = dot(&from, &across) / size;
    let turned = cross(&from, &one);
    let v = dot(way, &turned) / size;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0).then(|| dot(&two, &turned) / size)
}

/// The corners of a triangle and points inside it, no farther apart than `spacing`.
fn spread(corners: [Vector; 3], spacing: f64) -> impl Iterator<Item = Vector> {
    let [a, b, c] = corners;
    let (one, two) = (subtract(&b, &a), subtract(&c, &a));
    let longest = norm(&one).max(norm(&two)).max(norm(&subtract(&c, &b)));
    let steps = (longest / spacing).ceil().clamp(1.0, 4096.0) as u32;
    (0..=steps).flat_map(move |i| {
        (0..=steps - i).map(move |j| {
            let (u, v) = (
                f64::from(i) / f64::from(steps),
                f64::from(j) / f64::from(steps),
            );
            add(&a, &add(&scale(&one, u), &scale(&two, v)))
        })
    })
}
