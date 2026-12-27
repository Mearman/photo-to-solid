//! The suites `web` and `webmobile` of `T-003`, on the rig of the browsers.

use runtime_testkit::fixture::Order;
use runtime_testkit::host_cases::Outcome;
use runtime_testkit::rig::{Rig as _, complete, outcomes, stored_manifest};
use runtime_testkit::scenario::{Scenario, Step};

use compute_backend::kernel::Kernel;
use core_contracts::names::StageKind;

use crate::rig::{WebRig, answer};

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err(format!($($message)+));
        }
    };
}

/// The tests that run in every browser.
pub const NAMES: &[&str] = &[
    "cpu_fallback_triggers",
    "cpu_only_scalar",
    "live_probes",
    "context_loss",
    "wgsl_workload",
    "bundle_size",
    "tiled_weights",
    "cpu_deterministic",
    "cpu_cross_isa",
    "measured_peak",
    "limits",
    "limits_planned",
    "f16_present_and_absent",
    "chunk_bound",
    "weight_version",
];

/// The tests that run only in the browser of a mobile host.
pub const MOBILE: &[&str] = &["inflight_cap", "chunk_bound"];

const LOWEST: &str = "computed geometry-reconstruction on cpu at minimum minimum";
/// Longer than a whole case takes in one of several browsers that share a slow machine, in milliseconds. A case reports no progress before it ends. The runner's own patience is longer, so a case that hangs is still told as timed out.
const PATIENT: u64 = 150_000;
/// Makes a desktop engine count as mobile.
const AS_MOBILE: &str = "desktop";

fn has(log: &[String], start: &str) -> bool {
    log.iter().any(|line| line.starts_with(start))
}

fn count(log: &[String], start: &str) -> usize {
    log.iter().filter(|line| line.starts_with(start)).count()
}

async fn job(
    rig: &WebRig,
    order: Order,
    absent: &[&str],
    heartbeat: Option<u64>,
    budget: Option<u64>,
) -> Result<(Vec<String>, String), String> {
    rig.fresh().await?;
    let mut scenario = Scenario::job(order, vec![Step::Run]);
    scenario.absent = absent.iter().map(|name| (*name).to_owned()).collect();
    if let Some(heartbeat) = heartbeat {
        scenario.limits[0] = heartbeat;
    }
    if let Some(budget) = budget {
        scenario.budget = budget;
    }
    let log = complete(rig, &scenario).await?;
    let outcome = outcomes(&log).pop().unwrap_or_default();
    Ok((log, outcome))
}

fn ordered(script: &str) -> Order {
    Order::new().told(StageKind::Reconstruction, &format!("compute:{script}"))
}

/// Runs a test inside a stage worker and returns its log.
async fn inside(
    rig: &WebRig,
    case: &str,
    absent: &[&str],
    budget: Option<u64>,
) -> Result<Vec<String>, String> {
    let order = ordered(&format!("case={case}"));
    let (log, outcome) = job(rig, order, absent, Some(PATIENT), budget).await?;
    let wrong: Vec<_> = log
        .iter()
        .filter(|line| line.starts_with("wrong "))
        .collect();
    ensure!(outcome == "completed", "{case} is {outcome}: {wrong:?}");
    Ok(log)
}

/// Whether the engine exposes an adapter, which the runner says that it must where the conventions require one.
async fn adapter(rig: &WebRig, log: &[String]) -> Result<bool, String> {
    let found = has(log, "adapter ");
    let required = answer(rig.0.requires_adapter()).await?.is_truthy();
    ensure!(
        found || !required,
        "this engine must expose an adapter: {log:?}"
    );
    Ok(found)
}

async fn devices(rig: &WebRig) -> Result<Vec<&'static str>, String> {
    let log = inside(rig, "limits", &[], None).await?;
    Ok(if adapter(rig, &log).await? {
        vec!["cpu", "wgpu"]
    } else {
        vec!["cpu"]
    })
}

