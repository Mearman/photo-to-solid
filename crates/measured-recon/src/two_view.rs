//! Two views of one scene: which matches agree on a geometry, and the pose of the second camera.
//!
//! The eight-point method and its search are ported from `crates/matching/src/lib.rs` of WebSfM 1.2.0, and the search with the five-point method from `src/core/sfm/essential.js`. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`.

use crate::camera::{Camera, triangulate};
use crate::linear::{
    Draws, IDENTITY, Matrix, Vector, apply, column, determinant, eigen, multiply, singular, solve,
    transpose,
};

/// A pair of places, one in each view.
pub type Pair = [[f64; 2]; 2];

/// The squared distance of a pair from an epipolar geometry, to first order.
#[must_use]
pub fn sampson(geometry: &Matrix, [one, two]: &Pair) -> f64 {
    let (one, two) = ([one[0], one[1], 1.0], [two[0], two[1], 1.0]);
    let (line, back) = (apply(geometry, &one), apply(&transpose(geometry), &two));
    let off = two[0] * line[0] + two[1] * line[1] + line[2];
    let size = line[0] * line[0] + line[1] * line[1] + back[0] * back[0] + back[1] * back[1];
    if size > 0.0 {
        off * off / size
    } else {
        f64::INFINITY
    }
}

/// Moves places to their middle and scales them, so that the equations have numbers of one size.
fn conditioned(places: impl Iterator<Item = [f64; 2]> + Clone) -> [f64; 3] {
    let count = places.clone().count() as f64;
    let sum = places
        .clone()
        .fold([0.0; 2], |sum, at| [sum[0] + at[0], sum[1] + at[1]]);
    let middle = sum.map(|part| part / count);
    let far: f64 = places
        .map(|at| (at[0] - middle[0]).hypot(at[1] - middle[1]))
        .sum();
    let factor = if far > 0.0 {
        std::f64::consts::SQRT_2 * count / far
    } else {
        1.0
    };
    [factor, middle[0], middle[1]]
}

/// The fundamental matrix that fits eight or more pairs best.
#[must_use]
pub fn eight_point(pairs: &[Pair]) -> Option<Matrix> {
    if pairs.len() < 8 {
        return None;
    }
    let one = conditioned(pairs.iter().map(|pair| pair[0]));
    let two = conditioned(pairs.iter().map(|pair| pair[1]));
    let moved =
        |[factor, x, y]: [f64; 3], at: [f64; 2]| [factor * (at[0] - x), factor * (at[1] - y)];
    let mut square = [[0.0; 9]; 9];
    for pair in pairs {
        let ([x, y], [u, v]) = (moved(one, pair[0]), moved(two, pair[1]));
        let row = [u * x, u * y, u, v * x, v * y, v, x, y, 1.0];
        for (target, factor) in square.iter_mut().zip(row) {
            for (cell, other) in target.iter_mut().zip(row) {
                *cell += factor * other;
            }
        }
    }
    let [(_, f), ..] = eigen(square);
    let mut parts = singular(&[[f[0], f[1], f[2]], [f[3], f[4], f[5]], [f[6], f[7], f[8]]]);
    for row in &mut parts.left {
        row[0] *= parts.values[0];
        row[1] *= parts.values[1];
        row[2] = 0.0;
    }
    let flat = multiply(&parts.left, &transpose(&parts.right));
    let matrix = |[factor, x, y]: [f64; 3]| {
        [
            [factor, 0.0, -factor * x],
            [0.0, factor, -factor * y],
            [0.0, 0.0, 1.0],
        ]
    };
    let whole = multiply(&multiply(&transpose(&matrix(two)), &flat), &matrix(one));
    whole
        .iter()
        .flatten()
        .all(|number| number.is_finite())
        .then_some(whole)
}

/// A geometry with the pairs that agree with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Agreed {
    /// The fundamental or essential matrix.
    pub geometry: Matrix,
    /// Whether each pair agrees.
    pub inliers: Vec<bool>,
    /// How many do.
    pub count: usize,
}

fn agree(geometry: Matrix, pairs: &[Pair], bound: f64) -> Agreed {
    let inliers: Vec<bool> = pairs
        .iter()
        .map(|pair| sampson(&geometry, pair) < bound)
        .collect();
    let count = inliers.iter().filter(|inlier| **inlier).count();
    Agreed {
        geometry,
        inliers,
        count,
    }
}

