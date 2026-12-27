//! Parametric jobs from one photograph and from several.

use std::rc::Rc;

use core_contracts::choices::{MarkedRectangle, Question};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ReconstructionModel, ReconstructionViews,
};
use core_contracts::names::ViewStatus::{Checked, Conditioned, Unused};
use core_contracts::names::{JobState, Route, StageKind};
use core_contracts::schema::{
    CalibrationSignal, CameraPose, CameraPoses, ImagePoint, SignalReading,
};
use core_contracts::stage::{ReconstructionOutput, StageContext, read_artefact, write_artefact};
use measured_recon::camera::Camera;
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

/// A thin plate from the side, with a target beside it that lies level with its face.
pub fn beside_a_target() -> Given {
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
    given
}

pub fn rectified_by_target() {
    let bench = Bench::new(&Setup::new());
    bench.submit(&beside_a_target());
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
    by_poses();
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

/// The contour route with camera poses that a set is given, whatever registration makes of it.
struct Posed {
    inner: Rc<dyn ReconstructionModel>,
    cameras: Vec<Option<Camera>>,
}

impl Component for Posed {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl ReconstructionModel for Posed {
    fn routes(&self) -> &[Route] {
        self.inner.routes()
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let mut poses = CameraPoses {
                views: Vec::new(),
                unregistered: Vec::new(),
            };
            for (image, camera) in views.images.iter().zip(&self.cameras) {
                let image = read_artefact(context, *image).await?.image;
                match camera {
                    Some(camera) => poses.views.push(CameraPose {
                        image,
                        rotation: camera.rotation,
                        translation: camera.translation,
                        focal_length_px: camera.focal,
                        principal_point: camera.centre,
                        reprojection_error_px: Some(0.1),
                    }),
                    None => poses.unregistered.push(image),
                }
            }
            let views = ReconstructionViews {
                poses: Some(write_artefact(context, &poses).await?),
                ..views.clone()
            };
            self.inner.reconstruct(context, &views, seed).await
        })
    }
}

/// Reconstructs a part where the photographs in `posed` have the cameras that took them.
fn posed(given: &Given, posed: &[usize]) -> Bench {
    let camera = |at: usize| posed.contains(&at).then(|| given.photos[at].camera);
    let cameras: Vec<_> = (0..given.photos.len()).map(camera).collect();
    let setup = Setup::new().reroute(move |routes| {
        let inner = Rc::clone(&routes.parametric[0]);
        routes.parametric = vec![Rc::new(Posed {
            inner,
            cameras: cameras.clone(),
        })];
    });
    let bench = Bench::new(&setup);
    bench.submit(given);
    bench.view(StageKind::Reconstruction);
    assert!(bench.has(StageKind::Reconstruction), "{}", bench.failure());
    bench
}

/// What a part is told when its outlines were not intersected.
fn from_one_photo(bench: &Bench) -> bool {
    let notices = bench.route_report().notices;
    notices
        .iter()
        .any(|notice| notice.contains("made from one photo instead"))
}

