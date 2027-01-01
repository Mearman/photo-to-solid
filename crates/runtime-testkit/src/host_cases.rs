//! The `host::` tests of `T-004`, which every host passes. Each drives real applications through a [`Rig`] and judges them by the shared log and the bytes in the store.

use std::collections::BTreeSet;

use artefact_store::manifest::{ImageFault, Item, JobManifest};
use artefact_store::probe::Refusal;
use artefact_store::storage::{BLOBS, JOBS, Key, WEIGHTS};
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::MemoryTier;
use core_contracts::names::StageKind::{
    Calibration, Export, Ingestion, Reconstruction, Solidification,
};
use core_contracts::names::{ExportFormat, JobState, StageKind, StepKind};
use orchestrator::host::Isolation;

use crate::fixture::{JOB, Order};
use crate::rig::{
    AppId, Rig, complete, find, finish, outcomes, runs, stored_manifest, stored_manifest_of,
};
use crate::scenario::{
    Action, DELIVERED, Fate, Interruption, Rule, Scenario, Step, Twist, WEIGHT, reported,
};

/// What a test returns: nothing, or what went wrong.
pub type Outcome = Result<(), String>;

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err(format!($($message)+));
        }
    };
}

macro_rules! equal {
    ($left:expr, $right:expr, $($message:tt)+) => {
        match (&$left, &$right) {
            (left, right) => {
                if left != right {
                    let what = format!($($message)+);
                    return Err(format!("{what}: {left:?} is not {right:?}"));
                }
            }
        }
    };
}

/// Declares the tests with the table that a runner goes through.
macro_rules! tests {
    ($($name:ident,)+) => {
        /// The name of every test.
        pub const NAMES: &[&str] = &[$(stringify!($name),)+];

        /// Runs the test called `name`.
        ///
        /// # Errors
        /// Returns what the test found wrong, or that there is no such test.
        pub async fn run(name: &str, rig: &dyn Rig) -> Outcome {
            match name {
                $(stringify!($name) => $name(rig).await,)+
                name => Err(format!("no test {name}")),
            }
        }
    };
}

tests! {
    boundary_ends_first,
    storage_exhausted,
    torn_publish,
    delivery,
    delivery_failure,
    delivery_repeat,
    marker_before_launch,
    terminate_and_reclaim,
    late_reply,
    artefacts_persist,
    corrupt_blob_replaced,
    adopt_final_commit,
    sha256_adapter,
    delivery_buffer,
    commits_survive_rejection,
    collect_unreferenced,
    storage_error,
    bit_flip_every_path,
    no_overwrite,
    bit_flip_commit,
    chunk_bound,
    step_down,
    bundle_round_trip,
    step_kind_routing,
    blocked_export,
    suspended_time,
    single_owner,
}

const HEAVY: [StageKind; 4] = [Ingestion, Calibration, Reconstruction, Solidification];
/// A limit that a hang exceeds soon and that no healthy mock meets, in milliseconds. A slow shared runner can hold a healthy one up for seconds.
pub const SHORT: u64 = 8000;

fn open() -> Step {
    Step::Open(JOB.to_owned(), false)
}

/// A scenario whose stages time out after [`SHORT`].
const fn hurried(mut scenario: Scenario) -> Scenario {
    scenario.limits = [SHORT, SHORT, SHORT, 100];
    scenario
}

/// The report that a finished application logged last.
fn last_report(log: &[String]) -> Result<JobManifest, String> {
    let line = log.iter().rev().find(|line| line.starts_with("report "));
    reported(line.ok_or("no report")?)
}

fn last_outcome(log: &[String]) -> String {
    outcomes(log).pop().unwrap_or_default()
}

/// The stages that ran, by the first word of each run.
fn stages(log: &[String]) -> Vec<String> {
    let first = |run: String| run.split(' ').next().unwrap_or_default().to_owned();
    runs(log).into_iter().map(first).collect()
}

/// Fails if a stage allocates while another boundary that allocates still lives. Decoders allocate nothing and are left out.
fn one_at_a_time(log: &[String]) -> Outcome {
    let mut live = BTreeSet::new();
    for (index, line) in log.iter().enumerate() {
        let mut words = line.split(' ');
        match (words.next(), words.next(), words.next()) {
            (Some("boundary"), Some(id), Some("started")) => {
                live.insert(id.to_owned());
            }
            (Some("boundary"), Some(id), Some("ended")) => {
                live.remove(id);
            }
            (Some("allocate"), ..) => {
                ensure!(live.len() == 1, "{live:?} live when line {index} allocates");
            }
            _ => {}
        }
    }
    Ok(())
}

async fn boundary_ends_first(rig: &dyn Rig) -> Outcome {
    // Success, error, crash, and exhausted memory, each followed by a stage or a retry.
    // A host that cannot end a stage starts it one tier lower.
    let first = if rig.traits().isolates {
        "balanced"
    } else {
        "reduced"
    };
    let mut commands = vec![
        String::new(),
        format!("fail@{first}"),
        format!("oom@{first}"),
    ];
    // A trap on a thread ends the whole application, which no stage can follow.
    if rig.traits().isolates {
        commands.push(format!("trap@{first}"));
    }
    for command in commands {
        rig.fresh().await?;
        let mut order = Order::new().told(Reconstruction, &command);
        order.photos.clear();
        let steps = vec![Step::Run, Step::Resume];
        let log = complete(rig, &Scenario::job(order, steps)).await?;
        one_at_a_time(&log).map_err(|error| format!("{command}: {error}"))?;
        let ran = stages(&log)
            .iter()
            .filter(|stage| **stage == Reconstruction.name())
            .count();
        equal!(ran, if command.is_empty() { 1 } else { 2 }, "{command}");
    }
    // Timeout and cancellation, each followed by a rerun. A thread that hangs cannot be ended, so it is only cancelled, and asked to stop itself.
    let stop = if rig.traits().isolates {
        "hang"
    } else {
        "poll"
    };
    let ways: &[bool] = if rig.traits().isolates {
        &[false, true]
    } else {
        &[true]
    };
    for cancelled in ways.iter().copied() {
        rig.fresh().await?;
        let mut order = Order::new().told(Reconstruction, stop);
        order.photos.clear();
        let steps = vec![Step::Run, Step::Resume];
        let mut scenario = Scenario::job(order, steps);
        if !cancelled {
            scenario = hurried(scenario);
        }
        let app = rig.start(&scenario).await?;
        if cancelled {
            // The command's name in the line of the run, since not every command writes a line of its own.
            let entered = format!("[{stop}]");
            let first = rig.wait(app, &entered, 0).await?;
            rig.cancel(app).await?;
            rig.wait(app, &entered, first + 1).await?;
            rig.cancel(app).await?;
        }
        let log = finish(rig, app, 0).await?;
        one_at_a_time(&log)?;
        let state = if cancelled {
            JobState::Cancelled
        } else {
            JobState::TimedOut
        };
        equal!(
            outcomes(&log)[2..],
            [state.to_string(), state.to_string()],
            "two attempts"
        );
    }
    if rig.traits().processes {
        orphans_end_first(rig).await?;
    }
    Ok(())
}

/// The orchestrator alone is killed. Its helper ends by itself or, if it is stopped and cannot, by the hand of the next instance.
async fn orphans_end_first(rig: &dyn Rig) -> Outcome {
    rig.fresh().await?;
    let mut order = Order::new().told(Reconstruction, "hang@balanced");
    order.photos.clear();
    let app = rig.start(&Scenario::job(order, vec![Step::Run])).await?;
    rig.wait(app, "hang geometry", 0).await?;
    rig.kill(app).await?;
    let killed = rig.log().await?.len();
    let log = complete(rig, &Scenario::relaunch(vec![Step::Run])).await?;
    let ended = find(&log, "orphan helper-", 0)?;
    let allocated = find(&log, "allocate", 0)?;
    ensure!(
        ended < allocated,
        "the retry allocated before the orphan had ended"
    );
    ensure!(
        killed > 0 && last_outcome(&log) == "completed",
        "the retry did not complete"
    );
    Ok(())
}

async fn storage_exhausted(rig: &dyn Rig) -> Outcome {
    // Three stages are committed. Then every write of data is refused, and those of the state record are served only from the reserve.
    let command = format!("weight:{WEIGHT}");
    let order = Order::new().weighted(Solidification, &command, WEIGHT, None);
    let prepared = vec![Step::View(Reconstruction)];
    rig.fresh().await?;
    complete(rig, &Scenario::job(order.clone(), prepared)).await?;
    let committed = stored_manifest(rig).await?;
    equal!(committed.stages.len(), 3, "committed stages");

    // The weight is not stored yet, so the fourth stage would wait for it. Without a weight it starts, and its marker is the last thing that finds room.
    let mut plain = order.clone();
    plain.components.clear();
    let full = Scenario::relaunch(vec![
        Step::Submit(plain),
        Step::Arm,
        Step::Run,
        Step::AddInput("one more photograph".to_owned()),
        Step::AddWeight,
        Step::Report,
    ]);
    // The reserve is for the state record alone, so data finds no room even once it is given up.
    let data = |item: &str| Rule::new("create", item, Action::Refuse(Refusal::Full));
    let record = Rule {
        skip: 1,
        ..Rule::new("create", JOBS, Action::FullButForReserve)
    };
    let full = full.with(data(BLOBS)).with(data(WEIGHTS)).with(record);
    let full = full.with(data(BLOBS).in_boundary());
    let from = rig.log().await?.len();
    let app = rig.start(&full).await?;
    let log = finish(rig, app, from).await?;
    let report = last_report(&log)?;
    equal!(report.state, JobState::StorageExhausted, "state");
    let kinds: BTreeSet<_> = report
        .troubles
        .iter()
        .map(|(item, _)| match item {
            Item::Artefact(_) => "artefact",
            Item::Input(_) => "input",
            Item::Weight(name) if name == WEIGHT => "weight",
            _ => "other",
        })
        .collect();
    equal!(
        kinds,
        BTreeSet::from(["artefact", "input", "weight"]),
        "named items"
    );
    let recorded = stored_manifest(rig).await?;
    equal!(recorded.troubles, report.troubles, "the record on disk");

    let steps = vec![Step::AddWeight, Step::Resume, Step::Report];
    let log = complete(rig, &Scenario::relaunch(steps)).await?;
    equal!(outcomes(&log)[0], "owned storage-exhausted", "relaunch");
    equal!(last_report(&log)?.state, JobState::Completed, "resumed");
    equal!(
        stages(&log),
        [Solidification.name(), Export.name()],
        "stages after the checkpoint"
    );
    ensure!(
        runs(&log)[0].contains(heavy_tiers(rig)),
        "the tier changed: {log:?}"
    );

    unrecorded(rig, Refusal::Full, JobState::StorageExhausted).await
}