/// The samples of `size` pairs after which one without a wrong pair was drawn with `confidence`, if `share` of the pairs are right.
fn enough(share: f64, size: i32, confidence: f64) -> f64 {
    let clean = share.powi(size);
    if clean >= 1.0 {
        1.0
    } else {
        ((1.0 - confidence).ln() / (1.0 - clean).ln()).ceil()
    }
}

/// Searches the fundamental matrix with which most pairs agree within `bound` pixels.
#[must_use]
pub fn fundamental(pairs: &[Pair], bound: f64, samples: usize) -> Option<Agreed> {
    if pairs.len() < 8 {
        return None;
    }
    let bound = bound * bound;
    let mut draws = Draws::new(pairs.len() as u32 * 1031 + 7);
    let mut best: Option<Agreed> = None;
    let mut limit = samples as f64;
    let mut drawn = 0.0;
    while drawn < limit {
        drawn += 1.0;
        let sample = draws.sample::<8>(pairs.len()).map(|index| pairs[index]);
        let Some(geometry) = eight_point(&sample) else {
            continue;
        };
        let mut found = agree(geometry, pairs, bound);
        if best.as_ref().is_some_and(|best| best.count >= found.count) {
            continue;
        }
        // A fit to all that agree is kept only if no fewer agree with it.
        for _ in 0..4 {
            let agreed = pairs
                .iter()
                .zip(&found.inliers)
                .filter(|(_, inlier)| **inlier);
            let agreed: Vec<Pair> = agreed.map(|(pair, _)| *pair).collect();
            let Some(geometry) = eight_point(&agreed) else {
                break;
            };
            let again = agree(geometry, pairs, bound);
            let stable = again.inliers == found.inliers;
            if again.count < found.count {
                break;
            }
            found = again;
            if stable {
                break;
            }
        }
        limit = limit.min(enough(found.count as f64 / pairs.len() as f64, 8, 0.99));
        best = Some(found);
    }
    best.filter(|best| best.count >= 8)
}

/// Polynomials of up to the third degree in three unknowns. The first ten terms are those of the third degree and are eliminated; the others are the basis.
type Polynomial = [f64; 20];
const TERMS: [[u8; 3]; 20] = [
    [3, 0, 0],
    [2, 1, 0],
    [2, 0, 1],
    [1, 2, 0],
    [1, 1, 1],
    [1, 0, 2],
    [0, 3, 0],
    [0, 2, 1],
    [0, 1, 2],
    [0, 0, 3],
    [2, 0, 0],
    [1, 1, 0],
    [1, 0, 1],
    [0, 2, 0],
    [0, 1, 1],
    [0, 0, 2],
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
    [0, 0, 0],
];

fn term(powers: [u8; 3]) -> Option<usize> {
    TERMS.iter().position(|term| *term == powers)
}

fn product(one: &Polynomial, two: &Polynomial) -> Polynomial {
    let mut result = [0.0; 20];
    for (a, one) in TERMS.iter().zip(one).filter(|(_, one)| **one != 0.0) {
        for (b, two) in TERMS.iter().zip(two).filter(|(_, two)| **two != 0.0) {
            // No product here is of a higher degree than the third.
            if let Some(place) = term([a[0] + b[0], a[1] + b[1], a[2] + b[2]]) {
                result[place] += one * two;
            }
        }
    }
    result
}

fn combined(one: &Polynomial, factor: f64, two: &Polynomial) -> Polynomial {
    std::array::from_fn(|index| one[index] + factor * two[index])
}

fn value(polynomial: &Polynomial, at: &Vector) -> f64 {
    let terms = TERMS.iter().zip(polynomial);
    terms
        .map(|(powers, factor)| {
            factor
                * (0..3)
                    .map(|k| at[k].powi(i32::from(powers[k])))
                    .product::<f64>()
        })
        .sum()
}

fn slope(polynomial: &Polynomial, at: &Vector, axis: usize) -> f64 {
    let mut lower = [0.0; 20];
    for (powers, factor) in TERMS
        .iter()
        .zip(polynomial)
        .filter(|(powers, _)| powers[axis] > 0)
    {
        let mut reduced = *powers;
        reduced[axis] -= 1;
        if let Some(place) = term(reduced) {
            lower[place] += factor * f64::from(powers[axis]);
        }
    }
    value(&lower, at)
}

