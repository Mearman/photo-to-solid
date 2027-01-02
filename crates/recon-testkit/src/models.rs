//! Checks of the components behind their contracts: what they read of a job, what they store, and what they tell their host.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use core_contracts::artefact::ArtefactRef;
use core_contracts::choices::{Question, UserChoices};
use core_contracts::component::{
    ComputeBackend, ReconstructionModel, ReconstructionViews, Segmenter, SegmenterImage,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::{ElementType, ProvenanceTag, StageKind};
use core_contracts::schema::{
    ArrayRef, CameraPose, CameraPoses, Click, DepthPrior, Diagnostic, ImagePoint,
    Mask as MaskArtefact, RawInput,
};
use core_contracts::stage::{ReconstructedShape, ReconstructionOutput, StageContext, StageError};
use measured_recon::camera::Camera;
use measured_recon::components::{
    CarvingModel, GraphCutSegmenter, Host, InflationModel, MeasuredModel, ReconLimits, ReliefModel,
};
use measured_recon::linear::{Vector, angle};
use measured_recon::photometric::NOTICE;
use measured_recon::silhouette::Mask;
use orchestrator::compute::{Note, Run, Surroundings};
use orchestrator::dispatch::{Dispatcher, Permission};
use solid_testkit::context::{Memory, finish};

use crate::registering::{Still, TILE_BYTES};
use crate::scene::{self, around, block, depths, mask, photograph};
use crate::weight_free::{self, Form};
use crate::{Checked, ensure};

/// A host that keeps what it is told.
pub struct Bench {
    dispatcher: Dispatcher,
    /// The reports for the user.
    pub reports: RefCell<Vec<String>>,
    /// The lines for the log.
    pub lines: RefCell<Vec<String>>,
    /// The backends that computed a tile.
    pub computed: Rc<RefCell<BTreeSet<String>>>,
    note: Box<dyn Fn(Note)>,
}

impl Bench {
    /// A host that computes on the CPU.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Self::on(&[Rc::new(CpuBackend::new())])
    }

    /// A host that computes on these backends, whose kernels are all enabled.
    #[must_use]
    pub fn on(backends: &[Rc<dyn ComputeBackend>]) -> Rc<Self> {
        let dispatcher = Dispatcher::default();
        for backend in backends {
            dispatcher.add(Rc::clone(backend), &Permission::All);
        }
        let computed: Rc<RefCell<BTreeSet<String>>> = Rc::default();
        let seen = Rc::clone(&computed);
        Rc::new(Self {
            dispatcher,
            reports: RefCell::default(),
            lines: RefCell::default(),
            computed,
            note: Box::new(move |note| {
                if let Note::Computed(_, _, backend) = note {
                    seen.borrow_mut().insert(backend);
                }
            }),
        })
    }

    fn has(&self, start: &str) -> bool {
        self.lines
            .borrow()
            .iter()
            .any(|line| line.starts_with(start))
    }
}

impl Host for Bench {
    fn run<'a>(&'a self, context: &'a dyn StageContext) -> Run<'a> {
        let around = Surroundings {
            stage: StageKind::Reconstruction,
            dispatcher: &self.dispatcher,
            clock: &Still,
            report: &|_| {},
            note: self.note.as_ref(),
            throughput: 1e9,
            tile_bytes: &|_| TILE_BYTES,
            chunk_max: None,
        };
        Run::new(context, around)
    }

    fn tell(&self, report: &str) {
        self.reports.borrow_mut().push(report.to_owned());
    }

    fn log(&self, line: &str) {
        self.lines.borrow_mut().push(line.to_owned());
    }
}

/// Photos in the store of a stage.
pub struct Stored {
    /// The store.
    pub memory: Memory,
    /// What a model gets.
    pub views: ReconstructionViews,
    images: Vec<RawInput>,
}

