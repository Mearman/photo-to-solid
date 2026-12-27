//! Sketch profiles in space: their curves, their division into straight pieces, and the triangles that fill them.

use core_contracts::schema::{Sketch, SketchCurve, SketchLoop};
use solid_engine::vector::{Vector, add, cross, dot, length, scale, sub, unit};

use crate::turn::{Fineness, angle_between, cos_sin, divided, turned};

/// A plane with two axes, on which a sketch is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Where the sketch has its origin.
    pub origin: Vector,
    /// Its first axis.
    pub x: Vector,
    /// Its second axis.
    pub y: Vector,
    /// The direction in which it faces.
    pub normal: Vector,
}

impl Frame {
    /// The frame of a sketch, or `None` if its directions give none.
    #[must_use]
    pub fn of(sketch: &Sketch) -> Option<Self> {
        let normal = unit(sketch.normal)?;
        let given = unit(sketch.x_axis)?;
        let across = sub(given, scale(normal, dot(given, normal)));
        // An axis almost along the normal says nothing about the plane's first axis.
        if length(across) < 1e-6 {
            return None;
        }
        let x = unit(across)?;
        Some(Self {
            origin: sketch.origin,
            x,
            y: cross(normal, x),
            normal,
        })
    }

    /// A point of the sketch in space.
    #[must_use]
    pub fn point(&self, [x, y]: [f64; 2]) -> Vector {
        add(self.origin, self.direction([x, y]))
    }

    /// A direction of the sketch in space.
    #[must_use]
    pub fn direction(&self, [x, y]: [f64; 2]) -> Vector {
        add(scale(self.x, x), scale(self.y, y))
    }
}

/// A curve of a profile in space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// A straight line.
    Line {
        /// Where it starts.
        from: Vector,
        /// Where it ends.
        to: Vector,
    },
    /// A circular arc, or a whole circle where both ends are the same.
    Arc {
        /// Where it starts.
        from: Vector,
        /// Where it ends.
        to: Vector,
        /// Its centre.
        centre: Vector,
        /// The direction round which it runs anticlockwise.
        axis: Vector,
        /// Its angle in degrees.
        degrees: f64,
    },
}

impl Curve {
    /// Where the curve starts.
    #[must_use]
    pub const fn from(&self) -> Vector {
        match self {
            Self::Line { from, .. } | Self::Arc { from, .. } => *from,
        }
    }

    /// Where the curve ends.
    #[must_use]
    pub const fn to(&self) -> Vector {
        match self {
            Self::Line { to, .. } | Self::Arc { to, .. } => *to,
        }
    }

    fn reversed(self) -> Self {
        match self {
            Self::Line { from, to } => Self::Line { from: to, to: from },
            Self::Arc {
                from,
                to,
                centre,
                axis,
                degrees,
            } => Self::Arc {
                from: to,
                to: from,
                centre,
                axis: scale(axis, -1.0),
                degrees,
            },
        }
    }

    /// The points that divide the curve finely enough, without its end.
    #[must_use]
    pub fn points(&self, fineness: &Fineness) -> Vec<Vector> {
        match *self {
            Self::Line { from, .. } => vec![from],
            Self::Arc {
                from,
                to,
                centre,
                axis,
                degrees,
            } => {
                let radius = length(sub(from, centre));
                let [Some(start), Some(end)] = [from, to].map(|point| unit(sub(point, centre)))
                else {
                    return vec![from];
                };
                let halvings = fineness.halvings(radius, degrees);
                let mut points: Vec<_> = divided(start, end, axis, degrees, halvings)
                    .into_iter()
                    .map(|direction| add(centre, scale(direction, radius)))
                    .collect();
                points.pop();
                // The ends are the very points that the neighbours share.
                points[0] = from;
                points
            }
        }
    }

    /// The point halfway along the curve.
    #[must_use]
    pub fn middle(&self) -> Vector {
        match *self {
            Self::Line { from, to } => scale(add(from, to), 0.5),
            Self::Arc {
                from,
                centre,
                axis,
                degrees,
                ..
            } => turned(from, centre, axis, cos_sin(degrees / 2.0)),
        }
    }
}

/// A closed loop of curves, each with its number among the sketch's curves.
pub type Outline = Vec<(Curve, usize)>;

/// A profile in space. The outer loop runs anticlockwise round the normal, and the holes clockwise.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// Its plane.
    pub frame: Frame,
    /// The outer loop, and then the holes.
    pub loops: Vec<Outline>,
}

