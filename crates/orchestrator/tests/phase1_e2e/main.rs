//! The Phase 1 pipeline from photographs to files, without a network and without provisioned weights: the suite `e2e` of T-008.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod bench;
mod hybrids;
mod jobs;
mod memory;
mod native;
mod networks;
mod operators;
mod parametric;
mod routes;
mod sets;
// The weights suite shares this module and uses parts of it that this suite does not.
#[allow(dead_code)]
#[path = "../common/synthetic.rs"]
mod synthetic;
mod units;
mod weights;

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[global_allocator]
static ALLOCATOR: solid_testkit::counting::Whole = solid_testkit::counting::Whole;

/// A test by its name.
type Test = (&'static str, fn());
/// The names of some tests, and all that each of them runs.
type Sentence = (&'static [&'static str], &'static [fn()]);
/// A test by its name, with all that it runs.
type Chosen = (&'static str, Vec<fn()>);

/// Lists the tests of a module under the names that the plan gives them.
macro_rules! tests {
    ($($module:ident { $($name:ident,)+ })+) => {
        const SINGLE: &[Test] = &[$($((stringify!($name), $module::$name),)+)+];
    };
}

/// Tests that the plan states in one sentence for several names. Each runs all that the sentence asserts.
const TOGETHER: &[Sentence] = &[
    (
        &["gate_every_route", "report_every_route"],
        &[routes::gate_every_route, routes::report_every_route],
    ),
    (
        &["extrusion_depth", "single_view_parametric"],
        &[parametric::single_view_parametric],
    ),
    (
        &["composition_failures", "handoff"],
        &[hybrids::composition_failures, routes::handoff],
    ),
    (
        &[
            "calibration_status",
            "conflict_blocks_export",
            "uncalibrated_blocks_export",
        ],
        &[
            routes::calibration_status,
            routes::conflict_blocks_export,
            routes::uncalibrated_blocks_export,
        ],
    ),
    (
        &["corrupt_cached_weight", "kill_while_caching"],
        &[weights::corrupt_cached_weight, weights::kill_while_caching],
    ),
    (
        &["evicted_weight", "resume_after_eviction"],
        &[weights::evicted_weight, weights::resume_after_eviction],
    ),
    (
        &["missing_weights", "offline_routes"],
        &[weights::missing_weights, weights::offline_routes],
    ),
    (
        &["sidecar_every_export", "tags_per_route"],
        &[routes::sidecar_every_export, routes::tags_per_route],
    ),
    (
        &["hybrid_composition", "hybrid_one_solid"],
        &[
            hybrids::envelope_and_views,
            hybrids::hybrid_composition,
            routes::hybrid_one_solid,
        ],
    ),
    (
        &["all_views_forwarded", "view_usage"],
        &[sets::all_views_forwarded, routes::view_usage],
    ),
];

tests! {
    memory {
        inflight_cap,
        measured_peak,
    }
    operators {
        adapter_graphs,
        cpu_operators_cross_isa,
        cpu_operators_deterministic,
        operators_within_limits,
        parity_bar,
        release_between_models,
        role_selection,
        tiled_operators,
    }
    parametric {
        multi_view_parametric,
    }
    routes {
        dense_failure_on_one_target,
        dense_route_withheld,
        field_lineage,
        manual_override,
        mode_routing,
        no_silent_organic,
        parametric_lineage,
        registration_failure,
        relief_selection,
        route_selection,
        scale_from_signal,
        swap_components,
        uncalibrated_report,
    }
    sets {
        generated_in_camera,
        small_set_rules,
    }
    units {
        work_units,
    }
    native {
        uncalibrated_blocks_step,
    }
    weights {
        queue_writes,
        quota_while_caching,
        stage_gate,
        uncleared_slot,
        weight_identifiers,
    }
}

/// Runs the tests that the arguments choose, several at once, and prints a line for each in the form of `cargo test`.
fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [first, folder, lock] = arguments.as_slice()
        && first == native::HELPER
    {
        let ended = native::helper(folder.as_ref(), lock);
        return ExitCode::from(u8::from(ended.is_err()));
    }
    if let [first, folder, name, tier] = arguments.as_slice()
        && first == memory::MEASURED
    {
        memory::application(folder.as_ref(), name, tier);
        return ExitCode::SUCCESS;
    }
    let further: [Test; 2] = [
        ("registry_answers", weights::answers),
        ("slot_filling", weights::filling),
    ];
    let mut all: Vec<Chosen> = Vec::new();
    for (name, test) in SINGLE.iter().chain(&further) {
        all.push((name, vec![*test]));
    }
    for (names, checks) in TOGETHER {
        all.extend(names.iter().map(|name| (*name, checks.to_vec())));
    }
    all.sort_by_key(|(name, _)| *name);
    let exact = arguments.iter().any(|argument| argument == "--exact");
    let filters: Vec<&String> = arguments
        .iter()
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let count = all.len();
    all.retain(|(name, _)| {
        let matches = |filter: &&String| {
            if exact {
                *name == filter.as_str()
            } else {
                name.contains(filter.as_str())
            }
        };
        filters.is_empty() || filters.iter().any(matches)
    });
    let chosen = all.len();
    println!("\nrunning {chosen} tests");
    let failed = AtomicUsize::new(0);
    let waiting = Mutex::new(all.into_iter());
    let next = || waiting.lock().unwrap().next();
    let at_once = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..at_once.min(chosen) {
            scope.spawn(|| {
                while let Some((name, checks)) = next() {
                    let ended =
                        std::panic::catch_unwind(|| checks.iter().for_each(|check| check()));
                    let verdict = if ended.is_ok() { "ok" } else { "FAILED" };
                    println!("test {name} ... {verdict}");
                    failed.fetch_add(usize::from(ended.is_err()), Ordering::Relaxed);
                }
            });
        }
    });
    let failed = failed.into_inner();
    let verdict = if failed == 0 { "ok" } else { "FAILED" };
    println!(
        "\ntest result: {verdict}. {} passed; {failed} failed; 0 ignored; 0 measured; {} filtered out",
        chosen - failed,
        count - chosen
    );
    ExitCode::from(u8::from(failed > 0))
}
