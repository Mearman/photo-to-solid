//! Stages, a compiler, an exact exporter, and a decoder that allocate, hang, crash, or finish on command.
//!
//! The command of a stage is the identifier of its component, so that it reaches every kind of boundary on the path that a real choice takes. It is a list of acts separated by commas. An act may name the levels and backends at which alone it happens after an `@`, joined by `+`: `oom@reduced+gpu,units:3` runs out of memory on the reduced tier of the GPU, and otherwise reports three work units.

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::ladder::{Configuration, MemoryTier};
use core_contracts::names::{ElementType, MemoryKind, StageKind, StepKind, Verdict};
use core_contracts::schema::{
    ArrayRef, CalibrationResult, Diagnostic, Export, GateDefect, GatePredicate, GateVerdict, Grid,
    Mask, Mesh, Metric, PrintabilityReport, ProvenanceTags, RawInput, RejectedInput,
    SignedDistanceField,
};
use core_contracts::stage::{
    CalibrationInput, CalibrationOutput, CalibrationStage, ExportInput, ExportOutput, ExportStage,
    IngestionInput, IngestionOutput, IngestionStage, PeakEstimate, Progress, ReconstructedShape,
    ReconstructionInput, ReconstructionOutput, ReconstructionStage, STAGE_CONTRACT,
    SolidificationInput, SolidificationOutput, SolidificationStage, StageContext, StageDeclaration,
    StageError, read_all, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use orchestrator::pipeline::Stages;
use orchestrator::worker::{ImageDecoder, Workshop};

/// What the mocks need of the boundary that they run in.
pub trait Edge {
    /// Adds a line to the harness's log.
    fn log(&self, line: &str);

    /// Adds a line at which a rule of the harness may hold the caller.
    fn reached<'a>(&'a self, line: &'a str) -> LocalFuture<'a, ()> {
        self.log(line);
        Box::pin(std::future::ready(()))
    }

    /// Ends the boundary as a crash of native code would. On a host where the boundary is a thread, nothing contains it.
    fn trap(&self) -> LocalFuture<'_, ()>;

    /// Blocks the boundary's own thread until the harness lets it go, if ever.
    fn hang(&self) -> LocalFuture<'_, ()>;

    /// Reports the same number of finished work units again, as a stage does that is alive without getting on.
    fn repeat_progress(&self, units: u64);

    /// Lets this many milliseconds pass on the watchdog's clock.
    fn wait(&self, milliseconds: u64) -> LocalFuture<'_, ()>;

    /// Whether every injected error has ended.
    fn healed(&self) -> bool {
        false
    }

    /// What carries out the act `compute`, if the test has it.
    fn compute(&self) -> Option<Rc<dyn Compute>> {
        None
    }
}

/// Carries out the act `compute`, whose argument is a script. A test that has compute backends gives one.
pub trait Compute {
    /// Runs a network inside `stage` as `script` says, and hands each line of the log to `log`.
    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        stage: StageKind,
        script: &'a str,
        log: Rc<dyn Fn(&str)>,
    ) -> LocalFuture<'a, Result<(), StageError>>;
}

/// The bytes that the mocks plan for at the minimum memory tier. Each higher tier doubles them.
pub const PEAK_AT_MINIMUM: u64 = 3 << 20;

/// The planned peak of every heavy mock stage at one tier.
#[must_use]
pub const fn peak(tier: MemoryTier) -> u64 {
    match tier {
        MemoryTier::Minimum => PEAK_AT_MINIMUM,
        MemoryTier::Reduced => 2 * PEAK_AT_MINIMUM,
        MemoryTier::Balanced => 4 * PEAK_AT_MINIMUM,
        MemoryTier::Full => 8 * PEAK_AT_MINIMUM,
    }
}

