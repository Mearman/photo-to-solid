//! Whole jobs on the in-memory host, with the application's own stages and rendered photographs of solids whose measures are known.

use std::cell::RefCell;
use std::collections::BTreeMap;
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use artefact_store::store::WeightAnchor;
use cad_ir::compile::MeshCompiler;
use cad_ir::compose::Joiner;
use cad_ir::exact::{Absent, EitherStage, ExactKernel, ExactStage};
use cad_ir::parts::{ContourParts, PartLimits};
use cad_ir::settings::CadLimits;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, decode, encode};
use core_contracts::choices::{MarkedRegion, RouteReport, UserChoices};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ReconstructionModel, Segmenter, SegmenterImage,
    SolidKernel, contract_version,
};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::names::{
    ComponentKind, ElementType, ExportFormat, JobMode, JobState, Route, StageKind,
};
use core_contracts::schema::{
    ArrayRef, BooleanOperation, CalibrationResult, CalibrationSignal, CameraPose, Click,
    DepthPrior, Export, ExportSidecar, GateVerdict, Mask as MaskArtefact, MeasurementEndpoints,
    Mesh as MeshArtefact, PickView, PrintabilityReport, RawInput, SignalReading,
};
use core_contracts::stage::{
    ComponentChoice, JobRequest, ReconstructionOutput, SolidificationOutput, SolidificationStage,
    StageContext, StageOutput, read_all, read_artefact, write_artefact,
};
use ingestion_calibration::calibration::Calibration;
use ingestion_calibration::decode::Decoder;
use ingestion_calibration::ingestion::Ingestion;
use ingestion_calibration::settings::Settings;
use ingestion_calibration::solver::DefaultSolver;
use ingestion_calibration::support::QualifiedSensors;
use measured_recon::camera::Camera;
use measured_recon::components::{
    CarvingModel, Host, InflationModel, Kept, MeasuredModel, ReconLimits, ReliefModel, planned,
};
use measured_recon::linear::{Vector, add, scale};
use measured_recon::views::Cameras;
use orchestrator::gate::StageGate;
use orchestrator::pipeline::Stages;
use orchestrator::reconstruction::{Reconstruction, Routes};
use orchestrator::routing::RouteLimits;
use orchestrator::supervisor::{Offer, Opened, Orchestrator, OwnedJob};
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::Workshop;
use recon_testkit::models;
use recon_testkit::scene::{looking, paint};
use runtime_testkit::memory_host::{MockHost, World};
use runtime_testkit::photos::conditions;
use solid_engine::components::{FileExporter, RayCastAnalyser};
use solid_engine::settings::SolidLimits;
use solid_engine::stage::{Composer, FileStage, SolidStage};

/// The folder of the repository's files, which a mobile host has elsewhere.
#[cfg(not(target_family = "wasm"))]
pub fn root() -> PathBuf {
    recon_testkit::native::Repository::found().0
}

/// The bytes of a file of the repository, or `None` where there is none.
#[cfg(not(target_family = "wasm"))]
pub fn file(path: &str) -> Option<Vec<u8>> {
    std::fs::read(root().join(path)).ok()
}

#[cfg(not(target_family = "wasm"))]
const fn solid_kernel() -> manifold_adapter::Manifold {
    manifold_adapter::Manifold
}

// The module of a browser gets these from its page.
#[cfg(target_family = "wasm")]
pub use crate::host::{file, solid_kernel};

pub fn text(path: &str) -> String {
    let bytes = file(path).unwrap_or_else(|| panic!("there is no {path}"));
    String::from_utf8(bytes).unwrap()
}

/// The project's thresholds with some of them changed.
pub fn limits(changes: &[(&str, f64)]) -> Limits {
    let mut stored: serde_json::Value = serde_json::from_str(&text("configs/limits.json")).unwrap();
    for (key, value) in changes {
        assert!(stored[key]["value"].is_number(), "{key}");
        stored[key]["value"] = serde_json::json!(value);
    }
    Limits::parse(&stored.to_string()).unwrap()
}

pub fn limit(key: &str, unit: &str) -> f64 {
    limits(&[]).scalar(key, unit).unwrap()
}

// ---- Photographs

/// A solid by its distance: negative inside, and never larger than the way to the surface.
pub type Solid = Rc<dyn Fn(&Vector) -> f64>;

pub fn cuboid(centre: Vector, sides: Vector) -> Solid {
    Rc::new(move |point| {
        let q: Vector =
            std::array::from_fn(|axis| (point[axis] - centre[axis]).abs() - sides[axis] / 2.0);
        let outside = q.map(|part| part.max(0.0));
        let outside = outside.iter().map(|part| part * part).sum::<f64>().sqrt();
        outside + q[0].max(q[1]).max(q[2]).min(0.0)
    })
}

