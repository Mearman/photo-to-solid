//! The outline of a part in one photograph, and the plane in which it lies (`A-065`).

use core_contracts::choices::MarkedRectangle;
use core_contracts::schema::{Sketch, SketchCurve, SketchLoop};
use measured_recon::camera::Camera;
use measured_recon::linear::{Vector, add, cross, norm, scale, solve, subtract, unit};
use solid_engine::work::{EngineError, Work};

use crate::contour::{Loop, Raster, STEPS, doubled_area, simplified, trace};

/// How far in steps of the tracer a simplified outline may lie from the traced one. The steps of a slanted edge in a mask lie half a pixel to either side of it, so between two corners on the one side another may lie a whole pixel off, and still be no corner.
const REACH: i64 = 5 * STEPS / 4;
/// The least share of the outline's area that a hole or a separate region needs to count as more than a speck of the mask.
const SPECK: f64 = 0.002;

/// The least sine of the angle between two sides for their lines to fix the corner between them.
const SLANT: f64 = 0.03;

/// How far in pixels a corner has to lie from the line between its neighbours to count as one.
const FLAT: f64 = 0.4;

/// A closed outline with its holes, in pixels of the photograph with the first axis to the right and the second one down.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    /// The outline.
    pub outer: Vec<[f64; 2]>,
    /// Its holes.
    pub holes: Vec<Vec<[f64; 2]>>,
    /// Whether the mask holds another region of note, which the part leaves out.
    pub divided: bool,
}

/// The line that best fits some points: a point on it and its direction.
fn line(points: &[[i64; 2]]) -> Option<([f64; 2], [f64; 2])> {
    let count = points.len() as f64;
    let mean =
        [0, 1].map(|axis| points.iter().map(|point| point[axis] as f64).sum::<f64>() / count);
    let moment = |one: usize, two: usize| -> f64 {
        let parts = points
            .iter()
            .map(|point| (point[one] as f64 - mean[one]) * (point[two] as f64 - mean[two]));
        parts.sum()
    };
    let (xx, xy, yy) = (moment(0, 0), moment(0, 1), moment(1, 1));
    let turn = 0.5 * (2.0 * xy).atan2(xx - yy);
    (xx + yy > 0.0).then(|| (mean, [turn.cos(), turn.sin()]))
}

/// Leaves out every corner that lies almost on the line between its neighbours, such as the one where the tracer happened to begin. The fitted lines would put it on that line but for rounding, and the part's faces there would have no height.
fn cornered(mut corners: Loop) -> Loop {
    let mut at = 0;
    while at < corners.len() && corners.len() > 3 {
        let count = corners.len();
        let [a, p, b] = [at + count - 1, at, at + 1]
            .map(|index| corners[index % count].map(|part| part as f64));
        let chord = [b[0] - a[0], b[1] - a[1]];
        let off = (chord[0] * (p[1] - a[1]) - chord[1] * (p[0] - a[0])).abs();
        if off < FLAT * STEPS as f64 * chord[0].hypot(chord[1]) {
            corners.remove(at);
            // The corner before has another neighbour now.
            at = at.saturating_sub(1);
        } else {
            at += 1;
        }
    }
    corners
}