pub async fn run(name: &str, rig: &WebRig) -> Outcome {
    match name {
        "cpu_fallback_triggers" => cpu_fallback_triggers(rig).await,
        "context_loss" => context_loss(rig).await,
        "weight_version" => weight_version(rig).await,
        "cpu_only_scalar" => cpu_only_scalar(rig).await,
        "bundle_size" => answer(rig.0.bundle_size()).await.and_then(|size| {
            let size = size.as_string().ok_or("the runner gave no size")?;
            if size.starts_with("within ") {
                Ok(())
            } else {
                Err(size)
            }
        }),
        "wgsl_workload" => {
            let log = inside(rig, name, &[], None).await?;
            if adapter(rig, &log).await? {
                ensure!(has(&log, "adapter webgpu"), "{log:?}");
                ensure!(!has(&log, "the workload runs on the cpu"), "{log:?}");
                let every = format!("dispatched {}", Kernel::all().count());
                ensure!(has(&log, &every), "{log:?}");
            } else {
                ensure!(has(&log, "the workload runs on the cpu"), "{log:?}");
            }
            Ok(())
        }
        "cpu_cross_isa" => {
            let vectors = inside(rig, name, &[], None).await?;
            ensure!(has(&vectors, "path Simd128"), "{vectors:?}");
            let scalar = inside(rig, name, &["WebAssembly SIMD"], None).await?;
            ensure!(has(&scalar, "path Scalar"), "{scalar:?}");
            Ok(())
        }
        "chunk_bound" => {
            let mobile = answer(rig.0.is_mobile()).await?.is_truthy();
            let absent: &[&str] = if mobile { &[] } else { &[AS_MOBILE] };
            let log = inside(rig, name, absent, None).await?;
            adapter(rig, &log).await.map(drop)
        }
        "inflight_cap" => {
            let limits = include_str!("../../../configs/limits.json");
            let limits: serde_json::Value =
                serde_json::from_str(limits).map_err(|error| error.to_string())?;
            let cap = limits["inflight_cap"]["value"].as_u64().ok_or("no cap")?;
            inside(rig, name, &[], Some(cap)).await.map(drop)
        }
        case => {
            let log = inside(rig, case, &[], None).await?;
            let gpu = [
                "tiled_weights",
                "measured_peak",
                "limits",
                "limits_planned",
                "f16_present_and_absent",
            ];
            if gpu.contains(&case) {
                let has_adapter = adapter(rig, &log).await?;
                let parts = ["tiled_weights", "measured_peak"];
                ensure!(
                    has_adapter
                        || parts.contains(&case)
                        || has(&log, "the workload runs on the cpu"),
                    "{log:?}"
                );
            }
            Ok(())
        }
    }
}

async fn cpu_fallback_triggers(rig: &WebRig) -> Outcome {
    for device in devices(rig).await? {
        for trigger in [
            "unavailable",
            "limits",
            "pipeline=2",
            "validation=2",
            "without=matmul-int8",
        ] {
            let script = format!("{device};{trigger}");
            let (log, outcome) = job(rig, ordered(&script), &[], None, None).await?;
            ensure!(outcome == "completed", "{script}: {outcome} {log:?}");
            ensure!(has(&log, LOWEST), "{script}: {log:?}");
        }
    }
    Ok(())
}

async fn cpu_only_scalar(rig: &WebRig) -> Outcome {
    const SIMD: &str = "WebAssembly SIMD";
    const THREADS: &str = "SharedArrayBuffer";
    for (absent, path, workers) in [
        (vec![SIMD], "path Scalar", " workers 4"),
        (vec![THREADS], "path Simd128", " workers 1"),
        (vec![SIMD, THREADS], "path Scalar", " workers 1"),
    ] {
        let log = inside(rig, "cpu_only_scalar", &absent, None).await?;
        let line = format!("{path}{workers}");
        ensure!(has(&log, &line), "{absent:?}: no {line:?} in {log:?}");
    }
    Ok(())
}