/// The routes that camera poses open and close.
fn by_poses() {
    let statuses = |bench: &Bench| -> Vec<_> {
        let views = bench.route_report().views;
        views.iter().map(|used| used.status).collect()
    };
    // Crossing cameras give the part where it stood, in the frame's own units, and a view with only an axis takes no part.
    let bench = posed(&block_from(4, &[2, 3], None), &[0, 1, 2]);
    assert!(!from_one_photo(&bench));
    // The third outline of a block lies in the two others' already, so it may cut nothing away.
    let own = statuses(&bench);
    assert_eq!((own[0], own[1], own[3]), (Conditioned, Conditioned, Unused));
    assert_ne!(own[2], Unused);
    let (ends, millimetres) = (width(&bench), 60.0);
    let long = measured_recon::linear::norm(&measured_recon::linear::subtract(&ends[0], &ends[1]));
    // The face nearest to the camera is 20 closer than the middle at 2400, on whose plane the outline is drawn, so it seems larger by that share.
    assert!(near(long, 60.0 * 2400.0 / 2380.0, 0.005), "{long}");
    let middle = [0, 1, 2].map(|axis| f64::midpoint(ends[0][axis], ends[1][axis]));
    assert!(middle[0].abs() < 0.3, "{middle:?}");
    bench.pick(&[picked(ends, millimetres)]);
    let mut sides = bench.sides();
    sides.sort_by(f64::total_cmp);
    assert!(
        near(sides[0], 20.0, 0.01) && near(sides[1], 40.0, 0.01) && near(sides[2], 60.0, 0.01),
        "{sides:?}"
    );

    // Where one camera alone is known, the axes count.
    let bench = posed(&block_from(3, &[0, 1, 2], None), &[0]);
    assert!(!from_one_photo(&bench));
    assert_eq!(statuses(&bench), [Conditioned; 3]);
    // Without axes, one known camera is no intersection.
    let bench = posed(&block_from(3, &[], Some(40.0)), &[0]);
    assert!(from_one_photo(&bench));

    // Neither are two cameras that look along one line. How far away the part stands is then unknown, so the back is not held against it, whether a scale is known or not.
    let bench = posed(&front_and_back([58.0, 38.0, 20.0], false), &[0, 1]);
    assert!(from_one_photo(&bench));
    let beside = |bench: &Bench| {
        let report = bench.route_report();
        let [front, back] = &report.views[..] else {
            panic!("{report:?}");
        };
        assert_eq!(front.status, Conditioned, "{report:?}");
        (back.status, back.diagnostic.clone().unwrap_or_default())
    };
    let (status, told) = beside(&bench);
    assert!(
        status == Unused && told.contains("not known where"),
        "{told}"
    );
    bench.pick(&[picked(width(&bench), 60.0)]);
    bench.view(StageKind::Reconstruction);
    assert_eq!(beside(&bench), (status, told));

    // Crossing cameras whose outlines contradict each other leave one photo, whose entered depth is not to scale at first, so nothing is held against it before.
    // The fourth photo has no camera, so a scale would not help it, and it is told what does.
    let mut torn = block_from(4, &[], Some(40.0));
    let (other, _) = crate::jobs::sided(&cuboid([0.0; 3], [60.0, 40.0, 30.0]), 3);
    torn.photos[2] = other[2].clone();
    let bench = posed(&torn, &[0, 1, 2]);
    assert!(from_one_photo(&bench));
    let told = |bench: &Bench, reason: &str| {
        let views = bench.route_report().views.into_iter();
        let told = views.filter_map(|used| used.diagnostic);
        told.filter(|told| told.contains(reason)).count()
    };
    let [waiting, unplaced] = ["once a scale is known", "Assign an axis to it"];
    assert_eq!((told(&bench, waiting), told(&bench, unplaced)), (2, 1));
    bench.pick(&[picked(width(&bench), 60.0)]);
    bench.view(StageKind::Reconstruction);
    assert_eq!((told(&bench, waiting), told(&bench, unplaced)), (0, 1));

    // A printed target in the photograph fixes the place, and the back is held against the part for its size and for its outline. Either alone contradicts it.
    let told = |block: [f64; 3]| {
        let bench = posed(&front_and_back(block, true), &[0, 1]);
        assert!(from_one_photo(&bench));
        beside(&bench)
    };
    assert_eq!(told([60.0, 40.0, 20.0]), (Checked, String::new()));
    let (_, smaller) = told([57.0, 38.0, 20.0]);
    assert!(
        smaller.contains("the object appears") && !smaller.contains("overlap by only"),
        "{smaller}"
    );
    let (_, other) = told([48.0, 49.4, 20.0]);
    assert!(
        other.contains("overlap by only") && !other.contains("the object appears"),
        "{other}"
    );
}

/// A block of 60 by 40 by 20 from the front, and `behind` in its place from the back, with a printed target in the front photograph if `targeted`.
fn front_and_back(behind: [f64; 3], targeted: bool) -> Given {
    use crate::jobs::{FAR_FILM, SMALL, along};
    // Without a target, the back camera is turned by less than the angle at which two directions cross, so that a middle can be computed but not trusted.
    let tilt = if targeted { 0.0 } else { 2.0_f64.to_radians() };
    let cameras = [
        along([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        along(
            [0.0, tilt.sin(), -tilt.cos()],
            [0.0, tilt.cos(), tilt.sin()],
        ),
    ];
    let taken = |name: &str, block, camera| {
        let solid = cuboid([0.0; 3], block);
        photograph(name, &solid, camera, SMALL, Some(FAR_FILM))
    };
    let photos = [
        taken("the front", [60.0, 40.0, 20.0], cameras[0]),
        taken("the back", behind, cameras[1]),
    ];
    let mut given = Given::parametric(&photos, Some(20.0));
    if targeted {
        let corners = [[-20.0, 20.0], [20.0, 20.0], [20.0, -20.0], [-20.0, -20.0]];
        let corners = corners.map(|[x, y]| cameras[0].project(&[x, y, 0.0]).unwrap());
        given.signals = vec![target(corners, 40.0)];
    }
    given
}

fn measured_recon_ring() -> Vec<measured_recon::camera::Camera> {
    crate::jobs::ring(5)
}
