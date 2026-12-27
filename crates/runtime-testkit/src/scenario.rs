//! What the harness tells an application to do, and the application that does it.
//!
//! The application is the same on every host: it opens the store as a real one would, carries out the steps, and writes one line for each into the log that all of its boundaries share. The harness reads that log, and kills, freezes, and starts applications from outside.

use std::rc::Rc;
use std::sync::OnceLock;

use artefact_store::delivery::{Destination, Folder, HandOver};
use artefact_store::manifest::{JobId, JobManifest, TimeLimit};
use artefact_store::probe::Refusal;
use artefact_store::storage::Key;
use artefact_store::store::{ArtefactStore, StoreError, WeightAnchor};
use core_contracts::LocalFuture;
use core_contracts::names::{ExportFormat, StageKind};
use orchestrator::bundle::{Sink, Source};
use orchestrator::host::{Host, Isolation};
use orchestrator::job::Reply;
use orchestrator::recovery::Goal;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::Workshop;
use serde::{Deserialize, Serialize};

use crate::fixture::{Order, add_weight, anchor};
use crate::memory_host::LIMITS;
use crate::mocks::{Edge, PEAK_AT_MINIMUM};

/// The weight that the mock jobs use.
pub const WEIGHT: &str = "mock/weight-1";

/// What a recorder does at a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Holds the call back until the harness lets the application go on, if ever.
    Pause,
    /// Makes the call return this error.
    Refuse(Refusal),
    /// Makes the call fail for lack of capacity unless the reserve for the state record has been given back.
    FullButForReserve,
}

/// One instruction to the recorder of a process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// The start of the call's name.
    pub call: String,
    /// A part of the item's name.
    pub item: String,
    /// How many matching calls of the process pass first.
    pub skip: u64,
    /// How many calls the rule then strikes.
    pub times: u64,
    /// Whether the rule is for the boundaries, and not for the orchestrator.
    pub in_boundary: bool,
    /// The start of the line of the mocks before which the rule counts nothing.
    pub after: Option<String>,
    /// What it does.
    pub action: Action,
}

impl Rule {
    /// A rule for every matching call of the orchestrator.
    #[must_use]
    pub fn new(call: &str, item: &str, action: Action) -> Self {
        Self {
            call: call.to_owned(),
            item: item.to_owned(),
            skip: 0,
            times: u64::MAX,
            in_boundary: false,
            after: None,
            action,
        }
    }

    /// The same rule for the boundaries.
    #[must_use]
    pub const fn in_boundary(mut self) -> Self {
        self.in_boundary = true;
        self
    }

    /// The same rule for one call, after `skip` others.
    #[must_use]
    pub const fn once_after(mut self, skip: u64) -> Self {
        self.skip = skip;
        self.times = 1;
        self
    }
}

/// One step of the application.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// Opens a job. The flag states that the user has confirmed that no other instance runs.
    Open(String, bool),
    /// Lets go of a job.
    Close(String),
    /// Reads every artefact of a job without opening it, as an instance does that shows a job of another one.
    Look(String),
    /// Submits the order for the job opened last.
    Submit(Order),
    /// Stores the mock weight.
    AddWeight,
    /// Stores an input of these bytes.
    AddInput(String),
    /// Runs the job.
    Run,
    /// Lets the job go on.
    Resume,
    /// Exports the job.
    Export(ExportFormat),
    /// Makes a stage's output ready for a view.
    View(StageKind),
    /// Delivers the finished export, by hand-over if the flag is set.
    Deliver(bool),
    /// Deletes a job with the user's confirmation.
    Delete(String),
    /// Collects what nothing references.
    Collect,
    /// Changes a time limit, in milliseconds.
    SetLimit(TimeLimit, u64),
    /// Replays a complete reply of this stage, and the retirement, under every token that the job ever issued.
    Replay(StageKind),
    /// Lets the rules take effect. Until then no rule of a scenario that has this step does.
    Arm,
    /// Commits a first manifest with an artefact and a weight, for [`Step::PublishAll`].
    PrepareTorn,
    /// Writes an artefact, a weight, an export with its sidecar, and the manifest that names them.
    PublishAll,
    /// Checks that what [`Step::PrepareTorn`] committed is intact and that nothing partial is visible.
    CheckTorn,
    /// Repeats [`Step::PublishAll`] with this error at every write step in turn, and checks after each.
    SweepRejections(Refusal),
    /// Runs one case of the store's conformance suite on the host's own adapters.
    Conform(String),
    /// Writes the job bundle to the harness's file.
    ExportBundle,
    /// Reads the job bundle from the harness's file as a job of this name.
    ImportBundle(String),
    /// Leaves an intake unfinished in the middle, for as long as the application lives.
    HoldIntake,
    /// Writes the manifest of the job opened last to the log.
    Report,
    /// Lists the offers for the job.
    Offers,
    /// Ends every injected error, as a cause that has gone would.
    Heal,
    /// Waits until the harness says so.
    Hold,
}

