//! Points, lines, and the map between two planes.

/// A point in an image, with the centre of the first pixel at (0.5, 0.5).
pub type Point = [f64; 2];

/// Solves `matrix * x = right` by elimination with row exchanges, or returns `None` for a matrix that is singular to working precision.
#[must_use]
pub fn solve<const N: usize>(mut matrix: [[f64; N]; N], mut right: [f64; N]) -> Option<[f64; N]> {
    let largest = matrix
        .iter()
        .flatten()
        .fold(0.0, |most: f64, value| most.max(value.abs()));
    for column in 0..N {
        let pivot = (column..N).max_by(|a, b| {
            matrix[*a][column]
                .abs()
                .total_cmp(&matrix[*b][column].abs())
        })?;
        if matrix[pivot][column].abs() <= largest * f64::EPSILON {
            return None;
        }
        matrix.swap(column, pivot);
        right.swap(column, pivot);
        for row in column + 1..N {
            let factor = matrix[row][column] / matrix[column][column];
            for index in column..N {
                matrix[row][index] -= factor * matrix[column][index];
            }
            right[row] -= factor * right[column];
        }
    }
    let mut solution = [0.0; N];
    for row in (0..N).rev() {
        let known: f64 = (row + 1..N)
            .map(|index| matrix[row][index] * solution[index])
            .sum();
        solution[row] = (right[row] - known) / matrix[row][row];
    }
    solution
        .iter()
        .all(|value| value.is_finite())
        .then_some(solution)
}

/// A projective map from one plane to another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography(pub [[f64; 3]; 3]);

impl Homography {
    /// The map that takes the corners of the unit square, clockwise from the origin as an image shows them, to `corners`, or `None` where three of these lie on one line.
    #[must_use]
    pub fn from_unit_square(corners: &[Point; 4]) -> Option<Self> {
        const SQUARE: [Point; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        // Coordinates near one keep the system well conditioned whatever the size of the image.
        let centre =
            [0, 1].map(|axis| corners.iter().map(|corner| corner[axis]).sum::<f64>() / 4.0);
        let size = corners
            .iter()
            .map(|corner| distance(*corner, centre))
            .fold(0.0, f64::max);
        if size == 0.0 || !size.is_finite() {
            return None;
        }
        let mut matrix = [[0.0; 8]; 8];
        let mut right = [0.0; 8];
        for (index, ([x, y], corner)) in SQUARE.into_iter().zip(corners).enumerate() {
            let [u, v] = [0, 1].map(|axis| (corner[axis] - centre[axis]) / size);
            matrix[2 * index] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y];
            matrix[2 * index + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y];
            right[2 * index] = u;
            right[2 * index + 1] = v;
        }
        let [a, b, c, d, e, f, g, h] = solve(matrix, right)?;
        let bottom = [g, h, 1.0];
        let row = |own: [f64; 3], axis: usize| {
            [0, 1, 2].map(|column: usize| own[column] * size + centre[axis] * bottom[column])
        };
        Some(Self([row([a, b, c], 0), row([d, e, f], 1), bottom]))
    }

    /// Where the map takes `point`.
    #[must_use]
    pub fn apply(&self, [x, y]: Point) -> Point {
        let [u, v, w] = self.0.map(|row| row[0] * x + row[1] * y + row[2]);
        [u / w, v / w]
    }
}

/// The distance between two points.
#[must_use]
pub fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The area of a polygon, positive where its corners run clockwise as an image shows them.
pub(crate) fn area(corners: &[Point]) -> f64 {
    let next = corners.iter().cycle().skip(1);
    corners
        .iter()
        .zip(next)
        .map(|(a, b)| a[0] * b[1] - a[1] * b[0])
        .sum::<f64>()
        / 2.0
}

/// A line through a point along a unit direction.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    pub(crate) through: Point,
    pub(crate) along: Point,
}

impl Line {
    /// The line that fits `points` best, with each point's weight falling once it is more than a tenth of a pixel off, so that a few false edge points do not turn it.
    pub(crate) fn fit(points: &[Point]) -> Option<Self> {
        const NEAR: f64 = 0.1;
        let mut weights = vec![1.0; points.len()];
        let mut line = None;
        for _ in 0..8 {
            let total: f64 = weights.iter().sum();
            let mean = [0, 1].map(|axis| {
                points
                    .iter()
                    .zip(&weights)
                    .map(|(point, weight)| point[axis] * weight)
                    .sum::<f64>()
                    / total
            });
            let [mut xx, mut xy, mut yy] = [0.0; 3];
            for (point, weight) in points.iter().zip(&weights) {
                let [x, y] = [point[0] - mean[0], point[1] - mean[1]];
                xx += weight * x * x;
                xy += weight * x * y;
                yy += weight * y * y;
            }
            let angle = (2.0 * xy).atan2(xx - yy) / 2.0;
            let fitted = Self {
                through: mean,
                along: [angle.cos(), angle.sin()],
            };
            if xx + yy == 0.0 {
                return None;
            }
            for (weight, point) in weights.iter_mut().zip(points) {
                *weight = 1.0 / (fitted.offset(*point).abs() / NEAR).max(1.0).powi(2);
            }
            line = Some(fitted);
        }
        line
    }

    /// The signed distance of `point` from the line.
    pub(crate) fn offset(&self, point: Point) -> f64 {
        (point[0] - self.through[0]) * self.along[1] - (point[1] - self.through[1]) * self.along[0]
    }

    /// Where two lines meet, or `None` where they are parallel.
    pub(crate) fn meet(&self, other: &Self) -> Option<Point> {
        let matrix = [
            [self.along[0], -other.along[0]],
            [self.along[1], -other.along[1]],
        ];
        let right = [0, 1].map(|axis| other.through[axis] - self.through[axis]);
        let [t, _] = solve(matrix, right)?;
        Some([0, 1].map(|axis| self.through[axis] + t * self.along[axis]))
    }
}