/// Nothing can be written any more, the job's state neither, and then the application dies. A relaunch must find the fault, and not take the marker for exhausted memory.
async fn unrecorded(rig: &dyn Rig, refusal: Refusal, state: JobState) -> Outcome {
    // The capacity is refused when it is asked for, or only when the test write is made.
    for call in ["preallocate", "write"] {
        rig.fresh().await?;
        let order = Order::new().told(Reconstruction, "tile");
        let prepared = Scenario::job(order, vec![Step::View(Calibration)]);
        complete(rig, &prepared).await?;
        let marker = Rule {
            skip: 1,
            ..Rule::new("create", "", Action::Refuse(refusal))
        };
        let in_stage = Rule::new("create", BLOBS, Action::Refuse(refusal)).in_boundary();
        let steps = vec![Step::Arm, Step::Run, Step::Report, Step::Hold];
        let scenario = Scenario::relaunch(steps).with(marker).with(in_stage);
        let app = rig.start(&scenario).await?;
        let held = rig.wait(app, "holding", 0).await?;
        let log = rig.log().await?;
        equal!(
            last_report(&log[..held])?.state,
            state,
            "the state in memory"
        );
        rig.kill(app).await?;
        ensure!(
            stored_manifest(rig).await?.marker.is_some(),
            "the record was written after all"
        );

        let refused = Rule::new(call, "", Action::Refuse(refusal));
        let again = Scenario::relaunch(vec![Step::Report]).with(refused);
        let log = complete(rig, &again).await?;
        equal!(
            outcomes(&log)[0],
            format!("owned {state}"),
            "relaunch, {call} refused"
        );
        ensure!(
            last_report(&log)?.configuration.is_none(),
            "a tier was lost"
        );

        // The fault goes while the application runs, as one that the user has dealt with.
        let steps = vec![Step::Heal, Step::Resume, Step::Report];
        let refused = Rule::new(call, "", Action::Refuse(refusal));
        let log = complete(rig, &Scenario::relaunch(steps).with(refused)).await?;
        let report = last_report(&log)?;
        equal!(report.state, JobState::Completed, "healed");
        let run = runs(&log)
            .into_iter()
            .find(|run| run.starts_with(Reconstruction.name()));
        ensure!(
            run.is_some_and(|run| run.contains(heavy_tiers(rig))),
            "the tier changed"
        );
    }
    Ok(())
}

/// The calls that write, on any host.
fn writes(rig: &dyn Rig) -> Vec<&'static str> {
    let traits = rig.traits();
    vec![
        "create",
        "preallocate",
        "write",
        traits.flush,
        traits.publish,
        "claim",
    ]
}

async fn torn_publish(rig: &dyn Rig) -> Outcome {
    let mut torn = 0;
    for call in writes(rig) {
        for step in 0.. {
            rig.fresh().await?;
            let rule = Rule::new(call, "", Action::Pause).once_after(step);
            let steps = vec![Step::PrepareTorn, Step::Arm, Step::PublishAll];
            let mut scenario = Scenario::new(steps).with(rule);
            scenario.piece = Some(scenario.chunk / 2);
            let app = rig.start(&scenario).await?;
            let stopped = rig.wait(app, "paused ", 0).await;
            if stopped.is_err() {
                let log = finish(rig, app, 0).await?;
                equal!(last_outcome(&log), "ok", "the write without a death");
                flushed_first(rig, &log)?;
                break;
            }
            torn += 1;
            rig.kill(app).await?;
            let log = complete(rig, &Scenario::new(vec![Step::CheckTorn])).await?;
            equal!(last_outcome(&log), "ok", "a death at {call} {step}");
        }
    }
    ensure!(torn > 20, "only {torn} steps were interrupted");
    Ok(())
}

/// Every item that became visible was handed to the device first.
fn flushed_first(rig: &dyn Rig, log: &[String]) -> Outcome {
    let traits = rig.traits();
    let (publish, flush) = (
        format!("call {} ", traits.publish),
        format!("call {} ", traits.flush),
    );
    let mut flushed = BTreeSet::new();
    let mut published = 0;
    for line in log {
        if let Some(item) = line.strip_prefix(&flush) {
            flushed.insert(item);
        } else if let Some(items) = line.strip_prefix(&publish) {
            for item in items.split(' ') {
                ensure!(
                    flushed.remove(item),
                    "{item} was published before it was flushed"
                );
                published += 1;
            }
        }
    }
    ensure!(published > 5, "only {published} items were published");
    Ok(())
}

/// A completed job whose export is there to deliver.
async fn finished_job(rig: &dyn Rig, size: u64) -> Outcome {
    rig.fresh().await?;
    let mut order = Order::new().told(Export, &format!("file:{size}"));
    order.photos.clear();
    let log = complete(rig, &Scenario::job(order, vec![Step::Run])).await?;
    equal!(last_outcome(&log), "completed", "the job to deliver");
    Ok(())
}

/// The bytes that the two delivered files must have.
async fn expected_files(rig: &dyn Rig) -> Result<Vec<(String, Vec<u8>)>, String> {
    use core_contracts::schema::Export;
    let manifest = stored_manifest(rig).await?;
    let record = |address: &ContentAddress| {
        let record = manifest.artefacts.get(address);
        record
            .cloned()
            .ok_or_else(|| format!("{address} is not named"))
    };
    let mut files = Vec::new();
    let read = async |address: ContentAddress| -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        for chunk in record(&address)?.chunks {
            bytes.extend(
                rig.read(&Key::blob(chunk))
                    .await?
                    .ok_or("a chunk is gone")?,
            );
        }
        Ok(bytes)
    };
    let export = manifest
        .outputs
        .get(&StageKind::Export)
        .ok_or("no export")?[0];
    let export: Export = core_contracts::artefact::decode(&read(export).await?)
        .map_err(|error| error.to_string())?;
    for (name, address) in DELIVERED.iter().zip([export.sidecar, export.file]) {
        files.push(((*name).to_owned(), read(address).await?));
    }
    Ok(files)
}

/// No partial file has a final name, and the export is never there without its sidecar.
async fn sound_destination(rig: &dyn Rig, expected: &[(String, Vec<u8>)]) -> Outcome {
    let found = rig.delivered().await?;
    let whole = |name: &str| {
        let mut found = found.iter().filter(|(found, _)| found == name);
        found
            .next()
            .map(|(_, bytes)| expected.iter().any(|(n, b)| n == name && b == bytes))
    };
    let [sidecar, export] = DELIVERED;
    ensure!(
        whole(sidecar) != Some(false),
        "a partial sidecar has its final name"
    );
    ensure!(
        whole(export) != Some(false),
        "a partial export has its final name"
    );
    ensure!(
        whole(export).is_none() || whole(sidecar) == Some(true),
        "an export without its sidecar"
    );
    Ok(())
}

/// The calls of a delivery into a folder.
fn delivery_calls(rig: &dyn Rig) -> Vec<String> {
    let calls = ["create", "write", rig.traits().flush, "read", "rename"];
    calls.iter().map(|call| format!("deliver {call}")).collect()
}

async fn delivery(rig: &dyn Rig) -> Outcome {
    finished_job(rig, 200_000).await?;
    let expected = expected_files(rig).await?;
    if !rig.traits().browser {
        for call in delivery_calls(rig) {
            for (action, skip) in [Action::Pause, Action::Refuse(Refusal::Device)]
                .into_iter()
                .flat_map(|action| [(action, 0), (action, 1)])
            {
                rig.clear_delivered().await?;
                let rule = Rule::new(&call, "", action).once_after(skip);
                let scenario = Scenario::relaunch(vec![Step::Deliver(false)]).with(rule);
                let from = rig.log().await?.len();
                let app = rig.start(&scenario).await?;
                if action == Action::Pause {
                    rig.wait(app, "paused ", from).await?;
                    rig.kill(app).await?;
                } else {
                    let log = finish(rig, app, from).await?;
                    ensure!(
                        last_outcome(&log).starts_with("Err("),
                        "an error at {call} was lost"
                    );
                }
                sound_destination(rig, &expected)
                    .await
                    .map_err(|e| format!("{call} {skip}: {e}"))?;
            }
        }
        // A byte that changes in the temporary file after it was written.
        rig.clear_delivered().await?;
        let rule = Rule::new("deliver read", "", Action::Pause).once_after(1);
        let from = rig.log().await?.len();
        let app = rig
            .start(&Scenario::relaunch(vec![Step::Deliver(false)]).with(rule))
            .await?;
        rig.wait(app, "paused ", from).await?;
        let files = rig.delivered().await?;
        let temporary = files
            .iter()
            .map(|(name, _)| name)
            .find(|name| !DELIVERED.contains(&name.as_str()));
        rig.flip_delivered(temporary.ok_or("no temporary file")?)
            .await?;
        rig.release().await?;
        let log = finish(rig, app, from).await?;
        ensure!(
            last_outcome(&log).starts_with("Err("),
            "a changed file was delivered"
        );
        ensure!(
            rig.delivered()
                .await?
                .iter()
                .all(|(name, _)| name != DELIVERED[1]),
            "it has its final name"
        );

        rig.clear_delivered().await?;
        let log = complete(rig, &Scenario::relaunch(vec![Step::Deliver(false)])).await?;
        equal!(
            last_outcome(&log),
            "Ok(Saved)",
            "a delivery without a fault"
        );
        equal!(rig.delivered().await?.len(), 2, "files after a delivery");
        for name in DELIVERED {
            let flush = find(
                &log,
                &format!("call deliver {} {name}", rig.traits().flush),
                0,
            )?;
            let rename = find(&log, &format!("call deliver rename {name}"), 0)?;
            ensure!(flush < rename, "{name} was renamed before it was flushed");
        }
        sound_destination(rig, &expected).await?;
    }
    let log = complete(rig, &Scenario::relaunch(vec![Step::Deliver(true)])).await?;
    equal!(last_outcome(&log), "Ok(HandedOver)", "a hand-over");
    ensure!(
        !log.iter().any(|line| line.contains("Saved")),
        "a hand-over is reported as saved"
    );
    Ok(())
}

