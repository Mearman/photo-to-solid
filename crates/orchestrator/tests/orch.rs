//! The orchestrator on mock stages and components.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::conformance::Harness;
use artefact_store::digest::Sha256;
use artefact_store::manifest::{FencingToken, JobManifest};
use artefact_store::memory::MemoryHost;
use artefact_store::storage::{Key, Publication};
use artefact_store::store::{ArtefactStore, StoredPayload};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, encode};
use core_contracts::component::{
    BackendRank, CalibrationEvidence, CalibrationSolver, Component, ComponentFuture, ComponentInfo,
    ComputeBackend, DeviceReport, Exporter, InferenceRuntime, KernelCall, KernelOutput,
    LoadedModel, ParametricCompiler, PrintabilityAnalyser, PrinterThresholds, ReconstructionModel,
    ReconstructionViews, Segmenter, SegmenterImage, SolidKernel, contract_version,
};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::model_slot::{ModelLease, SlotEvent};
use core_contracts::names::{
    ComponentKind, ElementType, ExportFormat, JobState, Route, StageKind, StepKind, Verdict,
};
use core_contracts::schema::{
    ArrayRef, BooleanOperation, CalibrationResult, CalibrationSignal, Click, CompileReport, Export,
    GateVerdict, Grid, Mask, Mesh, Metric, ParametricRepresentation, PrintabilityReport,
    ProvenanceTags, RawInput, SignedDistanceField,
};
use core_contracts::stage::{
    CalibrationInput, CalibrationOutput, CalibrationStage, ExportInput, ExportOutput, ExportStage,
    IngestionInput, IngestionOutput, IngestionStage, PeakEstimate, Progress, ReconstructedShape,
    ReconstructionInput, ReconstructionOutput, ReconstructionStage, STAGE_CONTRACT,
    SolidificationInput, SolidificationOutput, SolidificationStage, StageContext, StageDeclaration,
    StageError, read_all, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use orchestrator::components::{Catalogue, ComponentError, Selection};
use orchestrator::job::{Job, JobError, Reply};
use orchestrator::pipeline::{JobRequest, Stages};

type Log = Rc<RefCell<Vec<String>>>;

/// How a mock stage treats the model slot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Models {
    ReleaseFirst,
    LoadEarly,
}

/// One type that implements all five stages and logs through which trait it was called.
struct MockStage {
    log: Log,
    models: Models,
}

fn declaration(kind: StageKind) -> StageDeclaration {
    StageDeclaration {
        peak: PeakEstimate {
            bytes: 1,
            derivation: "one byte of mock data".to_owned(),
        },
        work: 1,
        progress: if kind.is_heavy() {
            Progress::WorkUnits { expected: 1 }
        } else {
            Progress::Deadline
        },
    }
}

async fn array(context: &dyn StageContext) -> Result<ArrayRef, StageError> {
    let mut writer = context.create().await?;
    writer.append(&[0; 4]).await?;
    Ok(ArrayRef {
        address: writer.finish().await?,
        element: ElementType::F32,
        shape: vec![1],
    })
}

macro_rules! mock_stage {
    ($contract:ident, $kind:ident, $input:ident, $output:ident, |$this:ident, $context:ident, $value:ident| $body:expr) => {
        impl $contract for MockStage {
            fn contract(&self) -> ContractVersion {
                STAGE_CONTRACT
            }

            fn declare(&self, _: &$input, _: &Configuration) -> StageDeclaration {
                declaration(StageKind::$kind)
            }

            fn run<'a>(
                &'a self,
                $context: &'a dyn StageContext,
                $value: &'a $input,
            ) -> LocalFuture<'a, Result<$output, StageError>> {
                let $this = self;
                Box::pin(async move {
                    $this
                        .log
                        .borrow_mut()
                        .push(stringify!($contract).to_owned());
                    $context.work_unit_done();
                    $body
                })
            }
        }
    };
}

