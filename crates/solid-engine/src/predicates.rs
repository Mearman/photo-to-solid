//! The signs that the topological gate rests on (`A-012`).

use std::cmp::Ordering;

use crate::number::{Approx, Expansion, Formula, Real, sign};

/// A point whose coordinates `f32` holds exactly.
pub type Point = [f32; 3];

/// A vector in the arithmetic `R`.
type Vector<R> = [R; 3];

fn number<R: Real>(value: f32) -> R {
    R::of(f64::from(value))
}

fn between<R: Real>(from: &Point, to: &Point) -> Vector<R> {
    std::array::from_fn(|axis| number::<R>(to[axis]).minus(&number(from[axis])))
}

fn cross<R: Real>(a: &Vector<R>, b: &Vector<R>) -> Vector<R> {
    let part = |i: usize, j: usize| a[i].times(&b[j]).minus(&a[j].times(&b[i]));
    [part(1, 2), part(2, 0), part(0, 1)]
}

fn dot<R: Real>(a: &Vector<R>, b: &Vector<R>) -> R {
    a[0].times(&b[0])
        .plus(&a[1].times(&b[1]))
        .plus(&a[2].times(&b[2]))
}

fn squared<R: Real>(value: &R) -> R {
    value.times(value)
}

fn normal<R: Real>([a, b, c]: &[Point; 3]) -> Vector<R> {
    cross(&between(a, b), &between(a, c))
}

/// Six times the signed volume of a tetrahedron: positive if the fourth point lies on the side to which the triangle of the first three faces.
#[derive(Clone, Copy, Debug)]
pub struct Orientation3(pub [Point; 4]);

impl Formula for Orientation3 {
    fn value<R: Real>(&self) -> R {
        let [a, b, c, d] = &self.0;
        dot(&normal::<R>(&[*a, *b, *c]), &between(a, d))
    }
}

/// Twice the signed area of a triangle seen along `axis`.
#[derive(Clone, Copy, Debug)]
pub struct Orientation2 {
    /// The corners.
    pub points: [Point; 3],
    /// The axis that is left out.
    pub axis: usize,
}

impl Formula for Orientation2 {
    fn value<R: Real>(&self) -> R {
        let [a, b, c] = &self.points;
        let (u, v) = ((self.axis + 1) % 3, (self.axis + 2) % 3);
        let side = |from: &Point, to: &Point, axis: usize| {
            number::<R>(to[axis]).minus(&number(from[axis]))
        };
        side(a, b, u)
            .times(&side(a, c, v))
            .minus(&side(a, b, v).times(&side(a, c, u)))
    }
}

/// The squared length of an edge less the square of `limit` times the diagonal of the bounds.
#[derive(Clone, Copy, Debug)]
pub struct EdgeLength {
    /// The ends of the edge.
    pub ends: [Point; 2],
    /// Two opposite corners of the object's bounds.
    pub bounds: [Point; 2],
    /// The limit in units of the diagonal.
    pub limit: f64,
}

fn diagonal_squared<R: Real>([low, high]: &[Point; 2]) -> R {
    let diagonal = between::<R>(low, high);
    dot(&diagonal, &diagonal)
}

impl Formula for EdgeLength {
    fn value<R: Real>(&self) -> R {
        let edge = between::<R>(&self.ends[0], &self.ends[1]);
        let limit = squared(&R::of(self.limit)).times(&diagonal_squared(&self.bounds));
        dot(&edge, &edge).minus(&limit)
    }
}

/// Four times the squared area of a face less the same for `limit` times the squared diagonal of the bounds.
#[derive(Clone, Copy, Debug)]
pub struct FaceArea {
    /// The corners.
    pub corners: [Point; 3],
    /// Two opposite corners of the object's bounds.
    pub bounds: [Point; 2],
    /// The limit in units of the squared diagonal.
    pub limit: f64,
}

impl Formula for FaceArea {
    fn value<R: Real>(&self) -> R {
        let normal = normal::<R>(&self.corners);
        let limit = squared(&R::of(self.limit).times(&diagonal_squared(&self.bounds)));
        dot(&normal, &normal).minus(&R::of(4.0).times(&limit))
    }
}

/// The product of two faces' normals, which is negative if they turn by more than a right angle.
#[derive(Clone, Copy, Debug)]
pub struct NormalProduct(pub [[Point; 3]; 2]);

impl Formula for NormalProduct {
    fn value<R: Real>(&self) -> R {
        dot(&normal::<R>(&self.0[0]), &normal(&self.0[1]))
    }
}

/// The square of the product of two faces' normals less the square that it has at an angle of the given cosine.
#[derive(Clone, Copy, Debug)]
pub struct TurnSquared {
    /// The two faces.
    pub faces: [[Point; 3]; 2],
    /// The cosine of the angle.
    pub cosine: f64,
}

