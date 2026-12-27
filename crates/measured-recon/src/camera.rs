//! A pinhole camera, and points seen by two or more of them.

use crate::linear::{Matrix, Vector, add, angle, apply, eigen, subtract, transpose};

/// A camera with a pose. Pixels are places in the image with the centre of the first pixel at (0.5, 0.5), as in the contracts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The rotation from the reconstruction frame to the camera.
    pub rotation: Matrix,
    /// The translation from the reconstruction frame to the camera.
    pub translation: Vector,
    /// The focal length in pixels.
    pub focal: f64,
    /// The principal point in pixels.
    pub centre: [f64; 2],
}

impl Camera {
    /// A point in the frame of the camera.
    #[must_use]
    pub fn place(&self, point: &Vector) -> Vector {
        add(&apply(&self.rotation, point), &self.translation)
    }

    /// The pixel that shows a point, or `None` for one that is not in front of the camera.
    #[must_use]
    pub fn project(&self, point: &Vector) -> Option<[f64; 2]> {
        let [x, y, z] = self.place(point);
        (z > 0.0).then(|| {
            [
                self.focal * x / z + self.centre[0],
                self.focal * y / z + self.centre[1],
            ]
        })
    }

    /// The place of the camera in the reconstruction frame.
    #[must_use]
    pub fn position(&self) -> Vector {
        let back = apply(&transpose(&self.rotation), &self.translation);
        back.map(|part| -part)
    }

    /// The direction in which the camera looks, in the reconstruction frame.
    #[must_use]
    pub const fn direction(&self) -> Vector {
        self.rotation[2]
    }

    /// A pixel without the intrinsics: the ray through it at a depth of one.
    #[must_use]
    pub fn normalise(&self, pixel: &[f64; 2]) -> [f64; 2] {
        [
            (pixel[0] - self.centre[0]) / self.focal,
            (pixel[1] - self.centre[1]) / self.focal,
        ]
    }

    /// The point that a pixel shows at a depth, in the reconstruction frame.
    #[must_use]
    pub fn unproject(&self, pixel: &[f64; 2], depth: f64) -> Vector {
        let [x, y] = self.normalise(pixel);
        let seen = [x * depth, y * depth, depth];
        apply(
            &transpose(&self.rotation),
            &subtract(&seen, &self.translation),
        )
    }

    /// The distance in pixels between where the camera shows a point and where it was seen. It is infinite for a point behind the camera.
    #[must_use]
    pub fn error(&self, point: &Vector, seen: &[f64; 2]) -> f64 {
        self.project(point).map_or(f64::INFINITY, |shown| {
            (shown[0] - seen[0]).hypot(shown[1] - seen[1])
        })
    }
}

/// The point that several cameras see at the given pixels, by the linear method, or `None` where they do not fix one.
#[must_use]
pub fn triangulate<'a>(seen: impl IntoIterator<Item = (&'a Camera, [f64; 2])>) -> Option<Vector> {
    let mut square = [[0.0; 4]; 4];
    for (camera, pixel) in seen {
        let place = camera.normalise(&pixel);
        for (axis, number) in place.into_iter().enumerate() {
            let mut row = [0.0; 4];
            for (column, cell) in row.iter_mut().enumerate().take(3) {
                *cell = number * camera.rotation[2][column] - camera.rotation[axis][column];
            }
            row[3] = number * camera.translation[2] - camera.translation[axis];
            for (target, one) in square.iter_mut().zip(row) {
                for (cell, two) in target.iter_mut().zip(row) {
                    *cell += one * two;
                }
            }
        }
    }
    let [(_, [x, y, z, w]), ..] = eigen(square);
    let point = [x / w, y / w, z / w];
    point.iter().all(|part| part.is_finite()).then_some(point)
}

/// The angle in radians at which two cameras see a point.
#[must_use]
pub fn parallax(one: &Vector, two: &Vector, point: &Vector) -> f64 {
    angle(&subtract(one, point), &subtract(two, point))
}