pub fn ball(centre: Vector, radius: f64) -> Solid {
    Rc::new(move |point| {
        let apart: Vector = std::array::from_fn(|axis| point[axis] - centre[axis]);
        apart.iter().map(|part| part * part).sum::<f64>().sqrt() - radius
    })
}

/// A bar along an axis without ends, for holes.
pub fn rod(axis: usize, centre: Vector, radius: f64) -> Solid {
    Rc::new(move |point| {
        let square = (0..3)
            .filter(|at| *at != axis)
            .map(|at| (point[at] - centre[at]).powi(2));
        square.sum::<f64>().sqrt() - radius
    })
}

pub fn both(one: Solid, two: Solid) -> Solid {
    Rc::new(move |point| one(point).min(two(point)))
}

pub fn without(one: Solid, two: Solid) -> Solid {
    Rc::new(move |point| one(point).max(-two(point)))
}

/// A photograph with the camera that took it.
#[derive(Clone)]
pub struct Photo {
    pub name: String,
    pub file: Vec<u8>,
    pub camera: Camera,
    pub size: [usize; 2],
}

/// The focal length in pixels that a file states for this one in 35 mm film.
pub fn focal(film: u16, [width, height]: [usize; 2]) -> f64 {
    f64::from(film) * (width as f64).hypot(height as f64) / 43.266_615_305_567_87
}

/// A PNG file of a photograph, with its focal length where one is given.
pub fn png(pixels: &[u8], [width, height]: [usize; 2], film: Option<u16>) -> Vec<u8> {
    let mut file = Vec::new();
    let mut info = png::Info::with_size(width as u32, height as u32);
    info.color_type = png::ColorType::Rgb;
    info.bit_depth = png::BitDepth::Eight;
    if let Some(film) = film {
        // A TIFF header, one directory that points to the lens directory, and in that one the focal length in 35 mm film.
        let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
        let entry = |tag: u16, kind: u16, value: u32| {
            [
                tag.to_le_bytes().as_slice(),
                &kind.to_le_bytes(),
                &1_u32.to_le_bytes(),
                &value.to_le_bytes(),
            ]
            .concat()
        };
        tiff.extend([1, 0]);
        tiff.extend(entry(0x8769, 4, 26));
        tiff.extend([0; 4]);
        tiff.extend([1, 0]);
        tiff.extend(entry(0xA405, 3, u32::from(film)));
        tiff.extend([0; 4]);
        info.exif_metadata = Some(tiff.into());
    }
    let encoder = png::Encoder::with_info(&mut file, info).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels).unwrap();
    writer.finish().unwrap();
    file
}

/// Renders a painted solid before a black background. `film` is the focal length that the file states.
pub fn photograph(
    name: &str,
    solid: &Solid,
    camera: Camera,
    size: [usize; 2],
    film: Option<u16>,
) -> Photo {
    let from = camera.position();
    let pixel = |at: usize| {
        let place = [(at % size[0]) as f64 + 0.5, (at / size[0]) as f64 + 0.5];
        let ahead = camera.unproject(&place, 1.0);
        let along: Vector = std::array::from_fn(|axis| ahead[axis] - from[axis]);
        let length = along.iter().map(|part| part * part).sum::<f64>().sqrt();
        let along = scale(&along, 1.0 / length);
        far(solid, &from, &along).map_or(0, |far| {
            let there = add(&from, &scale(&along, far));
            64 + (paint(&there) * 190.0) as u8
        })
    };
    let pixels: Vec<u8> = (0..size[0] * size[1])
        .flat_map(|at| [pixel(at); 3])
        .collect();
    Photo {
        name: name.to_owned(),
        file: png(&pixels, size, film),
        camera,
        size,
    }
}

/// How far from the camera a solid begins at each pixel, or infinity where it does not.
pub fn depths(solid: &Solid, camera: &Camera, size: [usize; 2]) -> Vec<f64> {
    let from = camera.position();
    let at_pixel = |at: usize| {
        let place = [(at % size[0]) as f64 + 0.5, (at / size[0]) as f64 + 0.5];
        let ahead = camera.unproject(&place, 1.0);
        let along: Vector = std::array::from_fn(|axis| ahead[axis] - from[axis]);
        far(solid, &from, &measured_recon::linear::unit(&along)).unwrap_or(f64::INFINITY)
    };
    (0..size[0] * size[1]).map(at_pixel).collect()
}

/// How far along a ray a solid begins.
fn far(solid: &Solid, from: &Vector, along: &Vector) -> Option<f64> {
    let mut far = 0.0;
    for _ in 0..4000 {
        let step = solid(&add(from, &scale(along, far)));
        if step < 1e-4 {
            return Some(far);
        }
        far += step;
        if far > 1e5 {
            break;
        }
    }
    None
}