/// What becomes of the message with which a stage reports its whole output, for one stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Twist {
    /// The stage.
    pub stage: StageKind,
    /// What the orchestrator meets first.
    pub event: Interruption,
    /// What happens to the message.
    pub message: Fate,
}

/// What interrupts an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interruption {
    /// The user cancels.
    Cancel,
    /// The time limit passes.
    Timeout,
}

/// What happens to a stage's last message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fate {
    /// The host has received it when the interruption comes.
    Received,
    /// It arrives while the boundary is being ended.
    ArrivesLate,
    /// It is lost with the worker.
    Lost,
    /// It names a blob that is not stored.
    NamesMissing,
    /// The harness changes one of its blobs before the orchestrator sees it.
    Damaged,
}

/// All that one application is told.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    /// The steps, in order.
    pub steps: Vec<Step>,
    /// `heartbeat_timeout`, `stage_deadline`, `brep_timeout`, and `watchdog_tick` in milliseconds.
    pub limits: [u64; 4],
    /// The memory that one heavy stage may use.
    pub budget: u64,
    /// Where heavy stages run, or the host's own choice.
    pub isolation: Option<Isolation>,
    /// Where images are decoded, or the host's own choice.
    pub decoder: Option<Isolation>,
    /// Whether the host reports that its locks work.
    pub locks: bool,
    /// Whether published files are mapped where that is safe.
    pub mapping: bool,
    /// The kinds of mock memory whose release is withheld.
    pub withheld: Vec<core_contracts::names::MemoryKind>,
    /// The recorders' instructions.
    pub rules: Vec<Rule>,
    /// The most bytes that one write call takes, so that an item can be torn.
    pub piece: Option<usize>,
    /// What comes between the host and the orchestrator.
    pub twist: Option<Twist>,
    /// Browser interfaces to take away before the application starts, such as `StorageManager.getDirectory`.
    pub absent: Vec<String>,
    /// The chunk size of the store.
    pub chunk: usize,
    /// Runs the application's own first two stages and image decoder with these bounds in place of the mocks.
    pub photos: Option<PhotoBounds>,
    /// What the stages of another suite need to know, as only [`OWN`] can read it.
    #[serde(default)]
    pub own: Option<String>,
}

/// Makes the stages and the decoder of a scenario that brings a text of its own.
pub type MakeOwn = fn(&str, Rc<dyn Edge>) -> Workshop;

/// What reads [`Scenario::own`], in every process and worker of a test program that sets it.
pub static OWN: OnceLock<MakeOwn> = OnceLock::new();

/// The bounds under which photographs are accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoBounds {
    /// `image_bytes_max`.
    pub bytes: u64,
    /// `image_pixels_max`.
    pub pixels: u64,
}

/// The chunk size of the mock jobs' stores.
pub const CHUNK: usize = 1 << 16;

impl Scenario {
    /// An application that carries out `steps` with room to spare and time limits that no healthy mock meets.
    #[must_use]
    pub fn new(steps: Vec<Step>) -> Self {
        Self {
            steps,
            limits: [
                LIMITS.heartbeat,
                LIMITS.stage_deadline,
                LIMITS.exact_export,
                50,
            ],
            budget: 64 * PEAK_AT_MINIMUM,
            isolation: None,
            decoder: None,
            locks: true,
            mapping: false,
            withheld: Vec::new(),
            rules: Vec::new(),
            piece: None,
            twist: None,
            absent: Vec::new(),
            chunk: CHUNK,
            photos: None,
            own: None,
        }
    }

    /// Opens the mock job and submits `order` before `steps`.
    #[must_use]
    pub fn job(order: Order, steps: Vec<Step>) -> Self {
        let mut all = vec![
            Step::Open(crate::fixture::JOB.to_owned(), false),
            Step::Submit(order),
        ];
        all.extend(steps);
        Self::new(all)
    }

    /// Opens the mock job again before `steps`.
    #[must_use]
    pub fn relaunch(steps: Vec<Step>) -> Self {
        let mut all = vec![Step::Open(crate::fixture::JOB.to_owned(), false)];
        all.extend(steps);
        Self::new(all)
    }

