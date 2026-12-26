//! Vectors, cameras, and least squares in the few dimensions that calibration needs.

use core_contracts::schema::CameraPose;

/// A vector or point.
pub type Vector = [f64; 3];
/// A matrix, row by row.
pub type Matrix = [Vector; 3];

/// The difference `a - b`.
#[must_use]
pub fn minus(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The sum `a + scale * b`.
#[must_use]
pub fn plus(a: Vector, scale: f64, b: Vector) -> Vector {
    [
        a[0] + scale * b[0],
        a[1] + scale * b[1],
        a[2] + scale * b[2],
    ]
}

/// The inner product.
#[must_use]
pub fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The vector product.
#[must_use]
pub fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The length.
#[must_use]
pub fn length(a: Vector) -> f64 {
    dot(a, a).sqrt()
}

/// The vector of length one in the direction of `a`, or `None` if it has none.
#[must_use]
pub fn unit(a: Vector) -> Option<Vector> {
    let size = length(a);
    (size > 0.0 && size.is_finite()).then(|| a.map(|value| value / size))
}

/// The angle between two directions in degrees.
#[must_use]
pub fn angle(a: Vector, b: Vector) -> f64 {
    length(cross(a, b)).atan2(dot(a, b)).to_degrees()
}

/// The product of a matrix and a vector.
#[must_use]
pub fn turn(matrix: &Matrix, vector: Vector) -> Vector {
    matrix.map(|row| dot(row, vector))
}

/// The product of the transposed matrix and a vector.
#[must_use]
pub fn turn_back(matrix: &Matrix, vector: Vector) -> Vector {
    [0, 1, 2].map(|column| {
        matrix[0][column] * vector[0]
            + matrix[1][column] * vector[1]
            + matrix[2][column] * vector[2]
    })
}

/// The rotation about `axis` by its length in radians.
#[must_use]
pub fn rotation(axis: Vector) -> Matrix {
    let angle = length(axis);
    let [x, y, z] = unit(axis).unwrap_or([1.0, 0.0, 0.0]);
    let [s, c] = [angle.sin(), angle.cos()];
    let d = 1.0 - c;
    [
        [c + x * x * d, x * y * d - z * s, x * z * d + y * s],
        [y * x * d + z * s, c + y * y * d, y * z * d - x * s],
        [z * x * d - y * s, z * y * d + x * s, c + z * z * d],
    ]
}

/// The product of two matrices.
#[must_use]
pub fn times(a: &Matrix, b: &Matrix) -> Matrix {
    a.map(|row| turn_back(b, row))
}

/// Whether a matrix is a rotation to within what a file in decimal digits loses.
#[must_use]
pub fn is_rotation(matrix: &Matrix) -> bool {
    const NEAR: f64 = 1e-6;
    let square = times(
        matrix,
        &[0, 1, 2].map(|column| [0, 1, 2].map(|row| matrix[row][column])),
    );
    let orthogonal = (0..3).all(|row| {
        (0..3).all(|column| (square[row][column] - f64::from(u8::from(row == column))).abs() < NEAR)
    });
    orthogonal && dot(cross(matrix[0], matrix[1]), matrix[2]) > 0.0
}

/// One posed view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The rotation from the frame to the camera.
    pub rotation: Matrix,
    /// The translation from the frame to the camera.
    pub translation: Vector,
    /// The focal length in pixels.
    pub focal: f64,
    /// The principal point in pixels.
    pub centre: [f64; 2],
}

impl Camera {
    /// The camera of a stored pose, or `None` for one that is no camera.
    #[must_use]
    pub fn of(pose: &CameraPose) -> Option<Self> {
        let numbers = pose
            .translation
            .iter()
            .chain(&pose.principal_point)
            .chain([&pose.focal_length_px]);
        let sound = numbers.copied().all(f64::is_finite)
            && pose.focal_length_px > 0.0
            && is_rotation(&pose.rotation);
        sound.then_some(Self {
            rotation: pose.rotation,
            translation: pose.translation,
            focal: pose.focal_length_px,
            centre: pose.principal_point,
        })
    }

    /// The point in the camera's own frame.
    #[must_use]
    pub fn local(&self, point: Vector) -> Vector {
        plus(turn(&self.rotation, point), 1.0, self.translation)
    }

    /// Where the camera shows a point, which must lie before it for the result to mean anything.
    #[must_use]
    pub fn project(&self, point: Vector) -> [f64; 2] {
        let [x, y, z] = self.local(point);
        [
            self.focal * x / z + self.centre[0],
            self.focal * y / z + self.centre[1],
        ]
    }

    /// The camera's place in the frame.
    #[must_use]
    pub fn place(&self) -> Vector {
        turn_back(&self.rotation, self.translation).map(|value| -value)
    }

    /// The direction in the frame of the ray through an image point, one unit deep along the optical axis.
    #[must_use]
    pub fn ray(&self, [x, y]: [f64; 2]) -> Vector {
        turn_back(
            &self.rotation,
            [
                (x - self.centre[0]) / self.focal,
                (y - self.centre[1]) / self.focal,
                1.0,
            ],
        )
    }
}