impl Formula for TurnSquared {
    fn value<R: Real>(&self) -> R {
        let (a, b) = (normal::<R>(&self.faces[0]), normal(&self.faces[1]));
        let lengths = dot(&a, &a).times(&dot(&b, &b));
        squared(&dot(&a, &b)).minus(&squared(&R::of(self.cosine)).times(&lengths))
    }
}

/// On which side of a triangle's plane a point lies.
#[must_use]
pub fn side(triangle: &[Point; 3], point: &Point) -> Ordering {
    let [a, b, c] = *triangle;
    sign(&Orientation3([a, b, c, *point]))
}

/// Whether the normals of two faces turn by more than the angle whose cosine is `cosine`.
#[must_use]
pub fn turns_beyond(faces: [[Point; 3]; 2], cosine: f64) -> bool {
    let product = sign(&NormalProduct(faces));
    if cosine < 0.0 && product.is_ge() {
        return false;
    }
    let beyond = sign(&TurnSquared { faces, cosine });
    if cosine < 0.0 {
        product == Ordering::Less && beyond == Ordering::Greater
    } else {
        product == Ordering::Less || beyond == Ordering::Less
    }
}

/// Whether six times the volume that `faces` enclose is above `limit` times the cubed diagonal of the bounds, times six.
///
/// The faces are read again if rounding leaves the answer open.
#[must_use]
pub fn volume_above<I: Iterator<Item = [Point; 3]>>(
    faces: impl Fn() -> I,
    bounds: [Point; 2],
    limit: f64,
) -> bool {
    const ORIGIN: Point = [0.0; 3];
    fn total<R: Real>(faces: impl Iterator<Item = [Point; 3]>) -> R {
        faces.fold(R::of(0.0), |sum, [a, b, c]| {
            sum.plus(&Orientation3([ORIGIN, a, b, c]).value())
        })
    }
    fn excess<R: Real>(volume: &R, bounds: &[Point; 2], limit: f64) -> R {
        // Both sides are squared, since the cube of the diagonal is no polynomial of the coordinates.
        let diagonal = diagonal_squared::<R>(bounds);
        let cubed = diagonal.times(&diagonal).times(&diagonal);
        let limit = R::of(6.0).times(&R::of(limit));
        squared(volume).minus(&squared(&limit).times(&cubed))
    }
    let rounded: Approx = total(faces());
    let decided = rounded.sign().and_then(|positive| {
        let above = excess(&rounded, &bounds, limit).sign()?;
        Some(positive.is_gt() && above.is_gt())
    });
    decided.unwrap_or_else(|| {
        let exact: Expansion = total(faces());
        exact.sign().is_gt() && excess(&exact, &bounds, limit).sign().is_gt()
    })
}

/// The axis along which a triangle is seen with some area, or `None` if its corners lie on one line.
fn open_axis(points: &[Point; 3]) -> Option<usize> {
    (0..3).find(|axis| {
        let seen = Orientation2 {
            points: *points,
            axis: *axis,
        };
        sign(&seen).is_ne()
    })
}

/// Whether a segment in the plane of a triangle touches it, both seen along `axis`.
fn touches_in_plane(ends: &[Point; 2], triangle: &[Point; 3], axis: usize) -> bool {
    let turn = |a: Point, b: Point, c: Point| {
        sign(&Orientation2 {
            points: [a, b, c],
            axis,
        })
    };
    let [a, b, c] = *triangle;
    let around = turn(a, b, c);
    let within = |point: Point| {
        let sides = [turn(a, b, point), turn(b, c, point), turn(c, a, point)];
        sides.iter().all(|side| side.is_eq() || *side == around)
    };
    if within(ends[0]) || within(ends[1]) {
        return true;
    }
    let [p, q] = *ends;
    [(a, b), (b, c), (c, a)].into_iter().any(|(from, to)| {
        let (first, second) = (turn(p, q, from), turn(p, q, to));
        let (third, fourth) = (turn(from, to, p), turn(from, to, q));
        if first.is_eq() && second.is_eq() {
            // All four points lie on one line, so the bounds decide.
            return (0..3).filter(|other| *other != axis).all(|other| {
                let low = |x: Point, y: Point| x[other].min(y[other]);
                let high = |x: Point, y: Point| x[other].max(y[other]);
                low(p, q) <= high(from, to) && low(from, to) <= high(p, q)
            });
        }
        first != second && third != fourth
    })
}

/// Whether a closed segment and a closed triangle share a point.
#[must_use]
pub fn segment_meets_triangle(ends: &[Point; 2], triangle: &[Point; 3]) -> bool {
    let (from, to) = (side(triangle, &ends[0]), side(triangle, &ends[1]));
    if from == to && from.is_ne() {
        return false;
    }
    if from.is_eq() && to.is_eq() {
        return match open_axis(triangle) {
            Some(axis) => touches_in_plane(ends, triangle, axis),
            // A triangle without area is a defect of its own, which the gate names.
            None => false,
        };
    }
    let ([p, q], [a, b, c]) = (*ends, *triangle);
    let around = [(a, b), (b, c), (c, a)].map(|(u, v)| sign(&Orientation3([p, q, u, v])));
    let (left, right) = (
        around.contains(&Ordering::Greater),
        around.contains(&Ordering::Less),
    );
    !(left && right)
}