/// A camera that looks straight at a place from one side of the object.
pub fn towards(from: Vector, at: Vector, film: u16, size: [usize; 2]) -> Camera {
    looking(from, at, focal(film, size), size)
}

/// A camera above a plate that looks straight down on `at`, with the second axis up in its photograph.
pub fn above(at: Vector, height: f64, film: u16, size: [usize; 2]) -> Camera {
    Camera {
        rotation: [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
        translation: [-at[0], at[1], at[2] + height],
        focal: focal(film, size),
        centre: size.map(|side| side as f64 / 2.0),
    }
}

// ---- Components of the bench

/// Takes every pixel that is not black for the object, which a rendered photograph makes exact.
pub struct NotBlack;

impl Component for NotBlack {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "not-black".to_owned(),
            contract: contract_version(ComponentKind::Segmenter),
        }
    }
}

impl Segmenter for NotBlack {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        _: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<MaskArtefact>> {
        Box::pin(async move {
            let raw = read_artefact(context, image.image).await?;
            let pixels = read_all(context, image.pixels.address).await?;
            let coverage: Vec<u8> = pixels
                .chunks(3)
                .map(|pixel| if pixel[0] > 40 { 255 } else { 0 })
                .collect();
            let mut writer = context.create().await?;
            writer.append(&coverage).await?;
            context.work_unit_done();
            let coverage = ArrayRef {
                address: writer.finish().await?,
                element: ElementType::U8,
                shape: image.pixels.shape[..2].to_vec(),
            };
            let mask = MaskArtefact {
                image: raw.image,
                coverage,
            };
            write_artefact(context, &mask).await
        })
    }
}

/// The solid kernel with a log of its Booleans.
struct Logged {
    kernel: Rc<dyn SolidKernel>,
    log: Rc<RefCell<Vec<String>>>,
}

impl Component for Logged {
    fn info(&self) -> ComponentInfo {
        self.kernel.info()
    }
}

impl SolidKernel for Logged {
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        operation: BooleanOperation,
        left: ArtefactRef<MeshArtefact>,
        right: ArtefactRef<MeshArtefact>,
    ) -> ComponentFuture<'a, ArtefactRef<MeshArtefact>> {
        self.log
            .borrow_mut()
            .push(format!("manifold {operation:?}"));
        self.kernel.boolean(context, operation, left, right)
    }
}

/// Puts something round what joins the halves of a hybrid.
pub type Wrap = Rc<dyn Fn(Joiner, MeshCompiler) -> Rc<dyn Composer>>;
/// Puts something round the fourth stage, with the compiler that it has.
pub type Finish = Rc<dyn Fn(SolidStage, MeshCompiler) -> Rc<dyn SolidificationStage>>;
/// Changes the routes of a build.
pub type Reroute = Rc<dyn Fn(&mut Routes)>;

/// What a bench is built from.
#[derive(Clone)]
pub struct Setup {
    pub limits: Limits,
    pub segmenter: Rc<dyn Segmenter>,
    pub reroute: Option<Reroute>,
    pub kernel: Option<Rc<dyn ExactKernel>>,
    pub anchors: Vec<WeightAnchor>,
    /// What judges the backend of each stage, made anew at each launch.
    pub gate: Option<Rc<dyn Fn() -> StageGate>>,
    pub composer: Option<Wrap>,
    pub finish: Option<Finish>,
}

impl Setup {
    pub fn new() -> Self {
        Self::with(&[])
    }

    pub fn with(changes: &[(&str, f64)]) -> Self {
        Self {
            limits: limits(changes),
            segmenter: Rc::new(NotBlack),
            reroute: None,
            kernel: None,
            anchors: Vec::new(),
            gate: None,
            composer: None,
            finish: None,
        }
    }

    pub fn reroute(mut self, change: impl Fn(&mut Routes) + 'static) -> Self {
        self.reroute = Some(Rc::new(change));
        self
    }

    /// The compiler of parametric parts, on the application's own solid kernel.
    pub fn compiler(&self) -> MeshCompiler {
        MeshCompiler {
            limits: CadLimits::read(&self.limits).unwrap(),
            gate: SolidLimits::read(&self.limits).unwrap().gate,
            kernel: Rc::new(solid_kernel()),
            proposer: None,
            extent: None,
        }
    }

    /// What joins the parts of a hybrid.
    pub fn joiner(&self) -> Joiner {
        Joiner {
            route: RouteLimits::read(&self.limits).unwrap(),
            solid: SolidLimits::read(&self.limits).unwrap(),
            compiler: Rc::new(self.compiler()),
            kernel: Rc::new(solid_kernel()),
        }
    }