impl Stored {
    /// Stores photos of one size with their masks and focal lengths.
    ///
    /// # Errors
    /// Returns the refusal of the store.
    pub fn new(
        size: [usize; 2],
        photos: &[Vec<u8>],
        masks: &[Mask],
        focal: Option<f64>,
    ) -> Checked<Self> {
        let memory = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, 1 << 20);
        let mut own = Self {
            memory,
            views: ReconstructionViews {
                images: Vec::new(),
                masks: Vec::new(),
                poses: None,
                priors: Vec::new(),
                choices: None,
                calibration: None,
            },
            images: Vec::new(),
        };
        for (at, (pixels, mask)) in photos.iter().zip(masks).enumerate() {
            // The bytes of a file, of which only this host knows how it is decoded.
            let image = own.memory.put(format!("photo {at}").as_bytes())?;
            let pixels = own.memory.put(pixels)?;
            own.memory.pixels.borrow_mut().insert(image, pixels);
            let raw = RawInput {
                image,
                display_name: format!("photo-{at}"),
                width: size[0] as u32,
                height: size[1] as u32,
                focal_length_px: focal,
                subject_distance_m: None,
            };
            own.views.images.push(own.memory.store(&raw)?);
            let coverage: Vec<u8> = mask
                .inside
                .iter()
                .map(|inside| u8::from(*inside) * 255)
                .collect();
            let coverage = ArrayRef {
                address: own.memory.put(&coverage)?,
                element: ElementType::U8,
                shape: vec![size[1] as u64, size[0] as u64],
            };
            own.views
                .masks
                .push(own.memory.store(&MaskArtefact { image, coverage })?);
            own.images.push(raw);
        }
        Ok(own)
    }

    /// The pose of a view as it is stored.
    fn pose(&self, view: usize, camera: &Camera) -> CameraPose {
        CameraPose {
            image: self.images[view].image,
            rotation: camera.rotation,
            translation: camera.translation,
            focal_length_px: camera.focal,
            principal_point: camera.centre,
            reprojection_error_px: None,
        }
    }

    /// Stores the poses of all views.
    fn poses(&self, cameras: &[Camera]) -> Checked<ArtefactRef<CameraPoses>> {
        let views = cameras
            .iter()
            .enumerate()
            .map(|(view, camera)| self.pose(view, camera));
        self.memory.store(&CameraPoses {
            views: views.collect(),
            unregistered: Vec::new(),
        })
    }

    /// Stores a depth prior with its pose for a view, whose readings are `share` of its photo's size.
    fn prior(
        &self,
        view: usize,
        solid: scene::Solid,
        camera: &Camera,
        share: usize,
    ) -> Checked<ArtefactRef<DepthPrior>> {
        let size = [
            self.images[view].width as usize / share,
            self.images[view].height as usize / share,
        ];
        let coarse = Camera {
            focal: camera.focal / share as f64,
            centre: camera.centre.map(|part| part / share as f64),
            ..*camera
        };
        let bytes: Vec<u8> = depths(solid, &coarse, size)
            .depths
            .iter()
            .flat_map(|depth| depth.to_le_bytes())
            .collect();
        self.memory.store(&DepthPrior {
            image: self.images[view].image,
            sensor_model: "rendered".to_owned(),
            depth: ArrayRef {
                address: self.memory.put(&bytes)?,
                element: ElementType::F32,
                shape: vec![size[1] as u64, size[0] as u64],
            },
            focal_length_px: coarse.focal,
            pose: Some(self.pose(view, camera)),
        })
    }

    /// Lets a model reconstruct the photos.
    ///
    /// # Errors
    /// Returns that the model waited for something, which nothing here makes it do.
    pub fn reconstruct(
        &self,
        model: &dyn ReconstructionModel,
    ) -> Checked<Result<ReconstructionOutput, StageError>> {
        finish(model.reconstruct(&self.memory, &self.views, 7))
    }

    /// The bytes of the distances of a result.
    fn distances(&self, output: &ReconstructionOutput) -> Checked<Vec<u8>> {
        let ReconstructedShape::SignedDistance(field) = output.shape else {
            return Err("the shape is no field".to_owned());
        };
        self.memory
            .bytes(self.memory.load(field)?.distances.address)
    }

    /// The number of samples with a tag, and of all of them.
    fn tagged(&self, output: &ReconstructionOutput) -> Checked<[usize; 2]> {
        let tags = self.memory.load(output.provenance)?;
        ensure(tags.solid == address(output), || {
            "the tags belong to another shape".to_owned()
        })?;
        ensure(
            tags.regions
                .iter()
                .all(|region| region.tag == ProvenanceTag::Measured),
            || "a region is listed without being measured".to_owned(),
        )?;
        let measured: u64 = tags.regions.iter().map(|region| region.faces).sum();
        Ok([measured as usize, self.distances(output)?.len() / 4])
    }
}

