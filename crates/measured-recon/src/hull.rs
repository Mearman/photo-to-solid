//! Silhouette carving: the solid that every silhouette allows, less what a depth prior shows to be empty (`A-066`, `A-038`).

use crate::camera::Camera;
use crate::linear::{Vector, add, cross, dot, norm, scale, solve, subtract, unit};
use crate::silhouette::{Mask, Outline};
use crate::work::{ReconError, Work, filled, finish_unit};

/// Values at the points of a regular grid, with the first axis running fastest.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The first point.
    pub origin: Vector,
    /// The distance between neighbours.
    pub spacing: f64,
    /// The points along each axis.
    pub size: [usize; 3],
    /// The values.
    pub values: Vec<f32>,
}

impl Field {
    /// The place of a point.
    #[must_use]
    pub fn point(&self, [i, j, k]: [usize; 3]) -> Vector {
        let steps = [i, j, k].map(|step| step as f64 * self.spacing);
        add(&self.origin, &steps)
    }

    /// The value between the points, or `None` outside the grid.
    #[must_use]
    pub fn at(&self, place: &Vector) -> Option<f64> {
        let steps = scale(&subtract(place, &self.origin), 1.0 / self.spacing);
        let mut low = [0; 3];
        for axis in 0..3 {
            let last = (self.size[axis] - 1) as f64;
            if !(steps[axis] >= 0.0 && steps[axis] <= last) {
                return None;
            }
            low[axis] = (steps[axis] as usize).min(self.size[axis].saturating_sub(2));
        }
        let part: Vector = std::array::from_fn(|axis| steps[axis] - low[axis] as f64);
        let mut sum = 0.0;
        for corner in 0..8usize {
            let step = [corner & 1, corner >> 1 & 1, corner >> 2];
            let weight: f64 = (0..3)
                .map(|axis| {
                    if step[axis] == 1 {
                        part[axis]
                    } else {
                        1.0 - part[axis]
                    }
                })
                .product();
            if weight > 0.0 {
                let [i, j, k] = [0, 1, 2].map(|axis| low[axis] + step[axis]);
                sum += weight * f64::from(self.values[(k * self.size[1] + j) * self.size[0] + i]);
            }
        }
        Some(sum)
    }
}

/// Depths along the axis of a camera, one for each of its pixels or of a coarser image of the same view.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthMap {
    /// The camera, whose pixels are those of the map.
    pub camera: Camera,
    /// The width of the map.
    pub width: usize,
    /// The height of the map.
    pub height: usize,
    /// The depths in the reconstruction frame's unit, row by row. Zero marks a pixel without one.
    pub depths: Vec<f32>,
}

impl DepthMap {
    /// Whether a place lies on the map.
    #[must_use]
    pub fn contains(&self, [x, y]: [f64; 2]) -> bool {
        x >= 0.0 && y >= 0.0 && x < self.width as f64 && y < self.height as f64
    }

    /// The depth at the pixel that holds a place.
    #[must_use]
    pub fn nearest(&self, [x, y]: [f64; 2]) -> Option<f64> {
        if !(x >= 0.0 && y >= 0.0 && x < self.width as f64 && y < self.height as f64) {
            return None;
        }
        let depth = f64::from(self.depths[y as usize * self.width + x as usize]);
        (depth > 0.0).then_some(depth)
    }

    /// The depth at a place: between the four pixels around it where they show one smooth surface, whose depths differ by no more than `step`, and else that of the nearest pixel.
    #[must_use]
    pub fn at(&self, place: [f64; 2], step: f64) -> Option<f64> {
        let near = self.nearest(place)?;
        let (u, v) = (place[0] - 0.5, place[1] - 0.5);
        let (x, y) = (u.floor(), v.floor());
        let around = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
            .map(|[dx, dy]| self.nearest([x + dx + 0.5, y + dy + 0.5]));
        let [Some(a), Some(b), Some(c), Some(d)] = around else {
            return Some(near);
        };
        let (least, most) = (a.min(b).min(c).min(d), a.max(b).max(c).max(d));
        if most - least > step {
            return Some(near);
        }
        // The inverse of depth is linear across a plane.
        let (fx, fy) = (u - x, v - y);
        Some(1.0 / ((1.0 - fy) * ((1.0 - fx) / a + fx / b) + fy * ((1.0 - fx) / c + fx / d)))
    }
}

/// One view of the object.
#[derive(Clone, Debug)]
pub struct Sight {
    /// The camera.
    pub camera: Camera,
    /// Its silhouette.
    pub outline: Outline,
    /// The place of the middle of the silhouette, and its largest distance from there, in pixels.
    reach: ([f64; 2], f64),
}

