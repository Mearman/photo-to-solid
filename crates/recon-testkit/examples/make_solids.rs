//! Makes the solids that the evaluation of the custom models scores (`A-031`, `A-068`), with the third and the fourth stage of the application: `make_solids [--exact LIBRARIES] MODEL BACKEND THREADS OUT [WEIGHT...] < jobs.jsonl`.
//!
//! MODEL is `phase1` for the routes of Phase 1 with the weights of the model that generates from one photograph, or `decoder-mobile`, `decoder-desktop`, `generator-mobile`, or `generator-desktop` for a custom model, whose files WEIGHT names in the order in which its component loads them. BACKEND is `cpu` or a native backend, beside which the CPU computes what that one has no kernel for.
//!
//! A line of the jobs holds a photograph set. Its images are files of four bytes for each pixel, the last of which is not zero inside the object. An answer has the line's place and says whether there is a solid, which is then in `OUT/N.stl`, whether the first attempt gave it, whether it was closed before any repair, and else the reason. For the part that a decoder first told, which is then in `OUT/N.json`, it also says whether the file parses as the representation again, whether every token was the likeliest of all and not only of those that the grammar allows, whether the part has a fillet or chamfer, and with the kernel of LIBRARIES whether an exact export of it succeeds. The last line of the standard error holds the kernels that ran on each backend.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cad_ir::compile::{Extent, MeshCompiler};
use cad_ir::decoder::{DecoderModel, DecoderSizes, Redecoder};
use cad_ir::exact::ExactKernel;
use cad_ir::grammar::Grammar;
use cad_ir::parts::{ContourParts, PartLimits};
use cad_ir::settings::CadLimits;
use cad_testkit::exact::{Order, export};
use core_contracts::artefact::{decode, encode};
use core_contracts::choices::UserChoices;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ComputeBackend, InferenceRuntime, LoadedModel,
    ReconstructionModel, ReconstructionViews, Tensor,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{ElementType, ExportFormat, JobMode, Route};
use core_contracts::schema::{
    ArrayRef, CalibrationResult, CameraPose, CameraPoses, DepthPrior, FeatureOperation,
    GatePredicate, Mask, ParametricRepresentation, RawInput,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionInput, ReconstructionStage, SolidificationInput,
    SolidificationStage, StageContext, StageError,
};
use manifold_adapter::Manifold;
use measured_recon::components::{CarvingModel, Host, Kept, ReconLimits, ReliefModel, planned};
use measured_recon::linear::{Matrix, Vector};
use measured_recon::views::Cameras;
use occt_adapter::Occt;
use orchestrator::adapters::TripoModel;
use orchestrator::generator::{GeneratorModel, GeneratorSizes};
use orchestrator::inference::GraphRuntime;
use orchestrator::reconstruction::{Reconstruction, Routes};
use orchestrator::routing::RouteLimits;
use recon_testkit::compute_backend::cpu::CpuBackend;
use recon_testkit::compute_backend::meter::Meter;
use recon_testkit::compute_backend::model::StoredModels;
use recon_testkit::models;
use recon_testkit::networks::{Asked, TestEngine};
use recon_testkit::registering::TILE_BYTES;
use serde::Deserialize;
use serde_json::{Value, json};
use solid_engine::components::RayCastAnalyser;
use solid_engine::extraction::extract;
use solid_engine::gate::judge;
use solid_engine::mesh::Solid;
use solid_engine::settings::SolidLimits;
use solid_engine::stage::{Attempt, Batches, SolidStage, read_shape};
use solid_engine::work::EngineError;
use solid_testkit::context::{Memory, finish};

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// The bytes of a chunk of the store.
const CHUNK: usize = 4 << 20;
/// The routes that the custom models replace.
const PHASE_1: &str = "phase1";
/// The millimetres for each unit of an exact export. The longest side of a part is two units, and the printability report of the export expects one of printable size: in a part as small as the thinnest wall, every sample of that wall looks at every face.
const MILLIMETRES: f64 = 10.0;
/// The rotation that changes nothing.
const AS_IT_LIES: [f64; 4] = [1.0, 0.0, 0.0, 0.0];

/// The camera of a photograph.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pose {
    rotation: Matrix,
    translation: Vector,
    centre: [f64; 2],
}