async fn delivery_failure(rig: &dyn Rig) -> Outcome {
    finished_job(rig, 1000).await?;
    let browser = rig.traits().browser;
    let calls = if browser {
        vec![
            "hand over begin".to_owned(),
            "hand over append".to_owned(),
            "hand over finish".to_owned(),
        ]
    } else {
        delivery_calls(rig)
    };
    for call in calls {
        rig.clear_delivered().await?;
        let rule = Rule::new(&call, "", Action::Refuse(Refusal::Device)).once_after(1);
        let log = complete(
            rig,
            &Scenario::relaunch(vec![Step::Deliver(browser)]).with(rule),
        )
        .await?;
        let shown = last_outcome(&log);
        ensure!(
            shown.starts_with("Err(Destination"),
            "{call} failed and {shown} was shown"
        );
        ensure!(
            shown.contains(DELIVERED[1]),
            "{shown} does not name the file"
        );
        ensure!(
            shown.contains("destination"),
            "{shown} does not name the destination"
        );
    }
    // A delivery that dies with the application leaves no record, and the next start reports nothing.
    let call = if browser {
        "hand over append"
    } else {
        "deliver write"
    };
    let rule = Rule::new(call, "", Action::Pause).once_after(1);
    let from = rig.log().await?.len();
    let app = rig
        .start(&Scenario::relaunch(vec![Step::Deliver(browser)]).with(rule))
        .await?;
    rig.wait(app, "paused ", from).await?;
    rig.kill(app).await?;
    let log = complete(rig, &Scenario::relaunch(vec![Step::Report])).await?;
    let report = last_report(&log)?;
    ensure!(
        report.state == JobState::Completed && report.diagnostic.is_none(),
        "a death was reported"
    );
    Ok(())
}

async fn delivery_repeat(rig: &dyn Rig) -> Outcome {
    finished_job(rig, 200_000).await?;
    let expected = expected_files(rig).await?;
    let browser = rig.traits().browser;
    let call = if browser {
        "hand over append"
    } else {
        "deliver write"
    };
    for action in [Action::Refuse(Refusal::Device), Action::Pause] {
        rig.clear_delivered().await?;
        let rule = Rule::new(call, "", action).once_after(1);
        let from = rig.log().await?.len();
        let app = rig
            .start(&Scenario::relaunch(vec![Step::Deliver(browser)]).with(rule))
            .await?;
        if action == Action::Pause {
            rig.wait(app, "paused ", from).await?;
            rig.kill(app).await?;
        } else {
            finish(rig, app, from).await?;
        }
        rig.clear_delivered().await?;
        let log = complete(rig, &Scenario::relaunch(vec![Step::Deliver(browser)])).await?;
        ensure!(
            last_outcome(&log).starts_with("Ok("),
            "the repeat failed: {log:?}"
        );
        ensure!(find(&log, "launch", 0).is_err(), "the repeat ran a stage");
        let mut found = rig.delivered().await?;
        found.sort();
        let mut expected = expected.clone();
        expected.sort();
        let sizes = |files: &[(String, Vec<u8>)]| -> Vec<(String, usize)> {
            let size = |(name, bytes): &(String, Vec<u8>)| (name.clone(), bytes.len());
            files.iter().map(size).collect()
        };
        ensure!(
            found == expected,
            "the repeat delivered {:?} and not {:?}",
            sizes(&found),
            sizes(&expected)
        );
    }
    Ok(())
}

/// The tiers and backend of a heavy stage's first run: a host that cannot end a stage starts it a memory tier lower.
fn heavy_tiers(rig: &dyn Rig) -> &'static str {
    if rig.traits().isolates {
        "balanced balanced gpu"
    } else {
        "reduced balanced gpu"
    }
}

async fn marker_before_launch(rig: &dyn Rig) -> Outcome {
    let targets = HEAVY.iter().map(|stage| (*stage, ExportFormat::ThreeMf));
    for (index, (stage, format)) in targets.chain([(Export, ExportFormat::Step)]).enumerate() {
        rig.fresh().await?;
        let mut order = Order::new().told(stage, "salt:marked");
        order.format = format;
        order.photos.clear();
        let pause = Rule::new("launch", "", Action::Pause).once_after(index as u64);
        let app = rig
            .start(&Scenario::job(order.clone(), vec![Step::Run]).with(pause))
            .await?;
        rig.wait(app, "paused launch", 0).await?;
        rig.kill(app).await?;
        let (manifest, key) = stored_manifest_of(rig, JOB).await?;
        let marker = manifest
            .marker
            .ok_or_else(|| format!("{stage} has no marker"))?;
        equal!(marker.stage, stage, "the marker's stage");
        equal!(Some(marker.token), manifest.active, "the marker's token");
        equal!(
            Some(marker.token.0),
            key.generation(),
            "the token's generation"
        );
        let kind = if stage == Export {
            StepKind::ExactExport
        } else {
            StepKind::Stage
        };
        equal!(marker.step_kind, kind, "the marker's step");
        // A host that cannot end a stage starts a heavy one a tier lower.
        let tier = if stage.is_heavy() && !rig.traits().isolates {
            MemoryTier::Reduced
        } else {
            MemoryTier::Balanced
        };
        equal!(marker.memory_tier, tier, "the marker's tier");
        equal!(marker.backend, "gpu", "the marker's backend");
        equal!(
            marker.component.as_deref(),
            Some("salt:marked"),
            "the marker's component"
        );
    }
    // A marker that cannot be written keeps the stage from starting and names the cause.
    for (refusal, state) in [
        (Refusal::Full, JobState::StorageExhausted),
        (Refusal::Permission, JobState::StorageError),
    ] {
        rig.fresh().await?;
        let mut order = Order::new();
        order.photos.clear();
        let rule = Rule::new("create", JOBS, Action::Refuse(refusal)).once_after(0);
        let scenario = Scenario::job(order, vec![Step::Arm, Step::Run, Step::Report]).with(rule);
        let log = complete(rig, &scenario).await?;
        ensure!(
            find(&log, "launch", 0).is_err(),
            "{refusal:?}: a stage started without a marker"
        );
        equal!(last_report(&log)?.state, state, "{refusal:?}");
    }
    Ok(())
}

async fn terminate_and_reclaim(rig: &dyn Rig) -> Outcome {
    let traits = rig.traits();
    let command = if traits.isolates {
        "scratch,hang"
    } else {
        "scratch,poll"
    };
    let mark = format!("call {} {JOBS}", traits.publish);
    for cancelled in [true, false] {
        for held in [false, true] {
            rig.fresh().await?;
            let mut order = Order::new().told(Reconstruction, command);
            order.photos.clear();
            let steps = vec![Step::Run, Step::Report, Step::Heal, Step::Collect];
            let mut scenario = Scenario::job(order, steps);
            if !cancelled {
                scenario = hurried(scenario);
                // A stage that polls reports work units, so only a stage that hangs can time out.
                if !traits.isolates {
                    continue;
                }
            }
            if held {
                scenario = scenario.with(Rule::new(
                    "delete",
                    "scratch",
                    Action::Refuse(Refusal::Permission),
                ));
            }
            let app = rig.start(&scenario).await?;
            let hung = rig.wait(app, "scratch 7 bytes", 0).await?;
            if cancelled {
                rig.cancel(app).await?;
            }
            let log = finish(rig, app, 0).await?;
            let ended = find(&log, " ended ", hung)?;
            let released = find(&log, "handles released", hung)?;
            let gone = find(&log, if held { "quarantined" } else { "deleted" }, hung)?;
            let marked = find(&log, &mark, hung)?;
            ensure!(
                ended < released && released < gone && gone < marked,
                "ended {ended}, released {released}, gone {gone}, marked {marked}"
            );
            let state = if cancelled {
                JobState::Cancelled
            } else {
                JobState::TimedOut
            };
            equal!(last_report(&log)?.state, state, "the job");
            ensure!(
                !last_report(&log)?.stages.contains_key(&Reconstruction),
                "the stage succeeded"
            );
            let left = rig.stored().await?;
            ensure!(
                !left
                    .iter()
                    .any(|(name, _)| name.contains("scratch") || name.starts_with("quarantine")),
                "a scratch file is left: {left:?}"
            );
            if held {
                let healed = find(&log, "healed", marked)?;
                find(&log, "deleted", healed)?;
                let read = log[gone..]
                    .iter()
                    .any(|line| line.contains("call read scratch"));
                ensure!(!read, "a quarantined file was read");
            }
        }
    }
    // A cancelled export of either kind ends alone, and the job exports again.
    for format in [ExportFormat::ThreeMf, ExportFormat::Step] {
        rig.fresh().await?;
        let isolated = traits.isolates && format == ExportFormat::Step;
        let command = if isolated || traits.browser {
            "hang"
        } else {
            "poll"
        };
        let mut order = Order::new();
        order.photos.clear();
        let steps = vec![
            Step::Run,
            Step::Submit(order.clone().told(Export, command)),
            Step::Run,
            Step::Report,
        ];
        let mut first = Scenario::job(order.clone(), steps);
        // The second submission asks for another format, so the export has to run again.
        if let Some(Step::Submit(second)) = first.steps.get_mut(3) {
            second.format = if format == ExportFormat::Step {
                format
            } else {
                ExportFormat::Stl
            };
        }
        let app = rig.start(&first).await?;
        let begun = rig.wait(app, &format!("[{command}]"), 0).await?;
        rig.cancel(app).await?;
        let log = finish(rig, app, 0).await?;
        let report = last_report(&log)?;
        ensure!(
            report.stages.contains_key(&Solidification),
            "a committed stage is gone"
        );
        ensure!(
            report.active.is_none() && report.marker.is_none(),
            "the attempt is not over"
        );
        equal!(
            report.state,
            JobState::Running,
            "the job that was submitted again"
        );
        let mut again = order.clone();
        again.format = if format == ExportFormat::Step {
            format
        } else {
            ExportFormat::Stl
        };
        let steps = vec![Step::Submit(again), Step::Run];
        let log = complete(rig, &Scenario::relaunch(steps)).await?;
        equal!(
            last_outcome(&log),
            "completed",
            "the export after a cancelled one"
        );
        ensure!(begun > 0, "no export began");
    }
    Ok(())
}

