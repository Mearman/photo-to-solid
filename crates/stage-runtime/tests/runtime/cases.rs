//! The `runtime::` tests, which only native hosts have.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use artefact_store::manifest::Item;
use artefact_store::probe::Refusal;
use artefact_store::storage::Key;
use core_contracts::limits::Limits;
use core_contracts::names::StageKind::{
    Calibration, Export, Ingestion, Reconstruction, Solidification,
};
use core_contracts::names::{ExportFormat, JobState, MemoryKind, StageKind};
use core_contracts::stage::Chunk;
use orchestrator::host::Isolation;
use runtime_testkit::fixture::Order;
use runtime_testkit::host_cases::Outcome;
use runtime_testkit::mocks::peak;
use runtime_testkit::rig::{Rig, complete, find, finish, outcomes, runs, stored_manifest};
use runtime_testkit::scenario::{Action, Rule, Scenario, Step, WEIGHT, reported};
use stage_runtime::native::measure::{measure, run as run_measurement};
use store_native::mapping::{MappingGate, Workload, map_read_only};
use store_native::storage::Mapping;

use crate::app::{CANCEL_INTERVAL, MEASURE};
use crate::rig::NativeRig;

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err(format!($($message)+));
        }
    };
}

/// A limit that a hang exceeds, in milliseconds. Each step of a healthy stage must end within it on a slow shared runner too.
const HANG_LIMIT: u64 = 8000;

/// The name of every test.
pub const NAMES: &[&str] = &[
    "degraded_fallback",
    "unstoppable_thread",
    "mmap_parity",
    "cache_cleared",
    "mmap_ratio",
    "preallocated_writes",
    "mapping_policy",
    "helper_process",
];

pub async fn run(name: &str, rig: &NativeRig) -> Outcome {
    match name {
        "degraded_fallback" => degraded_fallback(rig).await,
        "unstoppable_thread" => unstoppable_thread(rig).await,
        "mmap_parity" => mmap_parity(rig).await,
        "cache_cleared" => cache_cleared(rig).await,
        "mmap_ratio" => mmap_ratio(rig),
        "preallocated_writes" => preallocated_writes(rig).await,
        "mapping_policy" => mapping_policy(rig).await,
        "helper_process" => helper_process(rig).await,
        name => Err(format!("no test {name}")),
    }
}

/// An order without photographs, so that no decoder runs between the stages.
fn plain() -> Order {
    let mut order = Order::new();
    order.photos.clear();
    order
}

/// The job in threads of the application, as on a host that cannot isolate.
fn threaded(order: Order, steps: Vec<Step>) -> Scenario {
    let mut scenario = Scenario::job(order, steps);
    scenario.isolation = Some(Isolation::Thread);
    scenario
}

/// Everything that a stage has allocated is released before the next one allocates.
fn released_between(log: &[String]) -> Outcome {
    let mut live = BTreeSet::new();
    let mut fresh = true;
    for line in log {
        let mut words = line.split(' ');
        match (words.next(), words.next()) {
            (Some("run"), _) => fresh = true,
            (Some("allocate"), Some(kind)) => {
                ensure!(
                    !fresh || live.is_empty(),
                    "{live:?} are held when a stage allocates"
                );
                fresh = false;
                live.insert(kind.to_owned());
            }
            (Some("release"), Some(kind)) => {
                live.remove(kind);
            }
            _ => {}
        }
    }
    ensure!(live.is_empty(), "{live:?} are never released");
    Ok(())
}

/// The budget with which each heavy boundary was started.
fn budgets(log: &[String]) -> Vec<u64> {
    let launches = log.iter().filter_map(|line| line.strip_prefix("launch "));
    launches
        .filter_map(|launch| launch.split(' ').nth(2)?.parse().ok())
        .collect()
}