/// One photograph.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Photo {
    file: PathBuf,
    size: [u32; 2],
    /// The focal length in pixels.
    focal: f64,
    pose: Option<Pose>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    Organic,
    Parametric,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    kind: Kind,
    photos: Vec<Photo>,
    /// The extent of the part along its depth axis (`A-095`).
    depth: Option<f64>,
}

/// What a line gave.
#[derive(Default)]
struct Made {
    /// The solid as binary STL.
    solid: Option<Vec<u8>>,
    /// Whether the first attempt compiled.
    first: bool,
    /// The attempts of the compiler.
    attempts: usize,
    /// Whether the extracted surface was a closed two-manifold before any repair.
    closed: bool,
    reason: Option<String>,
    told: Option<Told>,
}

/// The part that a decoder first told.
struct Told {
    part: ParametricRepresentation,
    /// Whether the decoder would have told the same without the grammar.
    unmasked: bool,
    /// Whether it has a fillet or chamfer, whose surfaces only an exact kernel gives as they are.
    blended: bool,
    /// Whether the exact kernel exports it, where one was given.
    exact: Option<bool>,
}

/// The runtime with a note of each decode in which the grammar kept the likeliest token out.
struct Watched {
    runtime: Rc<GraphRuntime>,
    notes: Rc<RefCell<Vec<Note>>>,
}

/// One decode.
struct Note {
    /// The likeliest token of the last scores.
    likeliest: usize,
    kept_out: bool,
}

impl Component for Watched {
    fn info(&self) -> ComponentInfo {
        self.runtime.info()
    }
}

impl InferenceRuntime for Watched {
    fn load<'a>(
        &'a self,
        context: &'a dyn StageContext,
        weight: &'a str,
        lease: ModelLease,
    ) -> ComponentFuture<'a, Box<dyn LoadedModel + 'a>> {
        Box::pin(async move {
            let model = self.runtime.load(context, weight, lease).await?;
            let notes = Rc::clone(&self.notes);
            let model: Box<dyn LoadedModel + 'a> = Box::new(WatchedModel { model, notes });
            Ok(model)
        })
    }
}

struct WatchedModel<'a> {
    model: Box<dyn LoadedModel + 'a>,
    notes: Rc<RefCell<Vec<Note>>>,
}

/// The place of the largest number.
fn largest(values: &[f32]) -> usize {
    let mut best = 0;
    for (at, value) in values.iter().enumerate() {
        if *value > values[best] {
            best = at;
        }
    }
    best
}

impl LoadedModel for WatchedModel<'_> {
    fn lease(&self) -> &ModelLease {
        self.model.lease()
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        inputs: &'a [(&'a str, Tensor)],
    ) -> ComponentFuture<'a, Vec<(String, Tensor)>> {
        Box::pin(async move {
            let outputs = self.model.run(context, inputs).await?;
            let given = |name| {
                let mut all = inputs.iter();
                all.find(|(own, _)| *own == name).map(|(_, own)| own)
            };
            let scores = outputs.iter().find(|(name, _)| name == "scores");
            if let (Some(word), Some(place), Some((_, scores))) =
                (given("word"), given("place"), scores)
            {
                let mut notes = self.notes.borrow_mut();
                let likeliest = largest(&scores.values);
                if largest(&place.values) == 0 {
                    notes.push(Note {
                        likeliest,
                        kept_out: false,
                    });
                } else if let Some(note) = notes.last_mut() {
                    // The word that is given now is the token that was taken from the scores before.
                    note.kept_out |= largest(&word.values) != note.likeliest;
                    note.likeliest = likeliest;
                }
            }
            Ok(outputs)
        })
    }
}

struct Weight {
    name: String,
    bytes: Vec<u8>,
}

/// What one thread needs for its jobs.
struct Bench<'a> {
    model: &'a str,
    weights: &'a [Weight],
    backend: &'a str,
    limits: Limits,
    asked: Rc<Asked>,
    runtime: Rc<Watched>,
    notes: Rc<RefCell<Vec<Note>>>,
    exact: Option<Rc<dyn ExactKernel>>,
}

