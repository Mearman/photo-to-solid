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

/// Runs a part to the end and gives it the scale of its own width.
fn made(given: &Given, millimetres: f64) -> Bench {
    let bench = Bench::new(&Setup::new());
    bench.submit(given);
    bench.run();
    if bench.has(StageKind::Reconstruction) && bench.exported().is_none() {
        bench.pick(&[picked(width(&bench), millimetres)]);
    }
    bench
}

const SQUARELY: &str = "Take one squarely over the part";

pub fn single_view_parametric() {
    extrusion_depth();
    rectified_by_corners();
    rectified_by_target();
    let straight = |at: [f64; 3], film| above(at, 300.0, film, SIZE);
    let thick = plate(30.0);
    let shot = |solid: &Solid, camera, film| [photograph("thick", solid, camera, SIZE, film)];

    // A thick part that is solid and centred shows no side wall in a photograph from squarely above.
    let given = Given::parametric(
        &shot(&thick, straight([0.0; 3], 100), Some(100)),
        Some(30.0),
    );
    let bench = made(&given, 60.0);
    let sides = bench.sides();
    assert!(
        near(sides[0], 60.0, 0.01) && near(sides[1], 40.0, 0.01),
        "{sides:?}"
    );
    assert!(near(sides[2], 30.0, 1e-3), "{sides:?}");

    // Off the axis, or with a hole off the axis, it shows some.
    let holed = without(plate(30.0), rod(2, [18.0, 8.0, 0.0], 6.0));
    let refused = [
        Given::parametric(
            &shot(&thick, straight([45.0, 0.0, 0.0], 70), Some(70)),
            Some(30.0),
        ),
        Given::parametric(
            &shot(&holed, straight([0.0; 3], 100), Some(100)),
            Some(30.0),
        ),
    ];
    for given in &refused {
        let bench = made(given, 60.0);
        assert!(bench.exported().is_none());
        assert_eq!(
            bench.job.manifest().state,
            JobState::Failed,
            "{} {:?}",
            bench.failure(),
            bench
                .has(StageKind::Solidification)
                .then(|| bench.solidified().calibration.map(|own| bench.read(own)))
        );
        assert!(bench.failure().contains(SQUARELY), "{}", bench.failure());
    }
    // Without lens metadata nobody can tell, so the photograph is used with a notice.
    let blind = Given::parametric(
        &shot(&thick, straight([45.0, 0.0, 0.0], 70), None),
        Some(30.0),
    );
    let bench = made(&blind, 60.0);
    assert!(bench.exported().is_some(), "{}", bench.failure());
    let notices = bench.route_report().notices;
    assert!(
        notices
            .iter()
            .any(|notice| notice == cad_ir::parts::AS_TAKEN),
        "{notices:?}"
    );

    // A thick part in a tilted photograph is refused with marked corners once a measurement gives the scale.
    let camera = towards([90.0, -160.0, 260.0], [0.0; 3], 60, SIZE);
    let corners = [[-30.0, 20.0], [30.0, 20.0], [30.0, -20.0], [-30.0, -20.0]];
    let mut given = Given::parametric(&shot(&thick, camera, Some(60)), Some(30.0));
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
    assert!(bench.has(StageKind::Reconstruction), "{}", bench.failure());
    bench.pick(&[picked(width(&bench), 60.0)]);
    assert!(bench.failure().contains(SQUARELY), "{}", bench.failure());
    assert!(bench.exported().is_none());

    // So is one beside a level target, whether the lens is stated or found from the target, which has to be large for that.
    let size = [2000, 1500];
    let camera = towards([60.0, -200.0, 170.0], [30.0, 0.0, 0.0], 40, size);
    let corners = [[40.0, 50.0], [140.0, 50.0], [140.0, -50.0], [40.0, -50.0]];
    let corners = corners.map(|[x, y]| camera.project(&[x, y, 0.0]).unwrap());
    for film in [Some(40), None] {
        let photos = [photograph("beside a target", &thick, camera, size, film)];
        let mut given = Given::parametric(&photos, Some(30.0));
        given.signals = vec![target(corners, 100.0)];
        given.choices.target_is_level = true;
        let bench = Bench::new(&Setup::new());
        bench.submit(&given);
        bench.run();
        assert!(
            bench.calibration().scale().is_some(),
            "{film:?} {corners:?} {:?}",
            bench.calibration()
        );
        assert_eq!(bench.job.manifest().state, JobState::Failed);
        assert!(
            bench.failure().contains(SQUARELY),
            "{film:?}: {}",
            bench.failure()
        );
    }
}