async fn degraded_fallback(rig: &NativeRig) -> Outcome {
    // Success, an aborted attempt, and an exact export that fails and is tried again.
    let mut order = plain()
        .told(Reconstruction, "oom@reduced")
        .told(Export, "feature:rib-1,fail");
    order.format = ExportFormat::Step;
    let log = complete(rig, &threaded(order, vec![Step::Run, Step::Resume])).await?;
    ensure!(
        outcomes(&log)[2..] == ["awaiting-choice", "awaiting-choice"],
        "{:?}",
        outcomes(&log)
    );
    released_between(&log)?;
    let kinds = log
        .iter()
        .filter(|line| line.starts_with("allocate "))
        .count();
    ensure!(
        kinds == 3 * runs(&log).len(),
        "a stage did not allocate all three kinds"
    );
    ensure!(
        !log.iter().any(|line| line.contains("started process")),
        "a stage was isolated"
    );
    // Each heavy stage runs one tier below the job's own, the first one included, and an exact export at the job's own.
    let tiers: Vec<_> = runs(&log)
        .iter()
        .map(|run| run.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    let expected = [
        (Ingestion, "reduced"),
        (Calibration, "reduced"),
        (Reconstruction, "reduced"),
        (Reconstruction, "minimum"),
        (Solidification, "minimum"),
        (Export, "reduced"),
        (Export, "reduced"),
    ];
    let expected: Vec<_> = expected
        .iter()
        .map(|(stage, tier)| format!("{stage} {tier}"))
        .collect();
    ensure!(tiers == expected, "the tiers are {tiers:?}");
    // The job's own tier after the step down.
    ensure!(
        stored_manifest(rig).await?.configuration.is_some(),
        "the step down is not recorded"
    );

    // What is not released is taken off the next budget, and off no other.
    for kind in MemoryKind::ALL {
        rig.fresh().await?;
        let mut scenario = threaded(plain(), vec![Step::View(Calibration)]);
        scenario.withheld = vec![*kind];
        let log = complete(rig, &scenario).await?;
        let budgets = budgets(&log);
        let share = peak(core_contracts::ladder::MemoryTier::Reduced) / 3;
        // Heap memory of the runtime is unmapped when it is dropped, so only a library or a device can keep any.
        let kept = if *kind == MemoryKind::Heap { 0 } else { share };
        ensure!(
            budgets.len() == 2 && budgets[0] - budgets[1] == kept,
            "{kind}: {budgets:?}"
        );
    }
    Ok(())
}

async fn unstoppable_thread(rig: &NativeRig) -> Outcome {
    // A stage that works sees the cancellation in time, and has then ended like any other boundary.
    let app = rig
        .start(&threaded(
            plain().told(Reconstruction, "poll"),
            vec![Step::Run],
        ))
        .await?;
    rig.wait(app, "[poll]", 0).await?;
    rig.cancel(app).await?;
    let asked = std::time::Instant::now();
    rig.wait(app, "saw cancellation", 0).await?;
    ensure!(
        asked.elapsed() < CANCEL_INTERVAL,
        "the stage took {:?} to see it",
        asked.elapsed()
    );
    let log = finish(rig, app, 0).await?;
    ensure!(
        !log.iter().any(|line| line.contains("retired")),
        "a stage that returned was retired"
    );
    ensure!(outcomes(&log)[2] == "cancelled", "{:?}", outcomes(&log));

    // One that hangs is retired. The job is marked while the thread still runs, and goes on without what it holds.
    rig.fresh().await?;
    let steps = vec![
        Step::Run,
        Step::Report,
        Step::Submit(plain().told(Solidification, "salt:second")),
        Step::Run,
        Step::Report,
        Step::Hold,
        Step::Replay(Reconstruction),
        Step::Export(ExportFormat::Stl),
        Step::Report,
    ];
    let order = plain().told(Reconstruction, "scratch,hang,salt:late");
    let app = rig.start(&threaded(order, steps)).await?;
    let hung = rig.wait(app, "hang geometry", 0).await?;
    rig.cancel(app).await?;
    let holding = rig.wait(app, "holding", hung).await?;
    let log = rig.log().await?;
    let retired = find(&log, "retired", hung)?;
    let report = find(&log, "report ", hung)?;
    ensure!(
        retired < report,
        "the job was marked before the thread was retired"
    );
    ensure!(
        reported(&log[report])?.state == JobState::Cancelled,
        "the job is not cancelled"
    );
    let thread = log[retired]
        .split(' ')
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let ended = format!("boundary {thread} ended");
    ensure!(
        find(&log, &ended, 0).is_err(),
        "the thread had ended after all"
    );
    let before = budgets(&log[..hung]);
    let after = budgets(&log[retired..]);
    let held = peak(core_contracts::ladder::MemoryTier::Reduced);
    ensure!(
        after[0] == before[0] - held,
        "the budgets are {before:?}, then {after:?}"
    );
    ensure!(
        !log[retired..]
            .iter()
            .any(|line| line.contains("read scratch")),
        "its scratch was read"
    );
    ensure!(
        !log[retired..]
            .iter()
            .any(|line| line.contains(&format!("boundary {thread} started"))),
        "it got more work"
    );
    let second = log[..holding]
        .iter()
        .rfind(|line| line.starts_with("report "));
    let second = reported(second.ok_or("no second report")?)?;
    ensure!(
        second.state == JobState::Completed,
        "the second attempt is {}",
        second.state
    );

    rig.release().await?;
    let log = finish(rig, app, 0).await?;
    let returned = find(&log, &ended, holding)?;
    find(&log, &format!("boundary {thread} reclaimed"), returned)?;
    let last = budgets(&log[returned..]);
    ensure!(
        last.last() == before.first(),
        "its memory did not come back: {last:?}"
    );
    let third = reported(
        log.iter()
            .rfind(|line| line.starts_with("report "))
            .ok_or("no report")?,
    )?;
    ensure!(
        third.stages.get(&Reconstruction) == second.stages.get(&Reconstruction),
        "the retired thread's commit changed something"
    );
    ensure!(
        outcomes(&log)
            .iter()
            .any(|outcome| outcome.starts_with("accepted 0 of")),
        "nothing was replayed"
    );

    // A submission that hangs: its thread is retired, and the same attempt completes on the CPU.
    rig.fresh().await?;
    let order = plain().told(Reconstruction, "submit-hang@gpu");
    let mut scenario = threaded(order, vec![Step::Run, Step::Report]);
    scenario.limits[0] = HANG_LIMIT;
    scenario.limits[3] = 100;
    let log = complete(rig, &scenario).await?;
    find(&log, "retired", 0)?;
    ensure!(
        outcomes(&log)[2] == "completed",
        "after a hung submission: {:?} in {log:#?}",
        outcomes(&log)
    );
    let runs: Vec<_> = runs(&log)
        .into_iter()
        .filter(|run| run.starts_with(Reconstruction.name()))
        .collect();
    ensure!(
        runs.len() == 2 && runs[1].contains("minimum minimum cpu"),
        "{runs:?}"
    );
    let report = reported(
        log.iter()
            .rfind(|line| line.starts_with("report "))
            .ok_or("no report")?,
    )?;
    ensure!(
        report.configuration.is_none(),
        "the hung device cost the job a tier"
    );

    // A decode that hangs: its thread is retired, and the batch goes on.
    rig.fresh().await?;
    let mut order = Order::new();
    order.photos = vec!["hang".to_owned(), "good".to_owned()];
    let mut scenario = threaded(order, vec![Step::Run, Step::Report]);
    scenario.limits[0] = HANG_LIMIT;
    scenario.limits[3] = 100;
    let log = complete(rig, &scenario).await?;
    find(&log, "retired", 0)?;
    ensure!(
        outcomes(&log)[2] == "completed",
        "after a hung decode: {:?} in {log:#?}",
        outcomes(&log)
    );
    Ok(())
}

async fn case(rig: &NativeRig, case: &str, rules: Vec<Rule>) -> Result<Vec<String>, String> {
    rig.fresh().await?;
    let mut scenario = Scenario::new(vec![Step::Conform(case.to_owned())]);
    scenario.rules = rules;
    complete(rig, &scenario).await
}

fn passed(log: &[String]) -> Outcome {
    match outcomes(log).first() {
        Some(outcome) if outcome == "ok" => Ok(()),
        outcome => Err(format!("{outcome:?}")),
    }
}

async fn mmap_parity(rig: &NativeRig) -> Outcome {
    let log = case(rig, "mapping", Vec::new()).await?;
    passed(&log)?;
    let read = |how: &str| log.iter().filter(|line| line.starts_with(how)).count();
    let (mapped, unmapped) = (read("read mapped "), read("read unmapped "));
    ensure!(
        mapped == 5 && unmapped == 5,
        "{mapped} items read as mapped and {unmapped} as unmapped"
    );
    Ok(())
}

async fn cache_cleared(rig: &NativeRig) -> Outcome {
    let order = plain().weighted(Reconstruction, &format!("weight:{WEIGHT}"), WEIGHT, None);
    let mut scenario = Scenario::job(order, vec![Step::View(Calibration)]);
    scenario.steps.insert(1, Step::AddWeight);
    complete(rig, &scenario).await?;
    let before = rig.stored().await?;
    ensure!(
        before.iter().any(|(name, _)| name.starts_with("weights/")),
        "no weight is cached"
    );
    fs::remove_dir_all(rig.root.cache()).map_err(|error| error.to_string())?;
    let after = rig.stored().await?;
    let kept: Vec<_> = before
        .into_iter()
        .filter(|(name, _)| !name.starts_with("weights/"))
        .collect();
    ensure!(
        kept == after,
        "the cache held more than weights: {kept:?} {after:?}"
    );
    let log = complete(rig, &Scenario::relaunch(vec![Step::Run, Step::Report])).await?;
    let report = reported(
        log.iter()
            .find(|line| line.starts_with("report "))
            .ok_or("no report")?,
    )?;
    ensure!(
        report.state == JobState::ArtefactEvicted,
        "the job is {}",
        report.state
    );
    let named: Vec<_> = report.troubles.iter().map(|(item, _)| item).collect();
    ensure!(named == [&Item::Weight(WEIGHT.to_owned())], "{named:?}");
    let log = complete(
        rig,
        &Scenario::relaunch(vec![Step::AddWeight, Step::Resume]),
    )
    .await?;
    ensure!(outcomes(&log)[2] == "completed", "{:?}", outcomes(&log));
    ensure!(
        runs(&log)[0].starts_with(Reconstruction.name()),
        "a stage before the weight ran again"
    );
    Ok(())
}

/// A file of the project, which `scripts/native_stage_runtime.sh` copies next to the program on a mobile host.
fn project_file(name: &str) -> Result<Vec<u8>, String> {
    let folder = std::env::var_os("PHOTO_TO_SOLID_FILES");
    let folder = folder.map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        Into::into,
    );
    fs::read(folder.join(name)).map_err(|error| format!("{name}: {error}"))
}

