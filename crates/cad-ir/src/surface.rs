//! The surfaces that a part's features declare, and how far a point lies from each.

use serde::{Deserialize, Serialize};
use solid_engine::vector::{Vector, add, cross, dot, length, scale, sub, unit};

/// An analytic surface. Every direction is a unit vector.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Surface {
    /// A plane.
    Plane {
        /// A point on it.
        point: Vector,
        /// Its normal.
        normal: Vector,
    },
    /// A circular cylinder.
    Cylinder {
        /// A point on its axis.
        point: Vector,
        /// The direction of its axis.
        axis: Vector,
        /// Its radius.
        radius: f64,
    },
    /// A cone.
    Cone {
        /// Its tip.
        tip: Vector,
        /// The direction in which it opens.
        axis: Vector,
        /// The cosine and the sine of the angle between its axis and its side.
        half: [f64; 2],
    },
    /// A sphere.
    Sphere {
        /// Its centre.
        centre: Vector,
        /// Its radius.
        radius: f64,
    },
    /// A torus.
    Torus {
        /// Its centre.
        centre: Vector,
        /// The direction of its axis.
        axis: Vector,
        /// The distance of the tube's centre from the axis.
        major: f64,
        /// The radius of the tube.
        minor: f64,
    },
    /// Any other surface.
    Other,
}

/// A point's distance along an axis, its distance from the axis, and the unit direction away from it.
fn cylindrical(point: Vector, origin: Vector, axis: Vector) -> (f64, f64, Vector) {
    let arm = sub(point, origin);
    let along = dot(arm, axis);
    let across = sub(arm, scale(axis, along));
    (along, length(across), unit(across).unwrap_or([0.0; 3]))
}

impl Surface {
    /// The signed distance of a point from the surface, and the direction in which it grows.
    #[must_use]
    pub fn offset(&self, at: Vector) -> (f64, Vector) {
        match *self {
            Self::Plane { point, normal } => (dot(sub(at, point), normal), normal),
            Self::Cylinder {
                point,
                axis,
                radius,
            } => {
                let (_, out, away) = cylindrical(at, point, axis);
                (out - radius, away)
            }
            Self::Cone {
                tip,
                axis,
                half: [cosine, sine],
            } => {
                let (along, out, away) = cylindrical(at, tip, axis);
                let normal = sub(scale(away, cosine), scale(axis, sine));
                (out * cosine - along * sine, normal)
            }
            Self::Sphere { centre, radius } => {
                let arm = sub(at, centre);
                (length(arm) - radius, unit(arm).unwrap_or([0.0; 3]))
            }
            Self::Torus {
                centre,
                axis,
                major,
                minor,
            } => {
                let (_, _, away) = cylindrical(at, centre, axis);
                let ring = add(centre, scale(away, major));
                let arm = sub(at, ring);
                (length(arm) - minor, unit(arm).unwrap_or([0.0; 3]))
            }
            Self::Other => (f64::INFINITY, [0.0; 3]),
        }
    }

    /// The name of the kind of surface.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Plane { .. } => "plane",
            Self::Cylinder { .. } => "cylinder",
            Self::Cone { .. } => "cone",
            Self::Sphere { .. } => "sphere",
            Self::Torus { .. } => "torus",
            Self::Other => "other",
        }
    }

    /// Whether both are the same surface, with lengths compared within `reach` and directions within `reach` over `size`.
    #[must_use]
    pub fn same(&self, other: &Self, reach: f64, size: f64) -> bool {
        let turn = reach / size;
        let near = |a: f64, b: f64| (a - b).abs() <= reach;
        let parallel = |a: Vector, b: Vector| length(cross(a, b)) <= turn;
        let from_axis = |point: Vector, origin: Vector, axis: Vector| {
            cylindrical(point, origin, axis).1 <= reach
        };
        let together = |a: Vector, b: Vector| length(sub(a, b)) <= reach;
        match (*self, *other) {
            (
                Self::Plane { point, normal },
                Self::Plane {
                    point: other,
                    normal: facing,
                },
            ) => parallel(normal, facing) && dot(sub(other, point), normal).abs() <= reach,
            (
                Self::Cylinder {
                    point,
                    axis,
                    radius,
                },
                Self::Cylinder {
                    point: other,
                    axis: along,
                    radius: wide,
                },
            ) => near(radius, wide) && parallel(axis, along) && from_axis(other, point, axis),
            (
                Self::Cone { tip, axis, half },
                Self::Cone {
                    tip: other,
                    axis: along,
                    half: open,
                },
            ) => {
                let sides = (half[0] - open[0]).abs() <= turn && (half[1] - open[1]).abs() <= turn;
                together(tip, other) && parallel(axis, along) && dot(axis, along) > 0.0 && sides
            }
            (
                Self::Sphere { centre, radius },
                Self::Sphere {
                    centre: other,
                    radius: wide,
                },
            ) => near(radius, wide) && together(centre, other),
            (
                Self::Torus {
                    centre,
                    axis,
                    major,
                    minor,
                },
                Self::Torus {
                    centre: other,
                    axis: along,
                    major: wide,
                    minor: thick,
                },
            ) => {
                near(major, wide)
                    && near(minor, thick)
                    && parallel(axis, along)
                    && together(centre, other)
            }
            _ => false,
        }
    }
}

/// The surface that a straight line sweeps when it turns round an axis: a plane, a cylinder, or a cone.
#[must_use]
pub fn swept_line(from: Vector, to: Vector, origin: Vector, axis: Vector, reach: f64) -> Surface {
    let (low, near, _) = cylindrical(from, origin, axis);
    let (high, far, _) = cylindrical(to, origin, axis);
    let (rise, spread) = (high - low, far - near);
    if rise.abs() <= reach {
        return Surface::Plane {
            point: from,
            normal: axis,
        };
    }
    if spread.abs() <= reach {
        return Surface::Cylinder {
            point: origin,
            axis,
            radius: near,
        };
    }
    // The tip is where the line would meet the axis.
    let tip = add(origin, scale(axis, low - near * rise / spread));
    let opens = if rise * spread > 0.0 {
        axis
    } else {
        scale(axis, -1.0)
    };
    let slant = (rise * rise + spread * spread).sqrt();
    Surface::Cone {
        tip,
        axis: opens,
        half: [rise.abs() / slant, spread.abs() / slant],
    }
}

/// The surface that an arc sweeps when it turns round an axis in its plane: a sphere or a torus.
#[must_use]
pub fn swept_arc(centre: Vector, radius: f64, origin: Vector, axis: Vector, reach: f64) -> Surface {
    let (along, major, _) = cylindrical(centre, origin, axis);
    let middle = add(origin, scale(axis, along));
    if major <= reach {
        Surface::Sphere {
            centre: middle,
            radius,
        }
    } else {
        Surface::Torus {
            centre: middle,
            axis,
            major,
            minor: radius,
        }
    }
}