/// The acts of `command` that apply under `configuration`, each with its argument.
fn acts<'a>(command: &'a str, configuration: &Configuration) -> Vec<(&'a str, &'a str)> {
    let mut acts = Vec::new();
    for act in command.split(',').filter(|act| !act.is_empty()) {
        let (act, conditions) = act.split_once('@').unwrap_or((act, ""));
        let mut conditions = conditions.split('+').filter(|name| !name.is_empty());
        let tier = configuration.memory_tier.name();
        if conditions.all(|name| name == tier || name == configuration.backend) {
            acts.push(act.split_once(':').unwrap_or((act, "")));
        }
    }
    acts
}

fn argument(acts: &[(&str, &str)], name: &str) -> Option<String> {
    let mut acts = acts.iter();
    let found = acts.find(|(act, _)| *act == name);
    found.map(|(_, argument)| (*argument).to_owned())
}

fn number(text: &str) -> u64 {
    text.parse().unwrap_or(0)
}

/// Every mock in one value.
pub struct Mocks {
    edge: Rc<dyn Edge>,
}

impl Mocks {
    /// The mocks as the parts of a boundary.
    #[must_use]
    pub fn workshop(edge: Rc<dyn Edge>) -> Workshop {
        let mocks = Rc::new(Self { edge });
        Workshop {
            stages: Stages {
                ingestion: mocks.clone(),
                calibration: mocks.clone(),
                reconstruction: mocks.clone(),
                solidification: mocks.clone(),
                export: mocks.clone(),
            },
            decoder: mocks,
        }
    }

    /// Carries out the acts of a command that comes with an image.
    ///
    /// # Errors
    /// Returns the error that an act calls for.
    pub async fn obey(
        edge: Rc<dyn Edge>,
        context: &dyn StageContext,
        command: &str,
    ) -> Result<(), StageError> {
        let mocks = Self { edge };
        for (act, argument) in acts(command, context.configuration()) {
            mocks
                .act(context, StageKind::Ingestion, act, argument)
                .await?;
        }
        Ok(())
    }

    fn declaration(stage: StageKind, configuration: &Configuration) -> StageDeclaration {
        let bytes = peak(configuration.memory_tier);
        StageDeclaration {
            peak: PeakEstimate {
                bytes,
                derivation: format!(
                    "{PEAK_AT_MINIMUM} bytes at the minimum tier, doubled by each tier above it"
                ),
            },
            work: 1,
            progress: if stage.is_heavy() {
                Progress::WorkUnits { expected: 1 }
            } else {
                Progress::Deadline
            },
        }
    }

    /// Carries out the command of a stage and returns the text that sets its output apart.
    async fn perform(
        &self,
        context: &dyn StageContext,
        stage: StageKind,
    ) -> Result<String, StageError> {
        let command = context.component().unwrap_or_default();
        let configuration = context.configuration();
        let acts = acts(command, configuration);
        self.edge.log(&format!(
            "run {stage} {} {} {} [{command}]",
            configuration.memory_tier.name(),
            configuration.quality_tier.name(),
            configuration.backend
        ));
        let mut held = Vec::new();
        for kind in MemoryKind::ALL {
            let share = peak(configuration.memory_tier) / MemoryKind::ALL.len() as u64;
            held.push(context.allocate(*kind, share)?);
        }
        context.work_unit_done();
        for (act, argument) in &acts {
            self.act(context, stage, act, argument).await?;
        }
        drop(held);
        Ok(self::argument(&acts, "salt").unwrap_or_default())
    }

