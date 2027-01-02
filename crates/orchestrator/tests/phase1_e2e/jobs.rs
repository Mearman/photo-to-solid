//! One job for each route and mode, with what is known of its object.

use std::rc::Rc;

use core_contracts::choices::ViewAxis;
use core_contracts::names::{JobMode, JobState, Route};
use core_contracts::stage::ReconstructedShape;
use measured_recon::camera::Camera;
use measured_recon::linear::Vector;
use recon_testkit::scene::{around, block};
use recon_testkit::weight_free::{self, Form};

use crate::bench::*;

/// The size of the photographs of sets.
pub const SMALL: [usize; 2] = [320, 240];
/// Their focal length in 35 mm film.
pub const FILM: u16 = 60;

/// A painted block with a ball that bulges out of its top.
pub fn painted() -> Solid {
    Rc::new(block)
}

/// Photographs of a solid from cameras on a circle around it.
pub fn round(solid: &Solid, cameras: &[Camera]) -> Vec<Photo> {
    let shots = cameras.iter().enumerate();
    shots
        .map(|(at, camera)| photograph(&format!("photo {at}"), solid, *camera, SMALL, Some(FILM)))
        .collect()
}

/// Cameras that a small set is registered from.
pub fn ring(count: usize) -> Vec<Camera> {
    around(count, 13.0, 28.0, 210.0, focal(FILM, SMALL), SMALL)
}

/// One lone photograph of the block.
pub fn lone() -> Vec<Photo> {
    round(&painted(), &ring(1))
}

/// A lighting stack of a relief.
pub fn stack() -> Vec<Photo> {
    let stack = weight_free::stack(Form::Raised, &weight_free::apart(4));
    let size = [stack.width, stack.height];
    stack
        .photos
        .iter()
        .enumerate()
        .map(|(at, photo)| {
            // Black is kept for what lies outside the relief.
            let pixels: Vec<u8> = photo
                .iter()
                .zip(&stack.mask)
                .flat_map(|(value, inside)| {
                    let grey = if *inside { stored(*value) } else { 0 };
                    [grey; 3]
                })
                .collect();
            Photo {
                name: format!("light {at}"),
                file: png(&pixels, size, None),
                camera: ring(1)[0],
                size,
            }
        })
        .collect()
}

fn stored(value: f32) -> u8 {
    // The brightness is linear, and a file holds it as a screen shows it.
    let shown = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (shown * 255.0).round().clamp(0.0, 255.0) as u8
}

/// A far camera that looks along an axis of the object, which is what a prism takes for granted.
pub fn along(towards: Vector, up: Vector) -> Camera {
    let film = 900;
    let down = up.map(|part| -part);
    let ahead = towards.map(|part| -part);
    let right = measured_recon::linear::cross(&down, &ahead);
    Camera {
        rotation: [right, down, ahead],
        translation: [0.0, 0.0, 2400.0],
        focal: focal(film, SMALL),
        centre: SMALL.map(|side| side as f64 / 2.0),
    }
}

/// The far camera's focal length in 35 mm film.
pub const FAR_FILM: u16 = 900;

/// The four sides from which a set with assigned axes was taken: the front, the top, the right, and the back.
pub const SIDES: [(Vector, Vector); 4] = [
    ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
];

/// Photographs of a solid along the first axes of [`SIDES`], with the axes that a user assigns to them.
pub fn sided(solid: &Solid, count: usize) -> (Vec<Photo>, Vec<ViewAxis>) {
    let sides = SIDES.iter().take(count).enumerate();
    sides
        .map(|(at, (towards, up))| {
            let camera = along(*towards, *up);
            let name = format!("side {at}");
            let taken = photograph(&name, solid, camera, SMALL, Some(FAR_FILM));
            let axis = ViewAxis {
                image: photo(at as u8),
                towards: *towards,
                up: *up,
            };
            (taken, axis)
        })
        .unzip()
}

/// Which pixels of a photograph show a solid that is nearer to the camera than another one.
pub fn region(photo: &Photo, solid: &Solid, other: &Solid) -> Rc<Vec<u8>> {
    let alone = |solid: &Solid| depths(solid, &photo.camera, photo.size);
    let (own, other) = (alone(solid), alone(other));
    let marked = own.iter().zip(&other).map(|(own, other)| {
        if own.is_finite() && own <= other {
            255
        } else {
            0
        }
    });
    Rc::new(marked.collect())
}