async fn late_reply(rig: &dyn Rig) -> Outcome {
    let isolates = rig.traits().isolates;
    let stop = if isolates { "hang" } else { "poll" };
    // Cancellation.
    rig.fresh().await?;
    let mut order = Order::new().told(Reconstruction, stop);
    order.photos.clear();
    let steps = vec![
        Step::Run,
        Step::Replay(Reconstruction),
        Step::Replay(Export),
    ];
    let app = rig.start(&Scenario::job(order.clone(), steps)).await?;
    rig.wait(app, &format!("[{stop}]"), 0).await?;
    rig.cancel(app).await?;
    let mut logs = vec![finish(rig, app, 0).await?];
    // Relaunch after a death.
    rig.fresh().await?;
    let app = rig
        .start(&Scenario::job(order.clone(), vec![Step::Run]))
        .await?;
    rig.wait(app, &format!("[{stop}]"), 0).await?;
    rig.kill(app).await?;
    let steps = vec![Step::Replay(Reconstruction), Step::Replay(Export)];
    logs.push(complete(rig, &Scenario::relaunch(steps)).await?);
    // Timeout, and an export that is over.
    if isolates {
        rig.fresh().await?;
        let steps = vec![Step::Run, Step::Replay(Reconstruction)];
        logs.push(complete(rig, &hurried(Scenario::job(order.clone(), steps))).await?);
    }
    rig.fresh().await?;
    let mut done = Order::new();
    done.photos.clear();
    let steps = vec![
        Step::Run,
        Step::Replay(Export),
        Step::Replay(Solidification),
    ];
    logs.push(complete(rig, &Scenario::job(done, steps)).await?);
    for log in logs {
        let replays = outcomes(&log)
            .into_iter()
            .filter(|outcome| outcome.starts_with("accepted "));
        let mut seen = 0;
        for replay in replays {
            let right = replay.starts_with("accepted 0 of ") && replay.ends_with("unchanged true");
            ensure!(right, "a late reply changed something: {replay}");
            ensure!(
                !replay.starts_with("accepted 0 of 1 "),
                "no token had been issued: {replay}"
            );
            seen += 1;
        }
        ensure!(seen > 0, "nothing was replayed: {log:?}");
    }
    Ok(())
}

async fn artefacts_persist(rig: &dyn Rig) -> Outcome {
    use core_contracts::stage::Exchange as _;
    for (index, stage) in [Calibration, Reconstruction, Solidification, Export]
        .iter()
        .enumerate()
    {
        rig.fresh().await?;
        let mut order = Order::new();
        order.photos.clear();
        let pause = Rule::new("launch", "", Action::Pause).once_after(index as u64 + 1);
        let app = rig
            .start(&Scenario::job(order, vec![Step::Run]).with(pause))
            .await?;
        rig.wait(app, "paused launch", 0).await?;
        // The next stage has not started, and everything that the ones before it gave is on the disk.
        let manifest = stored_manifest(rig).await?;
        equal!(manifest.stages.len(), index + 1, "stages before {stage}");
        for record in manifest.stages.values() {
            for named in record.output.artefacts() {
                let stored = manifest
                    .artefacts
                    .get(&named.address)
                    .ok_or("an output is not named")?;
                for chunk in &stored.chunks {
                    ensure!(
                        rig.read(&Key::blob(*chunk)).await?.is_some(),
                        "{chunk} is not stored"
                    );
                }
            }
        }
        rig.kill(app).await?;
        let log = complete(rig, &Scenario::relaunch(vec![Step::Run])).await?;
        equal!(last_outcome(&log), "completed", "after a relaunch");
        let first = stages(&log)[0].clone();
        equal!(first, stage.name(), "the first stage after a relaunch");
    }
    Ok(())
}

async fn corrupt_blob_replaced(rig: &dyn Rig) -> Outcome {
    let command = format!("weight:{WEIGHT}");
    let mut order = Order::new().weighted(Reconstruction, &command, WEIGHT, None);
    order.calibrated = true;
    for what in ["input", "artefact", "weight"] {
        rig.fresh().await?;
        let mut scenario = Scenario::job(order.clone(), vec![Step::View(Ingestion)]);
        scenario.steps.insert(1, Step::AddWeight);
        complete(rig, &scenario).await?;
        let manifest = stored_manifest(rig).await?;
        let (key, supply) = match what {
            "input" => {
                let request = manifest.request.clone().ok_or("no request")?;
                let signal = manifest.artefacts[&request.signals[0].address()].chunks[0];
                let key = Key::blob(signal);
                let bytes = rig.read(&key).await?.ok_or("the signal is gone")?;
                let bytes = String::from_utf8(bytes).map_err(|error| error.to_string())?;
                (key, Some(Step::AddInput(bytes)))
            }
            "artefact" => (coverage(&manifest)?, None),
            _ => {
                let stored = rig.stored().await?;
                let mut names = stored
                    .iter()
                    .filter_map(|(name, _)| name.strip_prefix(WEIGHTS));
                let chunk = names
                    .find_map(|digest| digest.parse().ok())
                    .ok_or("no weight")?;
                (Key::weight(chunk), Some(Step::AddWeight))
            }
        };
        let right = rig.read(&key).await?.ok_or("the item is gone")?;
        rig.flip(&key).await?;
        let log = complete(rig, &Scenario::relaunch(vec![Step::Run])).await?;
        equal!(
            last_outcome(&log),
            "artefact-evicted",
            "the {what} is damaged"
        );
        ensure!(
            rig.read(&key).await?.is_none(),
            "the {what} is still at its address"
        );
        find(&log, "quarantined", 0)?;
        let mut steps: Vec<_> = supply.into_iter().collect();
        steps.push(Step::Resume);
        let log = complete(rig, &Scenario::relaunch(steps)).await?;
        equal!(
            last_outcome(&log),
            "completed",
            "after the {what} was replaced"
        );
        equal!(
            rig.read(&key).await?,
            Some(right),
            "the {what} after its replacement"
        );
    }
    Ok(())
}

/// The mask's pixels, which only the third stage reads, and only through its own boundary.
fn coverage(manifest: &JobManifest) -> Result<Key, String> {
    let mask = &manifest.artefacts[&manifest.outputs[&Ingestion][1]];
    let made = |address: &&ContentAddress| {
        let record = manifest.artefacts.get(*address);
        record.is_some_and(|record| record.produced_by.is_some())
    };
    let address = mask
        .references
        .iter()
        .find(made)
        .ok_or("the mask has no pixels")?;
    Ok(Key::blob(manifest.artefacts[address].chunks[0]))
}