impl<'a> Bench<'a> {
    fn new(
        text: &str,
        model: &'a str,
        backend: &'a str,
        weights: &'a [Weight],
        exact: Option<&str>,
    ) -> Result<Self, Failure> {
        let limits = Limits::parse(text).map_err(|error| error.to_string())?;
        let tile_min = limits.scalar("tile_min", "bytes");
        let tile_min = tile_min.map_err(|error| error.to_string())? as u64;
        let mut backends: Vec<Rc<dyn ComputeBackend>> = Vec::new();
        if backend != "cpu" {
            let opened = recon_testkit::native::open(backend, tile_min, Meter::new());
            backends.push(opened.map_err(|error| error.to_string())?);
        }
        backends.push(Rc::new(CpuBackend::new()));
        let engine = TestEngine::new(&backends, TILE_BYTES, None);
        let notes = Rc::default();
        Ok(Self {
            model,
            weights,
            backend,
            limits,
            asked: Rc::clone(&engine.asked),
            runtime: Rc::new(Watched {
                runtime: Rc::new(GraphRuntime::new(engine, Rc::new(StoredModels))),
                notes: Rc::clone(&notes),
            }),
            notes,
            exact: exact.map(|folder| Rc::new(Occt::new(folder, "evaluation")) as _),
        })
    }

    fn cad(&self) -> Result<CadLimits, Failure> {
        Ok(CadLimits::read(&self.limits).map_err(|error| error.to_string())?)
    }

    fn solid(&self) -> Result<SolidLimits, Failure> {
        Ok(SolidLimits::read(&self.limits).map_err(|error| error.to_string())?)
    }

    fn compiler(&self) -> Result<MeshCompiler, Failure> {
        Ok(MeshCompiler {
            limits: self.cad()?,
            gate: self.solid()?.gate,
            kernel: Rc::new(Manifold),
            proposer: None,
            extent: None,
        })
    }

    fn contours(&self) -> Result<ContourParts, Failure> {
        Ok(ContourParts {
            limits: PartLimits::read(&self.limits).map_err(|error| error.to_string())?,
            compiler: Rc::new(self.compiler()?),
        })
    }

    fn decoder(&self) -> Result<Option<DecoderModel>, Failure> {
        let sizes = match self.model {
            "decoder-mobile" => DecoderSizes::MOBILE,
            "decoder-desktop" => DecoderSizes::DESKTOP,
            _ => return Ok(None),
        };
        Ok(Some(DecoderModel {
            id: self.model.to_owned(),
            runtime: Rc::clone(&self.runtime) as _,
            sizes,
            grammar: Rc::new(Grammar::read()?),
            limits: self.cad()?,
            parts: self.contours()?,
        }))
    }

    fn generator(&self) -> Option<Rc<dyn ReconstructionModel>> {
        let sizes = match self.model {
            "generator-mobile" => GeneratorSizes::MOBILE,
            "generator-desktop" => GeneratorSizes::DESKTOP,
            _ => return None,
        };
        Some(Rc::new(GeneratorModel {
            id: self.model.to_owned(),
            runtime: Rc::clone(&self.runtime) as _,
            sizes,
        }))
    }

    /// The third stage with the custom model in its slot, or with the components of Phase 1.
    fn reconstruction(&self) -> Result<Reconstruction, Failure> {
        let recon = ReconLimits::read(&self.limits).map_err(|error| error.to_string())?;
        let host: Rc<dyn Host> = models::Bench::new();
        let kept = Kept::default();
        let parametric: Rc<dyn ReconstructionModel> = match self.decoder()? {
            Some(decoder) => Rc::new(decoder),
            None => Rc::new(self.contours()?),
        };
        Ok(Reconstruction {
            limits: RouteLimits::read(&self.limits).map_err(|error| error.to_string())?,
            routes: Routes {
                measured: None,
                // The cameras of a parametric job are given, and a custom model works without any.
                registration: self.model == PHASE_1,
                sparse: self.generator(),
                carving: Rc::new(CarvingModel {
                    limits: recon,
                    host: Rc::clone(&host),
                    kept: kept.clone(),
                }),
                // The application asks a generator of small sets for two photographs at least. Without its further views, one is evaluated in the place of the model that takes a single photograph.
                single: vec![self.generator().unwrap_or_else(|| {
                    Rc::new(TripoModel::new(Rc::clone(&self.runtime) as _).surface_only())
                })],
                relief: vec![Rc::new(ReliefModel { limits: recon })],
                parametric: vec![parametric],
            },
            geometry: Rc::new(Cameras {
                limits: recon,
                host,
                kept,
            }),
            peak: planned,
        })
    }

