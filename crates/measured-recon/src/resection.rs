//! The pose of a camera from points whose places are known.
//!
//! Ported from `crates/reconstruction/src/pose.rs` of WebSfM 1.2.0, whose three-point method follows Persson and Nordberg, "Lambda Twist: An Accurate Fast Robust Perspective Three Point (P3P) Solver", ECCV 2018. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`.

use crate::camera::Camera;
use crate::linear::{
    Draws, Matrix, Vector, add, apply, column, cross, cubic_roots, dot, eigen, multiply,
    nearest_rotation, norm, rotation, scale, skew, solve, subtract, unit,
};

/// The rotation and translation that best take three points to three others.
fn align(world: &[Vector; 3], seen: &[Vector; 3]) -> (Matrix, Vector) {
    let middle =
        |points: &[Vector; 3]| scale(&add(&add(&points[0], &points[1]), &points[2]), 1.0 / 3.0);
    let (from, to) = (middle(world), middle(seen));
    let mut product = [[0.0; 3]; 3];
    for (world, seen) in world.iter().zip(seen) {
        let (one, two) = (subtract(world, &from), subtract(seen, &to));
        for row in 0..3 {
            for column in 0..3 {
                product[row][column] += two[row] * one[column];
            }
        }
    }
    let turned = nearest_rotation(&product);
    (turned, subtract(&to, &apply(&turned, &from)))
}

/// The poses from which three points lie on three rays of length one.
fn three_points(world: &[Vector; 3], rays: &[Vector; 3]) -> Vec<(Matrix, Vector)> {
    // Moved to their middle and scaled, so that the bounds below hold for every unit of length.
    let middle = scale(&add(&add(&world[0], &world[1]), &world[2]), 1.0 / 3.0);
    let size = world
        .iter()
        .map(|point| norm(&subtract(point, &middle)).powi(2))
        .sum::<f64>();
    let size = (size / 3.0).sqrt();
    if !(size > 0.0 && size.is_finite()) {
        return Vec::new();
    }
    let near = world.map(|point| scale(&subtract(&point, &middle), 1.0 / size));
    let square = |one: usize, two: usize| {
        let apart = subtract(&near[one], &near[two]);
        dot(&apart, &apart)
    };
    let (a12, a13, a23) = (square(0, 1), square(0, 2), square(1, 2));
    if a12.min(a13).min(a23) < 1e-12 {
        return Vec::new();
    }
    let (b12, b13, b23) = (
        dot(&rays[0], &rays[1]),
        dot(&rays[0], &rays[2]),
        dot(&rays[1], &rays[2]),
    );
    let first = [[1.0, -b12, 0.0], [-b12, 1.0, 0.0], [0.0; 3]];
    let second = [[1.0, 0.0, -b13], [0.0; 3], [-b13, 0.0, 1.0]];
    let third = [[0.0; 3], [0.0, 1.0, -b23], [0.0, -b23, 1.0]];
    let mix = |a: f64, one: &Matrix, b: f64, two: &Matrix| -> Matrix {
        std::array::from_fn(|row| std::array::from_fn(|k| a * one[row][k] + b * two[row][k]))
    };
    let one = mix(a23, &first, -a12, &third);
    let two = mix(a23, &second, -a13, &third);
    let volume = |a: &Matrix, b: &Matrix, c: &Matrix| {
        dot(&column(a, 0), &cross(&column(b, 1), &column(c, 2)))
    };
    let factors = [
        volume(&one, &one, &one),
        volume(&two, &one, &one) + volume(&one, &two, &one) + volume(&one, &one, &two),
        volume(&one, &two, &two) + volume(&two, &one, &two) + volume(&two, &two, &one),
        volume(&two, &two, &two),
    ];
    let mut found = Vec::new();
    for root in cubic_roots(factors) {
        let parts = eigen(mix(1.0, &one, root, &two));
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| parts[*a].0.abs().total_cmp(&parts[*b].0.abs()));
        let ((p, along), (q, across)) = (parts[order[1]], parts[order[2]]);
        // Only values of both signs give two real planes.
        if p * q >= 0.0 {
            continue;
        }
        let (along, across) = (
            scale(&along, p.abs().sqrt()),
            scale(&across, q.abs().sqrt()),
        );
        for normal in [add(&along, &across), subtract(&along, &across)] {
            let normal = unit(&normal);
            let smallest = (0..3).min_by(|a, b| normal[*a].abs().total_cmp(&normal[*b].abs()));
            let mut axis = [0.0; 3];
            axis[smallest.unwrap_or_default()] = 1.0;
            let u = unit(&subtract(&axis, &scale(&normal, dot(&axis, &normal))));
            let v = cross(&normal, &u);
            let form = |x: &Vector, y: &Vector| dot(x, &apply(&one, y));
            let (a, b, c) = (form(&u, &u), 2.0 * form(&u, &v), form(&v, &v));
            let mut directions = Vec::new();
            let inside = b * b - 4.0 * a * c;
            if a.abs() < 1e-14 {
                if b.abs() >= 1e-14 {
                    directions.push((1.0, -c / b));
                }
            } else if inside >= 0.0 {
                directions
                    .extend([1.0, -1.0].map(|sign| ((sign * inside.sqrt() - b) / (2.0 * a), 1.0)));
            }
            for (x, y) in directions {
                let direction = add(&scale(&u, x), &scale(&v, y));
                let size = dot(&direction, &apply(&first, &direction));
                if size <= 1e-12 {
                    continue;
                }
                let sign = if direction.iter().all(|part| *part < 0.0) {
                    -1.0
                } else {
                    1.0
                };
                let depths = scale(&direction, sign * (a12 / size).sqrt());
                if depths.iter().any(|depth| *depth <= 0.0) {
                    continue;
                }
                let seen = [0, 1, 2].map(|k| scale(&rays[k], depths[k]));
                found.push(align(&near, &seen));
            }
        }
    }
    let whole = |(turned, moved): (Matrix, Vector)| {
        (
            turned,
            subtract(&scale(&moved, size), &apply(&turned, &middle)),
        )
    };
    found.into_iter().map(whole).collect()
}