mock_stage!(
    IngestionStage,
    Ingestion,
    IngestionInput,
    IngestionOutput,
    |_stage, context, input| {
        let mut masks = Vec::new();
        for image in &input.images {
            let raw = read_artefact(context, *image).await?;
            assert_eq!(read_all(context, raw.image).await?, b"photograph");
            let mask = Mask {
                image: raw.image,
                coverage: array(context).await?,
            };
            masks.push(write_artefact(context, &mask).await?);
        }
        Ok(IngestionOutput {
            accepted: input.images.clone(),
            rejected: Vec::new(),
            masks,
        })
    }
);

mock_stage!(
    CalibrationStage,
    Calibration,
    CalibrationInput,
    CalibrationOutput,
    |_stage, context, _input| Ok(CalibrationOutput {
        poses: None,
        calibration: write_artefact(context, &CalibrationResult::Uncalibrated).await?,
    })
);

mock_stage!(
    ReconstructionStage,
    Reconstruction,
    ReconstructionInput,
    ReconstructionOutput,
    |stage, context, _input| {
        let encoder = context.model_slot("encoder")?;
        if stage.models == Models::ReleaseFirst {
            drop(encoder);
            context.model_slot("decoder")?;
        } else {
            context.model_slot("decoder")?;
        }
        let field = SignedDistanceField {
            grid: Grid {
                origin: [0.0; 3],
                spacing: 1.0,
            },
            distances: array(context).await?,
        };
        let shape = write_artefact(context, &field).await?;
        Ok(ReconstructionOutput {
            shape: ReconstructedShape::SignedDistance(shape),
            provenance: write_artefact(context, &tags(shape.address())).await?,
        })
    }
);

mock_stage!(
    SolidificationStage,
    Solidification,
    SolidificationInput,
    SolidificationOutput,
    |_stage, context, _input| {
        let mesh = Mesh {
            positions: array(context).await?,
            triangles: array(context).await?,
        };
        let solid = write_artefact(context, &mesh).await?;
        let verdict = GateVerdict {
            solid,
            defects: Vec::new(),
            tested_pairs: 0,
        };
        Ok(SolidificationOutput {
            solid,
            verdict: write_artefact(context, &verdict).await?,
            report: write_artefact(context, &report(solid)).await?,
            provenance: write_artefact(context, &tags(solid.address())).await?,
            compilation: None,
        })
    }
);

mock_stage!(
    ExportStage,
    Export,
    ExportInput,
    ExportOutput,
    |_stage, context, input| {
        let export = Export {
            format: input.format,
            file: array(context).await?.address,
            sidecar: input.provenance.address(),
        };
        Ok(ExportOutput {
            export: write_artefact(context, &export).await?,
        })
    }
);

fn tags(solid: ContentAddress) -> ProvenanceTags {
    ProvenanceTags {
        solid,
        regions: Vec::new(),
    }
}

fn report(solid: ArtefactRef<Mesh>) -> PrintabilityReport {
    let metric = || Metric {
        verdict: Verdict::BlockedUncalibrated,
        value: None,
    };
    PrintabilityReport {
        solid,
        wall_thickness: metric(),
        wall_sampling: None,
        overhang: metric(),
        overhang_zones: Vec::new(),
        bodies: metric(),
        enclosed_voids: 0,
        stability: metric(),
        body_stability: Vec::new(),
        build_volume: metric(),
        notices: Vec::new(),
    }
}

fn configuration() -> Configuration {
    Configuration {
        memory_tier: MemoryTier::Balanced,
        quality_tier: QualityTier::Balanced,
        backend: "cpu".to_owned(),
    }
}

async fn open(host: &MemoryHost) -> Job {
    let storage = host.open().await.unwrap();
    let store = ArtefactStore::open(storage, Rc::new(Sha256), 1 << 16);
    let job = "mock-job".parse().unwrap();
    Job::open(store.await.unwrap(), job).await.unwrap()
}

async fn add<T: Schema>(job: &Job, value: &T) -> ArtefactRef<T> {
    let bytes = encode(value).unwrap();
    ArtefactRef::new(job.add_input(&bytes).await.unwrap())
}