    async fn act(
        &self,
        context: &dyn StageContext,
        stage: StageKind,
        act: &str,
        argument: &str,
    ) -> Result<(), StageError> {
        let refused = StageError::AllocationFailed {
            requested: u64::MAX,
        };
        match act {
            "oom" => return Err(refused),
            "allocate" => drop(context.allocate(MemoryKind::Heap, number(argument))?),
            "hoard" => {
                // Hangs with this much memory in its hands.
                let held = context.allocate(MemoryKind::Heap, number(argument))?;
                self.edge.log(&format!("hang {stage}"));
                self.edge.hang().await;
                drop(held);
            }
            "trap" => self.edge.trap().await,
            "hang" => {
                self.edge.log(&format!("hang {stage}"));
                self.edge.hang().await;
            }
            "fail" => {
                return Err(StageError::Diagnosed(Diagnostic {
                    stage,
                    reason: "the mock was told to fail".to_owned(),
                    subject: None,
                }));
            }
            "units" => {
                for _ in 0..number(argument) {
                    self.edge.wait(1000).await;
                    context.work_unit_done();
                }
            }
            "stall" => {
                self.edge.log(&format!("stall {stage}"));
                loop {
                    self.edge.wait(1000).await;
                    self.edge.repeat_progress(1);
                }
            }
            "wait" => {
                // In parts, so that a frozen stage still has work to do when it goes on.
                const PARTS: u64 = 5;
                for _ in 0..PARTS {
                    self.edge.wait(number(argument).div_ceil(PARTS)).await;
                }
            }
            // In one part, which is over once the time has passed, whether the stage stood still or not.
            "pause" => self.edge.wait(number(argument)).await,
            "poll" => {
                while !context.is_cancelled() {
                    self.edge.wait(100).await;
                    context.work_unit_done();
                }
                self.edge.log(&format!("saw cancellation {stage}"));
                return Err(StageError::Cancelled);
            }
            "scratch" => {
                context.write_scratch("mock", b"scratch").await?;
                let back = context.read_scratch("mock").await?;
                self.edge.log(&format!("scratch {} bytes", back.len()));
            }
            "tile" => {
                let mut writer = context.create().await?;
                writer.append(b"a tile that no message names").await?;
                writer.finish().await?;
                self.edge.log("tile written");
            }
            "tiles" => {
                for number in 0..number(argument) {
                    let mut writer = context.create_transient().await?;
                    writer.append(format!("tile {number}").as_bytes()).await?;
                    writer.finish().await?;
                }
            }
            "bulk" => {
                let mut writer = context.create().await?;
                let mut piece = [0; 1 << 16];
                for number in 0..number(argument) / piece.len() as u64 {
                    // No two chunks are the same, since the store would keep only one of them.
                    piece[..8].copy_from_slice(&number.to_le_bytes());
                    writer.append(&piece).await?;
                }
                writer.finish().await?;
            }
            "weight" => {
                let mut index = 0;
                while context.read_weight(argument, index).await?.is_some() {
                    index += 1;
                }
                self.edge
                    .log(&format!("weight {argument} read in {index} chunks"));
            }
            "submit-hang" => {
                context.submitting(true);
                self.edge.log(&format!("hang {stage}"));
                self.edge.hang().await;
                context.submitting(false);
            }
            "linger" => {
                // Keeps a chunk open while the harness changes the file beneath it.
                let chunk = context.read_weight(argument, 0).await?;
                self.edge.log("lingering");
                self.edge.hang().await;
                let sum: u64 = chunk
                    .iter()
                    .flat_map(|chunk| chunk.iter())
                    .map(|byte| u64::from(*byte))
                    .sum();
                self.edge.log(&format!("still there {sum}"));
            }
            "lose-context" => {
                let cpu = Configuration {
                    memory_tier: MemoryTier::Minimum,
                    quality_tier: core_contracts::ladder::QualityTier::Minimum,
                    backend: "cpu".to_owned(),
                };
                context.continue_with(&cpu).await?;
                self.edge.log("continued on cpu");
            }
            "compute" => {
                let Some(compute) = self.edge.compute() else {
                    return Err(StageError::Artefact("no compute backend".to_owned()));
                };
                let edge = Rc::clone(&self.edge);
                let log = Rc::new(move |line: &str| edge.log(line));
                compute.run(context, stage, argument, log).await?;
            }
            "compile" => {
                context
                    .step(StepKind::ParametricCompile, Some("fillet-1"))
                    .await?;
                match argument {
                    "oom" => return Err(refused),
                    "trap" => self.edge.trap().await,
                    "hang" => {
                        self.edge.log("hang compile");
                        self.edge.hang().await;
                    }
                    _ => {}
                }
                context.step(StepKind::Stage, None).await?;
                self.edge.log("compile over");
            }
            "feature" => {
                context.step(StepKind::ExactExport, Some(argument)).await?;
            }
            _ => {}
        }
        Ok(())
    }
}