async fn adopt_final_commit(rig: &dyn Rig) -> Outcome {
    let twisted = |event, message, command: &str| {
        let mut order = Order::new().told(Reconstruction, command);
        order.photos.clear();
        let mut scenario = Scenario::job(order, vec![Step::Run, Step::Report]);
        scenario.twist = Some(Twist {
            stage: Reconstruction,
            event,
            message,
        });
        // The interruption counts as one tick, which exceeds the limits, and no real one comes while the test runs.
        scenario.limits = [60_000, 60_000, 60_000, 90_000];
        scenario
    };
    for event in [Interruption::Cancel, Interruption::Timeout] {
        for message in [Fate::Received, Fate::ArrivesLate] {
            rig.fresh().await?;
            let log = complete(rig, &twisted(event, message, "wait:200")).await?;
            let report = last_report(&log)?;
            ensure!(
                report.stages.contains_key(&Reconstruction),
                "{event:?} {message:?}: not adopted"
            );
            let state = match event {
                Interruption::Cancel => JobState::Cancelled,
                Interruption::Timeout => JobState::Completed,
            };
            equal!(report.state, state, "{event:?} {message:?}");
            ensure!(report.active.is_none(), "the token is not retired");
        }
        for message in [Fate::Lost, Fate::NamesMissing] {
            rig.fresh().await?;
            let log = complete(rig, &twisted(event, message, "tile")).await?;
            let report = last_report(&log)?;
            ensure!(
                !report.stages.contains_key(&Reconstruction),
                "{event:?} {message:?}: adopted"
            );
            let state = match event {
                Interruption::Cancel => JobState::Cancelled,
                Interruption::Timeout => JobState::TimedOut,
            };
            equal!(report.state, state, "{event:?} {message:?}");
        }
        // A blob of the output changes before the orchestrator acts on the message that names it.
        rig.fresh().await?;
        let pause = Rule::new("interrupted after the message", "", Action::Pause);
        let app = rig
            .start(&twisted(event, Fate::Damaged, "salt:damaged").with(pause))
            .await?;
        rig.wait(app, "paused interrupted", 0).await?;
        let known = stored_manifest(rig).await?;
        for (name, _) in rig.stored().await? {
            let chunk = name
                .strip_prefix(BLOBS)
                .and_then(|digest| digest.parse().ok());
            if let Some(chunk) = chunk
                && !known
                    .artefacts
                    .values()
                    .any(|record| record.chunks.contains(&chunk))
            {
                rig.flip(&Key::blob(chunk)).await?;
            }
        }
        rig.release().await?;
        let log = finish(rig, app, 0).await?;
        let report = last_report(&log)?;
        ensure!(
            !report.stages.contains_key(&Reconstruction),
            "{event:?}: damaged output adopted"
        );
    }
    // A tile that is committed while the stage still works is no output of the stage.
    if rig.traits().isolates {
        rig.fresh().await?;
        let mut order = Order::new().told(Reconstruction, "tile,hang");
        order.photos.clear();
        let app = rig
            .start(&Scenario::job(order, vec![Step::Run, Step::Report]))
            .await?;
        rig.wait(app, "hang geometry", 0).await?;
        rig.cancel(app).await?;
        let log = finish(rig, app, 0).await?;
        ensure!(
            !last_report(&log)?.stages.contains_key(&Reconstruction),
            "a tile was adopted"
        );
    }
    // A death at each write step of the adoption.
    for call in writes(rig) {
        for step in 0.. {
            rig.fresh().await?;
            let mut scenario = twisted(Interruption::Cancel, Fate::Received, "");
            // What the stages before wrote does not count.
            let rule = Rule::new(call, "", Action::Pause).once_after(step);
            scenario.rules.push(Rule {
                after: Some("interrupted".to_owned()),
                ..rule
            });
            let app = rig.start(&scenario).await?;
            if rig.wait(app, "paused ", 0).await.is_err() {
                finish(rig, app, 0).await?;
                break;
            }
            rig.kill(app).await?;
            let manifest = stored_manifest(rig).await?;
            let adopted = manifest.stages.contains_key(&Reconstruction);
            let retired = manifest.active.is_none() && manifest.state == JobState::Cancelled;
            ensure!(
                adopted == retired,
                "{call} {step}: adopted {adopted}, retired {retired}"
            );
        }
    }
    Ok(())
}

async fn conform(rig: &dyn Rig, case: &str) -> Result<Vec<String>, String> {
    rig.fresh().await?;
    let log = complete(rig, &Scenario::new(vec![Step::Conform(case.to_owned())])).await?;
    equal!(last_outcome(&log), "ok", "{case}");
    Ok(log)
}

async fn sha256_adapter(rig: &dyn Rig) -> Outcome {
    let log = conform(rig, "sha256").await?;
    if rig.traits().browser {
        find(&log, "call SubtleCrypto.digest", 0)?;
    }
    Ok(())
}

async fn no_overwrite(rig: &dyn Rig) -> Outcome {
    conform(rig, "no_overwrite").await.map(drop)
}

async fn bit_flip_commit(rig: &dyn Rig) -> Outcome {
    conform(rig, "bit_flip_commit").await.map(drop)
}

async fn chunk_bound(rig: &dyn Rig) -> Outcome {
    conform(rig, "chunk_bound").await.map(drop)
}

/// `export_buffer_max` and `store_chunk_max` of the project's thresholds, in bytes.
const EXPORT_BUFFER_MAX: u64 = 64 << 20;
const STORE_CHUNK_MAX: usize = 4 << 20;

/// The peak that each measured step of a log reports, in order.
fn peaks(log: &[String]) -> Vec<u64> {
    let peaks = log.iter().filter_map(|line| line.strip_prefix("peak "));
    peaks.filter_map(|peak| peak.parse().ok()).collect()
}

async fn delivery_buffer(rig: &dyn Rig) -> Outcome {
    rig.fresh().await?;
    let size = 3 * EXPORT_BUFFER_MAX;
    let mut order = Order::new().told(Export, &format!("file:{size}"));
    order.photos.clear();
    let mut scenario = Scenario::job(order, vec![Step::Run]);
    scenario.chunk = STORE_CHUNK_MAX;
    let log = complete(rig, &scenario).await?;
    equal!(last_outcome(&log), "completed", "the large export");
    let ways = if rig.traits().browser {
        vec![true]
    } else {
        vec![false, true]
    };
    for by_hand_over in ways {
        let mut scenario = Scenario::relaunch(vec![Step::Deliver(by_hand_over)]);
        scenario.chunk = STORE_CHUNK_MAX;
        let log = complete(rig, &scenario).await?;
        ensure!(
            last_outcome(&log).starts_with("Ok("),
            "the delivery failed: {log:?}"
        );
        let peak = peaks(&log).pop().ok_or("no peak was measured")?;
        ensure!(
            peak >= STORE_CHUNK_MAX as u64,
            "a peak of {peak} bytes was not measured right"
        );
        ensure!(peak <= EXPORT_BUFFER_MAX, "a delivery held {peak} bytes");
        rig.clear_delivered().await?;
    }
    Ok(())
}

async fn commits_survive_rejection(rig: &dyn Rig) -> Outcome {
    for refusal in [Refusal::Full, Refusal::Permission, Refusal::Device] {
        rig.fresh().await?;
        let steps = vec![
            Step::PrepareTorn,
            Step::SweepRejections(refusal),
            Step::CheckTorn,
        ];
        let log = complete(rig, &Scenario::new(steps)).await?;
        equal!(outcomes(&log), ["ok", "ok", "ok"], "{refusal:?}");
        let refused = log
            .iter()
            .filter(|line| line.starts_with("refused "))
            .count();
        ensure!(refused > 20, "only {refused} calls were refused");
    }
    Ok(())
}

async fn collect_unreferenced(rig: &dyn Rig) -> Outcome {
    let names = async |prefix: &str| -> Result<BTreeSet<String>, String> {
        let stored = rig.stored().await?.into_iter().map(|(name, _)| name);
        Ok(stored.filter(|name| name.starts_with(prefix)).collect())
    };
    let named_by = async |jobs: &[&str]| -> Result<BTreeSet<String>, String> {
        let mut named = BTreeSet::new();
        for job in jobs {
            let (manifest, _) = stored_manifest_of(rig, job).await?;
            let chunks = manifest
                .artefacts
                .values()
                .flat_map(|record| &record.chunks);
            named.extend(chunks.map(|chunk| Key::blob(*chunk).to_string()));
        }
        Ok(named)
    };
    rig.fresh().await?;
    // A retained job with a weight, and an attempt that died and whose marker is unfinished.
    let mut order = Order::new();
    order.photos.clear();
    complete(
        rig,
        &Scenario::job(order.clone(), vec![Step::AddWeight, Step::Run]),
    )
    .await?;
    let mut unfinished = Scenario::new(vec![
        Step::Open("unfinished".to_owned(), false),
        Step::Submit(order.clone().told(Reconstruction, "salt:u,tile,hang")),
        Step::Run,
    ]);
    unfinished.isolation = None;
    let from = rig.log().await?.len();
    let app = rig.start(&unfinished).await?;
    rig.wait(app, "hang geometry", from).await?;
    rig.kill(app).await?;
    let weights = names(WEIGHTS).await?;
    ensure!(!weights.is_empty(), "no weight is cached");
    let tiles: BTreeSet<_> = {
        let named = named_by(&[JOB, "unfinished"]).await?;
        names(BLOBS).await?.difference(&named).cloned().collect()
    };
    ensure!(!tiles.is_empty(), "the attempt left no tile");

    // A live second instance in the middle of an intake, and one in the middle of a printable export.
    let from = rig.log().await?.len();
    let live = rig
        .start(&Scenario::new(vec![Step::HoldIntake, Step::Hold]))
        .await?;
    rig.wait(live, "holding", from).await?;
    let kept_before = names(BLOBS).await?;
    // An intake that dies in the same place, between two chunks.
    let from = rig.log().await?.len();
    let dying = rig
        .start(&Scenario::new(vec![Step::HoldIntake, Step::Hold]))
        .await?;
    rig.wait(dying, "holding", from).await?;
    rig.kill(dying).await?;
    let orphans: BTreeSet<_> = names(BLOBS)
        .await?
        .difference(&kept_before)
        .cloned()
        .collect();
    ensure!(!orphans.is_empty(), "the dead intake left nothing");

    // Opening the store collects exactly what the dead intake left.
    complete(rig, &Scenario::new(vec![])).await?;
    equal!(
        names(BLOBS).await?,
        kept_before,
        "blobs after the store opened"
    );
    equal!(names(WEIGHTS).await?, weights, "cached weights");
    let areas = names("areas/").await?;
    ensure!(
        areas
            .iter()
            .any(|name| name.contains("intake") && name.contains("staged")),
        "the live intake's staged data is gone: {areas:?}"
    );
    ensure!(
        !areas.iter().any(|name| orphans
            .iter()
            .any(|orphan| name.ends_with(&orphan[BLOBS.len()..]))),
        "the dead intake's area is left: {areas:?}"
    );

    // The end of a job collects too: here the tile of an attempt that then finishes.
    let finish_other = Scenario::new(vec![
        Step::Open("unfinished".to_owned(), false),
        Step::Submit(order.clone()),
        Step::Run,
    ]);
    let log = complete(rig, &finish_other).await?;
    equal!(
        last_outcome(&log),
        "completed",
        "the attempt after its death"
    );
    ensure!(
        names(BLOBS).await?.is_disjoint(&tiles),
        "the dead attempt's tile is left"
    );
    rig.release().await?;
    rig.ended(live).await?;
    complete(rig, &Scenario::new(vec![])).await?;
    equal!(
        names(BLOBS).await?,
        named_by(&[JOB, "unfinished"]).await?,
        "blobs once nobody else writes"
    );

    // An import that dies.
    complete(rig, &Scenario::relaunch(vec![Step::ExportBundle])).await?;
    let whole = names(BLOBS).await?;
    let steps = vec![Step::Arm, Step::ImportBundle("imported".to_owned())];
    let pause = Rule::new(rig.traits().publish, JOBS, Action::Pause);
    let from = rig.log().await?.len();
    let app = rig.start(&Scenario::new(steps).with(pause)).await?;
    rig.wait(app, "paused ", from).await?;
    rig.kill(app).await?;
    complete(rig, &Scenario::new(vec![])).await?;
    equal!(names(BLOBS).await?, whole, "blobs after an import died");
    ensure!(names("areas/").await?.is_empty(), "an area is left");

    // A damaged generation stops every collection until its job is deleted.
    for both in [false, true] {
        let photo = format!("only the newest generation names this {both}");
        complete(rig, &Scenario::relaunch(vec![Step::AddInput(photo)])).await?;
        let before = names(BLOBS).await?;
        let (_, newest) = stored_manifest_of(rig, JOB).await?;
        rig.flip(&newest).await?;
        if both {
            let generations = names(&format!("{JOBS}{JOB}/")).await?;
            for name in generations {
                if let Some(generation) = name
                    .rsplit('/')
                    .next()
                    .and_then(|number| number.parse().ok())
                {
                    let id = JOB.parse().map_err(|_| "no job")?;
                    let key = Key::manifest(&id, artefact_store::manifest::Generation(generation));
                    if key != newest {
                        rig.flip(&key).await?;
                    }
                }
            }
        } else {
            // A later commit of the job changes nothing about that.
            let log = complete(
                rig,
                &Scenario::relaunch(vec![Step::AddWeight, Step::Collect]),
            )
            .await?;
            ensure!(
                last_outcome(&log).contains("Suspended"),
                "it was collected: {log:?}"
            );
        }
        complete(rig, &Scenario::new(vec![])).await?;
        equal!(
            names(BLOBS).await?,
            before,
            "blobs beside a damaged manifest"
        );
        let log = complete(rig, &Scenario::new(vec![Step::Delete(JOB.to_owned())])).await?;
        equal!(last_outcome(&log), "Ok(Done)", "the deletion");
        equal!(
            names(BLOBS).await?,
            named_by(&["unfinished"]).await?,
            "blobs after the deletion"
        );
        complete(rig, &Scenario::job(order.clone(), vec![Step::Run])).await?;
    }
    Ok(())
}

