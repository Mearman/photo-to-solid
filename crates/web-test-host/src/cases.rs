//! The `web::` tests, which only browsers have.

use std::collections::BTreeSet;

use artefact_store::manifest::Item;
use artefact_store::probe::Refusal;
use artefact_store::storage::{BLOBS, JOBS, Key};
use core_contracts::names::StageKind::{Ingestion, Reconstruction};
use core_contracts::names::{JobState, StageKind};
use runtime_testkit::fixture::Order;
use runtime_testkit::host_cases::Outcome;
use runtime_testkit::rig::{AppId, Rig, complete, find, finish, outcomes, stored_manifest};
use runtime_testkit::scenario::{Action, Rule, Scenario, Step, reported};

use crate::rig::{WebRig, answer};

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err(format!($($message)+));
        }
    };
}

/// The name of every test.
pub const NAMES: &[&str] = &[
    "opfs_then_indexeddb",
    "persistence_requested",
    "origin_cleared",
    "one_worker_per_stage",
];

pub async fn run(name: &str, rig: &WebRig) -> Outcome {
    match name {
        "opfs_then_indexeddb" => opfs_then_indexeddb(rig).await,
        "persistence_requested" => persistence_requested(rig).await,
        "origin_cleared" => origin_cleared(rig).await,
        "one_worker_per_stage" => one_worker_per_stage(rig).await,
        name => Err(format!("no test {name}")),
    }
}

fn plain() -> Order {
    let mut order = Order::new();
    order.photos.clear();
    order
}

/// The two ways in which files with handles can be missing: no interface, and a refused trial.
fn without_files(mut scenario: Scenario, refused: bool) -> Scenario {
    if refused {
        let rule = Rule::new("try handle", "", Action::Refuse(Refusal::Permission));
        scenario.with(rule.clone()).with(rule.in_boundary())
    } else {
        scenario
            .absent
            .push("StorageManager.getDirectory".to_owned());
        scenario
    }
}

/// How the blobs of the store were read, in a part of the log.
fn reads(log: &[String], how: &str) -> usize {
    let start = format!("read {how} {BLOBS}");
    log.iter().filter(|line| line.starts_with(&start)).count()
}

async fn opfs_then_indexeddb(rig: &WebRig) -> Outcome {
    // Whether the harness itself can have a handle decides what the application must choose.
    let log = complete(rig, &Scenario::job(plain(), vec![Step::View(Ingestion)])).await?;
    let has_handles = find(&rig.log().await?, "harness can have handles", 0).is_ok();
    let choice = if has_handles {
        "choice files"
    } else {
        "choice indexeddb"
    };
    find(&log, choice, 0)?;
    for refused in [false, true] {
        rig.fresh().await?;
        let order = Order::new();
        let scenario = without_files(Scenario::job(order, vec![Step::View(Ingestion)]), refused);
        let log = complete(rig, &scenario).await?;
        find(&log, "choice indexeddb", 0)?;
        ensure!(
            find(&log, "choice files", 0).is_err(),
            "a worker chose files"
        );
        ensure!(
            reads(&log, "indexeddb") > 0 && reads(&log, "handle") == 0,
            "blobs came from files"
        );
    }

    // Blobs committed under either choice are listed and read under the other.
    for files_first in [true, false] {
        rig.fresh().await?;
        let mut first = Scenario::job(Order::new(), vec![Step::View(Ingestion)]);
        let mut second = Scenario::relaunch(vec![Step::Run, Step::Collect]);
        if files_first {
            // The files exist, but this worker gets no handle on them.
            second = without_files(second, true);
        } else {
            first = without_files(first, true);
        }
        complete(rig, &first).await?;
        let log = complete(rig, &second).await?;
        ensure!(
            outcomes(&log)[1] == "completed",
            "{files_first}: {:?}",
            outcomes(&log)
        );
        let how = match (files_first, has_handles) {
            (true, true) => "getFile",
            _ => "indexeddb",
        };
        ensure!(
            reads(&log, how) > 0,
            "{files_first}: no blob was read through {how}"
        );
        let manifest = stored_manifest(rig).await?;
        let named = manifest
            .artefacts
            .values()
            .flat_map(|record| &record.chunks);
        let named: BTreeSet<_> = named.map(|chunk| Key::blob(*chunk).to_string()).collect();
        let stored = rig.stored().await?.into_iter().map(|(name, _)| name);
        let stored: BTreeSet<_> = stored.filter(|name| name.starts_with(BLOBS)).collect();
        ensure!(stored == named, "{files_first}: a blob was not listed");
    }

    // A file whose handle a second tab holds is read without one.
    if has_handles {
        rig.fresh().await?;
        complete(
            rig,
            &Scenario::job(Order::new(), vec![Step::View(Ingestion)]),
        )
        .await?;
        let manifest = stored_manifest(rig).await?;
        let mask = manifest.outputs[&Ingestion][1];
        let key = Key::blob(manifest.artefacts[&mask].chunks[0]);
        answer(rig.0.hold(key.as_str())).await?;
        let log = complete(rig, &Scenario::relaunch(vec![Step::Run])).await?;
        ensure!(
            outcomes(&log)[1] == "completed",
            "beside another reader: {:?}",
            outcomes(&log)
        );
        find(&log, &format!("read getFile {key}"), 0)?;
    }

    // Any other refusal of a stored item is an error, and changes no choice.
    rig.fresh().await?;
    complete(
        rig,
        &Scenario::job(Order::new(), vec![Step::View(Ingestion)]),
    )
    .await?;
    let mask = stored_manifest(rig).await?.outputs[&Ingestion][1];
    let refuse = Rule::new("open", &mask.to_string(), Action::Refuse(Refusal::Unnamed));
    let steps = vec![Step::Run, Step::Report];
    let scenario = Scenario::relaunch(steps)
        .with(refuse.clone())
        .with(refuse.in_boundary());
    let log = complete(rig, &scenario).await?;
    let report = log
        .iter()
        .find(|line| line.starts_with("report "))
        .ok_or("no report")?;
    let report = reported(report)?;
    ensure!(
        report.state == JobState::StorageError,
        "a refusal gave {}",
        report.state
    );
    ensure!(
        report
            .troubles
            .iter()
            .any(|(item, _)| *item == Item::Artefact(mask)),
        "{:?}",
        report.troubles
    );
    let other = if has_handles {
        "choice indexeddb"
    } else {
        "choice files"
    };
    ensure!(find(&log, other, 0).is_err(), "the choice changed");

    // Each publication is one strict transaction, and nothing becomes visible in another way.
    let published = log
        .iter()
        .filter(|line| line.starts_with("call transaction "))
        .count();
    let committed = log
        .iter()
        .filter(|line| *line == "strict transaction committed")
        .count();
    ensure!(
        published > 0 && published == committed,
        "{published} publications in {committed} transactions"
    );
    let manifests = log
        .iter()
        .filter(|line| line.starts_with(&format!("read indexeddb {JOBS}")))
        .count();
    ensure!(manifests > 0, "the manifest is not in IndexedDB");
    Ok(())
}