fn workload() -> Result<Workload, String> {
    let text = project_file("tests/fixtures/storage/mapping_workload.json")?;
    serde_json::from_slice(&text).map_err(|error| error.to_string())
}

/// Runs a measuring process: `--measure <folder> <how>`.
pub fn measure_main(folder: &Path, how: &str) -> Result<(), String> {
    let right = |path: &Path| map_read_only(path).map(Chunk::new);
    let slow = |path: &Path| {
        // Slower than any file cache: more than the time in which the same chunk is read and digested.
        std::thread::sleep(Duration::from_millis(40));
        right(path)
    };
    let changed = |path: &Path| {
        let mut bytes = fs::read(path)?;
        if let Some(byte) = bytes.last_mut() {
            *byte ^= 1;
        }
        Ok(Chunk::new(bytes))
    };
    let hanging = |_: &Path| -> io::Result<Chunk> {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    };
    let mapped: &dyn Fn(&Path) -> io::Result<Chunk> = match how {
        "right" => &right,
        "slow" => &slow,
        "changed" => &changed,
        _ => &hanging,
    };
    let mut workload = workload()?;
    if how != "right" {
        // The verdict on these does not depend on the size, only on what is wrong with them.
        workload.bytes = 4 * workload.chunk;
    }
    run_measurement(&workload, folder, mapped).map_err(|error| error.to_string())
}