    pub fn workshop(
        &self,
        told: &Rc<models::Bench>,
        booleans: &Rc<RefCell<Vec<String>>>,
    ) -> Workshop {
        let settings = Settings::read(&self.limits).unwrap();
        let solid = SolidLimits::read(&self.limits).unwrap();
        let cad = CadLimits::read(&self.limits).unwrap();
        let route = RouteLimits::read(&self.limits).unwrap();
        let recon = ReconLimits::read(&self.limits).unwrap();
        let solver = Rc::new(DefaultSolver {
            settings,
            conditions: conditions(),
            sensors: QualifiedSensors::default(),
        });
        let host: Rc<dyn Host> = Rc::clone(told) as _;
        let kept = Kept::default();
        let kernel: Rc<dyn SolidKernel> = Rc::new(Logged {
            kernel: Rc::new(solid_kernel()),
            log: Rc::clone(booleans),
        });
        let compiler = Rc::new(MeshCompiler {
            limits: cad,
            gate: solid.gate,
            kernel: Rc::clone(&kernel),
            proposer: None,
            extent: None,
        });
        let mut routes = Routes {
            measured: Some(Rc::new(MeasuredModel {
                limits: recon,
                host: Rc::clone(&host),
                kept: kept.clone(),
            })),
            registration: true,
            sparse: None,
            carving: Rc::new(CarvingModel {
                limits: recon,
                host: Rc::clone(&host),
                kept: kept.clone(),
            }),
            single: vec![Rc::new(InflationModel)],
            relief: vec![Rc::new(ReliefModel { limits: recon })],
            parametric: vec![Rc::new(ContourParts {
                limits: PartLimits::read(&self.limits).unwrap(),
                compiler: Rc::clone(&compiler) as _,
            })],
        };
        if let Some(change) = &self.reroute {
            change(&mut routes);
        }
        let analyser = Rc::new(RayCastAnalyser { limits: solid });
        let joiner = Joiner {
            route,
            solid,
            compiler: Rc::clone(&compiler) as _,
            kernel,
        };
        let composer: Rc<dyn Composer> = match &self.composer {
            Some(wrap) => wrap(joiner, self.compiler()),
            None => Rc::new(joiner),
        };
        let exact: Rc<dyn ExactKernel> = self
            .kernel
            .clone()
            .unwrap_or_else(|| Rc::new(Absent("this bench has none".to_owned())));
        let last = SolidStage {
            limits: solid,
            analyser: Rc::clone(&analyser) as _,
            compiler: Some(Rc::clone(&compiler) as _),
            solver: Some(Rc::clone(&solver) as _),
            composer: Some(composer),
        };
        let solidification = match &self.finish {
            Some(wrap) => wrap(last, compiler.as_ref().clone()),
            None => Rc::new(last),
        };
        Workshop {
            stages: Stages {
                ingestion: Rc::new(Ingestion {
                    settings,
                    segmenter: Rc::clone(&self.segmenter),
                }),
                calibration: Rc::new(Calibration {
                    settings,
                    conditions: conditions(),
                    solver: Rc::clone(&solver) as _,
                }),
                reconstruction: Rc::new(Reconstruction {
                    limits: route,
                    routes,
                    geometry: Rc::new(Cameras {
                        limits: recon,
                        host,
                        kept,
                    }),
                    peak: planned,
                }),
                solidification,
                export: Rc::new(EitherStage {
                    printable: Rc::new(FileStage {
                        limits: solid,
                        exporter: Rc::new(FileExporter { limits: solid }),
                    }),
                    exact: Rc::new(ExactStage {
                        cad,
                        solid,
                        kernel: exact,
                        analyser,
                    }),
                }),
            },
            decoder: Rc::new(Decoder),
        }
    }
}

// ---- A job

/// What a job is given.
#[derive(Clone, Default)]
pub struct Given {
    pub photos: Vec<Photo>,
    pub mode: Option<JobMode>,
    pub route: Option<Route>,
    pub choices: UserChoices,
    /// The marked region of each photograph that has one: its number, and whether a pixel is in it.
    pub regions: Vec<(usize, Rc<Vec<u8>>)>,
    pub signals: Vec<CalibrationSignal>,
    /// The photographs, by number, whose cameras a sensor states, with the depth of each pixel.
    pub posed: Vec<(usize, Vec<f64>)>,
    pub format: Option<ExportFormat>,
    pub components: BTreeMap<StageKind, ComponentChoice>,
    pub tier: Option<MemoryTier>,
    /// The backend, or `None` for the CPU one.
    pub backend: Option<String>,
}

impl Given {
    pub fn organic(photos: &[Photo]) -> Self {
        Self {
            photos: photos.to_vec(),
            mode: Some(JobMode::Organic),
            ..Self::default()
        }
    }

    pub fn parametric(photos: &[Photo], depth: Option<f64>) -> Self {
        Self {
            photos: photos.to_vec(),
            mode: Some(JobMode::Parametric),
            choices: UserChoices {
                extrusion_depth: depth,
                ..UserChoices::default()
            },
            ..Self::default()
        }
    }

