//! The claims of measured reconstruction.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use core_contracts::limits::Limits;
use measured_recon::hull::Eligibility;
use measured_recon::registration::{errors, shares};
use measured_recon::tracks::{Matches, Tracks};
use recon_testkit::registering::{rendered, shown_errors};
use recon_testkit::{Counter, carving, scene};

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