/// The circle through three points: its centre and whether the points run anticlockwise. `None` if they lie on a line.
fn circle([a, b, c]: [[f64; 2]; 3]) -> Option<([f64; 2], bool)> {
    let [bx, by] = [b[0] - a[0], b[1] - a[1]];
    let [cx, cy] = [c[0] - a[0], c[1] - a[1]];
    let turn = 2.0 * (bx * cy - by * cx);
    let [bb, cc] = [bx * bx + by * by, cx * cx + cy * cy];
    // Points this close to a line give a circle whose centre is only rounding.
    if turn.abs() <= 1e-9 * bb.max(cc) {
        return None;
    }
    let centre = [
        a[0] + (cy * bb - by * cc) / turn,
        a[1] + (bx * cc - cx * bb) / turn,
    ];
    Some((centre, turn > 0.0))
}

fn outline(frame: &Frame, stored: &SketchLoop, first: usize) -> Result<Outline, String> {
    match stored {
        SketchLoop::Circle { centre, radius } => {
            let from = frame.point([centre[0] + radius, centre[1]]);
            let circle = Curve::Arc {
                from,
                to: from,
                centre: frame.point(*centre),
                axis: frame.normal,
                degrees: 360.0,
            };
            Ok(vec![(circle, first)])
        }
        SketchLoop::Path { start, curves } => {
            let mut at = *start;
            let mut outline = Outline::with_capacity(curves.len());
            for (index, curve) in curves.iter().enumerate() {
                let (next, resolved) = match *curve {
                    SketchCurve::Line { to } => {
                        let line = Curve::Line {
                            from: frame.point(at),
                            to: frame.point(to),
                        };
                        (to, line)
                    }
                    SketchCurve::Arc { through, to } => {
                        let (centre, anticlockwise) =
                            circle([at, through, to]).ok_or_else(|| {
                                "an arc runs through three points of a line".to_owned()
                            })?;
                        let centre = frame.point(centre);
                        let axis = scale(frame.normal, if anticlockwise { 1.0 } else { -1.0 });
                        let [from, to_] = [frame.point(at), frame.point(to)];
                        let ends = [from, to_].map(|point| unit(sub(point, centre)));
                        let [Some(start), Some(end)] = ends else {
                            return Err("an arc has no radius".to_owned());
                        };
                        let arc = Curve::Arc {
                            from,
                            to: to_,
                            centre,
                            axis,
                            degrees: angle_between(start, end, axis),
                        };
                        (to, arc)
                    }
                };
                outline.push((resolved, first + index));
                at = next;
            }
            Ok(outline)
        }
    }
}

impl Profile {
    /// The profile of a sketch.
    ///
    /// # Errors
    /// Returns the reason why the sketch has none.
    pub fn of(sketch: &Sketch) -> Result<Self, String> {
        let frame = Frame::of(sketch).ok_or("the sketch plane has no direction")?;
        let mut loops = Vec::new();
        let mut first = 0;
        for (index, stored) in sketch.loops().enumerate() {
            let mut outline = outline(&frame, stored, first)?;
            first += stored.curves();
            // A coarse division tells which way the loop runs.
            let coarse = Fineness {
                chord: f64::INFINITY,
                cosine: 0.0,
            };
            let points = outline
                .iter()
                .flat_map(|(curve, _)| curve.points(&coarse))
                .collect::<Vec<_>>();
            let area = points.iter().zip(points.iter().cycle().skip(1));
            let area: f64 = area
                .map(|(a, b)| {
                    let arms = [sub(*a, frame.origin), sub(*b, frame.origin)];
                    dot(cross(arms[0], arms[1]), frame.normal)
                })
                .sum();
            if (area > 0.0) != (index == 0) {
                outline.reverse();
                for (curve, _) in &mut outline {
                    *curve = curve.reversed();
                }
            }
            loops.push(outline);
        }
        Ok(Self { frame, loops })
    }

    /// Divides every curve.
    #[must_use]
    pub fn divide(&self, fineness: &Fineness) -> Divided {
        let mut divided = Divided {
            points: Vec::new(),
            curves: Vec::new(),
            loops: Vec::new(),
        };
        for outline in &self.loops {
            let first = divided.points.len();
            for (curve, number) in outline {
                let points = curve.points(fineness);
                divided.curves.extend(points.iter().map(|_| *number));
                divided.points.extend(points);
            }
            divided.loops.push(first..divided.points.len());
        }
        divided
    }
}

/// A profile as closed loops of straight pieces.
#[derive(Clone, Debug, PartialEq)]
pub struct Divided {
    /// The points of all loops.
    pub points: Vec<Vector>,
    /// The number of the curve that each piece belongs to, by the point where it starts.
    pub curves: Vec<usize>,
    /// The points of each loop.
    pub loops: Vec<std::ops::Range<usize>>,
}

