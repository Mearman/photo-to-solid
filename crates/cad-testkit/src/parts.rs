//! Parts whose measures follow from geometry.

use std::f64::consts::PI;

use core_contracts::schema::{
    BooleanOperation, Feature, FeatureOperation, ParametricRepresentation, Sketch, SketchCurve,
    SketchLoop,
};

/// A part with what is known of it.
#[derive(Clone, Debug)]
pub struct Known {
    /// Its name.
    pub name: &'static str,
    /// The part.
    pub part: ParametricRepresentation,
    /// The volume of the exact part.
    pub volume: f64,
    /// The area of its whole surface, or a little more. A mesh within a chord of the surface misses no more volume than the area times the chord.
    pub area: f64,
    /// The extents along the three axes.
    pub extents: [f64; 3],
    /// How many faces of the exact part lie on each kind of surface.
    pub surfaces: &'static [(&'static str, usize)],
}

/// A named feature.
#[must_use]
pub fn feature(name: &str, operation: FeatureOperation) -> Feature {
    Feature {
        name: name.to_owned(),
        operation,
    }
}

/// A part of these features.
#[must_use]
pub fn part(features: impl IntoIterator<Item = Feature>) -> ParametricRepresentation {
    ParametricRepresentation {
        features: features.into_iter().collect(),
    }
}

/// A closed loop of straight lines.
#[must_use]
pub fn polygon(points: &[[f64; 2]]) -> SketchLoop {
    let (start, rest) = points
        .split_first()
        .map_or(([0.0; 2], points), |(a, b)| (*a, b));
    let ends = rest.iter().copied().chain([start]);
    SketchLoop::Path {
        start,
        curves: ends.map(|to| SketchCurve::Line { to }).collect(),
    }
}

/// A rectangle with its lower left corner at `[x, y]`.
#[must_use]
pub fn rectangle([x, y]: [f64; 2], [width, height]: [f64; 2]) -> SketchLoop {
    polygon(&[
        [x, y],
        [x + width, y],
        [x + width, y + height],
        [x, y + height],
    ])
}

/// A circle.
#[must_use]
pub fn circle(centre: [f64; 2], radius: f64) -> SketchLoop {
    SketchLoop::Circle { centre, radius }
}

/// A sketch on a plane parallel to the first two axes at height `z`.
#[must_use]
pub fn level(z: f64, outer: SketchLoop, inner: Vec<SketchLoop>) -> Sketch {
    Sketch {
        origin: [0.0, 0.0, z],
        x_axis: [1.0, 0.0, 0.0],
        normal: [0.0, 0.0, 1.0],
        outer,
        inner,
    }
}

/// A sketch on the plane of the first and the third axis, whose second axis points up.
#[must_use]
pub fn upright(outer: SketchLoop) -> Sketch {
    Sketch {
        origin: [0.0; 3],
        x_axis: [1.0, 0.0, 0.0],
        normal: [0.0, -1.0, 0.0],
        outer,
        inner: Vec::new(),
    }
}

/// An extrusion.
#[must_use]
pub const fn extrusion(sketch: Sketch, depth: f64, boolean: BooleanOperation) -> FeatureOperation {
    FeatureOperation::Extrusion {
        sketch,
        depth,
        boolean,
    }
}

/// A turn of an upright sketch round the third axis.
#[must_use]
pub const fn turned(
    sketch: Sketch,
    angle_degrees: f64,
    boolean: BooleanOperation,
) -> FeatureOperation {
    FeatureOperation::Revolution {
        sketch,
        axis_origin: [0.0; 2],
        axis_direction: [0.0, 1.0],
        angle_degrees,
        boolean,
    }
}

/// A block that stands on the plate.
#[must_use]
pub fn block(name: &str, [width, height, depth]: [f64; 3]) -> Feature {
    let sketch = level(0.0, rectangle([0.0; 2], [width, height]), Vec::new());
    feature(name, extrusion(sketch, depth, BooleanOperation::Union))
}

/// The four upper edges of a block, by their middles.
#[must_use]
pub fn rim([width, height, depth]: [f64; 3]) -> Vec<[f64; 3]> {
    vec![
        [width / 2.0, 0.0, depth],
        [width, height / 2.0, depth],
        [width / 2.0, height, depth],
        [0.0, height / 2.0, depth],
    ]
}