/// The set of a block of 60 by 40 by 20 from its first sides, with the axes in `assigned`.
fn block_from(count: usize, assigned: &[usize], depth: Option<f64>) -> Given {
    let (photos, axes) = crate::jobs::sided(&cuboid([0.0; 3], [60.0, 40.0, 20.0]), count);
    let mut given = Given::parametric(&photos, depth);
    given.choices.axes = assigned.iter().map(|at| axes[*at]).collect();
    given
}

pub fn multi_view_parametric() {
    use core_contracts::names::ViewStatus::{Checked, Conditioned, Unused};
    let statuses = |bench: &Bench| -> Vec<_> {
        let views = bench.route_report().views;
        views.iter().map(|used| used.status).collect()
    };
    // Assigned axes.
    let bench = made(&block_from(3, &[0, 1, 2], None), 60.0);
    let sides = bench.sides();
    assert!(
        near(sides[0], 60.0, 0.005) && near(sides[1], 40.0, 0.005),
        "{sides:?}"
    );
    assert!(near(sides[2], 20.0, 0.01), "{sides:?}");
    assert_eq!(statuses(&bench), [Conditioned; 3]);

    // Neither poses nor axes, and front and back alone, leave the primary view, which asks for the depth.
    let cases: [(Given, &[_]); 2] = [
        (block_from(3, &[], None), &[Unused, Conditioned, Unused]),
        (block_from(4, &[0, 3], None), &[]),
    ];
    for (given, expected) in cases {
        let bench = Bench::new(&Setup::new());
        bench.submit(&given);
        assert_eq!(bench.run(), JobState::AwaitingChoice);
        assert_eq!(bench.offers(), [Offer::Answer(Question::ExtrusionDepth)]);
        assert!(bench.exported().is_none());
        let mut choices = bench.choices();
        choices.extrusion_depth = Some(20.0);
        bench.choose(&choices);
        let own = statuses(&bench);
        assert_eq!(
            own.iter().filter(|status| **status == Conditioned).count(),
            1
        );
        if expected.is_empty() {
            assert_eq!(
                own.iter().filter(|status| **status == Checked).count(),
                1,
                "{own:?}"
            );
        } else {
            assert_eq!(own, expected);
        }
        let notices = bench.route_report().notices;
        assert!(
            notices[0].contains("made from one photo instead"),
            "{notices:?}"
        );
    }

    // Outlines that share an extent but not a shape: one from the side of a thinner block misses its own outline.
    let mut wrong = block_from(3, &[0, 1, 2], Some(20.0));
    let (other, _) = crate::jobs::sided(&ball([0.0; 3], 20.0), 3);
    wrong.photos[2] = other[2].clone();
    let bench = Bench::new(&Setup::new());
    bench.submit(&wrong);
    bench.view(StageKind::Reconstruction);
    let notices = bench.route_report().notices;
    assert!(
        notices[0].contains("does not fit") || notices[0].contains("do not intersect"),
        "{notices:?}"
    );

    // Cameras that registration finds.
    let cameras = measured_recon_ring();
    let set = crate::jobs::round(&crate::jobs::painted(), &cameras);
    let bench = Bench::new(&Setup::new());
    bench.submit(&Given::parametric(&set, Some(36.0)));
    bench.view(StageKind::Reconstruction);
    let report = bench.route_report();
    assert!(
        bench
            .told
            .lines
            .borrow()
            .iter()
            .any(|line| line.starts_with("registration placed 5 of 5")),
        "{report:?}"
    );
}

fn measured_recon_ring() -> Vec<measured_recon::camera::Camera> {
    crate::jobs::ring(5)
}