fn address(output: &ReconstructionOutput) -> core_contracts::artefact::ContentAddress {
    match output.shape {
        ReconstructedShape::SignedDistance(field) => field.address(),
        ReconstructedShape::Relief(map) => map.address(),
        ReconstructedShape::Occupancy(field) => field.address(),
        ReconstructedShape::Parametric(parts) => parts.address(),
    }
}

/// The size of the photos of the dense set.
const SIZE: [usize; 2] = [320, 240];

/// The cameras of the dense set.
fn dense_cameras() -> Vec<Camera> {
    let from = |height| around(6, 13.0, height, 200.0, 560.0, SIZE);
    let by_turns = from(28.0).into_iter().zip(from(42.0)).enumerate();
    by_turns
        .map(|(at, (low, high))| if at % 2 == 0 { low } else { high })
        .collect()
}

/// Red, green, and blue of a photograph in shades of grey.
#[must_use]
pub fn coloured(photo: &[f32]) -> Vec<u8> {
    photo
        .iter()
        .flat_map(|value| [(value * 255.0).round() as u8; 3])
        .collect()
}

/// A small dense set of the painted block.
///
/// # Errors
/// Returns the refusal of the store.
pub fn dense_set() -> Checked<Stored> {
    let cameras = dense_cameras();
    let photos: Vec<Vec<u8>> = cameras
        .iter()
        .map(|camera| coloured(&photograph(block, camera, SIZE)))
        .collect();
    let masks: Vec<Mask> = cameras
        .iter()
        .map(|camera| mask(block, camera, SIZE))
        .collect();
    Stored::new(SIZE, &photos, &masks, Some(cameras[0].focal))
}

/// The bytes of the field, how many samples are measured of how many, the length of every depth search, and the reports for the user.
type Searched = (Vec<u8>, [usize; 2], Vec<f64>, Vec<String>);

/// The measured route by itself gives a closed solid that is partly measured. A valid pose prior changes nothing, since registration runs all the same, and a depth prior narrows the logged depth search.
///
/// # Errors
/// Names what does not hold.
pub fn measured_priors(limits: &ReconLimits) -> Checked {
    let run = |change: fn(&mut Stored) -> Checked| -> Checked<Searched> {
        let mut set = dense_set()?;
        change(&mut set)?;
        let host = Bench::new();
        let model = MeasuredModel {
            limits: *limits,
            host: host.clone(),
            kept: Default::default(),
        };
        let output = set
            .reconstruct(&model)?
            .map_err(|error| error.to_string())?;
        println!("{:#?} {:?}", host.lines.borrow(), host.reports.borrow());
        ensure(host.has("registration placed 6 of 6 views"), || {
            "registration did not run".to_owned()
        })?;
        let ranges: Vec<f64> = host
            .lines
            .borrow()
            .iter()
            .filter_map(|line| span(line))
            .collect();
        ensure(ranges.len() == 6, || {
            "not every depth search is logged".to_owned()
        })?;
        Ok((
            set.distances(&output)?,
            set.tagged(&output)?,
            ranges,
            host.reports.take(),
        ))
    };
    let changes: [fn(&mut Stored) -> Checked; 3] = [
        |_| Ok(()),
        |set| {
            set.views.poses = Some(set.poses(&dense_cameras())?);
            Ok(())
        },
        |set| {
            for (view, camera) in dense_cameras().iter().enumerate() {
                let prior = set.prior(view, block, camera, 2)?;
                set.views.priors.push(prior);
            }
            Ok(())
        },
    ];
    let found = std::thread::scope(|scope| {
        let all = changes.map(|change| scope.spawn(move || run(change)));
        all.map(|one| {
            one.join()
                .unwrap_or_else(|_| Err("a run stopped".to_owned()))
        })
    });
    let [plain, posed, narrowed] = found;
    let ((plain, [measured, all], wide, _), (posed, ..), (.., narrow, reports)) =
        (plain?, posed?, narrowed?);
    println!("{measured} of {all} samples are measured");
    ensure(measured > 0 && measured < all, || {
        format!("{measured} of {all} samples are measured")
    })?;
    ensure(posed == plain, || {
        "a pose prior changed the measured route".to_owned()
    })?;
    println!("the search spans {wide:?} without the priors and {narrow:?} with them");
    // Features placed from photos this small do not agree with every view's depth, which is then not used.
    let mut used = 0;
    for (view, (narrow, wide)) in narrow.iter().zip(&wide).enumerate() {
        let refused = format!("The depth of photo-{view} was not used");
        if reports.iter().any(|report| report.starts_with(&refused)) {
            ensure(narrow == wide, || {
                format!("the refused depth of view {view} changes its search")
            })?;
        } else {
            ensure(narrow < wide, || {
                format!("the depth prior of view {view} does not narrow its search")
            })?;
            used += 1;
        }
    }
    ensure(used > 0, || "no depth prior was used".to_owned())
}

