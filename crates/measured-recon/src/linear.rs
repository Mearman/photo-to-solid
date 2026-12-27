//! Small matrices, and the decompositions that two-view geometry needs.
//!
//! Ported from `crates/reconstruction/src/linalg.rs` of WebSfM 1.2.0. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`.

/// Three rows of three numbers.
pub type Matrix = [[f64; 3]; 3];
/// Three numbers.
pub type Vector = [f64; 3];

/// The matrix that changes nothing.
pub const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The product of two matrices.
#[must_use]
pub fn multiply(one: &Matrix, two: &Matrix) -> Matrix {
    one.map(|row| [0, 1, 2].map(|column| (0..3).map(|k| row[k] * two[k][column]).sum()))
}

/// Rows as columns.
#[must_use]
pub fn transpose(matrix: &Matrix) -> Matrix {
    [0, 1, 2].map(|row| [0, 1, 2].map(|column| matrix[column][row]))
}

/// The product of a matrix and a column.
#[must_use]
pub fn apply(matrix: &Matrix, vector: &Vector) -> Vector {
    matrix.map(|row| dot(&row, vector))
}

/// The inner product.
#[must_use]
pub fn dot(one: &Vector, two: &Vector) -> f64 {
    one[0] * two[0] + one[1] * two[1] + one[2] * two[2]
}

/// The outer product.
#[must_use]
pub fn cross(one: &Vector, two: &Vector) -> Vector {
    [
        one[1] * two[2] - one[2] * two[1],
        one[2] * two[0] - one[0] * two[2],
        one[0] * two[1] - one[1] * two[0],
    ]
}

/// The sum.
#[must_use]
pub fn add(one: &Vector, two: &Vector) -> Vector {
    [one[0] + two[0], one[1] + two[1], one[2] + two[2]]
}

/// The difference.
#[must_use]
pub fn subtract(one: &Vector, two: &Vector) -> Vector {
    [one[0] - two[0], one[1] - two[1], one[2] - two[2]]
}

/// The vector times a number.
#[must_use]
pub fn scale(vector: &Vector, factor: f64) -> Vector {
    vector.map(|part| part * factor)
}

/// The length.
#[must_use]
pub fn norm(vector: &Vector) -> f64 {
    dot(vector, vector).sqrt()
}

/// The vector with a length of one. One without a length stays as it is.
#[must_use]
pub fn unit(vector: &Vector) -> Vector {
    let length = norm(vector);
    if length > 0.0 {
        scale(vector, 1.0 / length)
    } else {
        *vector
    }
}

/// The determinant.
#[must_use]
pub fn determinant(matrix: &Matrix) -> f64 {
    dot(&matrix[0], &cross(&matrix[1], &matrix[2]))
}

/// A column of a matrix.
#[must_use]
pub fn column(matrix: &Matrix, index: usize) -> Vector {
    [matrix[0][index], matrix[1][index], matrix[2][index]]
}

/// The angle between two vectors in radians.
#[must_use]
pub fn angle(one: &Vector, two: &Vector) -> f64 {
    norm(&cross(one, two)).atan2(dot(one, two))
}

/// The matrix whose product with a vector is the outer product of `vector` with it.
#[must_use]
pub const fn skew(vector: &Vector) -> Matrix {
    let [x, y, z] = *vector;
    [[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]]
}

/// The rotation about `turn` by its length in radians.
#[must_use]
pub fn rotation(turn: &Vector) -> Matrix {
    let angle = norm(turn);
    if angle < 1e-12 {
        return IDENTITY;
    }
    let axis = skew(&scale(turn, 1.0 / angle));
    let twice = multiply(&axis, &axis);
    let (sine, rest) = (angle.sin(), 1.0 - angle.cos());
    let mut turned = IDENTITY;
    for (row, turned) in turned.iter_mut().enumerate() {
        for (column, number) in turned.iter_mut().enumerate() {
            *number += sine * axis[row][column] + rest * twice[row][column];
        }
    }
    turned
}

/// The eigenvalues of a symmetric matrix in ascending order, each with its vector of length one, by Jacobi's rotations.
#[must_use]
pub fn eigen<const N: usize>(mut matrix: [[f64; N]; N]) -> [(f64, [f64; N]); N] {
    let mut vectors = [[0.0; N]; N];
    for (index, row) in vectors.iter_mut().enumerate() {
        row[index] = 1.0;
    }
    diagonalise(&mut matrix, &mut vectors);
    let mut found: [(f64, [f64; N]); N] =
        std::array::from_fn(|k| (matrix[k][k], std::array::from_fn(|row| vectors[row][k])));
    found.sort_by(|one, two| one.0.total_cmp(&two.0));
    found
}