async fn persistence_requested(rig: &WebRig) -> Outcome {
    for granted in [true, false] {
        rig.fresh().await?;
        let mut scenario = Scenario::job(plain(), vec![Step::Run]);
        let answer = if granted {
            "persist grants"
        } else {
            "persist refuses"
        };
        scenario.absent.push(answer.to_owned());
        let log = complete(rig, &scenario).await?;
        let asked = find(&log, "call persist", 0)?;
        let launched = find(&log, "launch ", 0)?;
        ensure!(
            asked < launched,
            "persistent storage was asked for after the first job began"
        );
        let told = find(&log, "event persistence-refused", 0).is_ok();
        ensure!(
            told != granted,
            "granted {granted}, and the shell was told {told}"
        );
    }
    Ok(())
}

async fn origin_cleared(rig: &WebRig) -> Outcome {
    let log = complete(rig, &Scenario::job(plain(), vec![Step::Run])).await?;
    find(&log, "event bundle-import", 0)?;
    let log = complete(rig, &Scenario::relaunch(vec![Step::Report])).await?;
    ensure!(
        find(&log, "event bundle-import", 0).is_err(),
        "a filled store looks empty"
    );
    answer(rig.0.clear_origin()).await?;
    ensure!(rig.stored().await?.is_empty(), "the origin was not cleared");
    let log = complete(rig, &Scenario::new(vec![Step::Collect])).await?;
    find(&log, "event bundle-import", 0)?;
    ensure!(
        rig.stored()
            .await?
            .iter()
            .all(|(name, _)| !name.starts_with(JOBS)),
        "a job came back"
    );
    Ok(())
}

/// Waits until an application holds at the end of its job, and returns its log once no worker of a stage lives any more. The runtime's own word that it has terminated one proves nothing.
async fn without_workers(rig: &WebRig, app: AppId) -> Result<Vec<String>, String> {
    rig.wait(app, "holding", 0).await?;
    let alive = answer(rig.0.workers()).await?.as_f64();
    ensure!(alive == Some(0.0), "{alive:?} workers live after the job");
    rig.release().await?;
    finish(rig, app, 0).await
}

async fn one_worker_per_stage(rig: &WebRig) -> Outcome {
    let heavy = StageKind::ALL
        .iter()
        .filter(|stage| stage.is_heavy())
        .count();
    let started = |log: &[String]| {
        let lines = log.iter().filter(|line| line.ends_with(" started worker"));
        lines.cloned().collect::<Vec<_>>()
    };
    let ended = |log: &[String]| {
        log.iter()
            .filter(|line| line.ends_with(" ended worker"))
            .count()
    };
    let steps = vec![Step::Run, Step::Hold];
    let app = rig.start(&Scenario::job(plain(), steps.clone())).await?;
    let log = without_workers(rig, app).await?;
    // The printable export has a worker too, although it is no heavy stage.
    let workers: BTreeSet<_> = started(&log).into_iter().collect();
    ensure!(
        workers.len() == heavy + 1,
        "{workers:?} for {heavy} heavy stages"
    );
    ensure!(
        ended(&log) == workers.len(),
        "{} of {} workers were terminated",
        ended(&log),
        workers.len()
    );
    // Every other kind of exit: a failure, a trap, exhausted memory, a timeout, and a cancellation.
    for command in [
        "fail",
        "trap@balanced",
        "oom@balanced",
        "hang",
        "hang cancelled",
    ] {
        rig.fresh().await?;
        let act = command.split(' ').next().unwrap_or_default();
        let mut scenario = Scenario::job(plain().told(Reconstruction, act), steps.clone());
        if command == "hang" {
            scenario.limits = [1500, 1500, 1500, 100];
        }
        let app = rig.start(&scenario).await?;
        if command == "hang cancelled" {
            rig.wait(app, "hang geometry", 0).await?;
            rig.cancel(app).await?;
        }
        let log = without_workers(rig, app)
            .await
            .map_err(|error| format!("{command}: {error}"))?;
        let workers = started(&log);
        let distinct: BTreeSet<_> = workers.iter().collect();
        ensure!(
            distinct.len() == workers.len(),
            "{command}: a worker ran two stages"
        );
        ensure!(
            ended(&log) == workers.len(),
            "{command}: a worker was not terminated"
        );
    }
    Ok(())
}