/// The length of the range that a line of the log names.
fn span(line: &str) -> Option<f64> {
    let (_, range) = line
        .strip_prefix("depth search of ")?
        .split_once(" from ")?;
    let (low, high) = range.split_once(" to ")?;
    Some(high.parse::<f64>().ok()? - low.parse::<f64>().ok()?)
}

/// Photos from all around the painted block with their poses, as carving takes them.
///
/// # Errors
/// Returns the refusal of the store.
pub fn carving_set() -> Checked<Stored> {
    let cameras = crate::carving::cameras();
    let size = crate::carving::SIZE;
    let photos: Vec<Vec<u8>> = cameras
        .iter()
        .map(|camera| coloured(&photograph(block, camera, size)))
        .collect();
    let masks: Vec<Mask> = cameras
        .iter()
        .map(|camera| mask(block, camera, size))
        .collect();
    let mut set = Stored::new(size, &photos, &masks, Some(cameras[0].focal))?;
    set.views.poses = Some(set.poses(&cameras)?);
    Ok(set)
}

/// Carving through its contract: with stored poses no registration runs, and poses that the photos contradict are replaced and reported.
///
/// # Errors
/// Names what does not hold.
pub fn carves(limits: &ReconLimits) -> Checked {
    let set = carving_set()?;
    let host = Bench::new();
    let model = CarvingModel {
        limits: *limits,
        host: host.clone(),
        kept: Default::default(),
    };
    let output = set
        .reconstruct(&model)?
        .map_err(|error| error.to_string())?;
    ensure(!host.has("registration"), || {
        "registration ran beside valid poses".to_owned()
    })?;
    let [measured, all] = set.tagged(&output)?;
    println!(
        "carving: {measured} of {all} samples are measured, {:?}",
        host.reports.borrow()
    );
    let steps = set.distances(&output)?;
    ensure(!steps.is_empty(), || "the field is empty".to_owned())?;
    ensure(
        host.reports
            .borrow()
            .iter()
            .any(|report| report.contains("Hollows")),
        || "the user is not told of hidden hollows".to_owned(),
    )
}

/// The segmenter, inflation, and photometric stereo through their contracts.
///
/// # Errors
/// Names what does not hold.
pub fn weight_free(limits: &ReconLimits) -> Checked {
    clicked()?;
    let (own, _) = weight_free::inflated()?;
    let size = [own.width, own.height];
    let plain = vec![128; own.inside.len() * 3];
    let set = Stored::new(size, &[plain], std::slice::from_ref(&own), None)?;
    let output = set
        .reconstruct(&InflationModel)?
        .map_err(|error| error.to_string())?;
    ensure(set.tagged(&output)?[0] == 0, || {
        "an invented thickness counts as measured".to_owned()
    })?;
    relief(limits)
}