async fn request(job: &Job) -> JobRequest {
    let raw = RawInput {
        image: job.add_input(b"photograph").await.unwrap(),
        display_name: "front".to_owned(),
        width: 1,
        height: 1,
        focal_length_px: None,
        subject_distance_m: None,
    };
    JobRequest {
        images: vec![add(job, &raw).await],
        clicks: None,
        signals: Vec::new(),
        priors: Vec::new(),
        route: Some(Route::SingleImage),
        format: ExportFormat::ThreeMf,
        settings: None,
        thicken: false,
        configuration: configuration(),
        components: BTreeMap::new(),
    }
}

fn stages(models: Models) -> (Stages, Log) {
    let log = Log::default();
    let mock = Rc::new(MockStage {
        log: Rc::clone(&log),
        models,
    });
    let stages = Stages {
        ingestion: mock.clone(),
        calibration: mock.clone(),
        reconstruction: mock.clone(),
        solidification: mock.clone(),
        export: mock,
    };
    (stages, log)
}

/// An ingestion stage that a test changes, and that records the stored manifest when it starts.
struct Scripted {
    contract: ContractVersion,
    declaration: StageDeclaration,
    output: IngestionOutput,
    /// Called with the name of each function of the stage that the runner reaches.
    act: Box<dyn Fn(&str)>,
    watch: Watch,
}

/// What a second reader finds in the store.
#[derive(Clone)]
struct Watch {
    store: ArtefactStore,
    seen: Rc<RefCell<Vec<JobManifest>>>,
}

impl Watch {
    fn new(job: &Job) -> Self {
        Self {
            store: job.store().clone(),
            seen: Rc::default(),
        }
    }

    async fn look(&self) {
        let id = "mock-job".parse().unwrap();
        let stored = self.store.load_manifest(&id).await.unwrap().unwrap();
        self.seen.borrow_mut().push(stored.manifest);
    }
}

impl IngestionStage for Scripted {
    fn contract(&self) -> ContractVersion {
        self.contract
    }

    fn declare(&self, _: &IngestionInput, _: &Configuration) -> StageDeclaration {
        (self.act)("declare");
        self.declaration.clone()
    }

    fn run<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a IngestionInput,
    ) -> LocalFuture<'a, Result<IngestionOutput, StageError>> {
        Box::pin(async {
            self.watch.look().await;
            (self.act)("run");
            Ok(self.output.clone())
        })
    }
}

/// Runs a job whose first stage is as `change` makes it. Returns how the job ended, the stored manifest at each start of that stage, and the log of the other stages.
async fn scripted(
    job: &Job,
    change: impl FnOnce(&mut Scripted),
) -> (Result<ExportOutput, JobError>, Vec<JobManifest>, Log) {
    let request = request(job).await;
    let watch = Watch::new(job);
    let mut stage = Scripted {
        contract: STAGE_CONTRACT,
        declaration: declaration(StageKind::Ingestion),
        output: IngestionOutput {
            accepted: request.images.clone(),
            rejected: Vec::new(),
            masks: Vec::new(),
        },
        act: Box::new(|_| {}),
        watch: watch.clone(),
    };
    change(&mut stage);
    let (mut stages, log) = stages(Models::ReleaseFirst);
    stages.ingestion = Rc::new(stage);
    let ended = job.run(&stages, &request).await;
    (ended, watch.seen.take(), log)
}

#[test]
fn five_stage_order() {
    pollster::block_on(async {
        let job = open(&MemoryHost::new(Publication::Rename)).await;
        let request = request(&job).await;
        let (stages, log) = stages(Models::ReleaseFirst);
        job.run(&stages, &request).await.unwrap();
        assert_eq!(
            *log.borrow(),
            [
                "IngestionStage",
                "CalibrationStage",
                "ReconstructionStage",
                "SolidificationStage",
                "ExportStage"
            ]
        );
        let manifest = job.manifest();
        assert_eq!(manifest.state, JobState::Completed);
        assert!(manifest.outputs.keys().eq(StageKind::ALL));
        assert_eq!(job.work_units(), 1);

        // A request to cancel ends the job, also where the stage never sees it: before it starts, or in the work after its last checkpoint.
        for moment in ["declare", "run"] {
            let job = Rc::new(open(&MemoryHost::new(Publication::Rename)).await);
            let own = Rc::clone(&job);
            let (ended, _, later) = scripted(&job, |stage| {
                stage.act = Box::new(move |reached| {
                    if reached == moment {
                        own.request_cancel();
                    }
                });
            })
            .await;
            assert_eq!(ended, Err(JobError::Stage(StageError::Cancelled)));
            assert!(later.borrow().is_empty(), "another stage ran");
            let manifest = job.manifest();
            assert_eq!(manifest.state, JobState::Cancelled);
            assert!(manifest.active.is_none() && manifest.outputs.is_empty());
        }
    });
}