impl Sight {
    /// Prepares a view for carving. It is one work unit.
    ///
    /// # Errors
    /// Returns what [`Outline::new`] does, and that the silhouette is empty.
    pub fn new(camera: Camera, mask: &Mask, work: &dyn Work) -> Result<Self, ReconError> {
        let own = || {
            let inside = mask
                .inside
                .iter()
                .enumerate()
                .filter(|(_, inside)| **inside);
            inside.map(|(at, _)| {
                [
                    (at % mask.width) as f64 + 0.5,
                    (at / mask.width) as f64 + 0.5,
                ]
            })
        };
        let start = own()
            .next()
            .ok_or_else(|| ReconError::Unfit("a silhouette is empty".to_owned()))?;
        let (low, high) = own().fold((start, start), |(low, high), at| {
            (
                [low[0].min(at[0]), low[1].min(at[1])],
                [high[0].max(at[0]), high[1].max(at[1])],
            )
        });
        let middle = [
            f64::midpoint(low[0], high[0]),
            f64::midpoint(low[1], high[1]),
        ];
        let far = own()
            .map(|at| (at[0] - middle[0]).hypot(at[1] - middle[1]))
            .fold(0.0, f64::max);
        Ok(Self {
            camera,
            outline: Outline::new(mask, work)?,
            reach: (middle, far + 1.0),
        })
    }

    /// How far a point lies outside the cone of the silhouette, or inside it as a negative number. It is exact to first order near the cone.
    fn distance(&self, point: &Vector) -> f64 {
        let [_, _, depth] = self.camera.place(point);
        match self.camera.project(point) {
            Some(shown) => self.outline.at(shown) * depth / self.camera.focal,
            // What lies behind a camera is not in its photo.
            None => self.camera.focal.max(1.0),
        }
    }
}

/// The largest angle in degrees between the viewing directions of any two cameras.
#[must_use]
pub fn spread(cameras: &[Camera]) -> f64 {
    let pairs = cameras.iter().enumerate();
    let angles = pairs.flat_map(|(at, one)| {
        cameras[at + 1..]
            .iter()
            .map(|two| crate::linear::angle(&one.direction(), &two.direction()))
    });
    angles.fold(0.0, f64::max).to_degrees()
}

/// The thresholds that decide whether a set of photos can be carved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eligibility {
    /// `hull_views_min`.
    pub views_min: usize,
    /// `hull_spread_min` in degrees.
    pub spread_min: f64,
    /// `hull_reprojection_max` in pixels.
    pub reprojection_max: f64,
    /// `hull_silhouette_min`.
    pub silhouette_min: f64,
}

/// A posed view as the eligibility test sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Posed {
    /// The camera.
    pub camera: Camera,
    /// The mean reprojection error in pixels, where features were matched.
    pub error: Option<f64>,
    /// Whether the silhouette is closed and clear of the image border.
    pub closed: bool,
}

impl Eligibility {
    /// Which of the posed views may be carved with, or why the set may not be carved (`A-008`). A view with too large an error is left out.
    ///
    /// # Errors
    /// Returns the first condition that the set misses, in words for the user.
    pub fn check(&self, posed: &[Posed]) -> Result<Vec<usize>, String> {
        let exact = |view: &Posed| {
            view.error
                .is_none_or(|error| error <= self.reprojection_max)
        };
        let used: Vec<usize> = (0..posed.len()).filter(|at| exact(&posed[*at])).collect();
        if used.len() < self.views_min {
            return Err(format!(
                "Carving needs {} photos whose camera is known to within {} pixels, and {} have one.",
                self.views_min,
                self.reprojection_max,
                used.len()
            ));
        }
        let cameras: Vec<Camera> = used.iter().map(|at| posed[*at].camera).collect();
        let spread = spread(&cameras);
        if spread < self.spread_min {
            return Err(format!(
                "Carving needs photos from directions at least {} degrees apart, and these are {spread:.0} apart.",
                self.spread_min
            ));
        }
        let closed = used.iter().filter(|at| posed[**at].closed).count();
        if (closed as f64) < self.silhouette_min * used.len() as f64 {
            return Err(
                "Carving needs the whole object in every photo, clear of the border.".to_owned(),
            );
        }
        Ok(used)
    }
}

/// The box that surely holds the object: its lowest and highest corner.
pub type Bounds = [Vector; 2];

/// The longest line within a box.
#[must_use]
pub fn diagonal(bounds: &Bounds) -> f64 {
    norm(&subtract(&bounds[1], &bounds[0]))
}