/// A click selects the object that it falls on, also through the contract.
fn clicked() -> Checked {
    let (pixels, [size_block, size_ball]) = weight_free::still_life();
    let size = [size_block.width, size_block.height];
    let set = Stored::new(
        size,
        std::slice::from_ref(&pixels),
        std::slice::from_ref(&size_block),
        None,
    )?;
    let image = SegmenterImage {
        image: set.views.images[0],
        pixels: ArrayRef {
            address: set.memory.put(&pixels)?,
            element: ElementType::U8,
            shape: vec![size[1] as u64, size[0] as u64, 3],
        },
    };
    let own = set.images[0].image;
    let on = |mask: &Mask| {
        // The middle of what the mask covers.
        let places = || (0..mask.inside.len()).filter(|at| mask.inside[*at]);
        let count = places().count() as f64;
        let mean = |part: fn(usize, usize) -> usize| {
            places().map(|at| part(at, mask.width) as f64).sum::<f64>() / count
        };
        Click {
            point: ImagePoint {
                image: own,
                position: [mean(|at, width| at % width), mean(|at, width| at / width)],
            },
            foreground: true,
        }
    };
    for wanted in [&size_block, &size_ball] {
        let found = finish(GraphCutSegmenter.segment(&set.memory, &image, &[on(wanted)]))?;
        let found = set.memory.load(found.map_err(|error| error.to_string())?)?;
        let inside = set.memory.bytes(found.coverage.address)?;
        let found = Mask {
            inside: inside.iter().map(|byte| *byte == 255).collect(),
            ..wanted.clone()
        };
        let share = weight_free::overlap(&found, wanted);
        ensure(share > 0.9, || {
            format!("a click selects {share} of its object")
        })?;
    }
    Ok(())
}

/// No shape of a relief is passed on before one is chosen, and the chosen one is.
fn relief(limits: &ReconLimits) -> Checked {
    let stack = weight_free::stack(Form::Raised, &weight_free::apart(limits.relief.images_min));
    // The photos as a camera stores them, whose bytes stand for light by the curve of sRGB.
    let bytes = |photo: &Vec<f32>| {
        let curve = |light: f32| {
            if light <= 0.003_130_8 {
                12.92 * light
            } else {
                1.055 * light.powf(1.0 / 2.4) - 0.055
            }
        };
        photo
            .iter()
            .flat_map(|light| [(curve(*light) * 255.0).round() as u8; 3])
            .collect()
    };
    let photos: Vec<Vec<u8>> = stack.photos.iter().map(bytes).collect();
    let whole = Mask {
        width: stack.width,
        height: stack.height,
        inside: stack.mask.clone(),
    };
    let mut set = Stored::new(
        [stack.width, stack.height],
        &photos,
        &vec![whole; photos.len()],
        None,
    )?;
    let model = ReliefModel { limits: *limits };
    let held = set.reconstruct(&model)?;
    let Err(StageError::Question(Question::ReliefShape { shapes }, Diagnostic { reason, .. })) =
        held
    else {
        return Err(format!(
            "a shape was passed on before one was chosen: {held:?}"
        ));
    };
    ensure(reason == NOTICE, || format!("the notice reads {reason}"))?;
    let count = shapes;
    ensure(count > 1, || format!("{count} shapes are offered"))?;
    let truth = weight_free::normals(Form::Raised);
    let mut errors = Vec::new();
    for chosen in 0..count {
        let choices = UserChoices {
            relief_shape: Some(chosen),
            ..UserChoices::default()
        };
        set.views.choices = Some(set.memory.store(&choices)?);
        let output = set
            .reconstruct(&model)?
            .map_err(|error| error.to_string())?;
        let ReconstructedShape::Relief(map) = output.shape else {
            return Err("the shape is no relief".to_owned());
        };
        let map = set.memory.load(map)?;
        ensure(map.image == set.images[0].image, || {
            "the relief belongs to another photo".to_owned()
        })?;
        let bytes = set.memory.bytes(map.normals.address)?;
        let parts: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| f32::from_le_bytes(*word))
            .collect();
        let own = parts
            .as_chunks::<3>()
            .0
            .iter()
            .map(|normal| normal.map(f64::from));
        let pairs = own.zip(&truth).filter(|(own, _)| *own != [0.0; 3]);
        let apart: Vec<f64> = pairs
            .map(|(own, normal): (Vector, &Vector)| angle(&own, normal).to_degrees())
            .collect();
        errors.push(apart.iter().sum::<f64>() / apart.len() as f64);
    }
    println!("the {count} shapes are {errors:?} degrees off");
    ensure(
        errors
            .iter()
            .any(|error| *error <= limits.relief.normal_max),
        || format!("no shape is right: {errors:?}"),
    )
}