#[test]
fn release_before_next_model() {
    pollster::block_on(async {
        let job = open(&MemoryHost::new(Publication::Rename)).await;
        let request = request(&job).await;
        job.run(&stages(Models::ReleaseFirst).0, &request)
            .await
            .unwrap();
        let loaded = |model: &str| SlotEvent::Loaded(model.to_owned());
        let released = |model: &str| SlotEvent::Released(model.to_owned());
        let expected = [
            loaded("encoder"),
            released("encoder"),
            loaded("decoder"),
            released("decoder"),
        ];
        assert_eq!(job.model_slot().log(), expected);

        let early = job.run(&stages(Models::LoadEarly).0, &request).await;
        assert!(matches!(
            early,
            Err(JobError::Stage(StageError::ModelSlot(_)))
        ));
        assert_eq!(
            job.model_slot().log()[4..],
            [loaded("encoder"), released("encoder")]
        );
    });
}

#[test]
fn artefact_only_exchange() {
    pollster::block_on(async {
        let job = open(&MemoryHost::new(Publication::Rename)).await;
        let good = request(&job).await;
        let (stages, log) = stages(Models::ReleaseFirst);

        // A reference reads from an address alone: neither a path nor data passes for one.
        for text in [
            "\"/tmp/photo.jpg\"",
            "\"../blobs/photo\"",
            "[137, 80, 78, 71]",
            "{\"bytes\": \"iVBORw0KGgo=\"}",
        ] {
            let parsed = serde_json::from_str::<ArtefactRef<RawInput>>(text);
            assert!(parsed.is_err(), "{text} was taken for an artefact");
        }

        // An address that the store does not hold, and one that holds something else, stop the stage before it starts.
        let buffer = job.store().address(b"never stored").await.unwrap();
        let other = job.add_input(b"photograph").await.unwrap();
        let mask = CalibrationResult::Uncalibrated;
        let wrong_schema = add(&job, &mask).await.address();
        for address in [buffer, other, wrong_schema] {
            let mut bad = good.clone();
            bad.images = vec![ArtefactRef::new(address)];
            let refused = job.run(&stages, &bad).await;
            assert!(
                matches!(refused, Err(JobError::NotAnArtefact { address: named, .. }) if named == address)
            );
        }
        assert!(log.borrow().is_empty());

        // What each stage gave resolves to bytes in the store.
        job.run(&stages, &good).await.unwrap();
        let manifest = job.manifest();
        for address in manifest.outputs.values().flatten() {
            let record = &manifest.artefacts[address];
            let bytes = job.store().read(record).await.unwrap();
            assert_eq!(job.store().address(&bytes).await.unwrap(), *address);
        }

        // An output that nobody stored is refused, whether a stage gives it or a reply names it.
        let job = open(&MemoryHost::new(Publication::Rename)).await;
        let unstored = |ended: &JobError| matches!(ended, JobError::NotAnArtefact { address, .. } if *address == buffer);
        let (ended, _, later) = scripted(&job, |stage| {
            stage.output.masks = vec![ArtefactRef::new(buffer)];
        })
        .await;
        assert!(unstored(&ended.unwrap_err()));
        assert!(later.borrow().is_empty());
        assert_eq!(job.manifest().state, JobState::Failed);
        let settings = configuration();
        let begun = job.begin(StageKind::Ingestion, StepKind::Stage, &settings);
        let token = begun.await.unwrap();
        let before = job.manifest();
        let reply = Reply {
            token,
            stage: StageKind::Ingestion,
            payloads: Vec::new(),
            outputs: vec![buffer],
            record: None,
        };
        assert!(unstored(&job.accept(reply).await.unwrap_err()));
        assert_eq!(job.manifest(), before);

        // A stage that declares too little, or was built against another major version, does not start.
        let (ended, starts, _) = scripted(&job, |stage| {
            stage.declaration.peak.derivation.clear();
        })
        .await;
        assert!(matches!(ended, Err(JobError::Declaration(_))));
        assert!(starts.is_empty());
        let (ended, starts, _) = scripted(&job, |stage| {
            stage.contract = ContractVersion::new(STAGE_CONTRACT.major + 1, 0);
        })
        .await;
        assert!(matches!(ended, Err(JobError::Version(_))));
        assert!(starts.is_empty());
    });
}