/// The same for a matrix whose size is not known beforehand.
#[must_use]
pub fn eigen_of(mut matrix: Vec<Vec<f64>>) -> Vec<(f64, Vec<f64>)> {
    let size = matrix.len();
    let identity = |row: usize| {
        (0..size)
            .map(|column| f64::from(u8::from(row == column)))
            .collect()
    };
    let mut vectors: Vec<Vec<f64>> = (0..size).map(identity).collect();
    diagonalise(&mut matrix, &mut vectors);
    let own = |k: usize| (matrix[k][k], vectors.iter().map(|row| row[k]).collect());
    let mut found: Vec<(f64, Vec<f64>)> = (0..size).map(own).collect();
    found.sort_by(|one, two| one.0.total_cmp(&two.0));
    found
}

/// Turns a symmetric matrix until it is diagonal, and `vectors` with it.
fn diagonalise<R: AsMut<[f64]> + AsRef<[f64]>>(matrix: &mut [R], vectors: &mut [R]) {
    let count = matrix.len();
    // The bound is a share of the matrix's own size, which the rotations keep, so that small matrices are not taken for diagonal ones.
    let size: f64 = matrix
        .iter()
        .flat_map(|row| row.as_ref())
        .map(|number| number * number)
        .sum();
    let bound = 1e-15 * size.sqrt();
    for _ in 0..100 {
        let mut largest = 0.0f64;
        for p in 0..count {
            for q in p + 1..count {
                let own = |row: usize, column: usize| matrix[row].as_ref()[column];
                let (off, first, second) = (own(p, q), own(p, p), own(q, q));
                largest = largest.max(off.abs());
                if off.abs() <= 0.1 * bound {
                    continue;
                }
                let ratio = (second - first) / (2.0 * off);
                let tangent = ratio.signum() / (ratio.abs() + (1.0 + ratio * ratio).sqrt());
                let cosine = 1.0 / (1.0 + tangent * tangent).sqrt();
                let sine = tangent * cosine;
                for row in matrix.iter_mut().chain(vectors.iter_mut()) {
                    let row = row.as_mut();
                    let (a, b) = (row[p], row[q]);
                    (row[p], row[q]) = (cosine * a - sine * b, sine * a + cosine * b);
                }
                for k in 0..count {
                    let (a, b) = (matrix[p].as_ref()[k], matrix[q].as_ref()[k]);
                    matrix[p].as_mut()[k] = cosine * a - sine * b;
                    matrix[q].as_mut()[k] = sine * a + cosine * b;
                }
            }
        }
        if largest <= bound {
            break;
        }
    }
}

/// The decomposition of a matrix into two rotations or reflections and three factors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Singular {
    /// The first one, whose columns belong to the factors.
    pub left: Matrix,
    /// The factors, the largest first.
    pub values: Vector,
    /// The second one, whose columns belong to the factors.
    pub right: Matrix,
}

/// Decomposes a matrix of rank two or three.
#[must_use]
pub fn singular(matrix: &Matrix) -> Singular {
    let square = multiply(&transpose(matrix), matrix);
    let mut found = eigen(square);
    found.reverse();
    let values = found.map(|(value, _)| value.max(0.0).sqrt());
    let right = transpose(&found.map(|(_, vector)| vector));
    let mut columns = [[0.0; 3]; 3];
    for index in 0..3 {
        // The factors come from a squared matrix, so the smallest one of rank two is about 1e-8 of the largest and not 0.
        columns[index] = if index == 2 && values[2] <= 1e-6 * values[0] {
            cross(&columns[0], &columns[1])
        } else {
            let mut own = apply(matrix, &column(&right, index));
            for other in &columns[..index] {
                own = subtract(&own, &scale(other, dot(&own, other)));
            }
            unit(&own)
        };
    }
    Singular {
        left: transpose(&columns),
        values,
        right,
    }
}

/// The rotation nearest to a matrix.
#[must_use]
pub fn nearest_rotation(matrix: &Matrix) -> Matrix {
    let parts = singular(matrix);
    let mut left = parts.left;
    let turned = multiply(&left, &transpose(&parts.right));
    if determinant(&turned) >= 0.0 {
        return turned;
    }
    for row in &mut left {
        row[2] = -row[2];
    }
    multiply(&left, &transpose(&parts.right))
}