/// Finds the values near `start` for which the squares of the residuals sum to the least, by damped Gauss-Newton steps with numeric derivatives.
///
/// Returns the values with the root of the mean square of the residuals, or `None` if they do not settle or fewer residuals than values are given.
#[must_use]
pub fn least_squares<const N: usize>(
    start: [f64; N],
    residuals: impl Fn(&[f64; N]) -> Vec<f64>,
) -> Option<([f64; N], f64)> {
    let sum = |values: &[f64]| values.iter().map(|value| value * value).sum::<f64>();
    let mut at = start;
    let mut now = residuals(&at);
    if now.len() < N {
        return None;
    }
    let mut damping = 1e-3;
    for _ in 0..200 {
        let before = sum(&now);
        if !before.is_finite() {
            return None;
        }
        let mut slopes = Vec::with_capacity(N);
        for index in 0..N {
            let step = 1e-6 * at[index].abs().max(1e-3);
            let [mut above, mut below] = [at, at];
            above[index] += step;
            below[index] -= step;
            let [above, below] = [residuals(&above), residuals(&below)];
            slopes.push(
                above
                    .iter()
                    .zip(&below)
                    .map(|(a, b)| (a - b) / (2.0 * step))
                    .collect::<Vec<_>>(),
            );
        }
        let normal: [[f64; N]; N] = std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                slopes[row]
                    .iter()
                    .zip(&slopes[column])
                    .map(|(a, b)| a * b)
                    .sum()
            })
        });
        let right: [f64; N] = std::array::from_fn(|row| {
            -slopes[row]
                .iter()
                .zip(&now)
                .map(|(a, b)| a * b)
                .sum::<f64>()
        });
        let mut improved = false;
        while damping < 1e12 {
            let mut damped = normal;
            for (index, row) in damped.iter_mut().enumerate() {
                row[index] += damping * normal[index][index].max(f64::MIN_POSITIVE);
            }
            let Some(step) = fiducial::solve(damped, right) else {
                damping *= 10.0;
                continue;
            };
            let next = std::array::from_fn(|index| at[index] + step[index]);
            let found = residuals(&next);
            let after = sum(&found);
            if after < before {
                at = next;
                now = found;
                damping = (damping / 10.0).max(1e-12);
                improved = before - after > 1e-14 * before;
                break;
            }
            damping *= 10.0;
        }
        if !improved {
            break;
        }
    }
    let count = now.len() as f64;
    at.iter()
        .all(|value| value.is_finite())
        .then(|| (at, (sum(&now) / count).sqrt()))
}

/// The point that two or more rays meet closest to, by the squares of its errors in the images, with the root of their mean. `None` where the rays are parallel, or meet behind a camera.
#[must_use]
pub fn triangulate(views: &[(Camera, [f64; 2])]) -> Option<(Vector, f64)> {
    let mut matrix = [[0.0; 3]; 3];
    let mut right = [0.0; 3];
    for (camera, point) in views {
        let direction = unit(camera.ray(*point))?;
        let place = camera.place();
        for row in 0..3 {
            for column in 0..3 {
                // The part of a vector that is square to the ray.
                let across =
                    f64::from(u8::from(row == column)) - direction[row] * direction[column];
                matrix[row][column] += across;
                right[row] += across * place[column];
            }
        }
    }
    let start = fiducial::solve(matrix, right)?;
    let error = |point: &Vector| {
        let errors = views.iter().flat_map(|(camera, seen)| {
            let shown = camera.project(*point);
            [shown[0] - seen[0], shown[1] - seen[1]]
        });
        errors.collect()
    };
    let (point, off) = least_squares(start, error)?;
    views
        .iter()
        .all(|(camera, _)| camera.local(point)[2] > 0.0)
        .then_some((point, off))
}

/// The reconstructed object as calibration sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// The vertices in the reconstruction frame.
    pub vertices: Vec<Vector>,
    /// The triangles, by the places of their corners.
    pub triangles: Vec<[u32; 3]>,
}

impl Shape {
    /// How far the object reaches along `direction`, or `None` for an object without a vertex.
    #[must_use]
    pub fn extent(&self, direction: Vector) -> Option<f64> {
        let direction = unit(direction)?;
        let reaches = self.vertices.iter().map(|vertex| dot(*vertex, direction));
        let [least, most] = reaches.fold(
            [f64::INFINITY, f64::NEG_INFINITY],
            |[least, most], reach| [least.min(reach), most.max(reach)],
        );
        (most >= least).then_some(most - least)
    }

    /// How many times `direction` a ray from `place` goes before it first meets the object.
    #[must_use]
    pub fn meet(&self, place: Vector, direction: Vector) -> Option<f64> {
        let corner = |index: u32| self.vertices.get(index as usize).copied();
        let mut nearest: Option<f64> = None;
        for [a, b, c] in &self.triangles {
            let (Some(a), Some(b), Some(c)) = (corner(*a), corner(*b), corner(*c)) else {
                continue;
            };
            let [u, v] = [minus(b, a), minus(c, a)];
            let p = cross(direction, v);
            let volume = dot(u, p);
            if volume == 0.0 {
                continue;
            }
            let from = minus(place, a);
            let s = dot(from, p) / volume;
            let q = cross(from, u);
            let t = dot(direction, q) / volume;
            let along = dot(v, q) / volume;
            if s >= 0.0
                && t >= 0.0
                && s + t <= 1.0
                && along > 0.0
                && nearest.is_none_or(|nearest| along < nearest)
            {
                nearest = Some(along);
            }
        }
        nearest
    }
}