/// One job with the way to run it to its end.
pub struct Job {
    pub name: &'static str,
    pub given: Given,
    pub setup: Setup,
    /// The route that runs, or `None` for a part.
    pub route: Option<Route>,
    /// The mode.
    pub mode: JobMode,
    /// The thresholds that its setup changes.
    pub changes: Vec<(&'static str, f64)>,
}

/// Every route in the modes that reach it.
pub fn all() -> Vec<Job> {
    let job = |name, given: Given, changes: &[(&'static str, f64)], route| Job {
        changes: changes.to_vec(),
        name,
        mode: given.mode.unwrap(),
        given,
        setup: Setup::with(changes),
        route,
    };
    let set = round(&painted(), &ring(5));
    let (sides, axes) = sided(&cuboid([0.0; 3], [60.0, 40.0, 20.0]), 4);
    let mut from_axes = Given::parametric(&sides, None);
    from_axes.choices.axes = axes;
    let plate = [photograph(
        "plate",
        &cuboid([0.0, 0.0, -2.0], [60.0, 40.0, 4.0]),
        above([0.0; 3], 300.0, 60, SMALL),
        SMALL,
        Some(60),
    )];
    vec![
        job(
            "one photo",
            Given::organic(&lone()),
            &[],
            Some(Route::SingleImage),
        ),
        job(
            "carved",
            Given::organic(&set),
            &[("hull_spread_min", 40.0)],
            Some(Route::SparseView),
        ),
        job(
            "generated",
            Given::organic(&set[..3]),
            &[],
            Some(Route::SparseView),
        ),
        job(
            "measured",
            Given::organic(&set),
            &[
                ("dense_views_min", 5.0),
                ("dense_spread_min", 40.0),
                ("dense_overlap_min", 0.3),
            ],
            Some(Route::Measured),
        ),
        job(
            "relief",
            Given::organic(&stack()).by(Route::Relief),
            &[],
            Some(Route::Relief),
        ),
        job(
            "part of one photo",
            Given::parametric(&plate, Some(4.0)),
            &[],
            None,
        ),
        job("part of four photos", from_axes, &[], None),
        hybrid(1),
        hybrid(4),
    ]
}

/// The organic ball of the hybrid object, and its parametric plate.
pub fn halves() -> (Solid, Solid) {
    (
        ball([0.0, 0.0, 22.0], 16.0),
        cuboid([0.0, 0.0, 0.0], [60.0, 40.0, 20.0]),
    )
}

/// A plate with a ball on it, of which the plate is marked as parametric.
pub fn hybrid(count: usize) -> Job {
    let (organic, part) = halves();
    let (photos, axes) = sided(&both(Rc::clone(&organic), Rc::clone(&part)), count);
    let mut given = Given {
        mode: Some(JobMode::Hybrid),
        ..Given::organic(&photos)
    };
    given.choices.axes = axes;
    given.choices.extrusion_depth = Some(40.0);
    given.regions = photos
        .iter()
        .enumerate()
        .map(|(at, taken)| (at, region(taken, &part, &organic)))
        .collect();
    Job {
        name: if count == 1 {
            "hybrid of one photo"
        } else {
            "hybrid of four photos"
        },
        route: Some(if count == 1 {
            Route::SingleImage
        } else {
            Route::SparseView
        }),
        mode: JobMode::Hybrid,
        given,
        setup: Setup::new(),
        changes: Vec::new(),
    }
}

impl Job {
    /// Runs the job, answers what it asks, and gives it a scale by a measurement on the object.
    pub fn finished(&self) -> Bench {
        let bench = Bench::new(&self.setup);
        bench.submit(&self.given);
        let mut state = bench.run();
        if state == JobState::AwaitingChoice {
            let mut choices = bench.choices();
            choices.relief_shape = Some(0);
            state = bench.choose(&choices);
        }
        assert!(
            bench.has(core_contracts::names::StageKind::Reconstruction),
            "{}: {state}: {}",
            self.name,
            bench.failure()
        );
        if bench.exported().is_none() {
            let (ends, length) = self.measure(&bench);
            state = bench.pick(&[picked(ends, length)]);
        }
        assert_eq!(
            state,
            JobState::Completed,
            "{}: {}",
            self.name,
            bench.failure()
        );
        bench
    }

    /// Two opposite places of the object as it was made, and the millimetres that a user measures between them.
    pub fn measure(&self, bench: &Bench) -> ([Vector; 2], f64) {
        if self.mode != JobMode::Organic {
            return (crate::parametric::width(bench), 60.0);
        }
        let output = bench.reconstructed();
        let placement = output.placement.map(|placement| bench.read(placement));
        let solid = bench.solidified();
        let mesh = bench.read(solid.solid);
        let bytes = bench.bytes(mesh.positions.address);
        let corners = bytes.as_chunks::<24>().0.iter().map(|corner| {
            let part =
                |at: usize| f64::from_le_bytes(corner[at * 8..at * 8 + 8].try_into().unwrap());
            [part(0), part(1), part(2)]
        });
        // The solid lies as it was made, but for a shift to the plate, and so does its longest side.
        let mut sides = [0.0_f64; 3];
        for corner in corners {
            for axis in 0..3 {
                sides[axis] = sides[axis].max(corner[axis]);
            }
        }
        let axis = (0..3)
            .max_by(|a, b| sides[*a].total_cmp(&sides[*b]))
            .unwrap();
        let mut ends = [[0.0; 3]; 2];
        ends[1][axis] = sides[axis];
        let _ = placement;
        (ends, 60.0)
    }
}

/// Whether a shape is a field or a relief, and not a part.
pub fn is_organic(shape: ReconstructedShape) -> bool {
    !matches!(shape, ReconstructedShape::Parametric(_))
}