async fn context_loss(rig: &WebRig) -> Outcome {
    for device in devices(rig).await? {
        let script = format!("{device};lose=4");
        let (log, outcome) = job(rig, ordered(&script), &[], None, None).await?;
        ensure!(outcome == "completed", "{script}: {outcome} {log:?}");
        ensure!(count(&log, "reacquired") == 1, "{script}: {log:?}");
        ensure!(
            has(
                &log,
                "computed geometry-reconstruction on gpu at balanced balanced"
            ),
            "{script}: {log:?}"
        );
        let mut tiles: Vec<_> = log
            .iter()
            .filter(|line| line.starts_with("tile "))
            .collect();
        let all = tiles.len();
        tiles.sort_unstable();
        tiles.dedup();
        ensure!(
            tiles.len() == all,
            "{script}: a committed tile was computed again"
        );
        for faults in ["lose=4;reacquire=fail", "lose=4;lose=6"] {
            let script = format!("{device};{faults}");
            let (log, outcome) = job(rig, ordered(&script), &[], None, None).await?;
            ensure!(outcome == "completed", "{script}: {outcome} {log:?}");
            ensure!(
                has(&log, LOWEST) && !has(&log, "reused"),
                "{script}: {log:?}"
            );
        }
        for faults in ["opaque=4", "hang=4"] {
            let script = format!("{device};{faults}");
            let (log, outcome) = job(rig, ordered(&script), &[], Some(20_000), None).await?;
            ensure!(outcome == "completed", "{script}: {outcome} {log:?}");
            ensure!(has(&log, LOWEST), "{script}: {log:?}");
            let runs: Vec<_> = log
                .iter()
                .enumerate()
                .filter(|(_, line)| line.starts_with("run geometry-reconstruction"))
                .map(|(index, _)| index)
                .collect();
            ensure!(runs.len() == 2, "{script}: {log:?}");
            let between = &log[runs[0]..runs[1]];
            ensure!(
                has(between, "call terminate"),
                "{script}: the worker was not ended: {between:?}"
            );
        }
    }
    // The marker names the CPU and both lowest tiers before anything runs there.
    rig.fresh().await?;
    // The seventh tile that is read is the second one of the run on the CPU, before which the stage stands still.
    let order = ordered("cpu;lose=4;lose=6;stage-hang=7");
    let app = rig.start(&Scenario::job(order, vec![Step::Run])).await?;
    let lost = rig.wait(app, "on cpu", 0).await?;
    rig.wait(app, "hang stage", lost).await?;
    let marker = stored_manifest(rig)
        .await?
        .marker
        .ok_or("there is no marker")?;
    let lowest = marker.memory_tier.name() == "minimum" && marker.quality_tier.name() == "minimum";
    ensure!(marker.backend == "cpu" && lowest, "{marker:?}");
    rig.kill(app).await?;
    // A re-acquisition that never settles counts as failed.
    let script = ordered("cpu;lose=4;reacquire=hang");
    let (log, outcome) = job(rig, script, &[], Some(20_000), None).await?;
    ensure!(outcome == "completed", "{outcome} {log:?}");
    ensure!(has(&log, LOWEST) && !has(&log, "reacquired"), "{log:?}");
    // A retry at a lower memory tier has no attempt left.
    let command = "compute:cpu;lose=4;oom=6@balanced,compute:cpu;lose=4@reduced";
    let order = Order::new().told(StageKind::Reconstruction, command);
    let (log, outcome) = job(rig, order, &[], None, None).await?;
    ensure!(outcome == "completed", "{outcome} {log:?}");
    ensure!(count(&log, "reacquired") == 1, "{log:?}");
    let (log, outcome) = job(
        rig,
        ordered("cpu;stage-hang=4@gpu"),
        &[],
        Some(20_000),
        None,
    )
    .await?;
    ensure!(outcome == "timed-out", "{outcome} {log:?}");
    let order = Order::new()
        .told(StageKind::Reconstruction, "compute:cpu;lose=4")
        .told(StageKind::Solidification, "compute:cpu;lose=4");
    let (log, outcome) = job(rig, order, &[], None, None).await?;
    ensure!(
        outcome == "completed" && count(&log, "reacquired") == 2,
        "{outcome} {log:?}"
    );
    Ok(())
}

async fn weight_version(rig: &WebRig) -> Outcome {
    let own = compute_backend::weights::VERSION;
    for device in devices(rig).await? {
        for (major, minor) in [
            (own.major + 1, 0),
            (own.major - 1, own.minor),
            (own.major, own.minor + 1),
        ] {
            let script = format!("{device};version={major}.{minor}");
            let (log, outcome) = job(rig, ordered(&script), &[], None, None).await?;
            ensure!(outcome == "failed", "{script}: {outcome} {log:?}");
            ensure!(!has(&log, "tile "), "{script}: a kernel ran");
        }
        let script = format!("{device};version={}.{}", own.major, own.minor);
        let (log, outcome) = job(rig, ordered(&script), &[], None, None).await?;
        ensure!(outcome == "completed", "{script}: {outcome} {log:?}");
    }
    Ok(())
}