/// An export that ends without output.
struct FailingExport(StageError);

impl ExportStage for FailingExport {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &ExportInput, _: &Configuration) -> StageDeclaration {
        declaration(StageKind::Export)
    }

    fn run<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a ExportInput,
    ) -> LocalFuture<'a, Result<ExportOutput, StageError>> {
        Box::pin(async { Err(self.0.clone()) })
    }
}

#[test]
fn export_ends_alone() {
    pollster::block_on(async {
        let host = MemoryHost::new(Publication::Rename);
        let mut job = open(&host).await;
        let request = request(&job).await;
        let (good, _) = stages(Models::ReleaseFirst);
        job.run(&good, &request).await.unwrap();
        let input = export_input(&job);
        let finished = job.manifest().outputs;

        let refused = StageError::AllocationFailed { requested: 1 << 40 };
        for error in [refused, StageError::Cancelled] {
            let failing = FailingExport(error.clone());
            let ended = job.export(&failing, &input, &configuration()).await;
            assert_eq!(ended, Err(JobError::Stage(error)));
            assert_eq!(job.manifest().state, JobState::Completed);
            assert_eq!(job.manifest().outputs, finished);
        }
        for step in [StepKind::Stage, StepKind::ExactExport] {
            let begun = job.begin(StageKind::Export, step, &configuration()).await;
            begun.unwrap();
            job = open(&host).await;
            assert_eq!(job.manifest().state, JobState::Completed);
        }
        let export = good.export.as_ref();
        job.export(export, &input, &configuration()).await.unwrap();
        assert_eq!(job.manifest().state, JobState::Completed);
    });
}

/// The input of the export stage, as the finished fourth stage gave it.
fn export_input(job: &Job) -> ExportInput {
    let manifest = job.manifest();
    let outputs = &manifest.outputs[&StageKind::Solidification];
    ExportInput {
        solid: ArtefactRef::new(outputs[0]),
        verdict: ArtefactRef::new(outputs[1]),
        report: ArtefactRef::new(outputs[2]),
        provenance: ArtefactRef::new(outputs[3]),
        format: ExportFormat::ThreeMf,
    }
}

/// An export that records the stored manifest when it starts.
struct WatchedExport(Watch);

impl ExportStage for WatchedExport {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &ExportInput, _: &Configuration) -> StageDeclaration {
        declaration(StageKind::Export)
    }

    fn run<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a ExportInput,
    ) -> LocalFuture<'a, Result<ExportOutput, StageError>> {
        Box::pin(async {
            self.0.look().await;
            Err(StageError::Cancelled)
        })
    }
}

/// Checks that a late reply and a late end of each attempt change nothing, in memory or in the store.
async fn assert_rejected(job: &Job, stale: &[FencingToken], payload: &StoredPayload) {
    let before = job.manifest();
    let id = before.job.clone();
    let stored = job.store().load_manifest(&id).await.unwrap();
    for token in stale {
        let reply = Reply {
            token: *token,
            stage: StageKind::Export,
            outputs: vec![payload.address],
            payloads: vec![payload.clone()],
            record: None,
        };
        assert_eq!(job.accept(reply).await, Err(JobError::StaleToken(*token)));
        let retired = job.retire(*token, JobState::Failed).await;
        assert_eq!(retired, Err(JobError::StaleToken(*token)));
    }
    assert_eq!(job.manifest(), before);
    assert_eq!(job.store().load_manifest(&id).await.unwrap(), stored);
}