fn mmap_ratio(rig: &NativeRig) -> Outcome {
    let text = |error: io::Error| error.to_string();
    let folder = rig.root.0.join("workload");
    workload()?.generate(&folder).map_err(text)?;
    let limits = String::from_utf8(project_file("configs/limits.json")?)
        .map_err(|error| error.to_string())?;
    let limits = Limits::parse(&limits).map_err(|error| error.to_string())?;
    let ratio_max = limits
        .scalar("override_ratio_max", "number")
        .map_err(|error| error.to_string())?;
    let gate = |name: &str, ratio_max| {
        MappingGate::new(
            rig.root.0.join(name),
            "this build on this host".to_owned(),
            ratio_max,
        )
    };
    let command = |how: &str| -> Result<Command, String> {
        let mut command = Command::new(std::env::current_exe().map_err(text)?);
        command.arg(MEASURE).arg(&folder).arg(how);
        Ok(command)
    };
    let patience = Duration::from_secs(60);

    let real = gate("real", ratio_max);
    ensure!(
        real.is_due() && real.mapping() == Mapping::Off,
        "mapping is on before it was measured"
    );
    let measured = measure(&real, command("right")?, patience)?;
    println!(
        "mapped reads take {:.3} of the time of error-returning reads",
        measured.ratio
    );
    ensure!(measured.equal, "mapped reads gave other bytes");
    let on = measured.ratio <= ratio_max;
    ensure!(
        (real.mapping() == Mapping::On) == on,
        "a ratio of {} gave {:?}",
        measured.ratio,
        real.mapping()
    );
    // The same measurement on both sides of the threshold.
    for (ratio_max, mapping) in [
        (measured.ratio, Mapping::On),
        (measured.ratio * 0.99, Mapping::Off),
    ] {
        ensure!(
            gate("real", ratio_max).mapping() == mapping,
            "at {ratio_max} it is not {mapping:?}"
        );
    }
    let elsewhere = MappingGate::new(
        rig.root.0.join("real"),
        "another build".to_owned(),
        ratio_max,
    );
    ensure!(
        elsewhere.is_due() && elsewhere.mapping() == Mapping::Off,
        "another build trusts the ratio"
    );

    // Whatever the ratio, bytes that differ keep mapping off; whatever the bytes, slowness does.
    let slow = gate("slow", ratio_max);
    ensure!(
        measure(&slow, command("slow")?, patience)?.equal,
        "the slow mapping changed bytes"
    );
    ensure!(slow.mapping() == Mapping::Off, "a slowed mapping is on");
    let changed = gate("changed", f64::MAX);
    ensure!(
        !measure(&changed, command("changed")?, patience)?.equal,
        "a changed byte was not seen"
    );
    ensure!(
        changed.mapping() == Mapping::Off,
        "a mapping that changes bytes is on"
    );

    // One that hangs is ended by the watchdog, and not tried again.
    let hanging = gate("hanging", f64::MAX);
    let error = measure(&hanging, command("hanging")?, Duration::from_millis(1500));
    ensure!(
        error.is_err_and(|error| error.contains("hangs")),
        "a hanging measurement was not ended"
    );
    ensure!(
        hanging.mapping() == Mapping::Off && !hanging.is_due(),
        "it is on, or due again"
    );
    // So is one whose whole application was killed part-way: only the note that it began is left.
    let killed = gate("killed", f64::MAX);
    killed.begin().map_err(text)?;
    ensure!(
        killed.mapping() == Mapping::Off && !killed.is_due(),
        "a killed measurement counts"
    );
    ensure!(
        measure(&killed, command("right")?, patience).is_err(),
        "it was measured again"
    );
    Ok(())
}