async fn storage_error(rig: &dyn Rig) -> Outcome {
    for refusal in [Refusal::Permission, Refusal::Device, Refusal::Unnamed] {
        for what in ["artefact", "input", "weight", "record"] {
            rig.fresh().await?;
            let mut order = Order::new().told(Reconstruction, "salt:again");
            order.photos.clear();
            let (item, step, in_boundary) = match what {
                "artefact" => (BLOBS, Step::Run, true),
                "input" => (BLOBS, Step::AddInput("late photograph".to_owned()), false),
                "weight" => (WEIGHTS, Step::AddWeight, false),
                _ => (JOBS, Step::Run, false),
            };
            let mut rule = Rule::new("create", item, Action::Refuse(refusal)).once_after(0);
            rule.in_boundary = in_boundary;
            let mut steps = vec![Step::Arm, step, Step::Report, Step::Resume];
            if in_boundary {
                // The rule strikes once in each boundary, so the boundaries of the rerun have to be free of it.
                steps.insert(3, Step::Heal);
            }
            let log = complete(rig, &Scenario::job(order, steps).with(rule)).await?;
            let report = last_report(&log)?;
            equal!(
                report.state,
                JobState::StorageError,
                "{refusal:?} on {what}"
            );
            let (named, error) = report.troubles.first().ok_or("nothing is named")?;
            let right = match named {
                Item::Artefact(_) => "artefact",
                Item::Input(_) => "input",
                Item::Weight(_) => "weight",
                Item::Record => "record",
            };
            equal!(right, what, "the named item");
            ensure!(
                !error.is_empty() && error != "storage has no capacity left",
                "the error is {error:?}"
            );
            equal!(
                last_outcome(&log),
                "completed",
                "{refusal:?} on {what}, once it has stopped"
            );
        }
    }
    // A stored item that the host refuses to open may be intact, so it is not taken for lost.
    rig.fresh().await?;
    complete(
        rig,
        &Scenario::job(Order::new(), vec![Step::View(Ingestion)]),
    )
    .await?;
    let before = rig.stored().await?;
    let mask = stored_manifest(rig).await?.outputs[&Ingestion][1];
    let refuse = Rule::new(
        "open",
        &mask.to_string(),
        Action::Refuse(Refusal::Permission),
    );
    let steps = vec![Step::Run, Step::Report, Step::Heal, Step::Resume];
    let scenario = Scenario::relaunch(steps)
        .with(refuse.clone())
        .with(refuse.in_boundary());
    let log = complete(rig, &scenario).await?;
    let report = last_report(&log)?;
    equal!(report.state, JobState::StorageError, "a refusal to open");
    ensure!(
        report
            .troubles
            .iter()
            .any(|(item, _)| *item == Item::Artefact(mask)),
        "{:?}",
        report.troubles
    );
    equal!(last_outcome(&log), "completed", "once it opens again");
    let after = rig.stored().await?;
    let blobs = before.iter().filter(|(name, _)| name.starts_with(BLOBS));
    ensure!(
        blobs.into_iter().all(|item| after.contains(item)),
        "an intact item was given up"
    );

    unrecorded(rig, Refusal::Device, JobState::StorageError).await
}

async fn bit_flip_every_path(rig: &dyn Rig) -> Outcome {
    // How the item is stored, how it is read, and the recorder's word for that path.
    let refused = |scenario: Scenario| {
        let rule = Rule::new("try handle", "", Action::Refuse(Refusal::Permission));
        scenario.with(rule.clone()).with(rule.in_boundary())
    };
    let plain = |scenario: Scenario| scenario;
    let mapped = |mut scenario: Scenario| {
        scenario.mapping = true;
        scenario
    };
    type Change<'a> = &'a dyn Fn(Scenario) -> Scenario;
    let paths: Vec<(Change<'_>, Change<'_>, &str)> = if rig.traits().browser {
        let trial = complete(rig, &Scenario::new(vec![])).await?;
        if find(&trial, "choice files", 0).is_ok() {
            vec![
                (&plain, &plain, "read handle"),
                (&plain, &refused, "read getFile"),
                (&refused, &refused, "read indexeddb"),
            ]
        } else {
            vec![(&plain, &plain, "read indexeddb")]
        }
    } else {
        vec![
            (&plain, &plain, "read unmapped"),
            (&plain, &mapped, "read mapped"),
        ]
    };
    for (stored, read, line) in paths {
        rig.fresh().await?;
        let first = Scenario::job(Order::new(), vec![Step::View(Ingestion)]);
        complete(rig, &stored(first)).await?;
        let key = coverage(&stored_manifest(rig).await?)?;
        rig.flip(&key).await?;
        let second = Scenario::relaunch(vec![Step::Run, Step::Report]);
        let log = complete(rig, &read(second)).await?;
        find(&log, &format!("{line} {key}"), 0)?;
        equal!(
            last_report(&log)?.state,
            JobState::ArtefactEvicted,
            "a flipped bit, {line}"
        );
        ensure!(
            rig.read(&key).await?.is_none(),
            "the damaged item is still at its address"
        );
    }
    Ok(())
}

