//! What each step of a real job holds at most, beside what it said that it would need (`A-079`, `A-121`). Each job runs in an application of its own on the native host, so that nothing else allocates in the processes that are measured.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::{Configuration, MemoryTier};
use core_contracts::names::{ExportFormat, MemoryKind, StageKind};
use core_contracts::stage::{
    Allocation, CalibrationInput, CalibrationOutput, CalibrationStage, ExportInput, ExportOutput,
    ExportStage, IngestionInput, IngestionOutput, IngestionStage, ReconstructionInput,
    ReconstructionOutput, ReconstructionStage, SolidificationInput, SolidificationOutput,
    SolidificationStage, StageContext, StageDeclaration, StageError,
};
use core_contracts::version::ContractVersion;
use ingestion_calibration::decode::estimate;
use ingestion_calibration::header::{Probe, probe};
use measured_recon::components::planned;
use orchestrator::host::{
    Answer, Assignment, BoundaryId, Ending, Event, Host, Isolation, Message, Work,
};
use orchestrator::worker::{ImageDecoder, Memory, Workshop};
use serde_json::{Value, json};
use solid_testkit::counting::Whole;

use crate::bench::{Given, Photo, limit, png};
use crate::jobs::{self, Job};
use crate::native::Native;
use crate::parametric::beside_a_target;

/// The first argument of a process that runs one job to be measured.
pub const MEASURED: &str = "--measured-job-of-phase1";
/// The file that tells every process of an application that it is measured, and how.
const PLAN: &str = "plan.json";
const LOG: &str = "steps.log";
/// The step that decodes an image, which belongs to no stage of its own.
const DECODING: &str = "decoding";
const EXACT: &str = "exact export";

// ---- What a process holds

/// The host's working memory, which counts like the heap.
struct Tracked {
    inner: Rc<dyn Memory>,
}

/// A mapping, which takes memory only once somebody writes to it. A step that only asks whether the host would give so much holds nothing.
struct Block {
    inner: Box<dyn Allocation>,
    bytes: usize,
    used: bool,
}

impl Allocation for Block {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        if !std::mem::replace(&mut self.used, true) {
            Whole::take(self.bytes);
        }
        self.inner.bytes()
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if self.used {
            Whole::give_back(self.bytes);
        }
    }
}

impl Memory for Tracked {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        let inner = self.inner.allocate(kind, bytes)?;
        Some(Box::new(Block {
            inner,
            bytes: bytes as usize,
            used: false,
        }))
    }
}

// ---- The steps, watched

/// How a job is measured. Every process of its application reads it.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The thresholds that the job changes.
    changes: Vec<(String, f64)>,
    /// The step whose estimate says a single byte, and the memory that its boundary may use.
    lowered: Option<(String, u64)>,
    /// The memory that a heavy stage may use.
    pub budget: u64,
}

impl Plan {
    /// The plan of the application in this folder, if it is measured.
    pub fn read(folder: &Path) -> Option<Self> {
        let plan = std::fs::read(folder.join(PLAN)).ok()?;
        let plan: Value = serde_json::from_slice(&plan).unwrap();
        let changes = plan["changes"].as_array().unwrap().iter();
        Some(Self {
            changes: changes
                .map(|own| {
                    (
                        own[0].as_str().unwrap().to_owned(),
                        own[1].as_f64().unwrap(),
                    )
                })
                .collect(),
            lowered: plan["lowered"]
                .as_str()
                .map(|step| (step.to_owned(), plan["cap"].as_u64().unwrap())),
            budget: plan["budget"].as_u64().unwrap(),
        })
    }

    fn write(&self, folder: &Path) {
        let (step, cap) = self.lowered.clone().unzip();
        let plan = json!({
            "changes": self.changes, "lowered": step, "cap": cap, "budget": self.budget,
        });
        std::fs::write(folder.join(PLAN), plan.to_string()).unwrap();
    }

    /// The thresholds in the form that a setup takes.
    pub fn changes(&self) -> Vec<(&str, f64)> {
        let changes = self.changes.iter();
        changes.map(|(key, value)| (key.as_str(), *value)).collect()
    }

    fn lowers(&self, step: &str) -> bool {
        self.lowered.as_ref().is_some_and(|(own, _)| own == step)
    }
}

/// A step that writes down what it held.
struct Watched<S: ?Sized> {
    inner: Rc<S>,
    step: &'static str,
    plan: Rc<Plan>,
    log: PathBuf,
}

impl<S: ?Sized> Watched<S> {
    fn note(&self, step: &str, estimate: u64, peak: usize, ended: &str) {
        let line = json!({"step": step, "estimate": estimate, "peak": peak, "ended": ended});
        let file = OpenOptions::new().create(true).append(true).open(&self.log);
        // One write, so that the lines of two processes do not mix.
        file.unwrap()
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
    }