/// The essential matrices on which five pairs of normalised places agree.
#[must_use]
pub fn five_point(pairs: &[Pair; 5]) -> Vec<Matrix> {
    let mut square = [[0.0; 9]; 9];
    for [[x, y], [u, v]] in pairs {
        let row = [u * x, u * y, *u, v * x, v * y, *v, *x, *y, 1.0];
        for (target, one) in square.iter_mut().zip(row) {
            for (cell, two) in target.iter_mut().zip(row) {
                *cell += one * two;
            }
        }
    }
    let found = eigen(square);
    let space = [found[0].1, found[1].1, found[2].1, found[3].1];
    let entry = |row: usize, column: usize| {
        let mut polynomial = [0.0; 20];
        for (part, place) in space.iter().zip(16..20) {
            polynomial[place] = part[3 * row + column];
        }
        polynomial
    };
    let e: [[Polynomial; 3]; 3] =
        std::array::from_fn(|row| std::array::from_fn(|column| entry(row, column)));
    let minor = |a: usize, b: usize| {
        combined(
            &product(&e[1][a], &e[2][b]),
            -1.0,
            &product(&e[1][b], &e[2][a]),
        )
    };
    let mut equations = Vec::with_capacity(10);
    let flat = combined(
        &product(&e[0][0], &minor(1, 2)),
        -1.0,
        &product(&e[0][1], &minor(0, 2)),
    );
    equations.push(combined(&flat, 1.0, &product(&e[0][2], &minor(0, 1))));
    let sum =
        |parts: [Polynomial; 3]| combined(&combined(&parts[0], 1.0, &parts[1]), 1.0, &parts[2]);
    let squares: [[Polynomial; 3]; 3] = std::array::from_fn(|row| {
        std::array::from_fn(|column| sum([0, 1, 2].map(|k| product(&e[row][k], &e[column][k]))))
    });
    let trace = sum([0, 1, 2].map(|k| squares[k][k]));
    for row in 0..3 {
        for column in 0..3 {
            let whole = sum([0, 1, 2].map(|k| product(&squares[row][k], &e[k][column])));
            let twice = combined(&whole, 1.0, &whole);
            equations.push(combined(&twice, -1.0, &product(&trace, &e[row][column])));
        }
    }
    let original = equations.clone();
    for pivot in 0..10 {
        let largest = (pivot..10).max_by(|one, two| {
            equations[*one][pivot]
                .abs()
                .total_cmp(&equations[*two][pivot].abs())
        });
        let Some(largest) = largest.filter(|row| equations[*row][pivot].abs() > 1e-14) else {
            return Vec::new();
        };
        equations.swap(pivot, largest);
        let own = equations[pivot].map(|number| number / equations[pivot][pivot]);
        equations[pivot] = own;
        for (row, equation) in equations.iter_mut().enumerate() {
            if row != pivot {
                *equation = combined(equation, -equation[pivot], &own);
            }
        }
    }
    // Each row gives the product of the first unknown with a term of the basis.
    let action: [[f64; 10]; 10] = std::array::from_fn(|row| {
        let [a, b, c] = TERMS[10 + row];
        let place = term([a + 1, b, c]).unwrap_or_default();
        std::array::from_fn(|column| {
            if place >= 10 {
                f64::from(u8::from(place - 10 == column))
            } else {
                -equations[place][10 + column]
            }
        })
    });
    let mut matrices = Vec::new();
    for root in real_eigenvalues(action) {
        let Some(vector) = null_vector(&action, root) else {
            continue;
        };
        let mut at = [6, 7, 8].map(|place| vector[place] / vector[9]);
        polish(&original, &mut at);
        let whole: [f64; 9] = std::array::from_fn(|index| {
            at[0] * space[0][index]
                + at[1] * space[1][index]
                + at[2] * space[2][index]
                + space[3][index]
        });
        let size = whole
            .iter()
            .map(|number| number * number)
            .sum::<f64>()
            .sqrt();
        if size.is_finite() && size > 0.0 {
            matrices.push([0, 1, 2].map(|row| [0, 1, 2].map(|k| whole[3 * row + k] / size)));
        }
    }
    matrices
}

/// Takes a root of the equations closer to where all are zero, by Gauss and Newton's method.
fn polish(equations: &[Polynomial], at: &mut Vector) {
    for _ in 0..4 {
        let (mut square, mut right) = ([[0.0; 3]; 3], [0.0; 3]);
        for equation in equations {
            let off = value(equation, at);
            let slopes = [0, 1, 2].map(|axis| slope(equation, at, axis));
            for row in 0..3 {
                right[row] -= slopes[row] * off;
                for column in 0..3 {
                    square[row][column] += slopes[row] * slopes[column];
                }
            }
        }
        let Some(step) = solve(square, right) else {
            return;
        };
        *at = crate::linear::add(at, &step);
    }
}