async fn step_down(rig: &dyn Rig) -> Outcome {
    let tiers = |log: &[String]| -> Vec<String> {
        let runs = runs(log)
            .into_iter()
            .filter(|run| run.starts_with(Reconstruction.name()));
        runs.filter_map(|run| run.split(' ').nth(1).map(ToOwned::to_owned))
            .collect()
    };
    let order = |command: &str| {
        let mut order = Order::new().told(Reconstruction, command);
        order.photos.clear();
        order
    };
    let lower = if rig.traits().isolates {
        "reduced"
    } else {
        "minimum"
    };
    let first = if rig.traits().isolates {
        "balanced"
    } else {
        "reduced"
    };
    // A reported failure.
    rig.fresh().await?;
    let command = format!("oom@{first}");
    let log = complete(rig, &Scenario::job(order(&command), vec![Step::Run])).await?;
    equal!(last_outcome(&log), "completed", "after a reported failure");
    equal!(tiers(&log), [first, lower], "the tiers");
    equal!(stages(&log).len(), 6, "no committed stage ran again");
    // The death of the worker.
    let command = format!("hang@{first}");
    if rig.traits().isolates {
        rig.fresh().await?;
        let app = rig
            .start(&Scenario::job(order(&command), vec![Step::Run]))
            .await?;
        rig.wait(app, "hang geometry", 0).await?;
        rig.kill_boundary(app).await?;
        let log = finish(rig, app, 0).await?;
        equal!(last_outcome(&log), "completed", "after the worker's death");
        equal!(tiers(&log), [first, lower], "the tiers");
        equal!(stages(&log).len(), 6, "no committed stage ran again");
    }
    // The death of the whole process or tab.
    rig.fresh().await?;
    let app = rig
        .start(&Scenario::job(order(&command), vec![Step::Run]))
        .await?;
    rig.wait(app, "hang geometry", 0).await?;
    rig.kill(app).await?;
    let log = complete(rig, &Scenario::relaunch(vec![Step::Run])).await?;
    equal!(last_outcome(&log), "completed", "after the process's death");
    equal!(tiers(&log), [lower], "the tier after a relaunch");
    equal!(
        stages(&log)[0],
        Reconstruction.name(),
        "the first stage after a relaunch"
    );

    // Deaths at every tier, then on the CPU, then the halt.
    rig.fresh().await?;
    let mut scenario = Scenario::job(order("hang"), vec![Step::Run]);
    let mut seen = Vec::new();
    loop {
        let from = rig.log().await?.len();
        let app = rig.start(&scenario).await?;
        if rig.wait(app, "hang geometry", from).await.is_err() {
            let log = finish(rig, app, from).await?;
            equal!(last_outcome(&log), "halted", "after the last retry");
            break;
        }
        let log = rig.log().await?.split_off(from);
        let run = runs(&log).pop().unwrap_or_default();
        seen.push(run.split(' ').skip(1).take(3).collect::<Vec<_>>().join(" "));
        rig.kill(app).await?;
        ensure!(seen.len() < 8, "it never halts: {seen:?}");
        scenario = Scenario::relaunch(vec![Step::Run]);
    }
    let all = [
        "balanced balanced gpu",
        "reduced balanced gpu",
        "minimum balanced gpu",
        "minimum minimum cpu",
    ];
    let expected = if rig.traits().isolates {
        &all[..]
    } else {
        &all[1..]
    };
    equal!(seen, expected, "every attempt before the halt");

    // The output and the cleared marker are one commit, so a death right after it costs nothing.
    rig.fresh().await?;
    let pause = Rule::new("launch", "", Action::Pause).once_after(3);
    let app = rig
        .start(&Scenario::job(order(""), vec![Step::Run]).with(pause))
        .await?;
    rig.wait(app, "paused launch", 0).await?;
    let (manifest, _) = stored_manifest_of(rig, JOB).await?;
    ensure!(
        manifest.stages.contains_key(&Reconstruction),
        "the third stage is not committed"
    );
    rig.kill(app).await?;
    rig.fresh().await?;
    let after = Rule::new(rig.traits().publish, JOBS, Action::Pause).once_after(6);
    let steps = vec![Step::Arm, Step::Run];
    let app = rig
        .start(&Scenario::job(order(""), steps).with(after))
        .await?;
    rig.wait(app, "paused ", 0).await?;
    // Three stages have written a marker and an output each, and the next marker waits.
    let manifest = stored_manifest(rig).await?;
    ensure!(
        manifest.marker.is_none() && manifest.stages.len() == 3,
        "{:?}",
        manifest.marker
    );
    rig.kill(app).await?;
    let log = complete(rig, &Scenario::relaunch(vec![Step::Run, Step::Report])).await?;
    ensure!(
        last_report(&log)?.configuration.is_none(),
        "a tier was lost for nothing"
    );
    Ok(())
}

async fn bundle_round_trip(rig: &dyn Rig) -> Outcome {
    rig.fresh().await?;
    // Larger than the buffer may be, so that a bundle held whole would show.
    let bulk = format!("bulk:{}", EXPORT_BUFFER_MAX + (16 << 20));
    let mut order = Order::new()
        .on(MemoryTier::Minimum, "cpu")
        .told(Reconstruction, &bulk)
        .told(Solidification, "oom");
    order.photos.clear();
    let mut scenario = Scenario::job(order, vec![Step::Run, Step::ExportBundle]);
    scenario.chunk = STORE_CHUNK_MAX;
    let log = complete(rig, &scenario).await?;
    equal!(
        outcomes(&log)[2..],
        ["halted", "Ok(())"],
        "the halt and its bundle"
    );
    let written = peaks(&log);
    // The bundle is no part of the store, so it outlives it.
    complete(rig, &Scenario::new(vec![Step::Delete(JOB.to_owned())])).await?;
    let mut again = Order::new();
    again.photos.clear();
    let mut scenario = Scenario::new(vec![
        Step::ImportBundle(JOB.to_owned()),
        open(),
        Step::Submit(again),
        Step::Run,
    ]);
    scenario.chunk = STORE_CHUNK_MAX;
    let log = complete(rig, &scenario).await?;
    equal!(outcomes(&log)[0], "Ok(())", "the import");
    equal!(last_outcome(&log), "completed", "the imported job");
    equal!(
        stages(&log),
        [Solidification.name(), Export.name()],
        "the stages that ran"
    );
    let peaks: Vec<_> = written.into_iter().chain(peaks(&log)).collect();
    equal!(peaks.len(), 2, "measured steps");
    ensure!(
        peaks.iter().all(|peak| *peak <= EXPORT_BUFFER_MAX),
        "a bundle held {peaks:?} bytes"
    );
    Ok(())
}

/// Runs a job up to the line `at`, kills the whole application there, and returns the log of a relaunch that runs the job and reports.
async fn killed_at(rig: &dyn Rig, scenario: &Scenario, at: &str) -> Result<Vec<String>, String> {
    rig.fresh().await?;
    let app = rig.start(scenario).await?;
    rig.wait(app, at, 0).await?;
    rig.kill(app).await?;
    let mut again = Scenario::relaunch(vec![Step::Report, Step::Run, Step::Report]);
    again.decoder = scenario.decoder;
    again.isolation = scenario.isolation;
    again.limits = scenario.limits;
    complete(rig, &again).await
}

async fn step_kind_routing(rig: &dyn Rig) -> Outcome {
    let isolates = rig.traits().isolates;
    let without_photos = |mut order: Order| {
        order.photos.clear();
        order
    };
    // Row 11: the process dies during a compilation.
    let order = without_photos(Order::new().told(Solidification, "compile:hang"));
    let log = killed_at(rig, &Scenario::job(order, vec![Step::Run]), "hang compile").await?;
    equal!(outcomes(&log)[0], "owned failed", "row 11");
    let report = last_report(&log)?;
    equal!(
        report.diagnostic.and_then(|d| d.subject).as_deref(),
        Some("fillet-1"),
        "row 11's step"
    );
    ensure!(
        report.configuration.is_none() && runs(&log).is_empty(),
        "row 11 ran something"
    );
    // Row 9: a compilation reports that memory ran out.
    rig.fresh().await?;
    let first = if isolates { "balanced" } else { "reduced" };
    let order = without_photos(Order::new().told(Solidification, &format!("compile:oom@{first}")));
    let log = complete(rig, &Scenario::job(order, vec![Step::Run, Step::Report])).await?;
    equal!(last_report(&log)?.state, JobState::Completed, "row 9");
    ensure!(
        last_report(&log)?.configuration.is_some(),
        "row 9 lowered no tier"
    );

    // Row 12: the process dies while an image is decoded, in a thread or in a boundary of its own.
    let places: &[Isolation] = if isolates {
        &[Isolation::Thread, Isolation::Boundary]
    } else {
        &[Isolation::Thread]
    };
    for place in places {
        // The second photograph hangs its decoder at every tier, so its second death rejects it.
        let mut order = Order::new();
        order.photos = vec!["good".to_owned(), "hang".to_owned()];
        let mut scenario = Scenario::job(order, vec![Step::Run]);
        scenario.decoder = Some(*place);
        rig.fresh().await?;
        let app = rig.start(&scenario).await?;
        rig.wait(app, "hang ingestion", 0).await?;
        rig.kill(app).await?;
        let mut again = Scenario::relaunch(vec![Step::Report, Step::Run, Step::Report]);
        again.decoder = Some(*place);
        let from = rig.log().await?.len();
        let app = rig.start(&again).await?;
        let hung = rig.wait(app, "hang ingestion", from).await?;
        let log = rig.log().await?;
        let report = last_report(&log[from..])?;
        let retried: Vec<_> = report.images.values().collect();
        equal!(retried, [&ImageFault::RetryAtMinimum], "row 12, {place:?}");
        ensure!(
            report.configuration.is_none(),
            "row 12 lowered the stage's tier"
        );
        let decodes: Vec<_> = log[from..=hung]
            .iter()
            .filter(|line| line.starts_with("decode "))
            .collect();
        ensure!(
            decodes.len() == 2 && !decodes[0].starts_with("decode minimum"),
            "{decodes:?}"
        );
        ensure!(
            decodes[1].starts_with("decode minimum [hang"),
            "{decodes:?}"
        );
        rig.kill(app).await?;
        let log = complete(rig, &again).await?;
        let report = last_report(&log)?;
        ensure!(
            matches!(report.images.values().next(), Some(ImageFault::Rejected(_))),
            "not rejected"
        );
        equal!(
            report.state,
            JobState::Completed,
            "row 12 with one image left"
        );
    }

    // Row 13: the process dies during an exact export.
    let mut order = without_photos(Order::new().told(Export, "feature:hole-3,hang"));
    order.format = ExportFormat::Step;
    let log = killed_at(rig, &Scenario::job(order, vec![Step::Run]), "hang export").await?;
    equal!(outcomes(&log)[0], "owned awaiting-choice", "row 13");
    equal!(
        last_report(&log)?
            .diagnostic
            .and_then(|d| d.subject)
            .as_deref(),
        Some("hole-3"),
        "row 13's step"
    );
    ensure!(runs(&log).is_empty(), "row 13 ran something");

    // Row 14: a decoder traps, reports exhausted memory, or hangs, and the batch goes on at the same tier.
    let mut faults = vec!["oom", "hang"];
    if isolates {
        faults.push("trap");
    }
    for place in places {
        for fault in &faults {
            if *fault == "trap" && *place == Isolation::Thread {
                continue;
            }
            rig.fresh().await?;
            let mut order = Order::new();
            order.photos = vec![(*fault).to_owned(), "good".to_owned()];
            let mut scenario = Scenario::job(order, vec![Step::Run, Step::Report]);
            scenario.decoder = Some(*place);
            scenario.limits[0] = SHORT;
            scenario.limits[3] = 100;
            let log = complete(rig, &scenario).await?;
            let report = last_report(&log)?;
            equal!(
                report.state,
                JobState::Completed,
                "row 14, {fault} in {place:?}"
            );
            ensure!(
                matches!(report.images.values().next(), Some(ImageFault::Rejected(_))),
                "{fault}: not rejected"
            );
            equal!(report.images.len(), 1, "{fault}: rejected images");
            ensure!(report.configuration.is_none(), "{fault}: the tier changed");
        }
    }

    // After the decoding or the compilation is over, a death follows row 10 and a timeout row 4.
    for (stage, command) in [
        (Ingestion, "after-hang@balanced"),
        (Solidification, "compile,hang@balanced"),
    ] {
        let command = if isolates {
            command.to_owned()
        } else {
            command.replace("balanced", "reduced")
        };
        let mut order = Order::new().told(stage, &command);
        if stage == Solidification {
            order.photos.clear();
        }
        let scenario = Scenario::job(order.clone(), vec![Step::Run]);
        let log = killed_at(rig, &scenario, &format!("hang {stage}")).await?;
        let report = last_report(&log)?;
        equal!(outcomes(&log)[0], "owned running", "{stage}: row 10");
        ensure!(
            report.configuration.is_some(),
            "{stage}: row 10 lowered no tier"
        );
        ensure!(report.images.is_empty(), "{stage}: an image was blamed");
        if isolates {
            rig.fresh().await?;
            let log = complete(rig, &hurried(Scenario::job(order, vec![Step::Run]))).await?;
            equal!(last_outcome(&log), "timed-out", "{stage}: row 4");
        }
    }

    // A printable export that dies or finds no memory leaves the job as it stood.
    let complete_job = without_photos(Order::new());
    for command in ["oom", "hang"] {
        rig.fresh().await?;
        complete(rig, &Scenario::job(complete_job.clone(), vec![Step::Run])).await?;
        let before = stored_manifest(rig).await?;
        let mut order = complete_job.clone().told(Export, command);
        order.format = ExportFormat::Stl;
        // The request changes in the store without a stage, so that only the export's own component is new.
        let steps = vec![
            Step::Submit(order),
            Step::View(Solidification),
            Step::Run,
            Step::Report,
        ];
        let from = rig.log().await?.len();
        let app = rig.start(&Scenario::relaunch(steps)).await?;
        let log = if command == "hang" {
            rig.wait(app, "hang export", from).await?;
            rig.kill(app).await?;
            complete(rig, &Scenario::relaunch(vec![Step::Report])).await?
        } else {
            finish(rig, app, from).await?
        };
        let report = last_report(&log)?;
        ensure!(
            report.configuration.is_none() && report.spent.is_none(),
            "{command}: a tier or backend changed"
        );
        ensure!(
            !matches!(report.state, JobState::Halted | JobState::Failed),
            "{command}: {}",
            report.state
        );
        for stage in [Ingestion, Calibration, Reconstruction] {
            equal!(
                report.stages.get(&stage),
                before.stages.get(&stage),
                "{command}: {stage}"
            );
        }
        let mut again = complete_job.clone();
        again.format = ExportFormat::Stl;
        let log = complete(
            rig,
            &Scenario::relaunch(vec![Step::Submit(again), Step::Run]),
        )
        .await?;
        equal!(
            last_outcome(&log),
            "completed",
            "{command}: the export repeated"
        );
    }
    Ok(())
}