    /// Stores the photographs of a job as the first two stages leave them.
    fn stored(&self, memory: &Memory, job: &Job) -> Result<ReconstructionInput, Failure> {
        let organic = job.kind == Kind::Organic;
        let (mut images, mut masks, mut poses) = (Vec::new(), Vec::new(), Vec::new());
        let mut priors = Vec::new();
        for (at, photo) in job.photos.iter().enumerate() {
            let bytes = std::fs::read(&photo.file)?;
            let (pixels, _) = bytes.as_chunks::<4>();
            let [width, height] = photo.size;
            if pixels.len() as u64 != u64::from(width) * u64::from(height) {
                return Err(format!("{} has another size", photo.file.display()).into());
            }
            let colours: Vec<u8> = pixels
                .iter()
                .flat_map(|own| [own[0], own[1], own[2]])
                .collect();
            let inside: Vec<u8> = pixels
                .iter()
                .map(|own| u8::from(own[3] > 0) * 255)
                .collect();
            // The bytes of a file, of which only this host knows how it is decoded.
            let image = memory.put(format!("{at} {}", photo.file.display()).as_bytes())?;
            let decoded = memory.put(&colours)?;
            memory.pixels.borrow_mut().insert(image, decoded);
            images.push(memory.store(&RawInput {
                image,
                display_name: format!("photo-{at}"),
                width,
                height,
                focal_length_px: Some(photo.focal),
                subject_distance_m: None,
            })?);
            let coverage = ArrayRef {
                address: memory.put(&inside)?,
                element: ElementType::U8,
                shape: vec![u64::from(height), u64::from(width)],
            };
            masks.push(memory.store(&Mask { image, coverage })?);
            let pose = photo.pose.map(|pose| CameraPose {
                image,
                rotation: pose.rotation,
                translation: pose.translation,
                focal_length_px: photo.focal,
                principal_point: pose.centre,
                reprojection_error_px: None,
            });
            // The route for small sets takes a camera as a sensor gives it and holds it against the photographs (`A-038`). This sensor measured no depth.
            if organic && pose.is_some() {
                let readings = vec![0; pixels.len() * size_of::<f32>()];
                priors.push(memory.store(&DepthPrior {
                    image,
                    sensor_model: "poses".to_owned(),
                    depth: ArrayRef {
                        address: memory.put(&readings)?,
                        element: ElementType::F32,
                        shape: vec![u64::from(height), u64::from(width)],
                    },
                    focal_length_px: photo.focal,
                    pose,
                })?);
            } else {
                poses.extend(pose);
            }
        }
        let choices = UserChoices {
            extrusion_depth: job.depth,
            ..UserChoices::default()
        };
        Ok(ReconstructionInput {
            images,
            masks,
            poses: match poses.is_empty() {
                true => None,
                false => Some(memory.store(&CameraPoses {
                    views: poses,
                    unregistered: Vec::new(),
                })?),
            },
            calibration: memory.store(&CalibrationResult::Uncalibrated)?,
            priors,
            choices: Some(memory.store(&choices)?),
            route: organic.then_some(match job.photos.len() {
                1 => Route::SingleImage,
                _ => Route::SparseView,
            }),
            mode: Some(if organic {
                JobMode::Organic
            } else {
                JobMode::Parametric
            }),
        })
    }