    /// Stores what the job is given through `put`, and gives the request with the address of each photograph.
    pub fn request(
        &self,
        put: &dyn Fn(&[u8]) -> ContentAddress,
    ) -> (JobRequest, Vec<ContentAddress>) {
        fn stored<T: Schema>(put: &dyn Fn(&[u8]) -> ContentAddress, value: &T) -> ArtefactRef<T> {
            ArtefactRef::new(put(&encode(value).unwrap()))
        }
        let mut images = Vec::new();
        let mut addresses = Vec::new();
        for photo in &self.photos {
            let image = put(&photo.file);
            addresses.push(image);
            images.push(stored(
                put,
                &RawInput {
                    image,
                    display_name: photo.name.clone(),
                    width: 1,
                    height: 1,
                    focal_length_px: None,
                    subject_distance_m: None,
                },
            ));
        }
        let mut choices = self.choices.clone();
        for (photo, coverage) in &self.regions {
            let [width, height] = self.photos[*photo].size;
            choices.regions.push(MarkedRegion {
                image: addresses[*photo],
                coverage: ArrayRef {
                    address: put(coverage),
                    element: ElementType::U8,
                    shape: vec![height as u64, width as u64],
                },
            });
        }
        let own = |number: ContentAddress| addresses[usize::from(number.digest()[0])];
        for axis in &mut choices.axes {
            axis.image = own(axis.image);
        }
        if let Some(marked) = &mut choices.rectangle {
            for corner in &mut marked.corners {
                corner.image = own(corner.image);
            }
        }
        let signals = self.signals.iter().map(|signal| {
            let mut signal = signal.clone();
            match &mut signal.reading {
                SignalReading::Target { corners, .. } => {
                    for corner in corners {
                        corner.image = own(corner.image);
                    }
                }
                SignalReading::Measurement {
                    endpoints: MeasurementEndpoints::PosedViews(ends),
                    ..
                } => {
                    for end in ends.iter_mut().flatten() {
                        end.image = own(end.image);
                    }
                }
                _ => {}
            }
            stored(put, &signal)
        });
        let signals = signals.collect();
        let priors = self.posed.iter().map(|(at, depths)| {
            let Photo { camera, size, .. } = &self.photos[*at];
            // A place without a surface has the depth 0.
            let stated = depths.iter().map(|depth| {
                let depth = if depth.is_finite() { *depth } else { 0.0 };
                (depth as f32).to_le_bytes()
            });
            stored(
                put,
                &DepthPrior {
                    image: addresses[*at],
                    sensor_model: "rendered".to_owned(),
                    depth: ArrayRef {
                        address: put(&stated.collect::<Vec<_>>().concat()),
                        element: ElementType::F32,
                        shape: vec![size[1] as u64, size[0] as u64],
                    },
                    focal_length_px: camera.focal,
                    pose: Some(CameraPose {
                        image: addresses[*at],
                        rotation: camera.rotation,
                        translation: camera.translation,
                        focal_length_px: camera.focal,
                        principal_point: camera.centre,
                        reprojection_error_px: None,
                    }),
                },
            )
        });
        let request = JobRequest {
            signals,
            images,
            clicks: None,
            priors: priors.collect(),
            object_signals: Vec::new(),
            route: self.route,
            mode: self.mode,
            handed_over: None,
            choices: Some(stored(put, &choices)),
            format: self.format.unwrap_or(ExportFormat::Stl),
            configuration: Configuration {
                memory_tier: self.tier.unwrap_or(MemoryTier::Balanced),
                quality_tier: QualityTier::Balanced,
                backend: self.backend.clone().unwrap_or_else(|| "cpu".to_owned()),
            },
            components: self.components.clone(),
            settings: None,
            thicken: false,
        };
        (request, addresses)
    }

    pub fn by(mut self, route: Route) -> Self {
        self.route = Some(route);
        self
    }
}

/// One job on the in-memory host.
pub struct Bench {
    pub world: World,
    pub host: Rc<MockHost>,
    pub orchestrator: Orchestrator,
    pub job: Box<OwnedJob>,
    pub images: RefCell<Vec<ContentAddress>>,
    pub told: Rc<models::Bench>,
    pub booleans: Rc<RefCell<Vec<String>>>,
    pub setup: Setup,
}

impl Bench {
    pub fn new(setup: &Setup) -> Self {
        let world = World::new();
        world.budget.set(4 << 30);
        world.chunk.set(limit("store_chunk_max", "bytes") as usize);
        world.limits.set(TimeLimits {
            heartbeat: 1 << 40,
            stage_deadline: 1 << 40,
            exact_export: 1 << 40,
            tick: 5000,
        });
        let told = models::Bench::new();
        let booleans = Rc::new(RefCell::new(Vec::new()));
        let (own, own_told, own_log) = (setup.clone(), Rc::clone(&told), Rc::clone(&booleans));
        world
            .workshop
            .replace(Rc::new(move |_| own.workshop(&own_told, &own_log)));
        let (host, orchestrator, job) = Self::open(&world, setup);
        Self {
            world,
            host,
            orchestrator,
            job,
            images: RefCell::default(),
            told,
            booleans,
            setup: setup.clone(),
        }
    }