async fn blocked_export(rig: &dyn Rig) -> Outcome {
    rig.fresh().await?;
    let mut order = Order::new().told(Export, "hang");
    order.photos.clear();
    let mut scenario = Scenario::job(order, vec![Step::Run, Step::Offers]);
    scenario.limits[1] = SHORT;
    scenario.limits[3] = 100;
    let log = complete(rig, &scenario).await?;
    let ended = outcomes(&log);
    equal!(ended[2], "timed-out", "a write that never returns");
    ensure!(
        ended[3].contains("LongerLimit(StageDeadline)"),
        "no longer limit is offered: {}",
        ended[3]
    );
    Ok(())
}

/// How long an application stands still or is hidden, and how long its stage may work and does, in milliseconds.
struct Pace {
    /// The limit that the test shortens.
    limit: u64,
    /// The work of a stage that stands still with its application, which is less than the limit.
    work: u64,
    /// The pause of a stage whose application is hidden, which is more than the limit.
    pause: u64,
    /// More than the limit and than the pause.
    away: u64,
}

impl Pace {
    fn slower(factor: u64) -> Self {
        Self {
            limit: 8000 * factor,
            work: 6000 * factor,
            pause: 10_000 * factor,
            away: 12_000 * factor,
        }
    }
}

async fn suspended_time(rig: &dyn Rig) -> Outcome {
    // Each kind of limit: work units in a heavy stage, and the deadline of an export.
    for (stage, limit) in [(Reconstruction, 0), (Export, 1)] {
        frozen_time(rig, stage, limit).await?;
        if rig.traits().background {
            hidden_time(rig, stage, limit).await?;
        }
    }
    Ok(())
}

/// A job whose stage carries out `command` under a shortened limit, started, with the line at which the stage began.
async fn limited(
    rig: &dyn Rig,
    stage: StageKind,
    limit: (usize, u64),
    command: &str,
) -> Result<(AppId, usize), String> {
    rig.fresh().await?;
    let mut order = Order::new().told(stage, command);
    order.photos.clear();
    let mut scenario = Scenario::job(order, vec![Step::Run]);
    scenario.limits[limit.0] = limit.1;
    scenario.limits[3] = 500;
    let app = rig.start(&scenario).await?;
    let begun = rig.wait(app, &format!("[{command}]"), 0).await?;
    Ok((app, begun))
}

/// The stage works for less than its limit, and the application stands still for more than it.
async fn frozen_time(rig: &dyn Rig, stage: StageKind, limit: usize) -> Outcome {
    let pace = Pace::slower(1);
    let command = format!("wait:{}", pace.work);
    let (app, begun) = limited(rig, stage, (limit, pace.limit), &command).await?;
    rig.freeze(app, pace.away).await?;
    let over = find(&rig.log().await?, " ended ", begun).is_ok();
    let log = finish(rig, app, 0).await?;
    // The outcome comes first: a stage that is over may also be one that the watchdog ended as soon as the application went on.
    equal!(last_outcome(&log), "completed", "{stage}, frozen");
    ensure!(!over, "{stage} was over before the application went on");
    Ok(())
}

/// A hidden page may go on, so the stage itself takes longer than its limit.
///
/// The time until the host has hidden the application counts, and a busy host can take longer for that than the limit. A slower pace leaves it more time, while an application that counts hidden time runs out of it at every pace.
async fn hidden_time(rig: &dyn Rig, stage: StageKind, limit: usize) -> Outcome {
    let mut outcome = String::new();
    for factor in [1, 2, 4] {
        let pace = Pace::slower(factor);
        let command = format!("pause:{}", pace.pause);
        let (app, begun) = limited(rig, stage, (limit, pace.limit), &command).await?;
        rig.hide(app, pace.away).await?;
        let log = finish(rig, app, 0).await?;
        outcome = last_outcome(&log);
        if outcome != "timed-out" {
            equal!(outcome, "completed", "{stage}, hidden");
            find(&log, "background notice", begun)?;
            return Ok(());
        }
    }
    equal!(outcome, "completed", "{stage}, hidden at every pace");
    Ok(())
}

async fn single_owner(rig: &dyn Rig) -> Outcome {
    rig.fresh().await?;
    // A host that cannot end a stage starts it one tier lower.
    let first = if rig.traits().isolates {
        "balanced"
    } else {
        "reduced"
    };
    let command = format!("hang@{first}+gpu");
    let mut order = Order::new().told(Reconstruction, &command);
    order.photos.clear();
    let first = rig
        .start(&Scenario::job(order.clone(), vec![Step::Run]))
        .await?;
    rig.wait(first, "[hang@", 0).await?;
    let steps = vec![open(), Step::Delete(JOB.to_owned())];
    let log = complete(rig, &Scenario::new(steps)).await?;
    equal!(
        outcomes(&log),
        ["read-only running", "Ok(OwnedElsewhere)"],
        "a second instance"
    );
    let marker = stored_manifest(rig).await?.marker;
    ensure!(marker.is_some(), "the second instance acted on the marker");
    ensure!(
        find(&log, "launch", 0).is_err(),
        "the second instance ran a stage"
    );
    rig.kill(first).await?;
    let log = complete(rig, &Scenario::relaunch(vec![Step::Report])).await?;
    ensure!(
        outcomes(&log)[0].starts_with("owned "),
        "nobody took over: {log:?}"
    );
    ensure!(
        last_report(&log)?.marker.is_none(),
        "the marker is not resolved"
    );

    // A host without locks cannot tell, so the user must.
    let mut without = Scenario::new(vec![open(), Step::Open(JOB.to_owned(), true)]);
    without.locks = false;
    let log = complete(rig, &without).await?;
    ensure!(
        outcomes(&log)[0].starts_with("read-only"),
        "opened without a lock: {log:?}"
    );
    ensure!(
        outcomes(&log)[1].starts_with("owned"),
        "not opened after a confirmation: {log:?}"
    );
    Ok(())
}
