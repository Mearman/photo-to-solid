//! The claims of measured reconstruction.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::cpu::vector::VectorPath;
use core_contracts::component::contract_version;
use core_contracts::limits::Limits;
use core_contracts::names::{ComponentKind, Route};
use core_contracts::stage::{ReconstructedShape, StageError};
use core_contracts::version::ContractVersion;
use measured_recon::components::{MeasuredModel, ReconLimits};
use measured_recon::hull::Eligibility;
use measured_recon::photometric::ReliefLimits;
use measured_recon::ply;
use measured_recon::registration::{errors, shares};
use measured_recon::support::SupportLimits;
use measured_recon::tracks::{Matches, Tracks};
use orchestrator::components::{Catalogue, ComponentError, Selection};
use recon_testkit::native::{self, Repository};
use recon_testkit::reference::{compare, read_ply};
use recon_testkit::registering::{carved, rendered, shown_errors};
use recon_testkit::small_scene::{build_with_threads, ran_on};
use recon_testkit::{
    Counter, carving, kernels, models, posing, scene, support, units, weight_free,
};
use runtime_testkit::components::{Log, MockComponent, offer};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn limits() -> Limits {
    Limits::parse(&std::fs::read_to_string(root().join("configs/limits.json")).unwrap()).unwrap()
}

fn limit(name: &str, unit: &str) -> f64 {
    limits().scalar(name, unit).unwrap()
}

/// One number of the parity tolerance manifest.
fn tolerance(artefact: &str, name: &str) -> f64 {
    let text = std::fs::read_to_string(root().join("configs/parity_tolerances.json")).unwrap();
    let all: serde_json::Value = serde_json::from_str(&text).unwrap();
    all[artefact]["values"][name]["value"].as_f64().unwrap()
}

fn eligibility() -> Eligibility {
    Eligibility {
        views_min: limit("hull_views_min", "views") as usize,
        spread_min: limit("hull_spread_min", "degrees"),
        reprojection_max: limit("hull_reprojection_max", "pixels"),
        silhouette_min: limit("hull_silhouette_min", "ratio"),
    }
}

#[test]
fn registration_only() {
    let found = rendered(scene::block, &Counter::new()).unwrap();
    let bound = limit("hull_reprojection_max", "pixels");
    println!(
        "errors {:?}, shares {:?}",
        found.registration.errors, found.registration.shares
    );
    assert!(
        found
            .registration
            .errors
            .iter()
            .all(|error| error.is_some_and(|error| error <= bound))
    );
    let shown = shown_errors(scene::block, &found).unwrap();
    println!("shown {shown:?}");
    assert!(shown.iter().all(|error| *error <= bound), "{shown:?}");
    let hull = carved(scene::block, &found, &prior_bounds()).unwrap();
    assert_eq!(hull.used.len(), found.cameras.len());
    assert!(hull.field.values.iter().any(|value| *value < 0.0));

    // Three views: the first shares features 0 to 3 with the second and 3 to 4 with the third.
    let table = [
        Matches {
            views: [0, 1],
            pairs: vec![[0, 0], [1, 1], [2, 2], [3, 3]],
        },
        Matches {
            views: [0, 2],
            pairs: vec![[3, 0], [4, 1]],
        },
    ];
    assert_eq!(shares(4, &table), [4.0 / 5.0, 1.0, 1.0, 0.0]);
    let mut tracks = Tracks::default();
    let camera = found.views[0].camera();
    // Straight ahead, so the camera shows it at its principal point.
    tracks.insert([0.0, 0.0, 5.0], [(0, 0), (1, 0)]);
    tracks.insert([0.0, 0.0, 7.0], [(0, 1)]);
    let [x, y] = camera.centre;
    let features = [vec![[x + 3.0, y + 4.0], [x, y - 1.0]], vec![[x, y]], vec![]];
    assert_eq!(
        errors(&[Some(camera), Some(camera), None], &features, &tracks),
        [Some(3.0), Some(0.0), None]
    );
}

#[test]
fn carving() {
    carving::matches_exact_hull(tolerance("fields_and_meshes", "surface_deviation_p95_max"))
        .unwrap();
}

#[test]
fn primary_view() {
    carving::primary_views(&eligibility()).unwrap();
}

fn recon_limits() -> ReconLimits {
    ReconLimits::read(&limits()).unwrap()
}

fn relief_limits() -> ReliefLimits {
    ReliefLimits {
        images_min: limit("relief_images_min", "images") as usize,
        spread_max: limit("light_spread_max", "ratio"),
        normal_max: limit("normal_error_max", "degrees"),
    }
}

#[test]
fn weight_free_components() {
    weight_free::segments(limit("mask_iou_min", "number")).unwrap();
    weight_free::inflates(tolerance("masks", "intersection_over_union_min")).unwrap();
    weight_free::nothing_fits(&relief_limits()).unwrap();
    weight_free::reliefs(&relief_limits()).unwrap();
    models::weight_free(&recon_limits()).unwrap();
}

#[test]
fn weight_free_repeatable() {
    let limits = relief_limits();
    let all = || {
        (
            weight_free::masks().unwrap(),
            weight_free::inflated().unwrap().1,
            weight_free::offered(weight_free::Form::Raised, limits.images_min, &limits).unwrap(),
        )
    };
    let first = all();
    // The components run on whichever worker calls them, alone or beside others.
    for workers in [1, 2, 5] {
        std::thread::scope(|scope| {
            let running: Vec<_> = (0..workers).map(|_| scope.spawn(all)).collect();
            for run in running {
                assert!(run.join().unwrap() == first, "{workers} workers");
            }
        });
    }
}

