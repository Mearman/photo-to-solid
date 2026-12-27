//! The parts of the conformance fixture as plain numbers in space.

use serde::Deserialize;

pub type Vector = [f64; 3];

/// A line or an arc, by points on it.
#[derive(Clone, Copy, Debug)]
pub enum Piece {
    Line(Vector),
    /// Through the first point to the second.
    Arc(Vector, Vector),
}

/// A closed run of pieces.
#[derive(Clone, Debug)]
pub struct Outline {
    pub start: Vector,
    pub pieces: Vec<Piece>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Boolean {
    Union,
    Difference,
    Intersection,
}

#[derive(Clone, Debug)]
pub enum Step {
    Extrusion {
        /// The outline and then the holes.
        outlines: Vec<Outline>,
        along: Vector,
        boolean: Boolean,
    },
    Revolution {
        outlines: Vec<Outline>,
        origin: Vector,
        axis: Vector,
        degrees: f64,
        boolean: Boolean,
    },
    /// A point on each edge.
    Fillet(Vec<Vector>, f64),
    Chamfer(Vec<Vector>, f64),
}

pub struct Part(pub Vec<Step>);

#[derive(Deserialize)]
struct Stored {
    body: Body,
}

#[derive(Deserialize)]
struct Body {
    features: Vec<Feature>,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case")]
enum Feature {
    Extrusion {
        sketch: Sketch,
        depth: f64,
        boolean: Boolean,
    },
    Revolution {
        sketch: Sketch,
        axis_origin: [f64; 2],
        axis_direction: [f64; 2],
        angle_degrees: f64,
        boolean: Boolean,
    },
    Fillet {
        edges: Vec<Vector>,
        radius: f64,
    },
    Chamfer {
        edges: Vec<Vector>,
        distance: f64,
    },
}

#[derive(Deserialize)]
struct Sketch {
    origin: Vector,
    x_axis: Vector,
    normal: Vector,
    outer: Loop,
    inner: Vec<Loop>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Loop {
    Circle { centre: [f64; 2], radius: f64 },
    Path { start: [f64; 2], curves: Vec<Curve> },
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Curve {
    Line { to: [f64; 2] },
    Arc { through: [f64; 2], to: [f64; 2] },
}

impl Sketch {
    fn turned(&self, [x, y]: [f64; 2]) -> Vector {
        let ([a, b, c], [i, j, k]) = (self.normal, self.x_axis);
        let side = [b * k - c * j, c * i - a * k, a * j - b * i];
        std::array::from_fn(|axis| x * self.x_axis[axis] + y * side[axis])
    }

    fn placed(&self, point: [f64; 2]) -> Vector {
        let turned = self.turned(point);
        std::array::from_fn(|axis| self.origin[axis] + turned[axis])
    }

    fn outlines(&self) -> Vec<Outline> {
        let outline = |stored: &Loop| match stored {
            // A whole circle in two halves, since the candidates end every curve at two points.
            Loop::Circle {
                centre: [x, y],
                radius,
            } => {
                let at = |i: f64, j: f64| self.placed([x + i * radius, y + j * radius]);
                Outline {
                    start: at(1.0, 0.0),
                    pieces: vec![
                        Piece::Arc(at(0.0, 1.0), at(-1.0, 0.0)),
                        Piece::Arc(at(0.0, -1.0), at(1.0, 0.0)),
                    ],
                }
            }
            Loop::Path { start, curves } => Outline {
                start: self.placed(*start),
                pieces: curves
                    .iter()
                    .map(|curve| match curve {
                        Curve::Line { to } => Piece::Line(self.placed(*to)),
                        Curve::Arc { through, to } => {
                            Piece::Arc(self.placed(*through), self.placed(*to))
                        }
                    })
                    .collect(),
            },
        };
        std::iter::once(&self.outer)
            .chain(&self.inner)
            .map(outline)
            .collect()
    }
}

impl Part {
    /// Reads the stored form of a part, which the application's own schema has checked.
    pub fn read(text: &str) -> Result<Self, String> {
        let stored: Stored = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let steps = stored
            .body
            .features
            .into_iter()
            .map(|feature| match feature {
                Feature::Extrusion {
                    sketch,
                    depth,
                    boolean,
                } => Step::Extrusion {
                    outlines: sketch.outlines(),
                    along: sketch.normal.map(|part| part * depth),
                    boolean,
                },
                Feature::Revolution {
                    sketch,
                    axis_origin,
                    axis_direction,
                    angle_degrees,
                    boolean,
                } => Step::Revolution {
                    outlines: sketch.outlines(),
                    origin: sketch.placed(axis_origin),
                    axis: sketch.turned(axis_direction),
                    degrees: angle_degrees,
                    boolean,
                },
                Feature::Fillet { edges, radius } => Step::Fillet(edges, radius),
                Feature::Chamfer { edges, distance } => Step::Chamfer(edges, distance),
            });
        Ok(Self(steps.collect()))
    }
}

/// The distance between two points.
pub fn apart(one: Vector, other: Vector) -> f64 {
    let sum: f64 = (0..3).map(|axis| (one[axis] - other[axis]).powi(2)).sum();
    sum.sqrt()
}
