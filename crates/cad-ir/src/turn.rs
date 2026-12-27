//! Turns and arcs without the platform's trigonometry, whose last digits differ between targets.

use solid_engine::vector::{Vector, add, cross, dot, length, scale, sub, unit};

/// The cosine and the sine of an angle in degrees, from sums and products alone.
#[must_use]
pub fn cos_sin(degrees: f64) -> [f64; 2] {
    let turns = degrees % 360.0;
    let quarter = (turns / 90.0).round();
    let rest = (turns - quarter * 90.0).to_radians();
    let square = rest * rest;
    // Taylor's series for at most an eighth of a turn. Ten terms leave less than the last digit.
    let (mut cosine, mut sine) = (1.0, 1.0);
    for step in (1..=10).rev() {
        let two = f64::from(2 * step);
        cosine = 1.0 - cosine * square / (two * (two - 1.0));
        sine = 1.0 - sine * square / (two * (two + 1.0));
    }
    sine *= rest;
    match (quarter as i64).rem_euclid(4) {
        0 => [cosine, sine],
        1 => [-sine, cosine],
        2 => [-cosine, -sine],
        _ => [sine, -cosine],
    }
}

/// Turns `point` round the line through `origin` along the unit vector `axis`.
#[must_use]
pub fn turned(point: Vector, origin: Vector, axis: Vector, [cosine, sine]: [f64; 2]) -> Vector {
    let arm = sub(point, origin);
    let along = scale(axis, dot(arm, axis));
    let across = sub(arm, along);
    let side = cross(axis, across);
    add(
        origin,
        add(along, add(scale(across, cosine), scale(side, sine))),
    )
}

/// How finely curves are divided.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fineness {
    /// The largest distance of a chord from its curve.
    pub chord: f64,
    /// The cosine of the largest turn between neighbouring chords.
    pub cosine: f64,
}

impl Fineness {
    /// The fineness for a part with the diagonal `size`.
    #[must_use]
    pub fn new(chord_max: f64, angle_max: f64, size: f64) -> Self {
        Self {
            chord: chord_max * size,
            cosine: cos_sin(angle_max)[0],
        }
    }

    /// The number of times that an arc of `degrees` with this radius is halved.
    #[must_use]
    pub fn halvings(&self, radius: f64, degrees: f64) -> u32 {
        let mut halvings = 0;
        let mut angle = degrees.abs();
        loop {
            // A chord over an angle lies a radius times one minus the cosine of its half from the arc.
            let [half, _] = cos_sin(angle / 2.0);
            let [whole, _] = cos_sin(angle);
            let fine = angle <= 90.0 && whole >= self.cosine && radius * (1.0 - half) <= self.chord;
            if fine || halvings == HALVINGS_MAX {
                return halvings;
            }
            halvings += 1;
            angle /= 2.0;
        }
    }
}

/// The most times that an arc is halved. A chord over a millionth of a turn is shorter than any tolerance that a part of this size has.
const HALVINGS_MAX: u32 = 20;

/// The angle in degrees from the unit vector `from` to `to`, anticlockwise round `axis`, above 0 and at most 360. It decides counts and spans, never a coordinate.
#[must_use]
pub fn angle_between(from: Vector, to: Vector, axis: Vector) -> f64 {
    let cosine = dot(from, to).clamp(-1.0, 1.0);
    let forward = dot(cross(from, to), axis);
    // Bisection against the series above, so that all targets agree.
    let (mut low, mut high) = (0.0, 180.0);
    for _ in 0..60 {
        let middle = (low + high) / 2.0;
        if cos_sin(middle)[0] > cosine {
            low = middle;
        } else {
            high = middle;
        }
    }
    let angle = (low + high) / 2.0;
    // Near its ends the cosine hardly changes, where the sine tells more.
    let small = length(cross(from, to));
    let angle = if small < 1e-6 {
        let near = small.to_degrees();
        if cosine > 0.0 { near } else { 180.0 - near }
    } else {
        angle
    };
    if forward < 0.0 { 360.0 - angle } else { angle }
}

/// The unit vectors that divide an arc from `from` to `to` round `axis` into `2^halvings` equal parts, the two ends included. The arc turns anticlockwise by `degrees`.
#[must_use]
pub fn divided(from: Vector, to: Vector, axis: Vector, degrees: f64, halvings: u32) -> Vec<Vector> {
    let mut directions = vec![from, to];
    let mut span = degrees;
    for _ in 0..halvings {
        let mut finer = Vec::with_capacity(2 * directions.len());
        for pair in directions.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            // Up to half a turn the middle lies along the sum. Beyond, it is found by a turn.
            let middle = if span < 170.0 {
                unit(add(a, b))
            } else {
                unit(turned(a, [0.0; 3], axis, cos_sin(span / 2.0)))
            };
            finer.push(a);
            finer.push(middle.unwrap_or(a));
        }
        finer.push(to);
        directions = finer;
        span /= 2.0;
    }
    directions
}