/// The real eigenvalues of a matrix, by the QR method on its Hessenberg form.
fn real_eigenvalues<const N: usize>(mut a: [[f64; N]; N]) -> Vec<f64> {
    // Reduction to Hessenberg form by elimination with pivots.
    for m in 1..N.saturating_sub(1) {
        let largest =
            (m..N).max_by(|one, two| a[*one][m - 1].abs().total_cmp(&a[*two][m - 1].abs()));
        let largest = largest.unwrap_or(m);
        if a[largest][m - 1] == 0.0 {
            continue;
        }
        a.swap(m, largest);
        for row in &mut a {
            row.swap(m, largest);
        }
        for i in m + 1..N {
            let factor = a[i][m - 1] / a[m][m - 1];
            if factor == 0.0 {
                continue;
            }
            for k in 0..N {
                a[i][k] -= factor * a[m][k];
            }
            for row in &mut a {
                row[m] += factor * row[i];
            }
        }
    }
    let mut roots = Vec::new();
    let mut high = N;
    let mut turns = 0;
    let size: f64 = a.iter().flatten().map(|number| number.abs()).sum();
    while high > 0 {
        if high == 1 {
            roots.push(a[0][0]);
            break;
        }
        let small = |k: usize, a: &[[f64; N]; N]| {
            let near = a[k][k].abs() + a[k - 1][k - 1].abs();
            a[k][k - 1].abs() <= 1e-15 * if near > 0.0 { near } else { size }
        };
        let low = (1..high).rev().find(|k| small(*k, &a)).unwrap_or(0);
        if low == high - 1 {
            roots.push(a[low][low]);
            high -= 1;
            turns = 0;
            continue;
        }
        let (p, q) = (high - 2, high - 1);
        let (half, spread) = ((a[p][p] + a[q][q]) / 2.0, (a[p][p] - a[q][q]) / 2.0);
        let inside = spread * spread + a[p][q] * a[q][p];
        if low == p {
            // A block of two with a negative value inside has two roots that are not real.
            if inside >= 0.0 {
                roots.extend([half + inside.sqrt(), half - inside.sqrt()]);
            }
            high -= 2;
            turns = 0;
            continue;
        }
        turns += 1;
        if turns > 200 {
            return roots;
        }
        // Two shifts at once keep the numbers real: the first column of the product of both shifted matrices starts the step.
        let (sum, product) = if turns % 11 == 10 {
            let off = a[q][p].abs() + a[p][p - 1].abs();
            (1.5 * off, off * off)
        } else {
            (2.0 * half, half * half - inside)
        };
        let l = low;
        let mut lead = [
            a[l][l] * a[l][l] + a[l][l + 1] * a[l + 1][l] - sum * a[l][l] + product,
            a[l + 1][l] * (a[l][l] + a[l + 1][l + 1] - sum),
            if l + 2 < high {
                a[l + 1][l] * a[l + 2][l + 1]
            } else {
                0.0
            },
        ];
        for k in low..high - 1 {
            let width = 3.min(high - k);
            let length = lead[..width]
                .iter()
                .map(|number| number * number)
                .sum::<f64>()
                .sqrt();
            if length > 0.0 {
                let mut mirror = lead;
                mirror[0] += length.copysign(lead[0]);
                let twice = 2.0
                    / mirror[..width]
                        .iter()
                        .map(|number| number * number)
                        .sum::<f64>();
                for column in 0..N {
                    let along: f64 = (0..width).map(|i| mirror[i] * a[k + i][column]).sum();
                    for i in 0..width {
                        a[k + i][column] -= twice * along * mirror[i];
                    }
                }
                for row in &mut a {
                    let along: f64 = (0..width).map(|i| mirror[i] * row[k + i]).sum();
                    for i in 0..width {
                        row[k + i] -= twice * along * mirror[i];
                    }
                }
            }
            if k + 1 < high - 1 {
                lead = [
                    a[k + 1][k],
                    a[k + 2][k],
                    if k + 3 < high { a[k + 3][k] } else { 0.0 },
                ];
            }
        }
        // What the step leaves below the first diagonal is rounding.
        for row in low + 2..high {
            for column in low..row - 1 {
                a[row][column] = 0.0;
            }
        }
    }
    roots
}