    /// The stages and the decoder of the application.
    #[must_use]
    pub fn workshop(&self, edge: Rc<dyn Edge>) -> Workshop {
        match (&self.own, OWN.get()) {
            (Some(own), Some(make)) => make(own, edge),
            _ => crate::photos::workshop(self.photos, edge),
        }
    }

    /// Adds a rule.
    #[must_use]
    pub fn with(mut self, rule: Rule) -> Self {
        self.rules.push(rule);
        self
    }

    /// The time limits as the orchestrator takes them.
    #[must_use]
    pub const fn time_limits(&self) -> TimeLimits {
        let [heartbeat, stage_deadline, exact_export, tick] = self.limits;
        TimeLimits {
            heartbeat,
            stage_deadline,
            exact_export,
            tick,
        }
    }
}

/// The destination of a test delivery.
pub enum Place {
    /// A folder that allows renames.
    Folder(Rc<dyn Folder>),
    /// A hand-over.
    HandOver(Rc<dyn HandOver>),
}

/// What the application needs of its platform besides the host.
pub trait Platform {
    /// The host.
    fn host(&self) -> Rc<dyn Host>;

    /// The recorder's edge, which has the log.
    fn edge(&self) -> Rc<dyn Edge>;

    /// Where a delivery goes: a folder that allows renames, or a hand-over.
    fn destination(&self, by_hand_over: bool) -> Place;

    /// The file that bundles are written to.
    fn sink(&self) -> Box<dyn Sink>;

    /// The file that bundles are read from.
    fn source(&self) -> Box<dyn Source>;

    /// Ends every injected error in every process.
    fn heal(&self);

    /// Gives this process's recorder new rules, which take effect at once. An empty list ends the old ones.
    fn arm(&self, rules: Vec<Rule>);

    /// Runs a case that only this kind of host has.
    fn own_case<'a>(&'a self, case: &'a str) -> LocalFuture<'a, Result<(), String>>;

    /// Changes one byte of a published item beneath the store.
    fn flip<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>>;

    /// Starts to measure the memory of this process, its host's included.
    fn reset_peak(&self);

    /// The most memory in bytes that was in use since [`Platform::reset_peak`], above what was in use then.
    fn peak(&self) -> u64;

    /// Waits until the harness lets the application go on.
    fn hold(&self) -> LocalFuture<'_, ()>;
}

/// Runs a scenario. Each step ends in the line `step <number> <outcome>`, and the last line is `done`.
pub async fn run(platform: &dyn Platform, scenario: &Scenario) {
    let edge = platform.edge();
    match steps(platform, scenario, edge.as_ref()).await {
        Ok(()) => edge.log("done"),
        Err(error) => edge.log(&format!("broken {error}")),
    }
}

/// The trust anchor of the mock application.
///
/// # Errors
/// Returns the digest's error.
pub async fn anchors(host: &dyn Host) -> Result<Vec<WeightAnchor>, String> {
    Ok(vec![anchor(host.digest().as_ref(), WEIGHT).await?])
}