/// Moves the corners of a simplified outline to where the lines meet that fit the traced points between them best. A mask knows an edge only to half a pixel, and many of its pixels together know it far better. The corners also leave the grid of the pixels, on which three of them would often lie on one line. A corner that the lines do not fix stays.
fn fitted(traced: &[[i64; 2]], corners: &[[i64; 2]]) -> Vec<[f64; 2]> {
    let mut places = Vec::with_capacity(corners.len());
    let mut from = 0;
    for corner in corners {
        let Some(at) = (from..traced.len()).find(|at| traced[*at] == *corner) else {
            return corners
                .iter()
                .map(|[x, y]| [*x as f64, *y as f64])
                .collect();
        };
        places.push(at);
        from = at + 1;
    }
    let count = corners.len();
    let side = |at: usize| {
        let (start, end) = (places[at], places[(at + 1) % count]);
        let end = if end <= start {
            end + traced.len()
        } else {
            end
        };
        // The points next to a corner belong to both of its sides.
        let own: Vec<[i64; 2]> = (start + 1..end)
            .map(|at| traced[at % traced.len()])
            .collect();
        (own.len() >= 4).then(|| line(&own)).flatten()
    };
    let sides: Vec<_> = (0..count).map(side).collect();
    (0..count)
        .map(|at| {
            let own = corners[at].map(|part| part as f64);
            let (Some((p, d)), Some((q, e))) = (sides[(at + count - 1) % count], sides[at]) else {
                return own;
            };
            let cross = d[0] * e[1] - d[1] * e[0];
            let share = ((q[0] - p[0]) * e[1] - (q[1] - p[1]) * e[0]) / cross;
            let meet = [p[0] + share * d[0], p[1] + share * d[1]];
            let moved = (meet[0] - own[0]).hypot(meet[1] - own[1]);
            if cross.abs() > SLANT && moved <= 2.0 * STEPS as f64 {
                meet
            } else {
                own
            }
        })
        .collect()
}

/// Traces the largest region of a mask of one `u8` for each pixel, or gives `None` for an empty one.
///
/// # Errors
/// Returns the refusal of the host or of `work`.
pub fn outline_of(
    coverage: &[u8],
    size: [usize; 2],
    work: &dyn Work,
) -> Result<Option<Outline>, EngineError> {
    let regions = trace(
        &Raster {
            size,
            values: coverage,
        },
        work,
    )?;
    let area = |points: &[[i64; 2]]| doubled_area(points).unsigned_abs();
    let Some(largest) = regions.iter().max_by_key(|region| area(&region.outer)) else {
        return Ok(None);
    };
    let whole = area(&largest.outer) as f64;
    let counts = |points: &[[i64; 2]]| area(points) as f64 > SPECK * whole;
    let height = size[1] as f64;
    let pixels = |points: &Loop| -> Vec<[f64; 2]> {
        let kept = fitted(points, &cornered(simplified(points, REACH)));
        kept.iter()
            .map(|[x, y]| {
                let [x, y] = [x, y].map(|part| part / STEPS as f64);
                [x, height - y]
            })
            .collect()
    };
    let others = regions.iter().filter(|region| counts(&region.outer));
    Ok(Some(Outline {
        outer: pixels(&largest.outer),
        holes: largest
            .holes
            .iter()
            .filter(|hole| counts(hole))
            .map(pixels)
            .collect(),
        divided: others.count() > 1,
    }))
}

/// A plane with two axes, whose normal points away from the camera that sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    /// The origin.
    pub origin: Vector,
    /// The first axis.
    pub x: Vector,
    /// The second axis.
    pub y: Vector,
}

impl Plane {
    /// The direction in which the plane faces away from the camera.
    #[must_use]
    pub fn normal(&self) -> Vector {
        cross(&self.x, &self.y)
    }

    /// The plane across the line of sight of a camera at a depth, with the axes of the photograph.
    #[must_use]
    pub fn across(camera: &Camera, depth: f64) -> Self {
        Self {
            origin: camera.unproject(&camera.centre, depth),
            x: camera.rotation[0],
            y: camera.rotation[1],
        }
    }

    /// Where the ray through a pixel meets the plane, in the plane's own coordinates, or `None` where it does not meet it in front of the camera.
    #[must_use]
    pub fn meets(&self, camera: &Camera, pixel: &[f64; 2]) -> Option<[f64; 2]> {
        let from = camera.position();
        let along = subtract(&camera.unproject(pixel, 1.0), &from);
        let normal = self.normal();
        let dot = |a: &Vector, b: &Vector| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let share = dot(&subtract(&self.origin, &from), &normal) / dot(&along, &normal);
        let there = subtract(&add(&from, &scale(&along, share)), &self.origin);
        (share.is_finite() && share > 0.0).then(|| [dot(&there, &self.x), dot(&there, &self.y)])
    }