    /// What the first decode told.
    fn told(&self, part: ParametricRepresentation) -> Result<Told, Failure> {
        let end = Grammar::read()?.word("end");
        let first = self.notes.borrow();
        let note = first.first().ok_or("a part that nothing decoded")?;
        let blend = |operation: &FeatureOperation| {
            matches!(
                operation,
                FeatureOperation::Fillet { .. } | FeatureOperation::Chamfer { .. }
            )
        };
        let exact = match &self.exact {
            Some(kernel) => {
                let memory = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, CHUNK);
                let limits = (self.cad()?, self.solid()?);
                let order = Order {
                    scale: MILLIMETRES,
                    ..Order::default()
                };
                let export = export(Rc::clone(kernel), limits, &memory, &part, &order);
                let _alone = EXPORTS.lock().map_err(|error| error.to_string())?;
                Some(finish(export)??.is_ok())
            }
            None => None,
        };
        Ok(Told {
            unmasked: !note.kept_out && Some(note.likeliest) == end,
            blended: part.features.iter().any(|own| blend(&own.operation)),
            part,
            exact,
        })
    }

    fn made(&self, job: &Job) -> Result<Made, Failure> {
        let memory = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, CHUNK);
        let memory = memory.on(self.backend);
        for weight in self.weights {
            memory.give_weight(&weight.name, &weight.bytes);
        }
        self.notes.borrow_mut().clear();
        let input = self.stored(&memory, job)?;
        let stage = self.reconstruction()?;
        let output = match finish(stage.run(&memory, &input))? {
            Ok(output) => output,
            // What the user is told instead of a result is a failure of this object, and any other error is one of this program.
            Err(StageError::Diagnosed(diagnostic) | StageError::Question(_, diagnostic)) => {
                return Ok(Made {
                    reason: Some(diagnostic.reason),
                    ..Made::default()
                });
            }
            Err(error) => return Err(error.to_string().into()),
        };
        let solid = SolidStage {
            limits: self.solid()?,
            analyser: Rc::new(RayCastAnalyser {
                limits: self.solid()?,
            }),
            compiler: None,
            solver: None,
            composer: None,
        };
        if let ReconstructedShape::Parametric(part) = output.shape {
            let told = match self.decoder()? {
                Some(_) => Some(self.told(memory.load(part)?)?),
                None => None,
            };
            let mut compiler = self.compiler()?;
            if let (Some(model), Some(length)) = (self.decoder()?, job.depth) {
                let error_max = self.limits.scalar("scale_error_max", "ratio");
                compiler.extent = Some(Extent {
                    direction: [0.0, 0.0, 1.0],
                    length,
                    error_max: error_max.map_err(|error| error.to_string())?,
                });
                compiler.proposer = Some(Rc::new(Redecoder {
                    model,
                    views: ReconstructionViews {
                        images: input.images.clone(),
                        masks: input.masks.clone(),
                        poses: input.poses,
                        priors: Vec::new(),
                        choices: input.choices,
                        calibration: Some(input.calibration),
                    },
                    attempts: std::cell::Cell::new(0),
                }));
            }
            let stage = SolidStage {
                compiler: Some(Rc::new(compiler)),
                ..solid
            };
            let input = SolidificationInput::of(
                output.shape,
                output.provenance,
                input.calibration,
                ExportFormat::Stl,
            );
            return match finish(stage.run(&memory, &input))? {
                Ok(done) => {
                    let report = done.compilation.ok_or("a part without a compile report")?;
                    let attempts = memory.load(report)?.attempts;
                    let solid = finish(solid_engine::stage::read_solid(&memory, done.solid))??;
                    Ok(Made {
                        solid: Some(stl(&solid)),
                        first: attempts.len() == 1,
                        attempts: attempts.len(),
                        closed: true,
                        reason: attempts
                            .into_iter()
                            .find_map(|own| own.error)
                            .map(|error| error.reason),
                        told,
                    })
                }
                Err(StageError::Diagnosed(diagnostic)) => Ok(Made {
                    reason: Some(diagnostic.reason),
                    told,
                    ..Made::default()
                }),
                Err(error) => Err(error.to_string().into()),
            };
        }
        let work = Attempt(&memory);
        let field = finish(read_shape(&memory, output.shape))??;
        let mesh = match extract(&field, &work) {
            Ok(mesh) => mesh,
            // The model gave a field with no solid in it, which is a failure of this object.
            Err(EngineError::Input(reason)) => {
                return Ok(Made {
                    reason: Some(reason),
                    ..Made::default()
                });
            }
            Err(error) => return Err(error.into()),
        };
        let mesh = mesh.placed(AS_IT_LIES, 1.0)?;
        let batch = Batches::of(MemoryTier::Balanced).pairs;
        let judgement = judge(
            &Solid::round(&mesh, &work)?,
            &solid.limits.gate,
            batch,
            &work,
        )?;
        let closed = |predicate| {
            matches!(
                predicate,
                GatePredicate::Watertight | GatePredicate::TwoManifold
            )
        };
        let mut defects = judgement.defects.iter();
        let was_closed = !defects.any(|defect| closed(defect.predicate));
        match finish(solid.settle(&memory, &mesh))? {
            Ok(judged) => {
                // The gate lets no other solid out.
                let first = judged.judgement.defects.first();
                Ok(Made {
                    solid: first.is_none().then(|| stl(&judged.solid)),
                    first: judgement.defects.is_empty(),
                    attempts: 1,
                    closed: was_closed,
                    reason: first.map(|defect| defect.detail.clone()),
                    told: None,
                })
            }
            Err(StageError::Diagnosed(diagnostic)) => Ok(Made {
                closed: was_closed,
                reason: Some(diagnostic.reason),
                ..Made::default()
            }),
            Err(error) => Err(error.to_string().into()),
        }
    }
}