    fn lowered(&self, step: &str, mut declared: StageDeclaration) -> StageDeclaration {
        if self.plan.lowers(step) {
            declared.peak.bytes = 1;
        }
        declared
    }

    async fn measured<T>(
        &self,
        step: &str,
        estimate: u64,
        work: impl Future<Output = Result<T, StageError>>,
    ) -> Result<T, StageError> {
        let before = Whole::begin();
        let ended = work.await;
        let peak = Whole::most().saturating_sub(before);
        let outcome = match &ended {
            // A stage that leaves something to the user has done all of its work.
            Ok(_) | Err(StageError::Question(..)) => "completed".to_owned(),
            Err(StageError::AllocationFailed { .. }) => "refused".to_owned(),
            Err(error) => error.to_string(),
        };
        self.note(step, estimate, peak, &outcome);
        ended
    }
}

macro_rules! watched {
    ($($stage:ident($input:ty) -> $output:ty,)+) => {$(
        impl $stage for Watched<dyn $stage> {
            fn contract(&self) -> ContractVersion {
                self.inner.contract()
            }

            fn declare(&self, input: &$input, own: &Configuration) -> StageDeclaration {
                let step = step_of(self.step, input as &dyn std::any::Any);
                self.lowered(step, self.inner.declare(input, own))
            }

            fn run<'a>(
                &'a self,
                context: &'a dyn StageContext,
                input: &'a $input,
            ) -> LocalFuture<'a, Result<$output, StageError>> {
                let estimate = self.inner.declare(input, context.configuration()).peak.bytes;
                let step = step_of(self.step, input as &dyn std::any::Any);
                Box::pin(self.measured(step, estimate, self.inner.run(context, input)))
            }
        }
    )+};
}

watched! {
    IngestionStage(IngestionInput) -> IngestionOutput,
    CalibrationStage(CalibrationInput) -> CalibrationOutput,
    ReconstructionStage(ReconstructionInput) -> ReconstructionOutput,
    SolidificationStage(SolidificationInput) -> SolidificationOutput,
    ExportStage(ExportInput) -> ExportOutput,
}

/// The name of a stage, of which an exact export is a step of its own.
fn step_of(stage: &'static str, input: &dyn std::any::Any) -> &'static str {
    match input.downcast_ref::<ExportInput>() {
        Some(input) if input.format() == ExportFormat::Step => EXACT,
        _ => stage,
    }
}

impl ImageDecoder for Watched<dyn ImageDecoder> {
    fn decode<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<ContentAddress, StageError>> {
        Box::pin(async move {
            // The decoder states its estimate for the header that it reads first.
            let encoded = context.size(image).await?;
            let start = context.read_chunk(image, 0).await?.unwrap();
            let Ok(Probe::Header(header)) = probe(&start, start.len() as u64 == encoded) else {
                panic!("the photograph has no header");
            };
            drop(start);
            let estimate = estimate(&header, encoded, context.chunk_size());
            let work = self.inner.decode(context, image);
            self.measured(self.step, estimate, work).await
        })
    }
}

/// The same workshop and memory, whose steps write down what they held.
pub fn watch(
    workshop: Workshop,
    memory: Rc<dyn Memory>,
    folder: &Path,
    plan: &Plan,
) -> (Workshop, Rc<dyn Memory>) {
    let (plan, log) = (Rc::new(plan.clone()), folder.join(LOG));
    macro_rules! own {
        ($inner:expr, $step:expr) => {
            Rc::new(Watched {
                inner: $inner,
                step: $step,
                plan: Rc::clone(&plan),
                log: log.clone(),
            })
        };
    }
    let Workshop { stages, decoder } = workshop;
    let watched = Workshop {
        stages: orchestrator::pipeline::Stages {
            ingestion: own!(stages.ingestion, StageKind::Ingestion.name()),
            calibration: own!(stages.calibration, StageKind::Calibration.name()),
            reconstruction: own!(stages.reconstruction, StageKind::Reconstruction.name()),
            solidification: own!(stages.solidification, StageKind::Solidification.name()),
            export: own!(stages.export, StageKind::Export.name()),
        },
        decoder: own!(decoder, DECODING),
    };
    let memory = Tracked { inner: memory };
    (watched, Rc::new(memory))
}

/// The native host, on which the boundary of one step may use less memory than the others.
pub struct Capped {
    pub inner: Rc<dyn Host>,
    pub plan: Plan,
}

impl Host for Capped {
    fn isolation(&self) -> Isolation {
        self.inner.isolation()
    }

    fn decoder_isolation(&self) -> Isolation {
        self.inner.decoder_isolation()
    }

    fn storage(&self) -> &dyn artefact_store::storage::StorageHost {
        self.inner.storage()
    }

    fn digest(&self) -> Rc<dyn artefact_store::digest::Digest> {
        self.inner.digest()
    }

    fn locks(&self) -> Option<&dyn artefact_store::lock::LockProvider> {
        self.inner.locks()
    }

    fn instance(&self) -> &artefact_store::storage::AreaId {
        self.inner.instance()
    }

    fn launch<'a>(
        &'a self,
        assignment: &'a Assignment,
    ) -> LocalFuture<'a, Result<BoundaryId, String>> {
        let step = match &assignment.work {
            Work::Decode(_) => DECODING,
            Work::Stage(input) => match input.as_ref() {
                core_contracts::stage::StageInput::Export(input) => {
                    step_of(StageKind::Export.name(), input)
                }
                input => input.kind().name(),
            },
        };
        let mut own = assignment.clone();
        if let Some((_, cap)) = self
            .plan
            .lowered
            .as_ref()
            .filter(|(lowered, _)| lowered == step)
        {
            own.budget = *cap;
        }
        Box::pin(async move { self.inner.launch(&own).await })
    }

    fn answer(&self, boundary: BoundaryId, answer: Answer) {
        self.inner.answer(boundary, answer);
    }

    fn event(&self) -> LocalFuture<'_, Event> {
        self.inner.event()
    }

    fn end(&self, boundary: BoundaryId) -> LocalFuture<'_, Ending> {
        self.inner.end(boundary)
    }

    fn late(&self, boundary: BoundaryId) -> Vec<Message> {
        self.inner.late(boundary)
    }

    fn end_orphans(&self) -> LocalFuture<'_, Result<(), String>> {
        self.inner.end_orphans()
    }

    fn unreclaimed(&self) -> u64 {
        self.inner.unreclaimed()
    }
}

