//! The attempt-outcome table of the architecture, and which stage runs next.

use std::collections::{BTreeMap, BTreeSet};

use artefact_store::manifest::{HaltReport, Item, JobManifest, SpentRetries};
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{JobState, StageKind, StepKind};
use core_contracts::stage::{Exchange, PeakEstimate, StageInput, StageOutput};

/// The identifier of the CPU backend, on which `A-107` retries.
pub const CPU: &str = "cpu";

/// The tiers and the backend of a run that a GPU failure sends to the CPU (`A-073`).
#[must_use]
pub fn cpu() -> Configuration {
    Configuration {
        memory_tier: MemoryTier::Minimum,
        quality_tier: QualityTier::Minimum,
        backend: CPU.to_owned(),
    }
}

/// How an attempt ended, before the table decides what follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Its complete final output is committed.
    Finished,
    /// It reported a diagnosed failure.
    Diagnosed,
    /// The user cancelled it.
    Cancelled,
    /// It exceeded its time limit.
    TimedOut,
    /// Storage rejected or lost data.
    Storage,
    /// The host reported an allocation failure, or the estimate exceeds the budget.
    AllocationFailed,
    /// Its worker died while the orchestrator lived on.
    WorkerDied,
    /// The process or tab died with the orchestrator in it.
    ProcessDied,
}

/// The rows of the attempt-outcome table that end an attempt. Rows 8 and 14 let it go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Row 1.
    Succeeds,
    /// Row 2.
    Diagnosed,
    /// Row 3.
    Cancelled,
    /// Row 4.
    TimedOut,
    /// Rows 5 and 13: an exact export ended without its file, and the user chooses what follows.
    ExactExportEnds,
    /// Row 6.
    CompileEnds,
    /// Row 7.
    Storage,
    /// Rows 9 and 10: the attempt exhausted memory, or is taken to have.
    Exhausted,
    /// Row 11.
    DiedInCompile,
    /// Row 12.
    DiedInDecode,
    /// No row: an export attempt ends and leaves the job as it stood.
    ExportEnds,
}

/// The row that applies to an attempt of `stage` that ended during a step of kind `step`.
#[must_use]
pub const fn row(end: End, stage: StageKind, step: StepKind) -> Row {
    let exact = matches!(step, StepKind::ExactExport);
    let export = matches!(stage, StageKind::Export);
    match end {
        End::Finished => Row::Succeeds,
        End::Storage => Row::Storage,
        End::Cancelled if export => Row::ExportEnds,
        End::Cancelled => Row::Cancelled,
        _ if exact => Row::ExactExportEnds,
        End::TimedOut if matches!(step, StepKind::ParametricCompile) => Row::CompileEnds,
        End::TimedOut => Row::TimedOut,
        _ if export => Row::ExportEnds,
        End::Diagnosed => Row::Diagnosed,
        End::AllocationFailed => Row::Exhausted,
        End::WorkerDied if matches!(step, StepKind::ParametricCompile) => Row::CompileEnds,
        End::ProcessDied if matches!(step, StepKind::ParametricCompile) => Row::DiedInCompile,
        End::ProcessDied if matches!(step, StepKind::ImageDecode) => Row::DiedInDecode,
        End::WorkerDied | End::ProcessDied => Row::Exhausted,
    }
}

/// What the attempt that exhausted memory ran with.
#[derive(Clone, Debug)]
pub struct Exhausted {
    /// The stage.
    pub stage: StageKind,
    /// The tiers and the backend.
    pub configuration: Configuration,
    /// The component, where the stage has a choice.
    pub component: Option<String>,
    /// Its estimated peak.
    pub peak: PeakEstimate,
}

/// The retries that `stage` has spent.
#[must_use]
pub fn spent_by(manifest: &JobManifest, stage: StageKind) -> SpentRetries {
    let spent = manifest.spent.clone();
    spent
        .filter(|spent| spent.stage == stage)
        .unwrap_or(SpentRetries {
            stage,
            on_cpu: false,
            without_weight: false,
            reacquired: false,
        })
}

/// Applies rows 9 and 10: one memory tier lower, then the retries of `A-107` and `A-167`, then the clean halt of `A-108`.
pub fn step_down(manifest: &mut JobManifest, exhausted: Exhausted) {
    let Some(request) = &manifest.request else {
        return;
    };
    let stage = exhausted.stage;
    let spent = spent_by(manifest, stage);
    let choice = request.components.get(&stage);
    let replaceable =
        choice.is_some_and(|choice| !choice.weights.is_empty() && choice.without_weight.is_some());
    if exhausted.configuration.memory_tier != MemoryTier::Minimum {
        let mut own = configuration_of(manifest, request.configuration.clone());
        own.memory_tier = own.memory_tier.step_down().unwrap_or(MemoryTier::Minimum);
        manifest.configuration = Some(own);
    } else if exhausted.configuration.backend != CPU {
        manifest.spent = Some(SpentRetries {
            on_cpu: true,
            ..spent
        });
    } else if replaceable && !spent.without_weight {
        manifest.gave_way = choice.map(|choice| choice.id.clone());
        manifest.spent = Some(SpentRetries {
            without_weight: true,
            ..spent
        });
    } else {
        manifest.state = JobState::Halted;
        manifest.halt = Some(HaltReport {
            stage,
            peak: exhausted.peak,
            backend: exhausted.configuration.backend,
            component: exhausted.component,
        });
    }
}

fn configuration_of(manifest: &JobManifest, requested: Configuration) -> Configuration {
    manifest.configuration.clone().unwrap_or(requested)
}

