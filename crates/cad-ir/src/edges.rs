//! Which edge a point names, by one rule for the mesh compiler and every exact kernel.

use serde::{Deserialize, Serialize};
use solid_engine::vector::{Vector, add, cross, distance, dot, length, scale, sub, unit};

use crate::turn::{angle_between, cos_sin, turned};

/// The course of an edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeShape {
    /// A straight line.
    Line {
        /// Where it starts.
        from: Vector,
        /// Where it ends.
        to: Vector,
    },
    /// A circular arc, or a whole circle.
    Arc {
        /// Where it starts.
        from: Vector,
        /// Its centre.
        centre: Vector,
        /// The direction round which it runs anticlockwise.
        axis: Vector,
        /// Its angle in degrees.
        degrees: f64,
    },
    /// Any other curve, or a faceted one, as points along it.
    Points(Vec<Vector>),
}

/// An edge that a feature may name: one at which the surface turns. A seam or a smooth change from one face to the next is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    /// The kernel's own number for it.
    pub number: u32,
    /// Its course.
    pub shape: EdgeShape,
}

fn to_segment(point: Vector, from: Vector, to: Vector) -> f64 {
    let along = sub(to, from);
    let whole = dot(along, along);
    let share = if whole > 0.0 {
        (dot(sub(point, from), along) / whole).clamp(0.0, 1.0)
    } else {
        0.0
    };
    distance(point, add(from, scale(along, share)))
}

impl EdgeShape {
    /// The distance of a point from the edge.
    #[must_use]
    pub fn distance(&self, point: Vector) -> f64 {
        match self {
            Self::Line { from, to } => to_segment(point, *from, *to),
            Self::Arc {
                from,
                centre,
                axis,
                degrees,
            } => {
                let arm = sub(point, *centre);
                let flat = sub(arm, scale(*axis, dot(arm, *axis)));
                let [start, end] = self.ends();
                let beside = distance(point, start).min(distance(point, end));
                match (unit(flat), unit(sub(*from, *centre))) {
                    (Some(there), Some(first))
                        if angle_between(first, there, *axis) <= *degrees =>
                    {
                        let radius = distance(*from, *centre);
                        distance(point, add(*centre, scale(there, radius)))
                    }
                    // Beyond its ends, or on the axis, from which the whole arc is equally far.
                    _ => beside,
                }
            }
            Self::Points(points) => points
                .windows(2)
                .map(|pair| to_segment(point, pair[0], pair[1]))
                .fold(f64::INFINITY, f64::min),
        }
    }

    /// Both ends.
    #[must_use]
    pub fn ends(&self) -> [Vector; 2] {
        match self {
            Self::Line { from, to } => [*from, *to],
            Self::Arc {
                from,
                centre,
                axis,
                degrees,
            } => [*from, turned(*from, *centre, *axis, cos_sin(*degrees))],
            Self::Points(points) => {
                let first = points.first().copied().unwrap_or([f64::NAN; 3]);
                [first, points.last().copied().unwrap_or(first)]
            }
        }
    }

    /// The direction in which the edge leaves each of its ends.
    fn leaving(&self) -> [Option<Vector>; 2] {
        match self {
            Self::Line { from, to } => [unit(sub(*to, *from)), unit(sub(*from, *to))],
            Self::Arc { centre, axis, .. } => {
                let [from, to] = self.ends();
                [
                    unit(cross(*axis, sub(from, *centre))),
                    unit(cross(sub(to, *centre), *axis)),
                ]
            }
            Self::Points(points) => match points.as_slice() {
                [first, second, ..] => {
                    let last = [points[points.len() - 1], points[points.len() - 2]];
                    [unit(sub(*second, *first)), unit(sub(last[1], last[0]))]
                }
                _ => [None, None],
            },
        }
    }

    /// Whether the other edge goes on where this one ends, without a corner. Points count as the same within `reach`, and directions within `turn`, the sine of an angle.
    #[must_use]
    pub fn continues(&self, other: &Self, reach: f64, turn: f64) -> bool {
        let ends = |shape: &Self| {
            let [a, b] = shape.ends();
            let [from_a, from_b] = shape.leaving();
            [(a, from_a), (b, from_b)]
        };
        let there = ends(other);
        ends(self).iter().any(|(here, away)| {
            there.iter().any(|(end, onward)| match (away, onward) {
                (Some(away), Some(onward)) => {
                    distance(*here, *end) <= reach
                        && dot(*away, *onward) < 0.0
                        && length(cross(*away, *onward)) <= turn
                }
                _ => false,
            })
        })
    }
}

/// Finds the edge nearest to `point`. Two that are as near within `reach` are told apart only if one goes on where the other ends, since a fillet or a chamfer runs along both.
///
/// # Errors
/// Returns the reason why the point names no single edge.
pub fn nearest(edges: &[Edge], point: Vector, reach: f64, turn: f64) -> Result<usize, String> {
    let away: Vec<f64> = edges
        .iter()
        .map(|edge| edge.shape.distance(point))
        .collect();
    let nearest = (0..edges.len()).min_by(|a, b| away[*a].total_cmp(&away[*b]));
    let nearest = nearest.ok_or("the part has no edge")?;
    let rival = (0..edges.len()).any(|other| {
        other != nearest
            && away[other] <= away[nearest] + reach
            && !edges[nearest]
                .shape
                .continues(&edges[other].shape, reach, turn)
    });
    if rival {
        let [x, y, z] = point;
        return Err(format!(
            "the point ({x}, {y}, {z}) lies as near to one edge as to another"
        ));
    }
    Ok(nearest)
}

/// Adds every edge that goes on without a corner where a chosen one ends, until none is left, and returns the chosen ones in order.
#[must_use]
pub fn along(edges: &[Edge], chosen: &[usize], reach: f64, turn: f64) -> Vec<usize> {
    let mut taken = vec![false; edges.len()];
    let mut open = chosen.to_vec();
    while let Some(at) = open.pop() {
        if std::mem::replace(&mut taken[at], true) {
            continue;
        }
        open.extend((0..edges.len()).filter(|other| {
            !taken[*other] && edges[at].shape.continues(&edges[*other].shape, reach, turn)
        }));
    }
    (0..edges.len()).filter(|at| taken[*at]).collect()
}