fn support_limits() -> SupportLimits {
    SupportLimits {
        views_min: limit("support_views_min", "views") as usize,
        reprojection_max: limit("support_reprojection_max", "pixels"),
        depth_max: limit("support_depth_max", "D"),
    }
}

fn prior_bounds() -> posing::Bounds {
    posing::Bounds {
        eligibility: eligibility(),
        support: support_limits(),
    }
}

#[test]
fn priors_used() {
    posing::used(&prior_bounds()).unwrap();
    models::carves(&recon_limits()).unwrap();
    models::measured_priors(&recon_limits()).unwrap();
}

#[test]
fn priors_checked() {
    posing::checked(&prior_bounds()).unwrap();
}

#[test]
fn support_test() {
    // The plate and the sheet over it stand for an object of this diagonal.
    let limits = support_limits();
    support::tags(SupportLimits {
        depth_max: limits.depth_max * 100.0,
        ..limits
    })
    .unwrap();
}

#[test]
fn matches_upstream() {
    let repository = Repository::found();
    let reference = repository.reference().unwrap();
    let built = build_with_threads(&repository.photos().unwrap(), &Counter::new()).unwrap();
    ran_on(&built.ran, "cpu").unwrap();
    compare(
        &built.outcome(),
        &reference,
        &repository.tolerances().unwrap(),
    )
    .unwrap();
    for shape in [&reference.cloud, &reference.mesh] {
        assert!(!shape.points.is_empty());
        assert_eq!(read_ply(&ply::write(shape)).unwrap(), *shape);
    }
    assert!(!reference.mesh.triangles.is_empty());
}

#[test]
fn small_scene() {
    native::small_scene(&Repository::found()).unwrap();
}

#[test]
fn matching_on_wgpu() {
    native::matching_on_wgpu(&Repository::found()).unwrap();
}

#[test]
fn matching_within_limits() {
    native::matching_within_limits(&Repository::found()).unwrap();
}

#[test]
fn matching_on_native() {
    native::matching_on_native(&Repository::found()).unwrap();
}

#[test]
fn matching_by_platform() {
    native::matching_by_platform(&Repository::found()).unwrap();
}

#[test]
fn cpu_cross_isa() {
    let repository = Repository::found();
    let text = |path: &str| repository.text(path).unwrap();
    let workload = kernels::workload(&text("tests/fixtures/compute/dispatch_workload.json"));
    let tolerance = kernels::tolerance(&text("configs/parity_tolerances.json")).unwrap();
    let mut forced = Vec::new();
    for path in VectorPath::ALL.iter().filter(|path| path.is_available()) {
        let backend = CpuBackend::new().on(*path).unwrap();
        println!("{path:?}");
        // Python computed the reference without the crate.
        let external = |kernel: &str| repository.output("external_reference", kernel);
        let compared = kernels::compare(&backend, workload.as_ref().unwrap(), tolerance, &external);
        pollster::block_on(compared).unwrap();
        forced.push(*path);
    }
    assert!(
        forced.contains(&VectorPath::Scalar) && forced.len() >= 2,
        "{forced:?}"
    );
}

#[test]
fn work_units() {
    units::reported(&relief_limits(), support_limits()).unwrap();
}

#[test]
fn swap_reconstruction_model() {
    let host = models::Bench::new();
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut catalogue = Catalogue::default();
    let measured = MeasuredModel {
        limits: recon_limits(),
        host: host.clone(),
        kept: Default::default(),
    };
    catalogue.reconstruction_model(Rc::new(measured)).unwrap();
    for kind in ComponentKind::ALL {
        let own = contract_version(*kind);
        let mock = |id, contract| {
            Rc::new(MockComponent {
                id,
                contract,
                log: Rc::clone(&log),
            })
        };
        offer(&mut catalogue, *kind, mock("replacement", own)).unwrap();
        let next = ContractVersion::new(own.major + 1, 0);
        let refused = offer(&mut catalogue, *kind, mock("future", next));
        assert!(matches!(refused, Err(ComponentError::Version(_))), "{kind}");
    }
    let set = models::dense_set().unwrap();
    let kind = ComponentKind::ReconstructionModel;
    let replaced = Selection::from([(kind, "replacement".to_owned())]);
    let parts = catalogue.resolve(&replaced).unwrap();
    let refused = set
        .reconstruct(parts.reconstruction_model.as_ref())
        .unwrap();
    assert_eq!(refused.err(), Some(StageError::Cancelled));
    assert_eq!(*log.borrow(), [format!("replacement {kind}")]);
    assert!(host.lines.borrow().is_empty(), "the measured route ran");

    log.borrow_mut().clear();
    let parts = catalogue.resolve(&Selection::new()).unwrap();
    let own = &parts.reconstruction_model;
    assert_eq!(own.info().id, "measured-reconstruction");
    assert_eq!(own.routes(), [Route::Measured]);
    let output = set.reconstruct(own.as_ref()).unwrap().unwrap();
    assert!(matches!(
        output.shape,
        ReconstructedShape::SignedDistance(_)
    ));
    assert!(log.borrow().is_empty() && !host.lines.borrow().is_empty());
}