    /// The same plane shifted along its normal.
    #[must_use]
    pub fn shifted(&self, by: f64) -> Self {
        Self {
            origin: add(&self.origin, &scale(&self.normal(), by)),
            ..*self
        }
    }
}

/// An outline in the coordinates of a plane.
#[derive(Clone, Debug, PartialEq)]
pub struct Flat {
    /// The outline.
    pub outer: Vec<[f64; 2]>,
    /// Its holes.
    pub holes: Vec<Vec<[f64; 2]>>,
}

impl Flat {
    /// Carries an outline over point by point, or gives `None` if a point has no image.
    #[must_use]
    pub fn of(outline: &Outline, place: impl Fn(&[f64; 2]) -> Option<[f64; 2]>) -> Option<Self> {
        let carry = |points: &Vec<[f64; 2]>| points.iter().map(&place).collect::<Option<Vec<_>>>();
        Some(Self {
            outer: carry(&outline.outer)?,
            holes: outline.holes.iter().map(carry).collect::<Option<_>>()?,
        })
    }

    /// The lowest and the highest corner of the outline.
    #[must_use]
    pub fn bounds(&self) -> [[f64; 2]; 2] {
        let mut bounds = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
        for point in &self.outer {
            for axis in 0..2 {
                bounds[0][axis] = bounds[0][axis].min(point[axis]);
                bounds[1][axis] = bounds[1][axis].max(point[axis]);
            }
        }
        bounds
    }

    /// The sketch of the outline on a plane.
    #[must_use]
    pub fn sketch(&self, plane: &Plane) -> Sketch {
        let path = |points: &Vec<[f64; 2]>| {
            let [start, rest @ ..] = points.as_slice() else {
                return SketchLoop::Path {
                    start: [0.0; 2],
                    curves: Vec::new(),
                };
            };
            let back = std::iter::once(start);
            SketchLoop::Path {
                start: *start,
                curves: rest
                    .iter()
                    .chain(back)
                    .map(|to| SketchCurve::Line { to: *to })
                    .collect(),
            }
        };
        Sketch {
            origin: plane.origin,
            x_axis: plane.x,
            normal: plane.normal(),
            outer: path(&self.outer),
            inner: self.holes.iter().map(path).collect(),
        }
    }

    /// The largest shift of the outline by a side wall of this depth that faces the camera, a hole's included, for a camera whose foot on the plane and height above it are given (`A-065`).
    #[must_use]
    pub fn shift(&self, foot: [f64; 2], height: f64, depth: f64) -> f64 {
        let mut largest = 0.0_f64;
        let outer = std::iter::once((&self.outer, 1.0));
        for (points, side) in outer.chain(self.holes.iter().map(|hole| (hole, -1.0))) {
            let next = points.iter().cycle().skip(1);
            let area: f64 = points
                .iter()
                .zip(next.clone())
                .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
                .sum();
            for (a, b) in points.iter().zip(next) {
                // The wall's normal out of the material.
                let turn = side * area.signum();
                let out = [(b[1] - a[1]) * turn, (a[0] - b[0]) * turn];
                for end in [a, b] {
                    let to = [foot[0] - end[0], foot[1] - end[1]];
                    if out[0] * to[0] + out[1] * to[1] > 0.0 {
                        largest = largest.max(depth * to[0].hypot(to[1]) / height);
                    }
                }
            }
        }
        largest
    }
}

/// The projective map from a rectangle of the marked side ratio onto its corners in the photograph. The rectangle has its second side as long as in the photograph, so its units are about pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rectified {
    rows: [[f64; 3]; 3],
}