/// A point on a grid so fine that its rounding moves nothing that a tolerance could see, and so small that every product below fits.
type Cell = [i64; 2];

/// Twice the area of a triangle, positive if it runs anticlockwise.
fn turn(a: Cell, b: Cell, c: Cell) -> i128 {
    i128::from(b[0] - a[0]) * i128::from(c[1] - a[1])
        - i128::from(b[1] - a[1]) * i128::from(c[0] - a[0])
}

/// Whether `p` lies on the segment between `a` and `b`, given that it lies on their line.
fn between(a: Cell, b: Cell, p: Cell) -> bool {
    (0..2).all(|axis| (a[axis].min(b[axis])..=a[axis].max(b[axis])).contains(&p[axis]))
}

fn meet(a: Cell, b: Cell, c: Cell, d: Cell) -> bool {
    let sides = [turn(a, b, c), turn(a, b, d), turn(c, d, a), turn(c, d, b)].map(i128::signum);
    if sides[0] * sides[1] < 0 && sides[2] * sides[3] < 0 {
        return true;
    }
    (sides[0] == 0 && between(a, b, c))
        || (sides[1] == 0 && between(a, b, d))
        || (sides[2] == 0 && between(c, d, a))
        || (sides[3] == 0 && between(c, d, b))
}

impl Divided {
    fn after(&self, range: &std::ops::Range<usize>, at: usize) -> usize {
        if at + 1 == range.end {
            range.start
        } else {
            at + 1
        }
    }

    /// The points on the grid of the frame.
    fn cells(&self, frame: &Frame) -> Result<Vec<Cell>, String> {
        let flat = self.points.iter().map(|point| {
            let arm = sub(*point, self.points[0]);
            [dot(arm, frame.x), dot(arm, frame.y)]
        });
        let flat: Vec<_> = flat.collect();
        let size = flat
            .iter()
            .flatten()
            .fold(0.0_f64, |size, part| size.max(part.abs()));
        if !(size.is_finite() && size > 0.0) {
            return Err("the profile has no finite extent".to_owned());
        }
        let fine = (1_u64 << 40) as f64 / size;
        Ok(flat
            .into_iter()
            .map(|point| point.map(|part| (part * fine).round() as i64))
            .collect())
    }

    /// Fills the profile with triangles that run anticlockwise round the normal and use no other vertices.
    ///
    /// # Errors
    /// Returns the reason why the loops enclose no area: they cross or touch, or a hole lies outside.
    pub fn fill(&self, frame: &Frame) -> Result<Vec<[u32; 3]>, String> {
        let cells = self.cells(frame)?;
        self.check(&cells)?;
        let mut ring: Vec<usize> = self.loops[0].clone().collect();
        let mut holes: Vec<_> = self.loops[1..].iter().collect();
        // Holes are joined from the right, so that no later hole lies on an earlier bridge.
        let rightmost =
            |range: &std::ops::Range<usize>| range.clone().max_by_key(|at| (cells[*at], *at));
        holes.sort_by_key(|range| std::cmp::Reverse(rightmost(range).map(|at| (cells[at], at))));
        for (index, range) in holes.iter().enumerate() {
            let Some(from) = rightmost(range) else {
                continue;
            };
            let later = &holes[index..];
            let clear = |to: usize| {
                let [a, b] = [cells[from], cells[to]];
                let crosses = |c: usize, d: usize| {
                    let [p, q] = [cells[c], cells[d]];
                    // A piece that shares an end with the bridge may only touch it there.
                    if [p, q].iter().any(|end| [a, b].contains(end)) {
                        let other = if [a, b].contains(&p) { q } else { p };
                        return turn(a, b, other) == 0
                            && between(a, b, other)
                            && ![a, b].contains(&other);
                    }
                    meet(a, b, p, q)
                };
                let outer =
                    (0..ring.len()).any(|at| crosses(ring[at], ring[(at + 1) % ring.len()]));
                let inner = later.iter().any(|range| {
                    let mut points = (*range).clone();
                    points.any(|at| crosses(at, self.after(range, at)))
                });
                !outer && !inner
            };
            let inward = |at: usize| {
                let count = ring.len();
                let [a, b, c] = [
                    ring[(at + count - 1) % count],
                    ring[at],
                    ring[(at + 1) % count],
                ]
                .map(|point| cells[point]);
                let p = cells[from];
                if turn(a, b, c) > 0 {
                    turn(a, b, p) > 0 && turn(b, c, p) > 0
                } else {
                    turn(a, b, p) > 0 || turn(b, c, p) > 0
                }
            };
            let far = |at: usize| {
                let [a, b] = [cells[from], cells[ring[at]]];
                i128::from(a[0] - b[0]).pow(2) + i128::from(a[1] - b[1]).pow(2)
            };
            let mut order: Vec<usize> = (0..ring.len()).collect();
            order.sort_by_key(|at| (far(*at), *at));
            let to = order.into_iter().find(|at| inward(*at) && clear(ring[*at]));
            let to = to.ok_or("a hole of the profile lies outside it")?;
            let mut bridged = Vec::with_capacity(ring.len() + range.len() + 2);
            bridged.extend(&ring[..=to]);
            bridged.extend(from..range.end);
            bridged.extend(range.start..=from);
            bridged.extend(&ring[to..]);
            ring = bridged;
        }
        let triangles = clip(&cells, ring)?;
        let whole: i128 = self
            .loops
            .iter()
            .flat_map(|range| range.clone().map(|at| (at, self.after(range, at))))
            .map(|(a, b)| turn([0, 0], cells[a], cells[b]))
            .sum();
        let filled: i128 = triangles
            .iter()
            .map(|corners| turn(cells[corners[0]], cells[corners[1]], cells[corners[2]]))
            .sum();
        if whole != filled {
            return Err("the profile could not be filled".to_owned());
        }
        Ok(triangles
            .into_iter()
            .map(|corners| corners.map(|corner| corner as u32))
            .collect())
    }