async fn preallocated_writes(rig: &NativeRig) -> Outcome {
    let log = case(rig, "allocated", Vec::new()).await?;
    passed(&log)?;
    let write = find(&log, "call write", 0)?;
    let allocated = log[..write]
        .iter()
        .find_map(|line| line.strip_prefix("allocated "));
    let allocated = allocated
        .and_then(|line| line.split_once(" for "))
        .ok_or("nothing was allocated")?;
    let number = |text: &str| text.parse::<u64>().map_err(|error| error.to_string());
    let (space, size) = (number(allocated.0)?, number(allocated.1)?);
    ensure!(
        size == 3 << 20 && space >= size,
        "{space} bytes were allocated for {size}"
    );

    let log = case(rig, "too_large", Vec::new()).await?;
    passed(&log)?;
    ensure!(
        find(&log, "call write", 0).is_err(),
        "it was written before the disk was found full"
    );

    // Without preallocation, the full disk is met at a write, and is still reported as one.
    let unsupported = Rule::new("preallocate", "", Action::Refuse(Refusal::Unsupported));
    let log = case(rig, "allocated", vec![unsupported.clone()]).await?;
    passed(&log)?;
    find(&log, "preallocation unsupported", 0)?;
    rig.fresh().await?;
    let steps = vec![Step::Arm, Step::Run, Step::Report];
    let full = Rule::new("write", "blobs/", Action::Refuse(Refusal::Full)).in_boundary();
    let scenario = Scenario::job(plain(), steps)
        .with(unsupported.in_boundary())
        .with(full);
    let log = complete(rig, &scenario).await?;
    ensure!(
        outcomes(&log)[3] == "storage-exhausted",
        "{:?}",
        outcomes(&log)
    );
    Ok(())
}