    fn open(world: &World, setup: &Setup) -> (Rc<MockHost>, Orchestrator, Box<OwnedJob>) {
        let started = pollster::block_on(world.start(setup.anchors.clone()));
        let (host, mut orchestrator) = started.unwrap();
        if let Some(gate) = &setup.gate {
            orchestrator = orchestrator.with_stage_gate(gate());
        }
        let opened = pollster::block_on(orchestrator.open_job("bench".parse().unwrap(), false));
        let Opened::Owned(job) = opened.unwrap() else {
            panic!("the job is owned elsewhere");
        };
        (host, orchestrator, job)
    }

    /// Ends the process and starts another one on the same store.
    pub fn relaunch(self) -> Self {
        let Self {
            world,
            images,
            told,
            booleans,
            setup,
            host,
            orchestrator,
            job,
        } = self;
        drop((job, orchestrator, host));
        let (host, orchestrator, job) = Self::open(&world, &setup);
        Self {
            world,
            host,
            orchestrator,
            job,
            images,
            told,
            booleans,
            setup,
        }
    }

    pub fn add<T: Schema>(&self, value: &T) -> ArtefactRef<T> {
        let bytes = encode(value).unwrap();
        let added = self.orchestrator.add_input(&self.job, &bytes);
        ArtefactRef::new(pollster::block_on(added).unwrap())
    }

    pub fn put(&self, bytes: &[u8]) -> ContentAddress {
        pollster::block_on(self.orchestrator.add_input(&self.job, bytes)).unwrap()
    }

    /// Stores the photographs and starts the job.
    pub fn submit(&self, given: &Given) {
        let (request, images) = given.request(&|bytes| self.put(bytes));
        self.images.replace(images);
        pollster::block_on(self.orchestrator.start(&self.job, request)).unwrap();
    }

    pub fn run(&self) -> JobState {
        let ran = self.host.drive(self.orchestrator.run(&self.job));
        ran.unwrap().unwrap()
    }

    /// Runs the stages up to one and no further.
    pub fn view(&self, stage: StageKind) -> JobState {
        let ran = self.host.drive(self.orchestrator.view(&self.job, stage));
        ran.unwrap().unwrap()
    }

    pub fn export(&self, format: ExportFormat) -> JobState {
        // The kernel is made for a process of its own, and not for several threads of one.
        static EXACT: Mutex<()> = Mutex::new(());
        let exact = format == ExportFormat::Step && self.setup.kernel.is_some();
        let _alone = exact.then(|| EXACT.lock().unwrap_or_else(PoisonError::into_inner));
        let ran = self.host.drive(self.orchestrator.export(&self.job, format));
        ran.unwrap().unwrap()
    }

    pub fn choose(&self, choices: &UserChoices) -> JobState {
        let ran = self
            .host
            .drive(self.orchestrator.choose(&self.job, choices));
        ran.unwrap().unwrap()
    }

    /// The choices that the job was last given.
    pub fn choices(&self) -> UserChoices {
        let choices = self.job.manifest().request.unwrap().choices.unwrap();
        self.read(choices)
    }

    /// Hands the job signals that were picked on the object, and lets it go on.
    pub fn pick(&self, signals: &[CalibrationSignal]) -> JobState {
        let picked: Vec<_> = signals.iter().map(|signal| self.add(signal)).collect();
        let first = self.job.manifest().request.unwrap().signals;
        let set = self.orchestrator.set_signals(&self.job, &first, &picked);
        self.host.drive(set).unwrap().unwrap()
    }

    pub fn offers(&self) -> Vec<Offer> {
        pollster::block_on(self.orchestrator.offers(&self.job)).unwrap()
    }

    pub fn failure(&self) -> String {
        if std::env::var_os("SHOW_LOG").is_some() {
            let log = self.host.log();
            println!("{:#?}", &log[log.len().saturating_sub(40)..]);
        }
        let manifest = self.job.manifest();
        let diagnostic = manifest.diagnostic.or_else(|| self.job.last_failure());
        let reason = diagnostic.map_or_else(String::new, |diagnostic| diagnostic.reason);
        if manifest.troubles.is_empty() {
            reason
        } else {
            let named = |(item, why): &(artefact_store::manifest::Item, String)| match item {
                artefact_store::manifest::Item::Artefact(address)
                | artefact_store::manifest::Item::Input(address) => {
                    let bytes = &manifest.artefacts[address];
                    format!("{item:?} {bytes:?}")
                }
                item => format!("{item:?}: {why}"),
            };
            let troubles: Vec<_> = manifest.troubles.iter().map(named).collect();
            format!("{reason} {troubles:?}")
        }
    }