/// A pose with the points that agree with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// The camera.
    pub camera: Camera,
    /// Whether each point agrees.
    pub inliers: Vec<bool>,
    /// How many do.
    pub count: usize,
}

/// Moves a camera to where the errors of the points marked in `inliers` are smallest, by Gauss and Newton's method.
fn refine(mut camera: Camera, points: &[(Vector, [f64; 2])], inliers: &[bool]) -> Camera {
    for _ in 0..10 {
        let (mut square, mut right) = ([[0.0; 6]; 6], [0.0; 6]);
        for ((point, seen), _) in points.iter().zip(inliers).filter(|(_, inlier)| **inlier) {
            let turned = apply(&camera.rotation, point);
            let [x, y, z] = add(&turned, &camera.translation);
            if z <= 0.0 {
                continue;
            }
            let factor = camera.focal / z;
            let off = [
                factor * x + camera.centre[0] - seen[0],
                factor * y + camera.centre[1] - seen[1],
            ];
            let slopes = [
                [factor, 0.0, -factor * x / z],
                [0.0, factor, -factor * y / z],
            ];
            let turn = skew(&turned);
            for (slope, off) in slopes.iter().zip(off) {
                let row: [f64; 6] = std::array::from_fn(|index| {
                    if index < 3 {
                        slope[index]
                    } else {
                        -dot(slope, &column(&turn, index - 3))
                    }
                });
                for (index, one) in row.iter().enumerate() {
                    right[index] -= one * off;
                    for (cell, two) in square[index].iter_mut().zip(row) {
                        *cell += one * two;
                    }
                }
            }
        }
        for (index, row) in square.iter_mut().enumerate() {
            row[index] *= 1.001;
        }
        let Some([a, b, c, d, e, f]) = solve(square, right) else {
            break;
        };
        camera.translation = add(&camera.translation, &[a, b, c]);
        camera.rotation = multiply(&rotation(&[d, e, f]), &camera.rotation);
        if norm(&[a, b, c]) + norm(&[d, e, f]) < 1e-10 {
            break;
        }
    }
    camera
}

/// Finds the pose of a camera with known intrinsics from points that it sees, some of which may be wrong. A point agrees if its error is below `bound` pixels.
#[must_use]
pub fn resect(
    camera: Camera,
    points: &[(Vector, [f64; 2])],
    bound: f64,
    samples: usize,
) -> Option<Placed> {
    if points.len() < 4 {
        return None;
    }
    let bound = bound * bound;
    let error =
        |camera: &Camera, (point, seen): &(Vector, [f64; 2])| camera.error(point, seen).powi(2);
    // A wrong point costs the same however wrong it is.
    let cost = |camera: &Camera| -> f64 {
        points
            .iter()
            .map(|point| error(camera, point).min(bound))
            .sum()
    };
    let rays: Vec<Vector> = points
        .iter()
        .map(|(_, seen)| {
            let [x, y] = camera.normalise(seen);
            unit(&[x, y, 1.0])
        })
        .collect();
    let mut draws = Draws::new(points.len() as u32 * 1000 + 7);
    let mut best = (f64::INFINITY, camera);
    for _ in 0..samples {
        let sample = draws.sample::<3>(points.len());
        for (rotation, translation) in three_points(
            &sample.map(|index| points[index].0),
            &sample.map(|index| rays[index]),
        ) {
            let placed = Camera {
                rotation,
                translation,
                ..camera
            };
            let cost = cost(&placed);
            if cost < best.0 {
                best = (cost, placed);
            }
        }
    }
    let agreeing = |camera: &Camera| -> Vec<bool> {
        points
            .iter()
            .map(|point| error(camera, point) < bound)
            .collect()
    };
    for _ in 0..3 {
        let refined = refine(best.1, points, &agreeing(&best.1));
        let cost = cost(&refined);
        if cost <= best.0 {
            best = (cost, refined);
        } else {
            break;
        }
    }
    let inliers = agreeing(&best.1);
    let count = inliers.iter().filter(|inlier| **inlier).count();
    (count >= 4).then_some(Placed {
        camera: best.1,
        inliers,
        count,
    })
}