#[test]
fn stale_token_rejected() {
    pollster::block_on(async {
        for publication in [Publication::Rename, Publication::Transaction] {
            let host = MemoryHost::new(publication);
            let mut tokens = Vec::new();
            let mut last = None;
            for (stage, step) in [
                (StageKind::Reconstruction, StepKind::Stage),
                (StageKind::Export, StepKind::Stage),
                (StageKind::Export, StepKind::ExactExport),
                (StageKind::Export, StepKind::Stage),
            ] {
                let job = open(&host).await;
                let token = job.begin(stage, step, &configuration()).await.unwrap();
                // A second reader sees the token before the attempt does anything.
                let id = job.manifest().job;
                let stored = job.store().load_manifest(&id).await.unwrap().unwrap();
                assert_eq!(stored.manifest.active, Some(token));
                assert_eq!(
                    stored.manifest.marker.is_some(),
                    stage.is_heavy() || step == StepKind::ExactExport
                );
                tokens.push(token);
                last = Some((id, stored.generation));
            }

            // The newest manifest is damaged, so the job falls back to one that names an earlier attempt. That attempt was superseded, so its token stays rejected, also once a commit has replaced the damaged manifest. Recovery still finds it and can end it.
            let (id, generation) = last.unwrap();
            let key = Key::manifest(&id, generation);
            host.flip_bit(&key, 70).await.unwrap();
            let job = open(&host).await;
            let payload = job.store().put(b"late output").await.unwrap();
            assert_rejected(&job, &tokens, &payload).await;
            job.add_input(b"another photograph").await.unwrap();
            let job = open(&host).await;
            assert_rejected(&job, &tokens, &payload).await;
            let unfinished = job.manifest();
            let named = unfinished.active.unwrap();
            assert_eq!(unfinished.marker.map(|marker| marker.token), Some(named));
            job.retire(named, unfinished.state).await.unwrap();
            tokens.push(named);
            let settings = configuration();
            let begun = job.begin(StageKind::Export, StepKind::Stage, &settings);
            tokens.push(begun.await.unwrap());

            // An attempt that starts straight after a fall back does not get the token of the damaged manifest again.
            let stored = job.store().load_manifest(&id).await.unwrap().unwrap();
            let key = Key::manifest(&id, stored.generation);
            host.flip_bit(&key, 70).await.unwrap();
            let job = open(&host).await;
            let begun = job.begin(StageKind::Export, StepKind::Stage, &settings);
            let current = begun.await.unwrap();
            tokens.push(current);
            assert!(tokens.is_sorted_by(|earlier, later| earlier < later));

            assert_rejected(&job, &tokens[..tokens.len() - 1], &payload).await;

            // An attempt that was cancelled cannot commit either, and the one that is active can.
            let state = job.manifest().state;
            job.retire(current, state).await.unwrap();
            let reply = |token| Reply {
                token,
                stage: StageKind::Export,
                outputs: vec![payload.address],
                payloads: vec![payload.clone()],
                record: None,
            };
            let late = job.accept(reply(current)).await;
            assert_eq!(late, Err(JobError::StaleToken(current)));
            let next = job
                .begin(StageKind::Export, StepKind::Stage, &configuration())
                .await
                .unwrap();
            job.accept(reply(next)).await.unwrap();
            assert_eq!(job.manifest().state, JobState::Completed);
        }

        // The runner itself stores the token before it starts a stage, an export's included.
        let job = open(&MemoryHost::new(Publication::Rename)).await;
        let (ended, starts, _) = scripted(&job, |_| {}).await;
        ended.unwrap();
        let export = WatchedExport(Watch::new(&job));
        let (input, settings) = (export_input(&job), configuration());
        let ended = job.export(&export, &input, &settings).await;
        assert_eq!(ended, Err(JobError::Stage(StageError::Cancelled)));
        let exports = export.0.seen.take();
        assert_eq!((starts.len(), exports.len()), (1, 1));
        assert!(starts[0].active.is_some() && starts[0].active < exports[0].active);
    });
}

/// A component of every kind that only logs its identifier and refuses to work.
struct MockComponent {
    id: &'static str,
    contract: ContractVersion,
    log: Log,
}

impl MockComponent {
    fn called<T>(&self, kind: ComponentKind) -> Result<T, StageError> {
        self.log.borrow_mut().push(format!("{} {kind}", self.id));
        Err(StageError::Cancelled)
    }
}