async fn steps(
    platform: &dyn Platform,
    scenario: &Scenario,
    edge: &dyn Edge,
) -> Result<(), String> {
    if !scenario.steps.iter().any(|step| matches!(step, Step::Arm)) {
        platform.arm(own_rules(scenario));
    }
    let mut host = platform.host();
    let anchors = anchors(host.as_ref()).await?;
    if let Some(twist) = scenario.twist {
        host = Rc::new(crate::twist::Twisted::new(host, platform.edge(), twist));
    }
    let workshop = scenario.workshop(platform.edge());
    let limits = scenario.time_limits();
    let (budget, chunk) = (scenario.budget, scenario.chunk);
    let opened = Orchestrator::open(
        Rc::clone(&host),
        workshop.stages,
        anchors,
        limits,
        budget,
        chunk,
    );
    let orchestrator = opened.await.map_err(|error| error.to_string())?;
    edge.log("store open");
    let mut jobs: Vec<(String, Box<OwnedJob>)> = Vec::new();
    let mut held = Vec::new();
    for (number, step) in scenario.steps.iter().enumerate() {
        let outcome = match step {
            Step::Open(name, sole) => {
                let id = name.parse().map_err(|_| format!("{name} is no job"))?;
                match orchestrator.open_job(id, *sole).await {
                    Ok(Opened::Owned(owned)) => {
                        let state = owned.manifest().state;
                        jobs.push((name.clone(), owned));
                        format!("owned {state}")
                    }
                    Ok(Opened::ReadOnly(manifest)) => format!("read-only {}", manifest.state),
                    Err(error) => format!("refused {error}"),
                }
            }
            Step::Close(name) => {
                jobs.retain(|(open, _)| open != name);
                "closed".to_owned()
            }
            Step::Look(name) => {
                let id = name.parse().map_err(|_| format!("{name} is no job"))?;
                outcome(
                    look(orchestrator.store(), &id)
                        .await
                        .map_err(|error| error.to_string()),
                )
            }
            Step::Delete(name) => {
                let id = name.parse().map_err(|_| format!("{name} is no job"))?;
                format!("{:?}", orchestrator.delete_job(&id, true).await)
            }
            Step::Collect => format!("{:?}", orchestrator.collect().await),
            Step::SetLimit(limit, value) => {
                orchestrator.set_limit(*limit, *value);
                "set".to_owned()
            }
            Step::ImportBundle(name) => {
                let id = name.parse().map_err(|_| format!("{name} is no job"))?;
                let mut source = platform.source();
                platform.reset_peak();
                let read = orchestrator.import_bundle(id, source.as_mut()).await;
                edge.log(&format!("peak {}", platform.peak()));
                format!("{read:?}")
            }
            Step::HoldIntake => {
                held.push(hold_intake(host.as_ref(), chunk).await?);
                "intake begun".to_owned()
            }
            Step::Arm => {
                platform.arm(own_rules(scenario));
                "armed".to_owned()
            }
            Step::PrepareTorn => {
                outcome(artefact_store::conformance::torn_prepare(orchestrator.store()).await)
            }
            Step::PublishAll => {
                outcome(artefact_store::conformance::torn_publish(orchestrator.store()).await)
            }
            Step::CheckTorn => {
                outcome(artefact_store::conformance::torn_check(orchestrator.store()).await)
            }
            Step::SweepRejections(refusal) => {
                outcome(crate::sweeps::rejections(platform, orchestrator.store(), *refusal).await)
            }
            Step::Conform(case) => outcome(crate::sweeps::conform(platform, case).await),
            Step::Heal => {
                platform.heal();
                "healed".to_owned()
            }
            Step::Hold => {
                edge.log("holding");
                platform.hold().await;
                "let go".to_owned()
            }
            step => match jobs.last() {
                Some((_, owned)) => on_job(platform, &orchestrator, owned, step, edge).await,
                None => "no job is open".to_owned(),
            },
        };
        edge.log(&format!("step {number} {outcome}"));
    }
    Ok(())
}

async fn look(store: &ArtefactStore, job: &JobId) -> Result<(), StoreError> {
    let loaded = store.load_manifest(job).await?;
    let loaded = loaded.ok_or_else(|| StoreError::Missing(job.to_string()))?;
    for record in loaded.manifest.artefacts.values() {
        store.read(record).await?;
    }
    Ok(())
}

fn outcome(result: Result<(), String>) -> String {
    result.map_or_else(|error| format!("failed {error}"), |()| "ok".to_owned())
}

/// The rules of a scenario for the orchestrator's own process.
#[must_use]
pub fn own_rules(scenario: &Scenario) -> Vec<Rule> {
    let rules = scenario.rules.iter().filter(|rule| !rule.in_boundary);
    rules.cloned().collect()
}

/// The rules of a scenario for its boundaries.
#[must_use]
pub fn boundary_rules(scenario: &Scenario) -> Vec<Rule> {
    let rules = scenario.rules.iter().filter(|rule| rule.in_boundary);
    rules.cloned().collect()
}

/// What an unfinished intake keeps: its area's lock and its store.
type Intake = (
    Option<Box<dyn artefact_store::lock::LockGuard>>,
    ArtefactStore,
);

