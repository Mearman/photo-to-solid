//! Small sets of photographs: when they are carved, when one of them is generated from, and what becomes of the others.

use std::cell::RefCell;
use std::rc::Rc;

use core_contracts::names::{StageKind, ViewStatus};
use core_contracts::stage::ReconstructedShape;

use crate::bench::*;
use crate::jobs::*;

fn reconstructed(photos: &[Photo], changes: &[(&str, f64)]) -> Bench {
    let bench = Bench::new(&Setup::with(changes));
    bench.submit(&Given::organic(photos));
    bench.view(StageKind::Reconstruction);
    assert!(bench.has(StageKind::Reconstruction), "{}", bench.failure());
    bench
}

fn field(bench: &Bench) -> core_contracts::artefact::ContentAddress {
    let ReconstructedShape::SignedDistance(field) = bench.reconstructed().shape else {
        panic!("no field");
    };
    field.address()
}

/// How many views disagree with the solid by their size, and how many by their outline.
fn mismatches(bench: &Bench) -> [usize; 2] {
    let views = bench.route_report().views;
    ["than the solid would", "overlap by only"].map(|text| {
        let told = views.iter().filter_map(|used| used.diagnostic.as_ref());
        told.filter(|own| own.contains(text)).count()
    })
}

pub fn small_set_rules() {
    let set = round(&painted(), &ring(5));
    let wide = ("hull_spread_min", 40.0);
    let carved = |photos: &[Photo], changes: &[(&str, f64)]| {
        let report = reconstructed(photos, changes).route_report();
        report.components == ["silhouette-carving"]
    };
    std::thread::scope(|scope| {
        let (set, carved) = (&set, &carved);
        // Each threshold of eligibility, on both sides.
        scope.spawn(move || assert!(carved(set, &[wide])));
        scope.spawn(move || assert!(!carved(set, &[])));
        scope.spawn(move || assert!(carved(&set[..4], &[("hull_spread_min", 30.0)])));
        scope.spawn(move || assert!(!carved(&set[..3], &[("hull_spread_min", 20.0)])));
        scope.spawn(move || {
            assert!(carved(
                &set[..3],
                &[("hull_spread_min", 20.0), ("hull_views_min", 3.0)]
            ))
        });
        scope.spawn(move || assert!(!carved(set, &[wide, ("hull_reprojection_max", 0.05)])));
        scope.spawn(move || {
            // One photograph in which the object runs off the edge.
            let mut cameras = ring(5);
            cameras[4].centre[0] -= 70.0;
            let cut = round(&painted(), &cameras);
            assert!(!carved(&cut, &[wide]));
        });
        scope.spawn(move || {
            let bench = reconstructed(set, &[wide]);
            let told = bench.route_report().notices;
            assert!(
                told.iter()
                    .any(|notice| notice == measured_recon::components::FILLED),
                "{told:?}"
            );
            // The same photographs give the same solid again.
            assert_eq!(field(&bench), field(&reconstructed(set, &[wide])));
        });
        scope.spawn(move || {
            // An inflated outline fits its own view and contradicts those from the side.
            let bench = reconstructed(&set[..3], &[]);
            let [sizes, outlines] = mismatches(&bench);
            assert!(sizes > 0 && outlines > 0);
            let output = bench.reconstructed();
            assert!(output.placement.is_some() && output.poses.is_some());
            let statuses: Vec<_> = bench
                .route_report()
                .views
                .iter()
                .map(|used| used.status)
                .collect();
            assert_eq!(
                statuses
                    .iter()
                    .filter(|own| **own == ViewStatus::Checked)
                    .count(),
                2
            );
            assert_eq!(
                mismatches(&reconstructed(&set[..3], &[("scale_conflict_max", 0.5)]))[0],
                0
            );
            assert_eq!(
                mismatches(&reconstructed(&set[..3], &[("secondary_iou_min", 0.3)]))[1],
                0
            );
        });
        scope.spawn(move || {
            // The middle of a generated solid stands as deep as the points that registration found on the object.
            let bench = reconstructed(&set[..3], &[]);
            let output = bench.reconstructed();
            let placement = bench.read(output.placement.unwrap());
            let poses = bench.read(output.poses.unwrap());
            let used = bench.route_report().views;
            let primary = used
                .iter()
                .position(|own| own.status == ViewStatus::Conditioned)
                .unwrap();
            let pose = poses
                .views
                .iter()
                .find(|own| own.image == used[primary].image)
                .unwrap();
            // Registration has a unit of its own, which the distance between two cameras gives.
            let place = |pose: &core_contracts::schema::CameraPose| {
                let back = measured_recon::linear::transpose(&pose.rotation);
                measured_recon::linear::apply(&back, &pose.translation).map(|part| -part)
            };
            let apart = |one: [f64; 3], two: [f64; 3]| {
                measured_recon::linear::norm(&measured_recon::linear::subtract(&one, &two))
            };
            let unit = apart(set[0].camera.position(), set[2].camera.position())
                / apart(place(&poses.views[0]), place(&poses.views[2]));
            let shape = bench.read(match output.shape {
                ReconstructedShape::SignedDistance(field) => field,
                _ => panic!("no field"),
            });
            let [depth, height, width] =
                [0, 1, 2].map(|axis| shape.distances.shape[axis] as f64 - 1.0);
            let half = [width, height, depth].map(|side| side * shape.grid.spacing / 2.0);
            let middle = [0, 1, 2].map(|axis| shape.grid.origin[axis] + half[axis]);
            let moved = measured_recon::placing::moved(&placement, &middle);
            let ahead = measured_recon::linear::apply(&pose.rotation, &moved);
            let far = (ahead[2] + pose.translation[2]) * unit;
            // The camera stands 210 from the middle of the block, whose near faces lie up to 40 closer.
            assert!((165.0..210.0).contains(&far), "{far}");
        });
        scope.spawn(move || {
            // Photographs that share nothing leave all but the primary one unused.
            let photos = crate::routes::strangers(3);
            let bench = reconstructed(&photos, &[]);
            let report = bench.route_report();
            let unused = report
                .views
                .iter()
                .filter(|used| used.status == ViewStatus::Unused);
            assert_eq!(unused.count(), 2);
            assert!(bench.reconstructed().placement.is_none());
            // The largest outline is the primary one, whatever the order.
            let turned: Vec<_> = photos.iter().rev().cloned().collect();
            let first = |bench: &Bench| {
                let views = bench.route_report().views;
                let own = views
                    .iter()
                    .find(|used| used.status == ViewStatus::Conditioned);
                own.unwrap().image
            };
            assert_eq!(first(&bench), first(&reconstructed(&turned, &[])));
        });
    });
}