impl Component for MockComponent {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.to_owned(),
            contract: self.contract,
        }
    }
}

impl Segmenter for MockComponent {
    fn segment<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a SegmenterImage,
        _: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async { self.called(ComponentKind::Segmenter) })
    }
}

impl CalibrationSolver for MockComponent {
    fn solve<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a [ArtefactRef<CalibrationSignal>],
        _: &'a CalibrationEvidence,
    ) -> ComponentFuture<'a, ArtefactRef<CalibrationResult>> {
        Box::pin(async { self.called(ComponentKind::CalibrationSolver) })
    }
}

impl ReconstructionModel for MockComponent {
    fn routes(&self) -> &[Route] {
        &[]
    }

    fn reconstruct<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async { self.called(ComponentKind::ReconstructionModel) })
    }
}

impl InferenceRuntime for MockComponent {
    fn load<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ContentAddress,
        _: ModelLease,
    ) -> ComponentFuture<'a, Box<dyn LoadedModel + 'a>> {
        Box::pin(async { self.called(ComponentKind::InferenceRuntime) })
    }
}

impl ParametricCompiler for MockComponent {
    fn compile<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ArtefactRef<ParametricRepresentation>,
    ) -> ComponentFuture<'a, ArtefactRef<CompileReport>> {
        Box::pin(async { self.called(ComponentKind::ParametricCompiler) })
    }
}

impl SolidKernel for MockComponent {
    fn boolean<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: BooleanOperation,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<Mesh>> {
        Box::pin(async { self.called(ComponentKind::SolidKernel) })
    }
}

impl PrintabilityAnalyser for MockComponent {
    fn analyse<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<CalibrationResult>,
        _: PrinterThresholds,
    ) -> ComponentFuture<'a, ArtefactRef<PrintabilityReport>> {
        Box::pin(async { self.called(ComponentKind::PrintabilityAnalyser) })
    }
}

impl Exporter for MockComponent {
    fn formats(&self) -> &[ExportFormat] {
        &[]
    }

    fn export<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ExportFormat,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<GateVerdict>,
        _: ArtefactRef<ProvenanceTags>,
    ) -> ComponentFuture<'a, ArtefactRef<Export>> {
        Box::pin(async { self.called(ComponentKind::Exporter) })
    }
}

impl ComputeBackend for MockComponent {
    fn kernels(&self) -> Vec<String> {
        Vec::new()
    }

    fn device(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::Cpu,
            device: "mock".to_owned(),
            version: None,
            software: false,
        }
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, _: &KernelCall<'_>) -> u64 {
        0
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), core_contracts::component::BackendError>> {
        Box::pin(async { Ok(()) })
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, core_contracts::component::BackendError>> {
        Box::pin(async move {
            let _: Result<(), _> = self.called(ComponentKind::ComputeBackend);
            Err(core_contracts::component::BackendError::UnknownKernel(
                call.kernel.to_owned(),
            ))
        })
    }
}

fn offer(
    catalogue: &mut Catalogue,
    kind: ComponentKind,
    component: Rc<MockComponent>,
) -> Result<(), ComponentError> {
    match kind {
        ComponentKind::Segmenter => catalogue.segmenter(component),
        ComponentKind::CalibrationSolver => catalogue.calibration_solver(component),
        ComponentKind::ReconstructionModel => catalogue.reconstruction_model(component),
        ComponentKind::InferenceRuntime => catalogue.inference_runtime(component),
        ComponentKind::ParametricCompiler => catalogue.parametric_compiler(component),
        ComponentKind::SolidKernel => catalogue.solid_kernel(component),
        ComponentKind::PrintabilityAnalyser => catalogue.printability_analyser(component),
        ComponentKind::Exporter => catalogue.exporter(component),
        ComponentKind::ComputeBackend => catalogue.compute_backend(component),
    }
}

/// Reaches every chosen component from inside a stage.
struct CallsEveryComponent(orchestrator::components::Components);