/// Publishes one blob and leaves another staged in an intake area of its own, whose lock is held while the value lives.
async fn hold_intake(host: &dyn Host, chunk: usize) -> Result<Intake, String> {
    let name = format!("intake-{}-held", host.instance());
    let area =
        artefact_store::storage::AreaId::try_from(name).map_err(|error| error.to_string())?;
    let lock = match host.locks() {
        Some(locks) => locks.try_acquire(&area.lock()).await?,
        None => None,
    };
    let storage = host
        .storage()
        .open(&area)
        .await
        .map_err(|error| error.to_string())?;
    let store = ArtefactStore::open(storage, host.digest(), chunk).await;
    let store = store.map_err(|error| error.to_string())?;
    let bytes = format!("half an intake of {}", host.instance());
    store
        .put(bytes.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    let key = Key::blob(core_contracts::artefact::ContentAddress::from_digest(
        [7; 32],
    ));
    let staged = store
        .storage()
        .stage(&key, 4)
        .await
        .map_err(|error| error.to_string())?;
    store
        .storage()
        .append(staged, b"half")
        .await
        .map_err(|error| error.to_string())?;
    Ok((lock, store))
}

async fn on_job(
    platform: &dyn Platform,
    orchestrator: &Orchestrator,
    owned: &OwnedJob,
    step: &Step,
    edge: &dyn Edge,
) -> String {
    let state =
        |result: Result<core_contracts::names::JobState, orchestrator::job::JobError>| match result
        {
            Ok(state) => state.to_string(),
            Err(error) => format!("refused {error}"),
        };
    let done = |result: Result<(), orchestrator::job::JobError>| match result {
        Ok(()) => owned.manifest().state.to_string(),
        Err(error) => format!("refused {error}"),
    };
    match step {
        Step::Submit(order) => done(order.submit(orchestrator, owned).await),
        Step::AddWeight => done(add_weight(orchestrator, owned, WEIGHT).await),
        Step::AddInput(bytes) => done(
            orchestrator
                .add_input(owned, bytes.as_bytes())
                .await
                .map(drop),
        ),
        Step::Run => state(orchestrator.run(owned).await),
        Step::Resume => state(orchestrator.resume(owned, Goal::Export).await),
        Step::Export(format) => state(orchestrator.export(owned, *format).await),
        Step::View(stage) => state(orchestrator.view(owned, *stage).await),
        Step::Deliver(by_hand_over) => {
            platform.reset_peak();
            let outcome = deliver(platform, orchestrator, owned, *by_hand_over).await;
            edge.log(&format!("peak {}", platform.peak()));
            outcome
        }
        Step::Replay(stage) => replay(owned, *stage).await,
        Step::ExportBundle => {
            let mut sink = platform.sink();
            platform.reset_peak();
            let written = orchestrator.export_bundle(owned, sink.as_mut()).await;
            edge.log(&format!("peak {}", platform.peak()));
            format!("{written:?}")
        }
        Step::Report => {
            let manifest = owned.manifest();
            let text = serde_json::to_string(&manifest).unwrap_or_else(|error| error.to_string());
            edge.log(&format!("report {text}"));
            manifest.state.to_string()
        }
        Step::Offers => format!("{:?}", orchestrator.offers(owned).await),
        _ => "not a step of a job".to_owned(),
    }
}

/// The names under which a mock export is delivered.
pub const DELIVERED: [&str; 2] = ["part.3mf.json", "part.3mf"];

async fn deliver(
    platform: &dyn Platform,
    orchestrator: &Orchestrator,
    owned: &OwnedJob,
    by_hand_over: bool,
) -> String {
    let place = platform.destination(by_hand_over);
    let destination = match &place {
        Place::Folder(folder) => Destination::Folder(folder.as_ref()),
        Place::HandOver(target) => Destination::HandOver(target.as_ref()),
    };
    let [sidecar, name] = DELIVERED;
    format!(
        "{:?}",
        orchestrator
            .deliver(owned, name, sidecar, destination)
            .await
    )
}

/// Replays, under every token up to the newest generation, a complete reply and the retirement. An attempt that is over must change nothing by either.
async fn replay(owned: &OwnedJob, stage: StageKind) -> String {
    use artefact_store::manifest::{FencingToken, Generation};
    let id = owned.manifest().job;
    let store = owned.job().store();
    let Ok(Some(newest)) = store.load_manifest(&id).await else {
        return "the job has no manifest".to_owned();
    };
    let Ok(payload) = store.put(b"late output").await else {
        return "the late output was not stored".to_owned();
    };
    let before = owned.manifest();
    let mut accepted = 0;
    for generation in 1..=newest.newest.0 {
        let token = FencingToken(Generation(generation));
        let reply = Reply {
            token,
            stage,
            outputs: vec![payload.address],
            payloads: vec![payload.clone()],
            record: None,
        };
        accepted += usize::from(owned.job().accept(reply).await.is_ok());
        accepted += usize::from(owned.job().retire(token, before.state).await.is_ok());
    }
    let after = store.load_manifest(&id).await;
    let kept = after.is_ok_and(|after| after.as_ref() == Some(&newest));
    format!(
        "accepted {accepted} of {} unchanged {}",
        newest.newest.0,
        kept && owned.manifest() == before
    )
}

/// Reads the manifest from a `report` line.
///
/// # Errors
/// Returns what is wrong with the line.
pub fn reported(line: &str) -> Result<JobManifest, String> {
    let text = line.strip_prefix("report ").ok_or("no report")?;
    serde_json::from_str(text).map_err(|error| error.to_string())
}
