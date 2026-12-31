//! Pictures of the reconstructed object, in which the user picks the two ends of a length that they measured (`A-011`, `A-043`).
//!
//! The solid of a job without a scale stands in the units of its reconstruction, moved to the plate. A length does not change when both its ends move alike, so what is picked on the solid counts for the reconstruction.

use core_contracts::artefact::encode;
use core_contracts::names::StageKind;
use core_contracts::schema::{
    CalibrationSignal, MeasurementEndpoints, Mesh, PickView, SignalReading,
};
use core_contracts::stage::StageOutput;

use crate::preview::bitmap;
use crate::session::{Session, Status};

type Vector = [f64; 3];

/// The sides of a picture in pixels.
const SIDE: usize = 768;
/// The share of a picture's side that the object fills in the direction in which the view shows it longer. A length from end to end in that direction then has enough pixels for calibration to accept it, whatever the shape of the object.
const FILLED: f64 = 0.9;
/// How far the camera stands from the object, in units of the object's diagonal. From so far away, what lies behind looks almost as large as what lies in front.
const AWAY: f64 = 10.0;
/// What a pixel beside the object shows.
const BACKGROUND: [u8; 3] = [245, 245, 245];
/// The views, each by its axes to the right, down, and into the picture: from the front, from the side, and from above.
const VIEWS: [[Vector; 3]; 3] = [
    [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]],
    [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]],
    [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
];

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn minus(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The object as one view shows it.
struct Picture {
    view: PickView,
    /// The depth of the object at each pixel, or infinity beside it.
    depths: Vec<f64>,
    pixels: Vec<u8>,
}

/// Draws the triangles as `axes` sees them.
fn drawn(corners: &[Vector], triangles: &[[u32; 3]], axes: [Vector; 3]) -> Option<Picture> {
    let bound = |axis: usize, pick: fn(f64, f64) -> f64, from: f64| {
        corners.iter().map(|corner| corner[axis]).fold(from, pick)
    };
    let low = [0, 1, 2].map(|axis| bound(axis, f64::min, f64::INFINITY));
    let high = [0, 1, 2].map(|axis| bound(axis, f64::max, f64::NEG_INFINITY));
    let size = minus(high, low);
    let diagonal = dot(size, size).sqrt();
    if !diagonal.is_finite() || diagonal <= 0.0 {
        return None;
    }
    let middle = [0, 1, 2].map(|axis| f64::midpoint(low[axis], high[axis]));
    let shift = axes.map(|axis| -dot(axis, middle));
    // The axes of a view are those of the object, so each shows one side of its box.
    let shown = dot(axes[0], size).abs().max(dot(axes[1], size).abs());
    if shown <= 0.0 {
        return None;
    }
    let view = PickView {
        rotation: axes,
        translation: [shift[0], shift[1], shift[2] + AWAY * diagonal],
        // What lies nearest looks the largest, and nothing lies nearer than half a diagonal before the middle.
        focal_length_px: FILLED * SIDE as f64 * (AWAY - 0.5) * diagonal / shown,
    };
    let half = SIDE as f64 / 2.0;
    let seen = |corner: Vector| {
        let local: Vector =
            std::array::from_fn(|axis| dot(axes[axis], corner) + view.translation[axis]);
        let scale = view.focal_length_px / local[2];
        [local[0] * scale + half, local[1] * scale + half, local[2]]
    };
    let mut depths = vec![f64::INFINITY; SIDE * SIDE];
    let mut pixels: Vec<u8> = BACKGROUND.repeat(SIDE * SIDE);
    for triangle in triangles {
        let own = triangle.map(|corner| corners[corner as usize]);
        let normal = cross(minus(own[1], own[0]), minus(own[2], own[0]));
        let length = dot(normal, normal).sqrt();
        let [a, b, c] = own.map(seen);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if length <= 0.0 || area == 0.0 {
            continue;
        }
        // Light from the camera, so that every side that is seen is lit by how squarely it faces the viewer.
        let light = 60.0 + 160.0 * (dot(normal, axes[2]) / length).abs();
        let span = |axis: usize| {
            let own = [a[axis], b[axis], c[axis]];
            let first = own.iter().copied().fold(f64::INFINITY, f64::min);
            let last = own.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let inside = |place: f64| place.clamp(0.0, SIDE as f64) as usize;
            inside(first.floor())..inside(last.ceil())
        };
        for y in span(1) {
            for x in span(0) {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let share = |p: Vector, q: Vector| {
                    ((q[0] - p[0]) * (py - p[1]) - (q[1] - p[1]) * (px - p[0])) / area
                };
                let shares = [share(b, c), share(c, a), share(a, b)];
                if shares.iter().any(|share| *share < 0.0) {
                    continue;
                }
                // The inverse of the depth is what runs evenly over a picture.
                let near = 1.0 / (shares[0] / a[2] + shares[1] / b[2] + shares[2] / c[2]);
                let at = y * SIDE + x;
                if near < depths[at] {
                    depths[at] = near;
                    pixels[at * 3..at * 3 + 3].fill(light as u8);
                }
            }
        }
    }
    Some(Picture {
        view,
        depths,
        pixels,
    })
}

impl Picture {
    /// The place of the object that shows at a place of the picture, which is given as shares of its sides.
    fn point(&self, place: [f64; 2]) -> Result<Vector, String> {
        let pixel = place.map(|share| (share * SIDE as f64).floor());
        if !pixel.iter().all(|at| (0.0..SIDE as f64).contains(at)) {
            return Err("pick both ends inside the picture".to_owned());
        }
        let depth = self.depths[pixel[1] as usize * SIDE + pixel[0] as usize];
        if !depth.is_finite() {
            return Err("pick both ends on the object".to_owned());
        }
        let half = SIDE as f64 / 2.0;
        let local = [0, 1].map(|axis| {
            (place[axis] * SIDE as f64 - half) * depth / self.view.focal_length_px
                - self.view.translation[axis]
        });
        let local = [local[0], local[1], depth - self.view.translation[2]];
        // The rows of a rotation are the axes of the view.
        Ok(std::array::from_fn(|axis| {
            (0..3)
                .map(|row| self.view.rotation[row][axis] * local[row])
                .sum()
        }))
    }
}

impl Session {
    async fn picture(&self, view: usize) -> Result<Picture, String> {
        let axes = VIEWS.get(view).ok_or("there is no such view")?;
        let manifest = self.job().manifest();
        let record = manifest.stages.get(&StageKind::Solidification);
        let Some(StageOutput::Solidification(output)) = record.map(|record| &record.output) else {
            return Err("the job has no solid to measure yet".to_owned());
        };
        let mesh: Mesh = self.artefact(output.solid.address()).await?;
        let positions = self.read(mesh.positions.address).await?;
        let triangles = self.read(mesh.triangles.address).await?;
        let numbers: Vec<f64> = positions
            .as_chunks::<8>()
            .0
            .iter()
            .map(|bytes| f64::from_le_bytes(*bytes))
            .collect();
        let indices: Vec<u32> = triangles
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .collect();
        drawn(
            numbers.as_chunks::<3>().0,
            indices.as_chunks::<3>().0,
            *axes,
        )
        .ok_or_else(|| "the solid has no size".to_owned())
    }

    /// A picture of the solid as a BMP file, from the front, the side, or above, by its number from 0.
    ///
    /// # Errors
    /// Returns that the job has no solid yet or that there is no such view.
    pub async fn object(&self, view: usize) -> Result<Vec<u8>, String> {
        let picture = self.picture(view).await?;
        let side = SIDE as u32;
        Ok(bitmap([side, side], |x, y| {
            let at = (y as usize * SIDE + x as usize) * 3;
            [0, 1, 2].map(|channel| picture.pixels[at + channel])
        }))
    }

    /// Sets the scale by a length in millimetres between two places of a picture, which are given as shares of its sides, and runs the job on.
    ///
    /// # Errors
    /// Returns that a place is not on the object, or why the job could not go on. A length that calibration refuses is a diagnostic of the job.
    pub async fn measure(
        &self,
        view: usize,
        places: [[f64; 2]; 2],
        millimetres: f64,
    ) -> Result<Status, String> {
        let picture = self.picture(view).await?;
        let signal = CalibrationSignal {
            reading: SignalReading::Measurement {
                millimetres,
                endpoints: MeasurementEndpoints::Object {
                    points: [picture.point(places[0])?, picture.point(places[1])?],
                    view: picture.view,
                },
            },
        };
        let bytes = encode(&signal).map_err(|error| error.to_string())?;
        let stored = self.orchestrator.add_input(&self.job(), &bytes).await;
        let stored = stored.map_err(|error| error.to_string())?;
        let picked = [core_contracts::artefact::ArtefactRef::new(stored)];
        let job = self.job();
        let set = self.orchestrator.set_signals(&job, &[], &picked);
        set.await.map_err(|error| error.to_string())?;
        let ran = self.orchestrator.run(&self.job()).await;
        ran.map_err(|error| error.to_string())?;
        self.told().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box of 40 by 20 by 10 whose lowest corner is the origin.
    fn cuboid() -> (Vec<Vector>, Vec<[u32; 3]>) {
        let corner = |at: u32| {
            [
                f64::from(at & 1) * 40.0,
                f64::from(at >> 1 & 1) * 20.0,
                f64::from(at >> 2) * 10.0,
            ]
        };
        let sides = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let halves = |[a, b, c, d]: [u32; 4]| [[a, b, c], [a, c, d]];
        let triangles = sides.into_iter().flat_map(halves).collect();
        ((0..8).map(corner).collect(), triangles)
    }

    #[test]
    fn a_length_between_two_picked_places_is_that_of_the_object() {
        let (corners, triangles) = cuboid();
        for (axes, wide) in VIEWS.into_iter().zip([40.0, 20.0, 40.0]) {
            let picture = drawn(&corners, &triangles, axes).unwrap();
            // The first and the last pixel of the middle row that show the object.
            let row = &picture.depths[SIDE / 2 * SIDE..][..SIDE];
            let first = row.iter().position(|depth| depth.is_finite()).unwrap();
            let last = row.iter().rposition(|depth| depth.is_finite()).unwrap();
            let place = |at: usize| [(at as f64 + 0.5) / SIDE as f64, 0.5];
            let ends = [first, last].map(|at| picture.point(place(at)).unwrap());
            let apart = minus(ends[1], ends[0]);
            let length = dot(apart, apart).sqrt();
            assert!(
                (length - wide).abs() < 0.2,
                "{length} where {wide} is right"
            );
            // Calibration takes no length that spans fewer pixels than its fixtures did.
            assert!(last - first > 600, "{} pixels", last - first);
            assert!(picture.point([0.001, 0.001]).is_err());
        }
    }
}
