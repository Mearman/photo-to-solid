//! Hybrid jobs whose parts meet, miss each other, or hide each other.

use std::rc::Rc;

use core_contracts::names::{JobState, StageKind};
use orchestrator::supervisor::Offer;

use crate::bench::*;
use crate::jobs::*;

/// A hybrid job of an organic and a parametric solid, seen along the first axes.
fn of(organic: &Solid, part: &Solid, count: usize, marked: &[usize]) -> Job {
    let mut job = hybrid(count);
    let (photos, axes) = sided(&both(Rc::clone(organic), Rc::clone(part)), count);
    job.given.regions = marked
        .iter()
        .map(|at| (*at, region(&photos[*at], part, organic)))
        .collect();
    job.given.photos = photos;
    job.given.choices.axes = axes;
    job
}

fn ended(job: &Job) -> Bench {
    let bench = Bench::new(&job.setup);
    bench.submit(&job.given);
    bench.run();
    bench
}

fn blocked(bench: &Bench, reason: &str) {
    assert_eq!(bench.job.manifest().state, JobState::Failed);
    assert!(bench.failure().contains(reason), "{}", bench.failure());
    assert!(bench.exported().is_none() && !bench.has(StageKind::Solidification));
    let offers = bench.offers();
    assert!(offers.contains(&Offer::OrganicHandoff), "{offers:?}");
    assert!(!offers.contains(&Offer::PrintableExport));
}

pub fn composition_failures() {
    let (organic, part) = halves();
    // The ball floats above the plate, so the result is two bodies.
    let apart = of(&ball([0.0, 0.0, 22.0], 10.0), &part, 4, &[0, 1, 2, 3]);
    blocked(&ended(&apart), "separate bodies");
    // The primary view of the organic part has no axis, so it has no place in the frame of the assigned ones.
    let mut unassigned = of(&organic, &part, 4, &[0, 1, 2, 3]);
    unassigned.given.choices.axes.truncate(2);
    unassigned.given.regions = unassigned.given.regions.split_off(2);
    let bench = ended(&unassigned);
    assert_eq!(bench.job.manifest().state, JobState::Failed);
    assert!(bench.exported().is_none(), "{}", bench.failure());
    // An intersection that fails, and then a primary view whose extrusion fails too.
    let (photos, axes) = sided(&cuboid([0.0; 3], [60.0, 40.0, 20.0]), 2);
    let mut parts = Given::parametric(&photos, Some(1e-9));
    parts.choices.axes = vec![axes[0]];
    let bench = Bench::new(&Setup::new());
    bench.submit(&parts);
    bench.run();
    blocked(&bench, "");
}

/// The largest height at which the exported solid holds a facet within `reach` of a line along the third axis.
fn top(bench: &Bench, at: [f64; 2], reach: f64) -> f64 {
    let facets = bench.facets();
    let near = facets
        .iter()
        .flatten()
        .filter(|corner| (corner[0] - at[0]).hypot(corner[1] - at[1]) <= reach);
    near.map(|corner| corner[2])
        .fold(f64::NEG_INFINITY, f64::max)
}

pub fn hybrid_composition() {
    let (organic, _) = halves();
    std::thread::scope(|scope| {
        let organic = || ball([0.0, 0.0, 22.0], 16.0);
        // A hole drilled through the plate beside the ball stays free of organic material.
        scope.spawn(move || {
            let hole = rod(2, [22.0, 0.0, 0.0], 5.0);
            let drilled = without(cuboid([0.0; 3], [60.0, 40.0, 20.0]), hole);
            let job = of(&organic(), &drilled, 4, &[0, 1, 2, 3]);
            let bench = job.finished();
            let plain = hybrid(4).finished();
            let volume = plain.volume() - bench.volume();
            let expected = std::f64::consts::PI * 25.0 * 20.0;
            assert!(near(volume, expected, 0.05), "{volume} {expected}");
            assert!(top(&bench, [30.0, 20.0], 8.0) > 30.0);
        });
        // A ball that hides a part of the plate, and is hidden by it from the front, is no failure.
        scope.spawn(move || {
            let (_, plate) = halves();
            let job = of(&organic(), &plate, 4, &[0, 1, 2, 3]);
            let bench = job.finished();
            assert!(bench.verdict().passed());
        });
    });
    drop(organic);
}