async fn mapping_policy(rig: &NativeRig) -> Outcome {
    let log = case(rig, "mapping_policy", Vec::new()).await?;
    passed(&log)?;
    find(&log, "read mapped", 0)?;
    // An owned job's stages map, and an instance that does not own the job reads its artefacts without a mapping.
    rig.fresh().await?;
    let order = Order::new().told(Reconstruction, "hang");
    let mut scenario = Scenario::job(order, vec![Step::Run]);
    scenario.mapping = true;
    let app = rig.start(&scenario).await?;
    rig.wait(app, "hang geometry", 0).await?;
    ensure!(
        rig.lines()?
            .iter()
            .any(|line| line.starts_with("read mapped ")),
        "no stage mapped"
    );
    let look = Step::Look(runtime_testkit::fixture::JOB.to_owned());
    let mut other = Scenario::relaunch(vec![look]);
    other.mapping = true;
    let log = complete(rig, &other).await?;
    ensure!(
        outcomes(&log)[0].starts_with("read-only"),
        "{:?}",
        outcomes(&log)
    );
    ensure!(
        !log.iter().any(|line| line.starts_with("read mapped ")),
        "a job that is not owned was mapped"
    );
    ensure!(
        log.iter()
            .any(|line| line.starts_with("read unmapped blobs/")),
        "no artefact was read"
    );
    rig.kill(app).await?;

    if cfg!(any(target_os = "linux", target_os = "macos")) {
        truncated_mapping(rig).await?;
    }
    Ok(())
}

/// Another program truncates a file that a stage has mapped. Only the process of that stage ends.
async fn truncated_mapping(rig: &NativeRig) -> Outcome {
    rig.fresh().await?;
    let order = plain().weighted(Reconstruction, &format!("linger:{WEIGHT}"), WEIGHT, None);
    let mut scenario = Scenario::job(order, vec![Step::Run, Step::Report]);
    scenario.steps.insert(1, Step::AddWeight);
    scenario.mapping = true;
    let app = rig.start(&scenario).await?;
    rig.wait(app, "lingering", 0).await?;
    let anchor = runtime_testkit::fixture::anchor(&store_native::NativeDigest, WEIGHT).await?;
    let path = rig
        .root
        .cache()
        .join(Key::weight(anchor.chunks[0]).as_str());
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    file.set_len(0).map_err(|error| error.to_string())?;
    rig.release().await?;
    let log = finish(rig, app, 0).await?;
    ensure!(
        !log.iter().any(|line| line.starts_with("still there")),
        "the stage read past the end"
    );
    let report = reported(
        log.iter()
            .find(|line| line.starts_with("report "))
            .ok_or("no report")?,
    )?;
    ensure!(
        report.state == JobState::ArtefactEvicted,
        "the job is {}",
        report.state
    );
    ensure!(
        report
            .troubles
            .iter()
            .any(|(item, _)| *item == Item::Weight(WEIGHT.to_owned())),
        "{:?}",
        report.troubles
    );
    Ok(())
}

async fn helper_process(rig: &NativeRig) -> Outcome {
    let log = complete(rig, &Scenario::job(plain(), vec![Step::Run])).await?;
    ensure!(outcomes(&log)[2] == "completed", "{:?}", outcomes(&log));
    let started: Vec<_> = log
        .iter()
        .filter(|line| line.contains(" started "))
        .collect();
    let heavy = StageKind::ALL
        .iter()
        .filter(|stage| stage.is_heavy())
        .count();
    if cfg!(target_os = "ios") {
        ensure!(
            started.iter().all(|line| line.ends_with(" started thread")),
            "{started:?}"
        );
        ensure!(
            runs(&log)
                .iter()
                .take(heavy)
                .all(|run| run.contains(" reduced ")),
            "{:?}",
            runs(&log)
        );
        return Ok(());
    }
    let processes: BTreeSet<_> = started
        .iter()
        .filter_map(|line| line.split_once(" started process "))
        .map(|(_, process)| process)
        .collect();
    ensure!(
        processes.len() == heavy,
        "{} processes for {heavy} heavy stages",
        processes.len()
    );
    Ok(())
}