async fn array(context: &dyn StageContext, salt: &str) -> Result<ArrayRef, StageError> {
    let mut bytes = salt.as_bytes().to_vec();
    bytes.resize(4 * (salt.len() / 4 + 1), 0);
    let mut writer = context.create().await?;
    writer.append(&bytes).await?;
    Ok(ArrayRef {
        address: writer.finish().await?,
        element: ElementType::F32,
        shape: vec![bytes.len() as u64 / 4],
    })
}

/// Reads all that a stage was given, as a real one would.
async fn read_whole(context: &dyn StageContext, address: ContentAddress) -> Result<(), StageError> {
    read_all(context, address).await.map(drop)
}

macro_rules! mock_stage {
    ($contract:ident, $kind:ident, $input:ident, $output:ident, |$this:ident, $context:ident, $value:ident, $salt:ident| $body:expr) => {
        impl $contract for Mocks {
            fn contract(&self) -> ContractVersion {
                STAGE_CONTRACT
            }

            fn declare(&self, _: &$input, configuration: &Configuration) -> StageDeclaration {
                Self::declaration(StageKind::$kind, configuration)
            }

            fn run<'a>(
                &'a self,
                $context: &'a dyn StageContext,
                $value: &'a $input,
            ) -> LocalFuture<'a, Result<$output, StageError>> {
                let $this = self;
                Box::pin(async move {
                    let $salt = $this.perform($context, StageKind::$kind).await?;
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
    |mocks, context, input, salt| {
        let mut output = IngestionOutput {
            accepted: Vec::new(),
            rejected: Vec::new(),
            masks: Vec::new(),
        };
        for image in &input.images {
            let raw = read_artefact(context, *image).await?;
            match context.decode(raw.image).await? {
                Ok(pixels) => {
                    read_whole(context, pixels).await?;
                    let mask = Mask {
                        image: raw.image,
                        coverage: array(context, &format!("mask {salt} {}", raw.display_name))
                            .await?,
                    };
                    output.accepted.push(*image);
                    output.masks.push(write_artefact(context, &mask).await?);
                }
                Err(reason) => {
                    let rejected = rejected(&raw, reason);
                    output
                        .rejected
                        .push(write_artefact(context, &rejected).await?);
                }
            }
            context.work_unit_done();
        }
        let command = context.component().unwrap_or_default();
        mocks.after_decoding(context, command).await?;
        Ok(output)
    }
);

impl Mocks {
    /// The acts whose name starts with `after-` happen once every image is decoded.
    async fn after_decoding(
        &self,
        context: &dyn StageContext,
        command: &str,
    ) -> Result<(), StageError> {
        for (act, argument) in acts(command, context.configuration()) {
            if let Some(act) = act.strip_prefix("after-") {
                self.act(context, StageKind::Ingestion, act, argument)
                    .await?;
            }
        }
        Ok(())
    }
}

fn rejected(raw: &RawInput, reason: String) -> RejectedInput {
    RejectedInput {
        image: raw.image,
        display_name: raw.display_name.clone(),
        reason,
    }
}

mock_stage!(
    CalibrationStage,
    Calibration,
    CalibrationInput,
    CalibrationOutput,
    |_mocks, context, input, salt| {
        for mask in &input.masks {
            read_whole(context, mask.address()).await?;
        }
        let mut result = CalibrationResult::Uncalibrated;
        for signal in &input.signals {
            read_whole(context, signal.address()).await?;
            result = CalibrationResult::Calibrated {
                millimetres_per_unit: 1.0 + salt.len() as f64,
                signals: input.signals.clone(),
                verdicts: Vec::new(),
            };
        }
        Ok(CalibrationOutput {
            poses: None,
            calibration: write_artefact(context, &result).await?,
        })
    }
);

mock_stage!(
    ReconstructionStage,
    Reconstruction,
    ReconstructionInput,
    ReconstructionOutput,
    |mocks, context, input, salt| {
        mocks.edge.log(&format!(
            "reconstruct with {} priors and {} poses",
            input.priors.len(),
            if input.poses.is_some() {
                "given"
            } else {
                "image"
            }
        ));
        for mask in &input.masks {
            let mask = read_artefact(context, *mask).await?;
            read_whole(context, mask.coverage.address).await?;
        }
        let field = SignedDistanceField {
            grid: Grid {
                origin: [0.0; 3],
                spacing: 1.0,
            },
            distances: array(context, &format!("field {salt}")).await?,
        };
        let shape = write_artefact(context, &field).await?;
        Ok(ReconstructionOutput::of(
            ReconstructedShape::SignedDistance(shape),
            write_artefact(context, &tags(shape.address())).await?,
        ))
    }
);

mock_stage!(
    SolidificationStage,
    Solidification,
    SolidificationInput,
    SolidificationOutput,
    |_mocks, context, input, salt| {
        // The solid follows from the shape, so that another shape gives another solid.
        let mut from = String::new();
        if let ReconstructedShape::SignedDistance(shape) = input.shape {
            let field = read_artefact(context, shape).await?;
            read_whole(context, field.distances.address).await?;
            from = field.distances.address.to_string();
        }
        let mesh = Mesh {
            positions: array(
                context,
                &format!("positions {salt} {} {from}", input.format),
            )
            .await?,
            triangles: array(context, "triangles").await?,
        };
        let solid = write_artefact(context, &mesh).await?;
        let open = GateDefect {
            predicate: GatePredicate::Watertight,
            detail: "the mock was told to leave a hole".to_owned(),
        };
        let defects = if salt == "open" {
            vec![open]
        } else {
            Vec::new()
        };
        let verdict = GateVerdict {
            solid,
            defects,
            tested_pairs: 0,
        };
        Ok(SolidificationOutput {
            solid,
            verdict: write_artefact(context, &verdict).await?,
            report: write_artefact(context, &report(solid)).await?,
            provenance: write_artefact(context, &tags(solid.address())).await?,
            compilation: None,
            calibration: None,
        })
    }
);

mock_stage!(
    ExportStage,
    Export,
    ExportInput,
    ExportOutput,
    |_mocks, context, input, salt| {
        if let ExportInput::Solid(input) = input {
            let mesh = read_artefact(context, input.solid).await?;
            read_whole(context, mesh.positions.address).await?;
        }
        // The argument of `file` is the size of the export in bytes.
        let command = context.component().unwrap_or_default();
        let size = argument(&acts(command, context.configuration()), "file");
        let size = size.map_or(64, |size| number(&size));
        let mut writer = context.create().await?;
        let piece = [salt.len() as u8 + 7; 1 << 16];
        let mut left = size;
        while left > 0 {
            let now = left.min(piece.len() as u64);
            writer.append(&piece[..now as usize]).await?;
            left -= now;
        }
        let export = Export {
            format: input.format(),
            file: writer.finish().await?,
            sidecar: array(context, "sidecar").await?.address,
            kernel: None,
        };
        Ok(ExportOutput {
            export: write_artefact(context, &export).await?,
            verdict: None,
            report: None,
        })
    }
);

impl ImageDecoder for Mocks {
    /// The image's own bytes are the decoder's command.
    fn decode<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<ContentAddress, StageError>> {
        Box::pin(async move {
            let bytes = read_all(context, image).await?;
            let command = String::from_utf8_lossy(&bytes).into_owned();
            let configuration = context.configuration();
            let tier = configuration.memory_tier.name();
            self.edge.log(&format!("decode {tier} [{command}]"));
            for (act, argument) in acts(&command, configuration) {
                self.act(context, StageKind::Ingestion, act, argument)
                    .await?;
            }
            let pixels = array(context, &format!("pixels {command}")).await?;
            Ok(pixels.address)
        })
    }
}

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