/// What is left of a disc's or a frame's rim when its profile steps back by a quarter circle of this radius: the integrals over the height of the step and of its square.
fn round_steps(radius: f64) -> [f64; 2] {
    [
        radius.powi(2) * (1.0 - PI / 4.0),
        radius.powi(3) * (5.0 / 3.0 - PI / 2.0),
    ]
}

/// The same for a bevel.
fn flat_steps(distance: f64) -> [f64; 2] {
    [distance.powi(2) / 2.0, distance.powi(3) / 3.0]
}

/// The volume that a rounded or bevelled rim takes from a block.
fn off_block([width, height]: [f64; 2], [step, square]: [f64; 2]) -> f64 {
    2.0 * (width + height) * step - 4.0 * square
}

/// The volume that it takes from a disc.
fn off_disc(radius: f64, [step, square]: [f64; 2]) -> f64 {
    PI * (2.0 * radius * step - square)
}

/// Every construct that the representation has, in parts with known measures: straight and curved sketches with holes, extrusions, whole and partial revolutions, the three Booleans, and inward and outward fillets and chamfers on straight and round edges.
#[must_use]
pub fn known() -> Vec<Known> {
    use BooleanOperation::{Difference, Intersection, Union};
    let slot = SketchLoop::Path {
        start: [0.0, 0.0],
        curves: vec![
            SketchCurve::Line { to: [20.0, 0.0] },
            SketchCurve::Arc {
                through: [25.0, 5.0],
                to: [20.0, 10.0],
            },
            SketchCurve::Line { to: [0.0, 10.0] },
            SketchCurve::Arc {
                through: [-5.0, 5.0],
                to: [0.0, 0.0],
            },
        ],
    };
    let half_disc = SketchLoop::Path {
        start: [0.0, -10.0],
        curves: vec![
            SketchCurve::Arc {
                through: [10.0, 0.0],
                to: [0.0, 10.0],
            },
            SketchCurve::Line { to: [0.0, -10.0] },
        ],
    };
    let bracket = polygon(&[
        [0.0, 0.0],
        [30.0, 0.0],
        [30.0, 5.0],
        [5.0, 5.0],
        [5.0, 25.0],
        [0.0, 25.0],
    ]);
    let disc = |radius: f64, depth: f64| {
        let sketch = level(0.0, circle([0.0; 2], radius), Vec::new());
        feature("disc", extrusion(sketch, depth, Union))
    };
    let sides = [40.0, 30.0, 10.0];
    vec![
        Known {
            name: "plate-with-holes",
            surfaces: &[("cylinder", 1), ("plane", 10)],
            part: part([feature(
                "plate",
                extrusion(
                    level(
                        0.0,
                        rectangle([0.0; 2], [40.0, 30.0]),
                        vec![
                            circle([10.0, 15.0], 4.0),
                            rectangle([20.0, 10.0], [10.0, 10.0]),
                        ],
                    ),
                    5.0,
                    Union,
                ),
            )]),
            volume: 5.0 * (1200.0 - 16.0 * PI - 100.0),
            area: 2400.0 + 5.0 * (140.0 + 8.0 * PI + 40.0),
            extents: [40.0, 30.0, 5.0],
        },
        Known {
            name: "slot",
            surfaces: &[("cylinder", 2), ("plane", 4)],
            part: part([feature(
                "slot",
                extrusion(level(0.0, slot, Vec::new()), 4.0, Union),
            )]),
            volume: 4.0 * (200.0 + 25.0 * PI),
            area: 2.0 * (200.0 + 25.0 * PI) + 4.0 * (40.0 + 10.0 * PI),
            extents: [30.0, 10.0, 4.0],
        },
        Known {
            name: "ring",
            surfaces: &[("cylinder", 2), ("plane", 2)],
            part: part([feature(
                "ring",
                turned(upright(rectangle([10.0, 0.0], [5.0, 8.0])), 360.0, Union),
            )]),
            volume: PI * 125.0 * 8.0,
            area: PI * (2.0 * 125.0 + 2.0 * 25.0 * 8.0),
            extents: [30.0, 30.0, 8.0],
        },
        Known {
            name: "quarter-ring",
            surfaces: &[("cylinder", 2), ("plane", 4)],
            part: part([feature(
                "quarter",
                turned(upright(rectangle([10.0, 0.0], [5.0, 8.0])), 90.0, Union),
            )]),
            volume: PI * 125.0 * 2.0,
            area: PI * (2.0 * 125.0 + 2.0 * 25.0 * 8.0) / 4.0 + 80.0,
            extents: [15.0, 15.0, 8.0],
        },
        Known {
            name: "ball",
            surfaces: &[("sphere", 1)],
            part: part([feature("ball", turned(upright(half_disc), 360.0, Union))]),
            volume: 4000.0 * PI / 3.0,
            area: 400.0 * PI,
            extents: [20.0; 3],
        },
        Known {
            name: "joined",
            surfaces: &[("cylinder", 1), ("plane", 7)],
            part: part([
                block("base", [40.0, 30.0, 5.0]),
                feature(
                    "boss",
                    extrusion(
                        level(5.0, circle([20.0, 15.0], 8.0), Vec::new()),
                        10.0,
                        Union,
                    ),
                ),
            ]),
            volume: 6000.0 + 640.0 * PI,
            area: 2400.0 + 700.0 + 160.0 * PI,
            extents: [40.0, 30.0, 15.0],
        },
        Known {
            name: "drilled",
            surfaces: &[("cylinder", 1), ("plane", 6)],
            part: part([
                block("base", sides),
                feature(
                    "bore",
                    extrusion(
                        level(-1.0, circle([20.0, 15.0], 6.0), Vec::new()),
                        12.0,
                        Difference,
                    ),
                ),
            ]),
            volume: 12_000.0 - 360.0 * PI,
            area: 2400.0 + 1400.0 + 120.0 * PI,
            extents: sides,
        },
        Known {
            name: "shared",
            surfaces: &[("cylinder", 1), ("plane", 2)],
            part: part([
                block("base", [20.0, 20.0, 20.0]),
                feature(
                    "core",
                    extrusion(
                        level(-1.0, circle([10.0, 10.0], 8.0), Vec::new()),
                        30.0,
                        Intersection,
                    ),
                ),
            ]),
            volume: 1280.0 * PI,
            area: 128.0 * PI + 320.0 * PI,
            extents: [16.0, 16.0, 20.0],
        },
        Known {
            name: "rounded-rim",
            surfaces: &[("cylinder", 4), ("plane", 6)],
            part: part([
                block("base", sides),
                feature(
                    "rim",
                    FeatureOperation::Fillet {
                        edges: rim(sides),
                        radius: 3.0,
                    },
                ),
            ]),
            volume: 12_000.0 - off_block([40.0, 30.0], round_steps(3.0)),
            area: 3800.0,
            extents: sides,
        },
        Known {
            name: "bevelled-rim",
            surfaces: &[("plane", 10)],
            part: part([
                block("base", sides),
                feature(
                    "rim",
                    FeatureOperation::Chamfer {
                        edges: rim(sides),
                        distance: 2.0,
                    },
                ),
            ]),
            volume: 12_000.0 - off_block([40.0, 30.0], flat_steps(2.0)),
            area: 3800.0,
            extents: sides,
        },
        Known {
            name: "rounded-bracket",
            surfaces: &[("cylinder", 1), ("plane", 9)],
            part: part([
                feature(
                    "bracket",
                    extrusion(level(0.0, bracket, Vec::new()), 12.0, Union),
                ),
                feature(
                    "throat",
                    FeatureOperation::Fillet {
                        edges: vec![[5.0, 5.0, 6.0]],
                        radius: 4.0,
                    },
                ),
                feature(
                    "nose",
                    FeatureOperation::Chamfer {
                        edges: vec![[30.0, 5.0, 6.0]],
                        distance: 1.5,
                    },
                ),
            ]),
            volume: 12.0 * (250.0 + 16.0 * (1.0 - PI / 4.0) - 1.125),
            area: 2.0 * 260.0 + 12.0 * 110.0,
            extents: [30.0, 25.0, 12.0],
        },
        Known {
            name: "rounded-disc",
            surfaces: &[("cone", 1), ("cylinder", 1), ("plane", 2), ("torus", 1)],
            part: part([
                disc(12.0, 9.0),
                feature(
                    "rim",
                    FeatureOperation::Fillet {
                        edges: vec![[12.0, 0.0, 9.0]],
                        radius: 2.5,
                    },
                ),
                feature(
                    "foot",
                    FeatureOperation::Chamfer {
                        edges: vec![[0.0, 12.0, 0.0]],
                        distance: 1.5,
                    },
                ),
            ]),
            volume: 1296.0 * PI
                - off_disc(12.0, round_steps(2.5))
                - off_disc(12.0, flat_steps(1.5)),
            area: PI * (288.0 + 216.0),
            extents: [24.0, 24.0, 9.0],
        },
    ]
}