/// Solves a system of linear equations, or gives `None` where it has no single solution.
#[must_use]
pub fn solve<const N: usize>(mut matrix: [[f64; N]; N], mut right: [f64; N]) -> Option<[f64; N]> {
    for pivot in 0..N {
        let below = (pivot..N).max_by(|one, two| {
            matrix[*one][pivot]
                .abs()
                .total_cmp(&matrix[*two][pivot].abs())
        })?;
        matrix.swap(pivot, below);
        right.swap(pivot, below);
        let own = matrix[pivot];
        if own[pivot].abs() <= f64::MIN_POSITIVE {
            return None;
        }
        for row in pivot + 1..N {
            let factor = matrix[row][pivot] / own[pivot];
            for column in pivot..N {
                matrix[row][column] -= factor * own[column];
            }
            right[row] -= factor * right[pivot];
        }
    }
    for row in (0..N).rev() {
        let known: f64 = (row + 1..N).map(|k| matrix[row][k] * right[k]).sum();
        right[row] = (right[row] - known) / matrix[row][row];
    }
    right
        .iter()
        .all(|number| number.is_finite())
        .then_some(right)
}

/// Solves a system whose matrix, given row by row, is symmetric and positive, or gives `None` where it is not.
#[must_use]
pub fn solve_symmetric(mut matrix: Vec<f64>, mut right: Vec<f64>) -> Option<Vec<f64>> {
    let size = right.len();
    for row in 0..size {
        for column in 0..=row {
            let shared: f64 = (0..column)
                .map(|k| matrix[row * size + k] * matrix[column * size + k])
                .sum();
            let rest = matrix[row * size + column] - shared;
            matrix[row * size + column] = if row == column {
                if rest.is_nan() || rest <= 0.0 {
                    return None;
                }
                rest.sqrt()
            } else {
                rest / matrix[column * size + column]
            };
        }
    }
    for row in 0..size {
        let known: f64 = (0..row).map(|k| matrix[row * size + k] * right[k]).sum();
        right[row] = (right[row] - known) / matrix[row * size + row];
    }
    for row in (0..size).rev() {
        let known: f64 = (row + 1..size)
            .map(|k| matrix[k * size + row] * right[k])
            .sum();
        right[row] = (right[row] - known) / matrix[row * size + row];
    }
    Some(right)
}

/// The real roots of `c[3] x³ + c[2] x² + c[1] x + c[0]`.
#[must_use]
pub fn cubic_roots([c0, c1, c2, c3]: [f64; 4]) -> Vec<f64> {
    if c3.abs() < 1e-14 {
        if c2.abs() < 1e-14 {
            return if c1.abs() < 1e-14 {
                vec![]
            } else {
                vec![-c0 / c1]
            };
        }
        let inside = c1 * c1 - 4.0 * c2 * c0;
        if inside < 0.0 {
            return vec![];
        }
        return [1.0, -1.0]
            .map(|sign| (sign * inside.sqrt() - c1) / (2.0 * c2))
            .to_vec();
    }
    let (a, b, c) = (c2 / c3, c1 / c3, c0 / c3);
    let p = b - a * a / 3.0;
    let q = 2.0 * a * a * a / 27.0 - a * b / 3.0 + c;
    let shift = a / 3.0;
    let inside = q * q / 4.0 + p * p * p / 27.0;
    if inside > 1e-14 {
        let root = inside.sqrt();
        vec![(root - q / 2.0).cbrt() + (-q / 2.0 - root).cbrt() - shift]
    } else if inside < -1e-14 {
        let turn = (-q / (2.0 * (-(p * p * p) / 27.0).sqrt()))
            .clamp(-1.0, 1.0)
            .acos();
        let size = 2.0 * (-p / 3.0).sqrt();
        let full = std::f64::consts::TAU;
        [0.0, 1.0, 2.0]
            .map(|k| size * ((turn + k * full) / 3.0).cos() - shift)
            .to_vec()
    } else {
        let root = (-q / 2.0).cbrt();
        vec![2.0 * root - shift, -root - shift]
    }
}

/// A repeatable stream of numbers for drawing samples.
#[derive(Clone, Debug)]
pub struct Draws(u32);

impl Draws {
    /// Starts a stream.
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x9E37_79B9 } else { seed })
    }

    /// The next 32 bits.
    pub const fn draw(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// The next number from 0 up to but not including 1.
    pub fn share(&mut self) -> f64 {
        f64::from(self.draw()) / 4_294_967_296.0
    }

    /// Different indices below `count`, which is at least `N`.
    pub fn sample<const N: usize>(&mut self, count: usize) -> [usize; N] {
        let mut drawn = [0; N];
        let mut known = 0;
        while known < N {
            let index = self.draw() as usize % count;
            if !drawn[..known].contains(&index) {
                drawn[known] = index;
                known += 1;
            }
        }
        drawn
    }
}