    /// Checks that no two pieces meet but neighbours at their common end.
    fn check(&self, cells: &[Cell]) -> Result<(), String> {
        let mut pieces = Vec::with_capacity(cells.len());
        for range in &self.loops {
            pieces.extend(range.clone().map(|at| [at, self.after(range, at)]));
        }
        let low = |piece: &[usize; 2]| cells[piece[0]][0].min(cells[piece[1]][0]);
        let high = |piece: &[usize; 2]| cells[piece[0]][0].max(cells[piece[1]][0]);
        pieces.sort_by_key(low);
        for (index, piece) in pieces.iter().enumerate() {
            let [a, b] = piece.map(|at| cells[at]);
            if a == b {
                return Err("a curve of the profile has no length".to_owned());
            }
            for other in pieces[index + 1..]
                .iter()
                .take_while(|other| low(other) <= high(piece))
            {
                let [c, d] = other.map(|at| cells[at]);
                let touching = if piece[1] == other[0] && piece[0] == other[1] {
                    true
                } else if piece[1] == other[0] {
                    turn(a, b, d) == 0
                        && i128::from(d[0] - b[0]) * i128::from(a[0] - b[0])
                            + i128::from(d[1] - b[1]) * i128::from(a[1] - b[1])
                            > 0
                } else if other[1] == piece[0] {
                    turn(c, d, b) == 0
                        && i128::from(b[0] - d[0]) * i128::from(c[0] - d[0])
                            + i128::from(b[1] - d[1]) * i128::from(c[1] - d[1])
                            > 0
                } else {
                    meet(a, b, c, d)
                };
                if touching {
                    return Err("the profile crosses or touches itself".to_owned());
                }
            }
        }
        Ok(())
    }
}

/// Cuts one ear after another off a ring that may pass a point twice.
fn clip(cells: &[Cell], ring: Vec<usize>) -> Result<Vec<[usize; 3]>, String> {
    let mut triangles = Vec::with_capacity(ring.len());
    let mut left = ring;
    let mut at = 0;
    let mut tried = 0;
    while left.len() > 3 {
        let count = left.len();
        if tried > count {
            return Err("the profile could not be filled".to_owned());
        }
        at %= count;
        let corners = [
            left[(at + count - 1) % count],
            left[at],
            left[(at + 1) % count],
        ];
        let [a, b, c] = corners.map(|corner| cells[corner]);
        let holds = |p: Cell| {
            ![a, b, c].contains(&p)
                && turn(a, b, p) >= 0
                && turn(b, c, p) >= 0
                && turn(c, a, p) >= 0
        };
        if turn(a, b, c) > 0 && !left.iter().any(|other| holds(cells[*other])) {
            triangles.push(corners);
            left.remove(at);
            // Skipping the next corner keeps the triangles from all meeting in one point.
            at += 1;
            tried = 0;
        } else {
            at += 1;
            tried += 1;
        }
    }
    if let [a, b, c] = left[..] {
        if turn(cells[a], cells[b], cells[c]) <= 0 {
            return Err("the profile encloses no area".to_owned());
        }
        triangles.push([a, b, c]);
    }
    Ok(triangles)
}