/// The tiers, backend, component, and weights with which `stage` runs next, on a host that isolates it.
#[must_use]
pub fn setup_of(
    manifest: &JobManifest,
    stage: StageKind,
) -> Option<(Configuration, Option<String>, Vec<String>)> {
    let request = manifest.request.as_ref()?;
    let mut configuration = configuration_of(manifest, request.configuration.clone());
    let spent = manifest.spent.as_ref().filter(|spent| spent.stage == stage);
    if spent.is_some_and(|spent| spent.on_cpu) {
        configuration = cpu();
    }
    let Some(choice) = request.components.get(&stage) else {
        return Some((configuration, None, Vec::new()));
    };
    if spent.is_some_and(|spent| spent.without_weight) {
        return Some((configuration, choice.without_weight.clone(), Vec::new()));
    }
    let component = Some(choice.id.clone());
    Some((configuration, component, choice.weights.clone()))
}

/// What the user waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    /// The finished export.
    Export,
    /// A view of what one stage gave.
    View(StageKind),
}

impl Goal {
    /// The last stage that the goal needs.
    #[must_use]
    pub const fn stage(self) -> StageKind {
        match self {
            Self::Export => StageKind::Export,
            Self::View(stage) => stage,
        }
    }
}

/// What has to happen before a goal is reached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The input of the earliest stage that must run, or `None` if none must.
    pub next: Option<StageInput>,
    /// Every stage that must run, as far as is known now.
    pub stages: BTreeSet<StageKind>,
    /// Every lost artefact or input that is still needed.
    pub lost: BTreeSet<Item>,
}

/// The stages whose output `stage` reads.
const fn feeders(stage: StageKind) -> &'static [StageKind] {
    match stage {
        StageKind::Ingestion => &[],
        StageKind::Calibration => &[StageKind::Ingestion],
        StageKind::Reconstruction => &[StageKind::Ingestion, StageKind::Calibration],
        StageKind::Solidification => &[StageKind::Calibration, StageKind::Reconstruction],
        StageKind::Export => &[StageKind::Solidification],
    }
}

/// What each finished stage gave. The fourth stage's output counts only while it was made from what the job asks for now, since an exact export reads the scale in it without running that stage again.
#[must_use]
pub fn given(manifest: &JobManifest) -> BTreeMap<StageKind, StageOutput> {
    let stages = manifest.stages.iter();
    let mut given: BTreeMap<StageKind, StageOutput> = stages
        .map(|(stage, record)| (*stage, record.output.clone()))
        .collect();
    let solid = StageKind::Solidification;
    let request = manifest.request.as_ref();
    let wanted = request.and_then(|request| request.input_of(solid, &given));
    let made = manifest.stages.get(&solid).map(|record| &record.input);
    if made != wanted.as_ref() {
        given.remove(&solid);
    }
    given
}

/// Finds the earliest stage that must run (`A-102`). A finished stage runs again only if something that is still needed is lost and it made it, or if its input is no longer what it read.
#[must_use]
pub fn plan(manifest: &JobManifest, lost: &BTreeSet<ContentAddress>, goal: Goal) -> Plan {
    let mut plan = Plan::default();
    let Some(request) = &manifest.request else {
        return plan;
    };
    let given = given(manifest);
    let mut needed = BTreeSet::new();
    if let Some(record) = manifest.stages.get(&goal.stage()) {
        reach(manifest, &record.output, &mut needed);
    }
    let made_by = |address: &ContentAddress| {
        let record = manifest.artefacts.get(address);
        record.and_then(|record| record.produced_by)
    };
    // An exact export builds the part itself, so the fourth stage has nothing to give it.
    let exact = goal == Goal::Export && request.exact_part(&given).is_some();
    for stage in StageKind::ALL.iter().rev() {
        if *stage > goal.stage() || (exact && *stage == StageKind::Solidification) {
            continue;
        }
        let input = request.input_of(*stage, &given);
        let record = manifest.stages.get(stage);
        let current = record.is_some_and(|record| Some(&record.input) == input.as_ref());
        let remade = needed
            .iter()
            .any(|address| lost.contains(address) && made_by(address) == Some(*stage));
        if current && !remade {
            continue;
        }
        plan.stages.insert(*stage);
        match &input {
            Some(input) => reach(manifest, input, &mut needed),
            None => {
                // A stage before this one has not run yet, so only what the others gave is known to be read.
                for feeder in feeders(*stage) {
                    if let Some(output) = given.get(feeder) {
                        reach(manifest, output, &mut needed);
                    }
                }
            }
        }
        if plan.next.as_ref().is_none_or(|next| next.kind() > *stage) && input.is_some() {
            plan.next = input;
        }
    }
    plan.lost = needed
        .intersection(lost)
        .map(|address| item(manifest, *address))
        .collect();
    plan
}

/// Whether an address is an input of the job or an artefact of one of its stages.
#[must_use]
pub fn item(manifest: &JobManifest, address: ContentAddress) -> Item {
    let record = manifest.artefacts.get(&address);
    match record.and_then(|record| record.produced_by) {
        Some(_) => Item::Artefact(address),
        None => Item::Input(address),
    }
}

/// Adds every artefact that `exchange` names, directly or through another artefact.
fn reach(manifest: &JobManifest, exchange: &impl Exchange, needed: &mut BTreeSet<ContentAddress>) {
    let mut open: Vec<_> = exchange
        .artefacts()
        .iter()
        .map(|listed| listed.address)
        .collect();
    while let Some(address) = open.pop() {
        let Some(record) = manifest.artefacts.get(&address) else {
            continue;
        };
        if needed.insert(address) {
            open.extend(&record.references);
        }
    }
}
