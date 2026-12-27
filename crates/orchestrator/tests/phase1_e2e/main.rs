//! The Phase 1 pipeline from photographs to files, without a network and without provisioned weights: the suite `e2e` of T-008.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod bench;
mod jobs;
mod parametric;

#[test]
fn extrusion_depth() {
    parametric::extrusion_depth();
    parametric::rectified_by_corners();
    parametric::rectified_by_target();
}

macro_rules! tried {
    ($($name:ident: $at:literal,)+) => {
        $(#[test]
        fn $name() {
            let job = &jobs::all()[$at];
            let from = std::time::Instant::now();
            let bench = job.finished();
            println!("{}: {:?} {:?} {:?} in {:?}", job.name, bench.sides(), bench.route_report(), bench.printability().stability, from.elapsed());
        })+
    };
}

tried! {
    try0: 0, try1: 1, try2: 2, try3: 3, try4: 4, try5: 5, try6: 6, try7: 7, try8: 8,
}