// ---- The jobs

/// A part with a scale, which is the one job here that leaves files, printable and exact.
const FILES: &str = "part with files";

/// The same photograph with `share` pixels for each one along both sides.
fn larger(photo: &Photo, share: usize) -> Photo {
    let mut reader = png::Decoder::new(std::io::Cursor::new(&photo.file))
        .read_info()
        .unwrap();
    let [width, height] = photo.size;
    let mut pixels = vec![0; width * height * 3];
    reader.next_frame(&mut pixels).unwrap();
    let size = [width * share, height * share];
    let place = |at: usize| (at / size[0] / share * width + at % size[0] / share) * 3;
    let wide = (0..size[0] * size[1]).flat_map(|at| &pixels[place(at)..place(at) + 3]);
    let wide: Vec<u8> = wide.copied().collect();
    let film = Some(
        (photo.camera.focal * 43.266_615 / (width as f64).hypot(height as f64)).round() as u16,
    );
    Photo {
        file: png(&wide, size, film),
        size,
        ..photo.clone()
    }
}

fn given(name: &str) -> (Given, Vec<(&'static str, f64)>) {
    if let Some((name, share)) = name.split_once(" x") {
        let (mut given, changes) = given(name);
        given.photos = given
            .photos
            .iter()
            .map(|photo| larger(photo, share.parse().unwrap()))
            .collect();
        return (given, changes);
    }
    if name == FILES {
        let mut given = beside_a_target();
        given.choices.target_is_level = true;
        return (given, Vec::new());
    }
    let job = jobs::all().into_iter().find(|job: &Job| job.name == name);
    let job = job.unwrap();
    (job.given, job.changes)
}

/// Runs one job in this process, as the argument after [`MEASURED`] says.
pub fn application(folder: &Path, name: &str, tier: &str) {
    let (mut given, _) = given(name);
    given.tier = MemoryTier::ALL
        .iter()
        .copied()
        .find(|own| own.name() == tier);
    let native = Native::new(folder);
    native.submit(&given);
    if name == FILES && native.has(StageKind::Export) {
        native.step();
    }
}

/// One line of a job's log.
#[derive(Clone, Debug)]
struct Step {
    name: String,
    estimate: u64,
    peak: u64,
    ended: String,
}

/// Runs a job in an application of its own, and returns what its steps wrote down.
fn run(
    base: &Path,
    name: &str,
    tier: MemoryTier,
    lowered: Option<(&str, u64)>,
    budget: u64,
) -> Vec<Step> {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let folder = base.join(NUMBER.fetch_add(1, Ordering::Relaxed).to_string());
    std::fs::create_dir_all(&folder).unwrap();
    let (_, changes) = given(name);
    let plan = Plan {
        changes: changes
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        lowered: lowered.map(|(step, cap)| (step.to_owned(), cap)),
        budget,
    };
    plan.write(&folder);
    let mut application = Command::new(std::env::current_exe().unwrap());
    application.args([
        MEASURED.as_ref(),
        folder.as_os_str(),
        name.as_ref(),
        tier.name().as_ref(),
    ]);
    let ended = application.output().unwrap();
    assert!(
        ended.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&ended.stderr)
    );
    let log = std::fs::read_to_string(folder.join(LOG)).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let steps = log.lines().map(|line| {
        let line: Value = serde_json::from_str(line).unwrap();
        let text = |key: &str| line[key].as_str().unwrap().to_owned();
        Step {
            name: text("step"),
            estimate: line["estimate"].as_u64().unwrap(),
            peak: line["peak"].as_u64().unwrap(),
            ended: text("ended"),
        }
    });
    steps.collect()
}