/// The bounds of what all silhouettes allow, found by carving coarse grids. Each grid is one work unit.
///
/// # Errors
/// Returns that no place lies inside every silhouette, or that the work was stopped.
pub fn bounds(sights: &[Sight], work: &dyn Work) -> Result<Bounds, ReconError> {
    const SIDE: usize = 40;
    // The point nearest to the rays through the middles of all silhouettes.
    let (mut square, mut right) = ([[0.0; 3]; 3], [0.0; 3]);
    for sight in sights {
        let (from, to) = (
            sight.camera.position(),
            sight.camera.unproject(&sight.reach.0, 1.0),
        );
        let along = unit(&subtract(&to, &from));
        for row in 0..3 {
            for column in 0..3 {
                let across = f64::from(u8::from(row == column)) - along[row] * along[column];
                square[row][column] += across;
                right[row] += across * from[column];
            }
        }
    }
    let nothing = || {
        ReconError::Unfit("No place lies inside the outline of every photo, so the photos do not show one object from the cameras found.".to_owned())
    };
    let middle = solve(square, right).ok_or_else(nothing)?;
    let radius = sights.iter().filter_map(|sight| {
        let depth = sight.camera.place(&middle)[2];
        (depth > 0.0).then(|| sight.reach.1 * depth / sight.camera.focal)
    });
    // No part of the object lies farther from its middle in a photo than the largest reach, and a slanted view hides no more than twice that.
    let radius = 2.0 * radius.fold(0.0, f64::max);
    if !(radius > 0.0) {
        return Err(nothing());
    }
    let mut found: Bounds = [
        middle.map(|part| part - radius),
        middle.map(|part| part + radius),
    ];
    for _ in 0..4 {
        let step: Vector =
            std::array::from_fn(|axis| (found[1][axis] - found[0][axis]) / (SIDE - 1) as f64);
        let reach = norm(&step);
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for at in 0..SIDE * SIDE * SIDE {
            let place = [at % SIDE, at / SIDE % SIDE, at / SIDE / SIDE];
            let point: Vector =
                std::array::from_fn(|axis| found[0][axis] + place[axis] as f64 * step[axis]);
            if sights.iter().all(|sight| sight.distance(&point) <= reach) {
                for axis in 0..3 {
                    low[axis] = low[axis].min(point[axis] - step[axis]);
                    high[axis] = high[axis].max(point[axis] + step[axis]);
                }
            }
        }
        finish_unit(work)?;
        if low[0] > high[0] {
            return Err(nothing());
        }
        for axis in 0..3 {
            found[0][axis] = found[0][axis].max(low[axis]);
            found[1][axis] = found[1][axis].min(high[axis]);
        }
    }
    Ok(found)
}

/// What to carve and how finely.
#[derive(Clone, Copy, Debug)]
pub struct Carving<'a> {
    /// The views.
    pub sights: &'a [Sight],
    /// The accepted depths. What lies in front of a depth is empty.
    pub depths: &'a [DepthMap],
    /// The bounds of the object.
    pub bounds: Bounds,
    /// The steps along the longest side of the bounds.
    pub steps: usize,
}

/// Carves the solid. The field is the distance to it to first order, negative inside, and positive at every border of the grid. Each layer of the grid is one work unit.
///
/// # Errors
/// Returns that nothing is left, a refusal of memory, or that the work was stopped.
pub fn carve(carving: &Carving<'_>, work: &dyn Work) -> Result<Field, ReconError> {
    let [low, high] = carving.bounds;
    let sides = subtract(&high, &low);
    let spacing = sides.into_iter().fold(0.0, f64::max) / carving.steps as f64;
    // Two steps around the bounds lie outside, so that the surface is closed.
    let size = sides.map(|side| (side / spacing).ceil() as usize + 5);
    let origin = low.map(|part| part - 2.0 * spacing);
    let smooth = 0.02 * diagonal(&carving.bounds);
    let mut field = Field {
        origin,
        spacing,
        size,
        values: filled(size.iter().product(), 0.0f32)?,
    };
    let mut values = std::mem::take(&mut field.values);
    let mut inside = false;
    for (k, layer) in values.chunks_exact_mut(size[0] * size[1]).enumerate() {
        for (at, value) in layer.iter_mut().enumerate() {
            let place = [at % size[0], at / size[0], k];
            let point = field.point(place);
            let mut most = f64::NEG_INFINITY;
            for sight in carving.sights {
                most = most.max(sight.distance(&point));
            }
            for map in carving.depths {
                let depth = map.camera.place(&point)[2];
                let seen = map
                    .camera
                    .project(&point)
                    .and_then(|shown| map.at(shown, smooth));
                if let Some(seen) = seen {
                    most = most.max(seen - depth);
                }
            }
            let edge = (0..3).any(|axis| place[axis] == 0 || place[axis] + 1 == size[axis]);
            *value = if edge { most.max(spacing) } else { most } as f32;
            inside |= *value < 0.0;
        }
        finish_unit(work)?;
    }
    if !inside {
        return Err(ReconError::Unfit(
            "Nothing is left after carving.".to_owned(),
        ));
    }
    field.values = values;
    Ok(field)
}

/// The direction in which a field grows fastest at a place, of length one.
#[must_use]
pub fn gradient(field: &Field, place: &Vector) -> Option<Vector> {
    let mut slope = [0.0; 3];
    for (axis, slope) in slope.iter_mut().enumerate() {
        let shifted = |step: f64| {
            let mut moved = *place;
            moved[axis] += step * field.spacing;
            field.at(&moved)
        };
        *slope = shifted(0.5)? - shifted(-0.5)?;
    }
    (dot(&slope, &slope) > 0.0).then(|| unit(&slope))
}

/// The normal of a triangle whose corners run anticlockwise seen from outside, with twice its area as length.
#[must_use]
pub fn facing([a, b, c]: &[Vector; 3]) -> Vector {
    cross(&subtract(b, a), &subtract(c, a))
}