/// The solid as binary STL.
fn stl(solid: &Solid) -> Vec<u8> {
    let mut bytes = vec![0; 80];
    bytes.extend((solid.triangles().len() as u32).to_le_bytes());
    for face in solid.triangles() {
        bytes.extend([0; 12]);
        for corner in face {
            for part in solid.positions()[*corner as usize] {
                bytes.extend(part.to_le_bytes());
            }
        }
        bytes.extend([0; 2]);
    }
    bytes
}

type Ran = BTreeMap<String, u64>;

/// Held during an exact export. The kernel has state of the whole process, which two exports at once corrupt, and the application never runs two in one process.
static EXPORTS: Mutex<()> = Mutex::new(());

/// The limits of the build, so that the binary also runs where its source is not.
const LIMITS: &str = include_str!("../../../configs/limits.json");

fn main() -> Result<(), Failure> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (exact, arguments) = match arguments.as_slice() {
        [flag, folder, rest @ ..] if flag == "--exact" => (Some(folder.as_str()), rest),
        all => (None, all),
    };
    let [model, backend, threads, out, files @ ..] = arguments else {
        return Err("usage: make_solids [--exact LIBRARIES] MODEL BACKEND THREADS OUT [WEIGHT...] < jobs.jsonl".into());
    };
    let wanted = match model.as_str() {
        "phase1" | "decoder-mobile" | "decoder-desktop" => 2,
        "generator-mobile" | "generator-desktop" => 3,
        _ => return Err(format!("there is no model {model}").into()),
    };
    if files.len() != wanted {
        return Err(format!("{model} takes {wanted} weights, not {}", files.len()).into());
    }
    let out = Path::new(out);
    std::fs::create_dir_all(out)?;
    let mut weights = Vec::new();
    for file in files {
        weights.push(Weight {
            name: file.clone(),
            bytes: std::fs::read(file)?,
        });
    }
    let lines: Vec<String> = std::io::stdin().lock().lines().collect::<Result<_, _>>()?;
    let next = AtomicUsize::new(0);
    let told = Mutex::new((std::io::stdout(), Ran::new()));
    let work = || -> Result<(), Failure> {
        let bench = Bench::new(LIMITS, model, backend, &weights, exact)?;
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(line) = lines.get(at) else {
                break;
            };
            let job: Job = serde_json::from_str(line)?;
            let made = bench
                .made(&job)
                .map_err(|error| format!("line {at}: {error}"))?;
            if let Some(solid) = &made.solid {
                std::fs::write(out.join(format!("{at}.stl")), solid)?;
            }
            let mut answer: Value = json!({
                "line": at, "solid": made.solid.is_some(), "first": made.first, "attempts": made.attempts, "closed": made.closed, "reason": made.reason,
            });
            if let Some(told) = &made.told {
                let text = encode(&told.part)?;
                let read = decode::<ParametricRepresentation>(&text);
                answer["parsed"] = json!(read.is_ok_and(|read| read == told.part));
                std::fs::write(out.join(format!("{at}.json")), text)?;
                answer["unmasked"] = json!(told.unmasked);
                answer["blended"] = json!(told.blended);
                answer["exact"] = json!(told.exact);
            }
            let mut told = told.lock().map_err(|_| "a thread died")?;
            writeln!(told.0, "{answer}")?;
        }
        let mut told = told.lock().map_err(|_| "a thread died")?;
        for ((backend, kernel), count) in bench.asked.ran.borrow().iter() {
            *told.1.entry(format!("{backend} {kernel}")).or_default() += count;
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        let count: usize = threads.parse()?;
        let all: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        all.into_iter()
            .try_for_each(|one| one.join().map_err(|_| "a thread died")?)
    })?;
    let told = told.into_inner().map_err(|_| "a thread died")?;
    eprintln!("{}", serde_json::to_string(&told.1)?);
    Ok(())
}
