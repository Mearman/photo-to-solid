//! Parametric jobs from one photograph and from several.

use core_contracts::choices::{MarkedRectangle, Question};
use core_contracts::names::{JobState, StageKind};
use core_contracts::schema::{CalibrationSignal, ImagePoint, SignalReading};
use orchestrator::supervisor::Offer;

use crate::bench::*;

const SIZE: [usize; 2] = [640, 480];

/// A plate of 60 by 40 with a depth, whose face lies in the plane where the third coordinate is zero.
fn plate(depth: f64) -> Solid {
    cuboid([0.0, 0.0, -depth / 2.0], [60.0, 40.0, depth])
}

/// The width of the part's face as the reconstruction draws it, by which a user measures it.
pub fn width(bench: &Bench) -> [[f64; 3]; 2] {
    let output = bench.reconstructed();
    let part = match (output.shape, output.part) {
        (core_contracts::stage::ReconstructedShape::Parametric(part), _) | (_, Some(part)) => part,
        _ => panic!("no part"),
    };
    let part = bench.read(part);
    let core_contracts::schema::FeatureOperation::Extrusion { sketch, .. } =
        &part.features[0].operation
    else {
        panic!("no extrusion");
    };
    let core_contracts::schema::SketchLoop::Path { start, curves } = &sketch.outer else {
        panic!("no path");
    };
    let mut points = vec![*start];
    for curve in curves {
        if let core_contracts::schema::SketchCurve::Line { to } = curve {
            points.push(*to);
        }
    }
    let low = points
        .iter()
        .map(|point| point[0])
        .fold(f64::INFINITY, f64::min);
    let high = points
        .iter()
        .map(|point| point[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let middle = points.iter().map(|point| point[1]).sum::<f64>() / points.len() as f64;
    let normal = sketch.normal;
    let x = sketch.x_axis;
    let y = measured_recon::linear::cross(&normal, &x);
    [low, high].map(|across| {
        std::array::from_fn(|axis| sketch.origin[axis] + x[axis] * across + y[axis] * middle)
    })
}

pub fn extrusion_depth() {
    let camera = above([0.0; 3], 300.0, 100, SIZE);
    let photos = [photograph("plate", &plate(4.0), camera, SIZE, Some(100))];
    let bench = Bench::new(&Setup::new());
    bench.submit(&Given::parametric(&photos, None));
    assert_eq!(bench.run(), JobState::AwaitingChoice);
    assert!(!bench.has(StageKind::Reconstruction) && bench.exported().is_none());
    assert!(bench.failure().contains("depth"), "{}", bench.failure());
    assert_eq!(bench.offers(), [Offer::Answer(Question::ExtrusionDepth)]);

    let mut choices = bench.choices();
    choices.extrusion_depth = Some(4.0);
    bench.choose(&choices);
    assert!(bench.exported().is_none(), "exported without a scale");
    assert_eq!(
        bench.pick(&[picked(width(&bench), 60.0)]),
        JobState::Completed,
        "{}",
        bench.failure()
    );
    let sides = bench.sides();
    println!("{sides:?}");
    assert!(
        near(sides[0], 60.0, 0.01) && near(sides[1], 40.0, 0.01),
        "{sides:?}"
    );
    assert!(near(sides[2], 4.0, 0.001), "{sides:?}");
    let (_, sidecar) = bench.exported().unwrap();
    assert!(sidecar.regions.iter().all(|region| {
        region.tag == core_contracts::names::ProvenanceTag::Inferred || region.faces == 0
    }));
}

pub fn rectified_by_corners() {
    // A thin plate that is seen at a slant, with the corners of its own face marked.
    let camera = towards([90.0, -160.0, 260.0], [0.0; 3], 60, SIZE);
    let photos = [photograph("slanted", &plate(0.4), camera, SIZE, Some(60))];
    let corners = [[-30.0, 20.0], [30.0, 20.0], [30.0, -20.0], [-30.0, -20.0]];
    let mut given = Given::parametric(&photos, Some(0.4));
    given.choices.rectangle = Some(MarkedRectangle {
        corners: corners.map(|[x, y]| ImagePoint {
            image: photo(0),
            position: camera.project(&[x, y, 0.0]).unwrap(),
        }),
        side_ratio: 1.5,
    });
    let bench = Bench::new(&Setup::new());
    bench.submit(&given);
    bench.run();
    assert_eq!(
        bench.pick(&[picked(width(&bench), 60.0)]),
        JobState::Completed,
        "{}",
        bench.failure()
    );
    let sides = bench.sides();
    assert!(
        near(sides[0], 60.0, 0.01) && near(sides[1], 40.0, 0.015),
        "{sides:?}"
    );
    let notices = bench.route_report().notices;
    assert!(
        !notices
            .iter()
            .any(|notice| notice == cad_ir::parts::AS_TAKEN)
    );
}

fn target(corners: [[f64; 2]; 4], side: f64) -> CalibrationSignal {
    CalibrationSignal {
        reading: SignalReading::Target {
            family: "DICT_6X6_250".to_owned(),
            identifier: 7,
            side_millimetres: side,
            corners: corners.map(|position| ImagePoint {
                image: photo(0),
                position,
            }),
            contrast: 0.9,
            bow_px: 0.0,
        },
    }
}

pub fn rectified_by_target() {
    let camera = towards([120.0, -200.0, 260.0], [20.0, 0.0, 0.0], 60, SIZE);
    let photos = [photograph(
        "beside a target",
        &plate(0.4),
        camera,
        SIZE,
        Some(60),
    )];
    let corners = [[40.0, 20.0], [80.0, 20.0], [80.0, -20.0], [40.0, -20.0]];
    let corners = corners.map(|[x, y]| camera.project(&[x, y, 0.0]).unwrap());
    let mut given = Given::parametric(&photos, Some(0.4));
    given.signals = vec![target(corners, 40.0)];
    let bench = Bench::new(&Setup::new());
    bench.submit(&given);
    bench.run();
    // Without the user's word the target sets neither plane nor scale.
    assert!(bench.exported().is_none());
    assert!(
        bench.calibration().scale().is_none(),
        "{:?}",
        bench.calibration()
    );
    let mut choices = bench.choices();
    choices.target_is_level = true;
    let state = bench.choose(&choices);
    assert_eq!(state, JobState::Completed, "{}", bench.failure());
    let sides = bench.sides();
    assert!(
        near(sides[0], 60.0, 0.015) && near(sides[1], 40.0, 0.015),
        "{sides:?}"
    );
    assert!(near(sides[2], 0.4, 0.001), "{sides:?}");
}