/// Directions along which two faces are often apart: the axes, and the diagonals of the planes between them.
const DIRECTIONS: [([usize; 2], f64); 9] = [
    ([0, 0], 0.0),
    ([1, 1], 0.0),
    ([2, 2], 0.0),
    ([0, 1], 1.0),
    ([0, 1], -1.0),
    ([1, 2], 1.0),
    ([1, 2], -1.0),
    ([2, 0], 1.0),
    ([2, 0], -1.0),
];

/// Whether some direction shows that two faces share nothing but the corner `shared`, which each of them names by its place, or nothing at all if there is none.
///
/// A rounded sum of two numbers never orders two points against their exact sums, so a strict order here is certain. No answer means nothing.
fn apart(corners: &[[Point; 3]; 2], shared: Option<[usize; 2]>) -> bool {
    DIRECTIONS.iter().any(|([first, second], weight)| {
        let along = |point: Point| f64::from(point[*first]) + weight * f64::from(point[*second]);
        let range = |face: usize| {
            let own = (0..3).filter(|corner| shared.is_none_or(|shared| shared[face] != *corner));
            own.map(|corner| along(corners[face][corner]))
                .fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], at| {
                    [low.min(at), high.max(at)]
                })
        };
        let ([a_low, a_high], [b_low, b_high]) = (range(0), range(1));
        match shared {
            None => a_high < b_low || b_high < a_low,
            // One face touches the plane through the corner nowhere else, and the other stays beyond it.
            Some(shared) => {
                let at = along(corners[0][shared[0]]);
                (a_high < at && b_low >= at)
                    || (a_low > at && b_high <= at)
                    || (b_high < at && a_low >= at)
                    || (b_low > at && a_high <= at)
            }
        }
    })
}

/// Whether two faces share a point other than the corners that they have in common.
///
/// Corners are common if their vertex indices are equal, so two vertices in one place are a contact.
#[must_use]
pub fn faces_meet(faces: [[u32; 3]; 2], corners: [[Point; 3]; 2]) -> bool {
    let common = |face: usize, corner: usize| {
        let other = &faces[1 - face];
        other
            .iter()
            .position(|vertex| *vertex == faces[face][corner])
    };
    let shared: Vec<usize> = (0..3)
        .filter(|corner| common(0, *corner).is_some())
        .collect();
    let edges =
        |face: usize| (0..3).map(move |from| [corners[face][from], corners[face][(from + 1) % 3]]);
    match shared.as_slice() {
        [] => !apart(&corners, None) && (0..2).any(|face| edges(face).any(|edge| segment_meets_triangle(&edge, &corners[1 - face]))),
        [first] if common(0, *first).is_some_and(|other| apart(&corners, Some([*first, other]))) => false,
        [_] => (0..2).any(|face| {
            // Whatever the two share beyond the common corner reaches the edge opposite to it in one of them.
            let opposite = (0..3).filter(|corner| common(face, *corner).is_none());
            let opposite: Vec<Point> = opposite.map(|corner| corners[face][corner]).collect();
            matches!(opposite.as_slice(), [p, q] if segment_meets_triangle(&[*p, *q], &corners[1 - face]))
        }),
        [first, second] => {
            // Neighbours that look the same way lie on both sides of their edge unless they are folded, which takes normals that oppose each other.
            let onward = |from: usize, to: usize| to == (from + 1) % 3;
            let places = [common(0, *first), common(0, *second)];
            if let [Some(from), Some(to)] = places
                && onward(*first, *second) != onward(from, to)
                && sign(&NormalProduct(corners)).is_gt()
            {
                return false;
            }
            let edge = [corners[0][*first], corners[0][*second]];
            let apex = |face: usize| {
                let mut own = (0..3).filter(|corner| common(face, *corner).is_none());
                own.next().map(|corner| corners[face][corner])
            };
            let (Some(a), Some(b)) = (apex(0), apex(1)) else {
                return true;
            };
            let [p, q] = edge;
            if sign(&Orientation3([p, q, a, b])).is_ne() {
                return false;
            }
            // In one plane they overlap exactly if both lie on the same side of the common edge.
            open_axis(&[p, q, a]).is_none_or(|axis| {
                let turn = |apex: Point| {
                    sign(&Orientation2 {
                        points: [p, q, apex],
                        axis,
                    })
                };
                turn(a) == turn(b)
            })
        }
        _ => true,
    }
}