/// Does each piece of work, a few at a time.
fn each<T: Sync, R: Send>(work: &[T], one: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        // A job computes on several threads itself.
        let at_once =
            std::thread::available_parallelism().map_or(1, |cores| cores.get().div_ceil(3));
        for _ in 0..work.len().min(at_once) {
            scope.spawn(|| {
                while let Some((at, own)) = {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    work.get(at).map(|own| (at, own))
                } {
                    let result = one(own);
                    done.lock().unwrap().insert(at, result);
                }
            });
        }
    });
    let done = done.into_inner().unwrap();
    assert_eq!(done.len(), work.len());
    done.into_values().collect()
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let own = format!("photo-to-solid-{name}-{}", std::process::id());
        Self(std::env::temp_dir().join(own))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// Jobs whose photographs have more pixels, by which most of what reconstruction holds grows. All are below the bound of every tier, so one tier is enough.
const LARGE: [&str; 4] = ["one photo x4", "carved x4", "measured x2", "relief x4"];

fn names() -> Vec<&'static str> {
    let small = jobs::all().into_iter().map(|job| job.name);
    small.chain([FILES]).collect()
}

/// Every step that a job without a model can have.
fn steps() -> BTreeSet<String> {
    let stages = StageKind::ALL.iter().map(|stage| stage.name());
    stages.chain([DECODING, EXACT]).map(str::to_owned).collect()
}

/// `A-079`: every step without a model, from decoding to the exact export in its helper process, stays within its estimate at every memory tier.
pub fn measured_peak() {
    let base = Folder::new("peaks");
    let mut work: Vec<_> = MemoryTier::ALL
        .iter()
        .flat_map(|tier| names().into_iter().map(|name| (*tier, name)))
        .collect();
    work.extend(LARGE.map(|name| (MemoryTier::Balanced, name)));
    let logs = each(&work, |(tier, name)| {
        run(&base.0, name, *tier, None, 8 << 30)
    });
    let mut wrong = Vec::new();
    for tier in MemoryTier::ALL {
        let mut seen = BTreeSet::new();
        for ((_, name), log) in work.iter().zip(&logs).filter(|((own, _), _)| own == tier) {
            for step in log {
                println!("{} {name}: {step:?}", tier.name());
                if step.ended != "completed" || step.peak > step.estimate || step.peak == 0 {
                    wrong.push(format!("{} {name}: {step:?}", tier.name()));
                }
                seen.insert(step.name.clone());
            }
        }
        assert_eq!(seen, steps(), "{}", tier.name());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `A-121`: on a host without a figure for its free memory, every step stays within the cap. One whose estimate is too low is refused before it holds what it would need.
pub fn inflight_cap() {
    let base = Folder::new("caps");
    let cap = limit("inflight_cap", "bytes") as u64;
    for photos in 1..=200 {
        let own = planned(MemoryTier::Minimum, photos, u64::MAX);
        assert!(own <= cap, "{photos} photos need {own} bytes");
    }
    let logs = each(&names(), |name| {
        run(&base.0, name, MemoryTier::Minimum, None, cap)
    });
    let mut largest: BTreeMap<String, (&str, u64)> = BTreeMap::new();
    for (name, log) in names().into_iter().zip(&logs) {
        for step in log {
            assert!(
                step.peak <= cap && step.ended == "completed",
                "{name}: {step:?}"
            );
            let known = largest.entry(step.name.clone()).or_insert((name, 0));
            if step.peak > known.1 {
                *known = (name, step.peak);
            }
        }
    }
    assert_eq!(largest.keys().cloned().collect::<BTreeSet<_>>(), steps());
    let work: Vec<_> = largest.iter().collect();
    let lowered = each(&work, |(step, (name, peak))| {
        // Less than the step needs, of which it says that it needs nothing.
        let own = peak / 2;
        (
            own,
            run(&base.0, name, MemoryTier::Minimum, Some((step, own)), cap),
        )
    });
    for ((step, (name, _)), (own, log)) in work.iter().zip(&lowered) {
        let tried: Vec<_> = log.iter().filter(|line| line.name == **step).collect();
        assert!(!tried.is_empty(), "{name}: {step} never ran");
        for line in tried {
            assert_eq!(line.ended, "refused", "{name}: {line:?}");
            assert!(line.peak <= *own, "{name}: {line:?} beyond {own}");
        }
    }
}