    pub fn bytes(&self, address: ContentAddress) -> Vec<u8> {
        let record = &self.job.manifest().artefacts[&address];
        pollster::block_on(self.orchestrator.store().read(record)).unwrap()
    }

    pub fn read<T: Schema>(&self, reference: ArtefactRef<T>) -> T {
        decode(&self.bytes(reference.address())).unwrap()
    }

    pub fn has(&self, stage: StageKind) -> bool {
        self.job.manifest().stages.contains_key(&stage)
    }

    pub fn reconstructed(&self) -> ReconstructionOutput {
        match &self.job.manifest().stages[&StageKind::Reconstruction].output {
            StageOutput::Reconstruction(output) => output.clone(),
            other => panic!("{other:?}"),
        }
    }

    pub fn route_report(&self) -> RouteReport {
        self.read(self.reconstructed().report.unwrap())
    }

    pub fn solidified(&self) -> SolidificationOutput {
        match &self.job.manifest().stages[&StageKind::Solidification].output {
            StageOutput::Solidification(output) => output.clone(),
            other => panic!("{other:?}"),
        }
    }

    pub fn verdict(&self) -> GateVerdict {
        self.read(self.solidified().verdict)
    }

    pub fn printability(&self) -> PrintabilityReport {
        self.read(self.solidified().report)
    }

    pub fn calibration(&self) -> CalibrationResult {
        let output = match &self.job.manifest().stages[&StageKind::Calibration].output {
            StageOutput::Calibration(output) => output.calibration,
            other => panic!("{other:?}"),
        };
        self.read(output)
    }

    /// The committed export with its sidecar, if there is one.
    pub fn exported(&self) -> Option<(Export, ExportSidecar)> {
        let manifest = self.job.manifest();
        let record = manifest.stages.get(&StageKind::Export)?;
        let StageOutput::Export(output) = &record.output else {
            panic!("no export");
        };
        let export = self.read(output.export);
        let sidecar = decode(&self.bytes(export.sidecar)).unwrap();
        Some((export, sidecar))
    }

    /// The corners of the exported STL file, three for each facet.
    pub fn facets(&self) -> Vec<[[f64; 3]; 3]> {
        let (export, _) = self.exported().unwrap();
        assert_eq!(export.format, ExportFormat::Stl);
        let file = self.bytes(export.file);
        let facet = |record: &[u8; 50]| {
            let number =
                |at: usize| f64::from(f32::from_le_bytes(record[at..at + 4].try_into().unwrap()));
            [12, 24, 36].map(|corner| [0, 4, 8].map(|part| number(corner + part)))
        };
        file[84..].as_chunks::<50>().0.iter().map(facet).collect()
    }

    /// The sides of the exported STL file's bounds.
    pub fn sides(&self) -> [f64; 3] {
        let facets = self.facets();
        let corners = || facets.iter().flatten();
        [0, 1, 2].map(|axis| {
            let along = || corners().map(|corner| corner[axis]);
            along().fold(f64::NEG_INFINITY, f64::max) - along().fold(f64::INFINITY, f64::min)
        })
    }

    /// The sides of the bounds of the solid that the fourth stage made.
    pub fn bounds(&self) -> [f64; 3] {
        let mesh = self.read(self.solidified().solid);
        let bytes = self.bytes(mesh.positions.address);
        let mut ends = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for corner in bytes.as_chunks::<24>().0 {
            for (axis, part) in corner.as_chunks::<8>().0.iter().enumerate() {
                let part = f64::from_le_bytes(*part);
                ends[0][axis] = ends[0][axis].min(part);
                ends[1][axis] = ends[1][axis].max(part);
            }
        }
        [0, 1, 2].map(|axis| ends[1][axis] - ends[0][axis])
    }

    /// The volume of the exported STL file.
    pub fn volume(&self) -> f64 {
        let six = |[a, b, c]: &[[f64; 3]; 3]| {
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        };
        self.facets().iter().map(six).sum::<f64>() / 6.0
    }
}

/// A number that stands for the photograph with this place in the job until [`Bench::submit`] knows its address.
pub fn photo(number: u8) -> ContentAddress {
    let mut digest = [0; 32];
    digest[0] = number;
    ContentAddress::from_digest(digest)
}