impl IngestionStage for CallsEveryComponent {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &IngestionInput, _: &Configuration) -> StageDeclaration {
        declaration(StageKind::Ingestion)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a IngestionInput,
    ) -> LocalFuture<'a, Result<IngestionOutput, StageError>> {
        Box::pin(async move {
            let chosen = &self.0;
            let address = input.images[0].address();
            let mesh = ArtefactRef::new(address);
            let image = SegmenterImage {
                image: input.images[0],
                pixels: array(context).await?,
            };
            let views = ReconstructionViews {
                images: input.images.clone(),
                masks: Vec::new(),
                poses: None,
                priors: Vec::new(),
            };
            let thresholds = PrinterThresholds {
                wall_min: 1.0,
                overhang_max: 1.0,
                components_max: 1,
                topple_min: 1.0,
                build_volume: [1.0; 3],
            };
            let call = KernelCall {
                kernel: "none",
                inputs: &[],
                parameters: &[],
                output_bytes: 0,
                submission: 0,
            };
            let union = BooleanOperation::Union;
            let lease = context.model_slot("weight")?;
            let scale = ArtefactRef::new(address);
            let format = ExportFormat::Stl;
            let verdict = ArtefactRef::new(address);
            let tags = ArtefactRef::new(address);
            let refused = [
                chosen
                    .segmenter
                    .segment(context, &image, &[])
                    .await
                    .is_err(),
                chosen
                    .calibration_solver
                    .solve(context, &[], &CalibrationEvidence::default())
                    .await
                    .is_err(),
                chosen
                    .reconstruction_model
                    .reconstruct(context, &views, 0)
                    .await
                    .is_err(),
                chosen
                    .inference_runtime
                    .load(context, address, lease)
                    .await
                    .is_err(),
                chosen
                    .parametric_compiler
                    .compile(context, ArtefactRef::new(address))
                    .await
                    .is_err(),
                chosen
                    .solid_kernel
                    .boolean(context, union, mesh, mesh)
                    .await
                    .is_err(),
                chosen
                    .printability_analyser
                    .analyse(context, mesh, scale, thresholds)
                    .await
                    .is_err(),
                chosen
                    .exporter
                    .export(context, format, mesh, verdict, tags)
                    .await
                    .is_err(),
                chosen.compute_backend.dispatch(call).await.is_err(),
            ];
            assert_eq!(refused, [true; 9]);
            Err(StageError::Cancelled)
        })
    }
}

#[test]
fn swap_each_component() {
    pollster::block_on(async {
        for replaced in ComponentKind::ALL {
            let log = Log::default();
            let component = |id, contract| {
                Rc::new(MockComponent {
                    id,
                    contract,
                    log: Rc::clone(&log),
                })
            };
            let mut catalogue = Catalogue::default();
            for kind in ComponentKind::ALL {
                let version = contract_version(*kind);
                offer(&mut catalogue, *kind, component("default", version)).unwrap();
                offer(&mut catalogue, *kind, component("replacement", version)).unwrap();
                let next = ContractVersion::new(version.major + 1, 0);
                let refused = offer(&mut catalogue, *kind, component("future", next));
                assert!(matches!(refused, Err(ComponentError::Version(_))));
            }
            let future = Selection::from([(*replaced, "future".to_owned())]);
            assert!(catalogue.resolve(&future).is_err());

            let selection = Selection::from([(*replaced, "replacement".to_owned())]);
            let chosen = catalogue.resolve(&selection).unwrap();
            let job = open(&MemoryHost::new(Publication::Rename)).await;
            let request = request(&job).await;
            let (mut stages, _) = stages(Models::ReleaseFirst);
            stages.ingestion = Rc::new(CallsEveryComponent(chosen));
            let ended = job.run(&stages, &request).await;
            assert_eq!(ended, Err(JobError::Stage(StageError::Cancelled)));

            let expected: BTreeMap<_, _> = ComponentKind::ALL
                .iter()
                .map(|kind| {
                    let id = if kind == replaced {
                        "replacement"
                    } else {
                        "default"
                    };
                    (format!("{id} {kind}"), 1)
                })
                .collect();
            let mut called = BTreeMap::new();
            for entry in log.borrow().iter() {
                *called.entry(entry.clone()).or_insert(0) += 1;
            }
            assert_eq!(called, expected);
        }
    });
}