impl Rectified {
    /// Solves for the map, or says what is wrong with the marks.
    ///
    /// # Errors
    /// Returns the reason in words for the user.
    pub fn of(marked: &MarkedRectangle) -> Result<Self, String> {
        let refused = || {
            "The marked corners are not those of a rectangle: mark its four corners in order round it, and give the length of the first side divided by that of the second.".to_owned()
        };
        let corners = marked.corners.each_ref().map(|corner| corner.position);
        let ratio = marked.side_ratio;
        if !(ratio.is_finite() && ratio > 0.0)
            || corners.iter().flatten().any(|part| !part.is_finite())
        {
            return Err(refused());
        }
        let turns: Vec<f64> = (0..4)
            .map(|at| {
                let [a, b, c] = [0, 1, 2].map(|step| corners[(at + step) % 4]);
                (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
            })
            .collect();
        let clockwise = turns[0] > 0.0;
        if turns
            .iter()
            .any(|turn| *turn == 0.0 || (*turn > 0.0) != clockwise)
        {
            return Err(refused());
        }
        let side = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let high = f64::midpoint(side(corners[1], corners[2]), side(corners[3], corners[0]));
        let wide = ratio * high;
        // Marks that run the other way round belong to a rectangle whose second side runs up, so that the plane is never mirrored.
        let down = if clockwise { high } else { -high };
        let flat = [[0.0, 0.0], [wide, 0.0], [wide, down], [0.0, down]];
        let mut matrix = [[0.0; 8]; 8];
        let mut right = [0.0; 8];
        for (at, ([x, y], [u, v])) in flat.iter().zip(&corners).enumerate() {
            matrix[2 * at] = [*x, *y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y];
            matrix[2 * at + 1] = [0.0, 0.0, 0.0, *x, *y, 1.0, -v * x, -v * y];
            right[2 * at] = *u;
            right[2 * at + 1] = *v;
        }
        let [a, b, c, d, e, f, g, h] = solve(matrix, right).ok_or_else(refused)?;
        Ok(Self {
            rows: [[a, b, c], [d, e, f], [g, h, 1.0]],
        })
    }

    /// The place on the plane that a pixel shows, or `None` beyond the horizon of the plane.
    #[must_use]
    pub fn flat(&self, [u, v]: &[f64; 2]) -> Option<[f64; 2]> {
        let [r0, r1, r2] = self.rows;
        let row = |r: [f64; 3], by: f64| [r[0] - by * r2[0], r[1] - by * r2[1]];
        let ([a, b], [c, d]) = (row(r0, *u), row(r1, *v));
        let [e, f] = [u - r0[2], v - r1[2]];
        let whole = a * d - b * c;
        let place = [(e * d - b * f) / whole, (a * f - e * c) / whole];
        let ahead = r2[0] * place[0] + r2[1] * place[1] + 1.0;
        (place.iter().all(|part| part.is_finite()) && ahead > 0.0).then_some(place)
    }

    /// The camera in the frame of the plane, for a focal length in pixels.
    #[must_use]
    pub fn camera(&self, focal: f64, centre: [f64; 2]) -> Option<Camera> {
        let column = |at: usize| -> Vector {
            let [a, b, c] = self.rows.map(|row| row[at]);
            [(a - centre[0] * c) / focal, (b - centre[1] * c) / focal, c]
        };
        let [first, second, third] = [column(0), column(1), column(2)];
        let length = f64::midpoint(norm(&first), norm(&second));
        if !(length.is_finite() && length > 0.0) {
            return None;
        }
        let x = unit(&first);
        // The marks fix two directions that are square to each other only as well as they were set.
        let slant = x[0] * second[0] + x[1] * second[1] + x[2] * second[2];
        let y = unit(&subtract(&second, &scale(&x, slant)));
        let z = cross(&x, &y);
        let shift = scale(&third, 1.0 / length);
        (shift[2] > 0.0).then_some(Camera {
            rotation: [0, 1, 2].map(|axis| [x[axis], y[axis], z[axis]]),
            translation: shift,
            focal,
            centre,
        })
    }
}