/// A measurement between two points picked on the reconstructed object.
pub fn picked(points: [[f64; 3]; 2], millimetres: f64) -> CalibrationSignal {
    let middle: Vector =
        std::array::from_fn(|axis| f64::midpoint(points[0][axis], points[1][axis]));
    let apart = (0..3)
        .map(|axis| (points[1][axis] - points[0][axis]).powi(2))
        .sum::<f64>()
        .sqrt();
    // The view looks square onto the line between the points.
    let line: Vector = std::array::from_fn(|axis| (points[1][axis] - points[0][axis]) / apart);
    let aside = if line[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let ahead = measured_recon::linear::unit(&measured_recon::linear::cross(&line, &aside));
    let down = measured_recon::linear::cross(&ahead, &line);
    let rotation = [line, down, ahead];
    let moved = measured_recon::linear::apply(&rotation, &middle);
    CalibrationSignal {
        reading: SignalReading::Measurement {
            millimetres,
            endpoints: MeasurementEndpoints::Object {
                points,
                view: PickView {
                    rotation,
                    translation: [-moved[0], -moved[1], 2.0 * apart - moved[2]],
                    focal_length_px: 4000.0,
                },
            },
        },
    }
}

/// The exact kernel of the application, from the folder that `scripts/native_occt.sh --build host FOLDER` fills.
///
/// Without it a test that needs an exact file fails, since a missing kernel must not look like one that refused.
#[cfg(not(target_family = "wasm"))]
pub fn exact_kernel() -> Rc<dyn ExactKernel> {
    exact_kernel_in("thread")
}

/// The same, with the name of the place where it runs, which an export records.
#[cfg(not(target_family = "wasm"))]
pub fn exact_kernel_in(boundary: &str) -> Rc<dyn ExactKernel> {
    let folder = std::env::var_os("PHOTO_TO_SOLID_OCCT").map(PathBuf::from);
    let folder = folder.unwrap_or_else(|| root().join("target/occt/host/shipped"));
    let library = folder.join(occt_adapter::Occt::library_name());
    assert!(
        library.is_file(),
        "there is no exact kernel at {}: run scripts/native_occt.sh, or name the folder of its libraries in PHOTO_TO_SOLID_OCCT",
        library.display()
    );
    Rc::new(occt_adapter::Occt::new(folder, boundary))
}

/// A slot's component by its identifier, without a weight.
pub fn component(id: &str) -> ComponentChoice {
    ComponentChoice {
        id: id.to_owned(),
        weights: Vec::new(),
        without_weight: None,
    }
}

/// Whether two numbers agree within a share of the larger one.
pub fn near(one: f64, two: f64, share: f64) -> bool {
    (one - two).abs() <= share * one.abs().max(two.abs())
}

/// A model that a test names, which records the views it is given and hands on what another one makes.
pub struct Recorded {
    pub id: &'static str,
    pub routes: Vec<Route>,
    pub inner: Rc<dyn ReconstructionModel>,
    pub seen: Rc<RefCell<Vec<Vec<ContentAddress>>>>,
}

impl Component for Recorded {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.to_owned(),
            contract: contract_version(ComponentKind::ReconstructionModel),
        }
    }
}

impl ReconstructionModel for Recorded {
    fn routes(&self) -> &[Route] {
        &self.routes
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a core_contracts::component::ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let mut images = Vec::new();
            for view in &views.images {
                images.push(read_artefact(context, *view).await?.image);
            }
            self.seen.borrow_mut().push(images);
            self.inner.reconstruct(context, views, seed).await
        })
    }
}

/// A model whose ball has so few samples that a test sees at once what the gate makes of it.
pub struct Coarse;

impl Component for Coarse {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "coarse-ball".to_owned(),
            contract: contract_version(ComponentKind::ReconstructionModel),
        }
    }
}

impl ReconstructionModel for Coarse {
    fn routes(&self) -> &[Route] {
        &[Route::SingleImage]
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        _: &'a core_contracts::component::ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            const SIDE: usize = 12;
            let distance = |at: usize| {
                let place = [at % SIDE, at / SIDE % SIDE, at / SIDE / SIDE];
                let square = place.map(|part| (part as f32 - 5.5).powi(2));
                square.iter().sum::<f32>().sqrt() - 4.0
            };
            let bytes: Vec<u8> = (0..SIDE.pow(3))
                .flat_map(|at| distance(at).to_le_bytes())
                .collect();
            let mut writer = context.create().await?;
            writer.append(&bytes).await?;
            let field = core_contracts::schema::SignedDistanceField {
                grid: core_contracts::schema::Grid {
                    origin: [0.0; 3],
                    spacing: 1.0,
                },
                distances: ArrayRef {
                    address: writer.finish().await?,
                    element: ElementType::F32,
                    shape: vec![SIDE as u64; 3],
                },
            };
            let field = write_artefact(context, &field).await?;
            let tags = core_contracts::schema::ProvenanceTags {
                solid: field.address(),
                regions: Vec::new(),
            };
            let tags = write_artefact(context, &tags).await?;
            context.work_unit_done();
            let shape = core_contracts::stage::ReconstructedShape::SignedDistance(field);
            Ok(ReconstructionOutput::of(shape, tags))
        })
    }
}