/// The vector that a matrix less `root` times the identity takes to zero, by inverse iteration. Its last number is not zero.
fn null_vector<const N: usize>(matrix: &[[f64; N]; N], root: f64) -> Option<[f64; N]> {
    let size: f64 = matrix.iter().flatten().map(|number| number.abs()).sum();
    let mut shifted = *matrix;
    for (index, row) in shifted.iter_mut().enumerate() {
        // The shift keeps the matrix from being exactly singular.
        row[index] -= root + 1e-13 * size;
    }
    let mut vector = [1.0; N];
    for _ in 0..3 {
        vector = solve(shifted, vector)?;
        let length = vector
            .iter()
            .map(|number| number * number)
            .sum::<f64>()
            .sqrt();
        vector = vector.map(|number| number / length);
    }
    (vector[N - 1].abs() > 1e-12).then_some(vector)
}

/// Searches the essential matrices with which most pairs of normalised places agree within `bound`. Over a plane two of them can fit alike, so every distinct one that keeps nine tenths of the best count is given, the best first.
#[must_use]
pub fn essential(pairs: &[Pair], bound: f64) -> Vec<Agreed> {
    let bound = bound * bound;
    let mut draws = Draws::new(0x2545_F491 ^ pairs.len() as u32);
    let mut found: Vec<Agreed> = Vec::new();
    if pairs.len() < 5 {
        return found;
    }
    let (mut limit, mut drawn, mut most) = (400.0f64, 0.0, 0);
    while drawn < limit {
        drawn += 1.0;
        let sample = draws.sample::<5>(pairs.len()).map(|index| pairs[index]);
        for geometry in five_point(&sample) {
            let new = agree(geometry, pairs, bound);
            if new.count > most {
                most = new.count;
                let share = most as f64 / pairs.len() as f64;
                limit = limit.min(enough(share, 5, 0.999).max(64.0));
            }
            if 10 * new.count < 9 * most {
                continue;
            }
            let alike = |other: &Agreed| {
                let one = geometry
                    .iter()
                    .flatten()
                    .zip(other.geometry.iter().flatten());
                one.map(|(one, two)| one * two).sum::<f64>().abs() > 0.999
            };
            match found.iter_mut().find(|other| alike(other)) {
                Some(known) if known.count < new.count => *known = new,
                Some(_) => {}
                None => found.push(new),
            }
            found.sort_by_key(|other| std::cmp::Reverse(other.count));
            found.truncate(8);
        }
    }
    found.retain(|other| 10 * other.count >= 9 * most && other.count >= 5);
    found.truncate(4);
    found
}

/// The four poses of a second camera that an essential matrix allows, beside a first one that stands still. The translation has a length of one.
#[must_use]
pub fn poses(essential: &Matrix) -> [(Matrix, Vector); 4] {
    let mut parts = singular(essential);
    for side in [&mut parts.left, &mut parts.right] {
        if determinant(side) < 0.0 {
            for row in side {
                row[2] = -row[2];
            }
        }
    }
    let turn = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let back = transpose(&parts.right);
    let one = multiply(&multiply(&parts.left, &turn), &back);
    let two = multiply(&multiply(&parts.left, &transpose(&turn)), &back);
    let along = column(&parts.left, 2);
    let against = along.map(|part| -part);
    [(one, along), (one, against), (two, along), (two, against)]
}

/// The second camera of the pose that puts most points in front of both, with those points by the place of their pair. `cameras` gives the intrinsics.
#[must_use]
pub fn place_second(
    essential: &Matrix,
    cameras: [Camera; 2],
    pairs: &[Pair],
) -> (Camera, Vec<(usize, Vector)>) {
    let first = Camera {
        rotation: IDENTITY,
        translation: [0.0; 3],
        ..cameras[0]
    };
    let mut best = (cameras[1], Vec::new());
    for (rotation, translation) in poses(essential) {
        let second = Camera {
            rotation,
            translation,
            ..cameras[1]
        };
        let points = pairs.iter().enumerate().filter_map(|(index, pair)| {
            let point = triangulate([(&first, pair[0]), (&second, pair[1])])?;
            let ahead = first.place(&point)[2] > 0.0 && second.place(&point)[2] > 0.0;
            ahead.then_some((index, point))
        });
        let points: Vec<_> = points.collect();
        if points.len() > best.1.len() {
            best = (second, points);
        }
    }
    best
}
