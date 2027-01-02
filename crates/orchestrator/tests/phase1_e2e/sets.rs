//! Small sets of photographs: when they are carved, when one of them is generated from, and what becomes of the others.

use std::cell::RefCell;
use std::rc::Rc;

use core_contracts::choices::Placement;
use core_contracts::names::{StageKind, ViewStatus};
use core_contracts::stage::ReconstructedShape;
use measured_recon::camera::Camera;
use measured_recon::linear::{IDENTITY, Vector, add, dot, norm, scale, subtract};
use measured_recon::placing::moved;
use recon_testkit::scene::looking;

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

/// A generated field, which is negative inside the solid, where its placement puts it.
struct Placed {
    values: Vec<f32>,
    /// The samples along each axis, the first axis first.
    samples: [usize; 3],
    spacing: f64,
    origin: Vector,
    placement: Placement,
}

impl Placed {
    fn of(bench: &Bench) -> Self {
        let output = bench.reconstructed();
        let ReconstructedShape::SignedDistance(field) = output.shape else {
            panic!("no field");
        };
        let field = bench.read(field);
        let bytes = bench.bytes(field.distances.address);
        let words = bytes.as_chunks::<4>().0.iter();
        Self {
            values: words.map(|word| f32::from_le_bytes(*word)).collect(),
            samples: [2, 1, 0].map(|axis| field.distances.shape[axis] as usize),
            spacing: field.grid.spacing,
            origin: field.grid.origin,
            placement: bench.read(output.placement.expect("the solid has no placement")),
        }
    }

    /// The middle of the field in the frame of the cameras.
    fn middle(&self) -> Vector {
        let half = [0, 1, 2].map(|axis| (self.samples[axis] - 1) as f64 * self.spacing / 2.0);
        moved(&self.placement, &add(&self.origin, &half))
    }

    /// Takes a point of the cameras' frame back into the field, and tells whether the solid holds it.
    fn holds(&self, point: &Vector) -> bool {
        let still = Placement {
            scale: 1.0,
            translation: [0.0; 3],
            ..self.placement
        };
        let from = subtract(point, &self.placement.translation);
        // The columns of a rotation are the images of the axes, so a product with each of them turns back.
        let own = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .map(|axis| dot(&moved(&still, &axis), &from) / self.placement.scale);
        let place = [0, 1, 2].map(|axis| (own[axis] - self.origin[axis]) / self.spacing);
        let inside = |axis: usize| place[axis].round() >= 0.0;
        if !(0..3).all(inside) {
            return false;
        }
        let [x, y, z] = place.map(|part| part.round() as usize);
        let [width, height, depth] = self.samples;
        x < width && y < height && z < depth && self.values[(z * height + y) * width + x] < 0.0
    }

    /// The pixels, of a grid with `STEP` between them, in which a camera sees the solid.
    fn seen(&self, camera: &Camera, size: [usize; 2]) -> Vec<bool> {
        let from = camera.position();
        let middle = camera.place(&self.middle())[2];
        let radius =
            norm(&self.samples.map(|count| count as f64)) * self.spacing * self.placement.scale
                / 2.0;
        let step = self.spacing * self.placement.scale / 2.0;
        let steps = (2.0 * radius / step).ceil() as usize;
        pixels(size)
            .map(|at| {
                let ahead = subtract(&camera.unproject(&at, 1.0), &from);
                (0..=steps)
                    .map(|count| middle - radius + count as f64 * step)
                    .any(|far| far > 0.0 && self.holds(&add(&from, &scale(&ahead, far))))
            })
            .collect()
    }
}

/// The pixels between two rays of a comparison of outlines.
const STEP: usize = 4;

fn pixels([width, height]: [usize; 2]) -> impl Iterator<Item = [f64; 2]> {
    let rows = (0..height).step_by(STEP);
    rows.flat_map(move |y| {
        (0..width)
            .step_by(STEP)
            .map(move |x| [x as f64 + 0.5, y as f64 + 0.5])
    })
}

pub fn generated_in_camera() {
    // The middle photograph is the nearest, so its outline is the largest.
    let mut cameras = ring(3);
    let near = scale(&cameras[1].position(), 0.85);
    cameras[1] = looking(near, [0.0; 3], cameras[1].focal, SMALL);
    let set = round(&painted(), &cameras);
    let bench = reconstructed(&set, &[]);
    let report = bench.route_report();
    assert_eq!(report.components, ["silhouette-inflation"]);
    let placed = Placed::of(&bench);
    let poses = bench.read(bench.reconstructed().poses.unwrap());
    assert_eq!(poses.views.len(), set.len());
    let order = bench.images.borrow().clone();
    let least = limit("secondary_iou_min", "number");
    for (at, photo) in set.iter().enumerate() {
        let used = report.views.iter().find(|own| own.image == order[at]);
        let status = used.unwrap().status;
        let own = poses.views.iter().find(|own| own.image == order[at]);
        let own = own.unwrap();
        // The camera that registration found, in the frame that registration chose.
        let camera = Camera {
            rotation: own.rotation,
            translation: own.translation,
            focal: own.focal_length_px,
            centre: own.principal_point,
        };
        // What the photograph shows is taken from the equations of the object, and not from the mask that the job made.
        let object = depths(&painted(), &photo.camera, photo.size);
        let object = |[x, y]: [f64; 2]| object[y as usize * photo.size[0] + x as usize].is_finite();
        let middle = camera.project(&placed.middle()).unwrap();
        assert!(object(middle), "{}: {middle:?}", photo.name);
        if at != 1 {
            assert_eq!(status, ViewStatus::Checked, "{}", photo.name);
            continue;
        }
        assert_eq!(status, ViewStatus::Conditioned);
        // In the frame's own camera a solid that stays in the camera's frame would look right too.
        assert!(
            norm(&camera.translation) > 0.0 && camera.rotation != IDENTITY,
            "the primary camera is the frame's own"
        );
        let seen = placed.seen(&camera, photo.size);
        let pairs = || pixels(photo.size).map(object).zip(&seen);
        let both = pairs().filter(|(one, two)| *one && **two).count();
        let any = pairs().filter(|(one, two)| *one || **two).count();
        let overlap = both as f64 / any as f64;
        println!("the placed solid overlaps the photograph by {overlap:.3}");
        assert!(overlap >= least, "{overlap}");
    }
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
            let record = |slot: &mut Rc<dyn core_contracts::component::ReconstructionModel>, id| {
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
            let reached = seen.borrow().contains(&images);
            assert!(reached, "{}: {}", job.name, bench.failure());
        }
    }
}