pub fn all_views_forwarded() {
    // At the lowest tier every accepted photograph reaches the route that takes several, in every mode.
    let seen = Rc::new(RefCell::new(Vec::new()));
    for job in all() {
        if job.given.photos.len() < 2 {
            continue;
        }
        let own = Rc::clone(&seen);
        own.borrow_mut().clear();
        let mut setup = job.setup.clone();
        setup = setup.reroute(move |routes| {
            let mut record = |slot: &mut Rc<dyn core_contracts::component::ReconstructionModel>,
                              id| {
                let inner = Rc::clone(slot);
                *slot = Rc::new(Recorded {
                    id,
                    routes: inner.routes().to_vec(),
                    inner,
                    seen: Rc::clone(&own),
                });
            };
            record(&mut routes.carving, "carving");
            record(&mut routes.relief[0], "relief");
            record(&mut routes.parametric[0], "parametric");
            if let Some(measured) = &mut routes.measured {
                record(measured, "measured");
            }
        });
        let bench = Bench::new(&setup);
        let mut given = job.given.clone();
        given.tier = Some(core_contracts::ladder::MemoryTier::Minimum);
        bench.submit(&given);
        bench.view(StageKind::Reconstruction);
        let images = bench.images.borrow().clone();
        if job.name == "generated" {
            // One photograph conditions the model, and the others reach the check.
            let views = bench.route_report().views;
            assert!(views.iter().all(|used| used.status != ViewStatus::Unused));
        } else {
            let reached = seen.borrow().iter().any(|own: &Vec<_>| *own == images);
            assert!(reached, "{}: {}", job.name, bench.failure());
        }
    }
}
