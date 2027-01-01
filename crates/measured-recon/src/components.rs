//! The components of this crate behind their contracts (`A-007`): the segmenter, and one reconstruction model for each organic route.

use std::cell::RefCell;
use std::rc::Rc;

use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::choices::{Question, RouteReport};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ReconstructionModel, ReconstructionViews, Segmenter,
    SegmenterImage, contract_version,
};
use core_contracts::ladder::MemoryTier;
use core_contracts::limits::{LimitError, Limits};
use core_contracts::names::{ComponentKind, ElementType, ProvenanceTag, Route, StageKind};
use core_contracts::schema::{
    ArrayRef, CameraPose, Click, DepthPrior, Diagnostic, Grid, Mask as MaskArtefact, NormalMap,
    ProvenanceRegion, ProvenanceTags, RawInput, SignedDistanceField,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, StageContext, StageError, read_all, read_artefact,
    write_artefact,
};
use orchestrator::compute::Run;

use crate::camera::Camera;
use crate::dense::DenseSet;
use crate::hull::{DepthMap, Eligibility, Field};
use crate::inflate::inflate;
use crate::matching::match_views;
use crate::photometric::{ReliefLimits, Stack, brightness, offer};
use crate::priors::{DepthVerdict, SensorDepth};
use crate::registration::{Registration, View, verify};
use crate::segment::{Picture, Seed, segment};
use crate::sift::{Features, detect};
use crate::silhouette::{Mask, Outline};
use crate::small_set::{PoseSource, SmallSet};
use crate::support::SupportLimits;
use crate::tracks::Matches;
use crate::work::{ReconError, StageWork, finish_unit};

/// The longest side in pixels at which a photo is worked on at any tier. A larger one is averaged down by a whole number.
const LONGEST: usize = 1600;

/// The longest side in pixels at which each of `views` photos is worked on at a memory tier (`A-003`).
///
/// What a route holds grows with the pixels of all views together, so the lower tiers bound those, and a set of any size stays within the plan of its tier.
#[must_use]
pub fn working_side(tier: MemoryTier, views: usize) -> usize {
    let all = match tier {
        // What `planned` gives for any number of photos then stays within `inflight_cap`.
        MemoryTier::Minimum => 2 << 20,
        MemoryTier::Reduced => 8 << 20,
        MemoryTier::Balanced => 32 << 20,
        MemoryTier::Full => return LONGEST,
    };
    LONGEST.min(usize::isqrt(all / views.max(1)))
}

/// The bytes that reconstruction holds at most with `views` photos of at most `pixels` pixels each (`A-079`).
///
/// Beside the fields of a solid it holds, for each working pixel, the scale space of one photo and what matching, the depth maps, and their fusion keep of every photo. Reading a photo takes a chunk of the store twice.
#[must_use]
pub fn planned(tier: MemoryTier, views: usize, pixels: u64) -> u64 {
    const FIELDS: u64 = 20 * (STEPS as u64).pow(3);
    const OF_ONE: u64 = 96;
    const OF_EACH: u64 = 88;
    const READING: u64 = 16 << 20;
    let side = working_side(tier, views) as u64;
    FIELDS + READING + pixels.min(side * side) * (OF_ONE + OF_EACH * views as u64)
}

/// The most features of one photo.
const FEATURES: usize = 8000;
/// By which share a focal length may be wrong that no metadata gives.
pub(crate) const FOCAL_ERROR: f64 = 0.3;
/// What carving tells the user (`A-008`).
pub const FILLED: &str =
    "Hollows that no outline shows stay filled, unless a depth sensor saw them.";
/// The steps along the longest side of a solid.
pub const STEPS: usize = 160;

/// What the models need of their host.
pub trait Host {
    /// A runner of kernels on the enabled backends, for one stage.
    fn run<'a>(&'a self, context: &'a dyn StageContext) -> Run<'a>;

    /// Takes a report for the user: what became of a prior (`A-038`).
    fn tell(&self, report: &str);

    /// Takes a line for the job's log.
    fn log(&self, line: &str);
}

/// The thresholds of the models.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReconLimits {
    /// Those of carving.
    pub eligibility: Eligibility,
    /// Those of the support test, with the depth as a share of the diagonal.
    pub support: SupportLimits,
    /// Those of relief.
    pub relief: ReliefLimits,
}

impl ReconLimits {
    /// Reads the thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one of them is missing.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        Ok(Self {
            eligibility: Eligibility {
                views_min: limits.scalar("hull_views_min", "views")? as usize,
                spread_min: limits.scalar("hull_spread_min", "degrees")?,
                reprojection_max: limits.scalar("hull_reprojection_max", "pixels")?,
                silhouette_min: limits.scalar("hull_silhouette_min", "ratio")?,
            },
            support: SupportLimits {
                views_min: limits.scalar("support_views_min", "views")? as usize,
                reprojection_max: limits.scalar("support_reprojection_max", "pixels")?,
                depth_max: limits.scalar("support_depth_max", "D")?,
            },
            relief: ReliefLimits {
                images_min: limits.scalar("relief_images_min", "images")? as usize,
                spread_max: limits.scalar("light_spread_max", "ratio")?,
                normal_max: limits.scalar("normal_error_max", "degrees")?,
            },
        })
    }
}

fn info(id: &str, kind: ComponentKind) -> ComponentInfo {
    ComponentInfo {
        id: id.to_owned(),
        contract: contract_version(kind),
    }
}

fn failed(error: ReconError) -> StageError {
    error.of_stage(StageKind::Reconstruction)
}

fn wrong(what: &str) -> StageError {
    StageError::Artefact(what.to_owned())
}

/// The segmenter that needs no weights.
#[derive(Clone, Copy, Debug, Default)]
pub struct GraphCutSegmenter;

impl Component for GraphCutSegmenter {
    fn info(&self) -> ComponentInfo {
        info("graph-cut-segmenter", ComponentKind::Segmenter)
    }
}

impl Segmenter for GraphCutSegmenter {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<MaskArtefact>> {
        Box::pin(async move {
            let raw = read_artefact(context, image.image).await?;
            let pixels = read_all(context, image.pixels.address).await?;
            let [height, width, 3] = image.pixels.shape[..] else {
                return Err(wrong("the pixels have no three channels"));
            };
            if image.pixels.element != ElementType::U8 || pixels.len() as u64 != width * height * 3
            {
                return Err(wrong("the pixels have another size than their shape"));
            }
            let picture = Picture {
                width: width as usize,
                height: height as usize,
                pixels: &pixels,
            };
            let seeds: Vec<Seed> = clicks
                .iter()
                .map(|click| Seed {
                    place: click.point.position,
                    on_object: click.foreground,
                })
                .collect();
            let mask = segment(&picture, &seeds, &StageWork(context))
                .map_err(|error| error.of_stage(StageKind::Ingestion))?;
            let coverage: Vec<u8> = mask
                .inside
                .iter()
                .map(|inside| if *inside { 255 } else { 0 })
                .collect();
            let coverage = array(context, &coverage, ElementType::U8, vec![height, width]).await?;
            write_artefact(
                context,
                &MaskArtefact {
                    image: raw.image,
                    coverage,
                },
            )
            .await
        })
    }
}

async fn array(
    context: &dyn StageContext,
    bytes: &[u8],
    element: ElementType,
    shape: Vec<u64>,
) -> Result<ArrayRef, StageError> {
    let mut writer = context.create().await?;
    writer.append(bytes).await?;
    Ok(ArrayRef {
        address: writer.finish().await?,
        element,
        shape,
    })
}

/// Runs of samples that the photographs measured.
fn regions(measured: &[bool]) -> Vec<ProvenanceRegion> {
    let mut regions: Vec<ProvenanceRegion> = Vec::new();
    for (at, _) in measured
        .iter()
        .enumerate()
        .filter(|(_, measured)| **measured)
    {
        let at = at as u64;
        match regions.last_mut() {
            Some(last) if last.first_face + last.faces == at => last.faces += 1,
            _ => regions.push(ProvenanceRegion {
                first_face: at,
                faces: 1,
                tag: ProvenanceTag::Measured,
            }),
        }
    }
    regions
}

/// Stores what a model tells the user. What became of each view is for the stage to say.
async fn report(
    context: &dyn StageContext,
    route: Route,
    notices: Vec<String>,
) -> Result<ArtefactRef<RouteReport>, StageError> {
    let report = RouteReport {
        route: Some(route),
        manual: false,
        components: Vec::new(),
        views: Vec::new(),
        notices,
    };
    write_artefact(context, &report).await
}

/// Stores a field with its tags.
async fn publish(
    context: &dyn StageContext,
    route: Route,
    field: &Field,
    measured: &[bool],
    notices: Vec<String>,
) -> Result<ReconstructionOutput, StageError> {
    let bytes: Vec<u8> = field
        .values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let [x, y, z] = field.size.map(|side| side as u64);
    let distances = array(context, &bytes, ElementType::F32, vec![z, y, x]).await?;
    let grid = Grid {
        origin: field.origin,
        spacing: field.spacing,
    };
    let shape = write_artefact(context, &SignedDistanceField { grid, distances }).await?;
    let tags = ProvenanceTags {
        solid: shape.address(),
        regions: regions(measured),
    };
    let provenance = write_artefact(context, &tags).await?;
    let shape = ReconstructedShape::SignedDistance(shape);
    Ok(ReconstructionOutput {
        report: Some(report(context, route, notices).await?),
        ..ReconstructionOutput::of(shape, provenance)
    })
}

/// A photo of the object, averaged down by `step`.
pub(crate) struct Shot {
    pub(crate) raw: RawInput,
    pub(crate) size: [usize; 2],
    pub(crate) step: usize,
    /// Red, green, and blue, or nothing where only the size was asked for.
    pixels: Vec<u8>,
    pub(crate) mask: Mask,
}

impl Shot {
    fn grey(&self) -> Vec<u8> {
        let colours = self.pixels.as_chunks::<3>().0.iter();
        colours
            .map(|[r, g, b]| {
                (0.299 * f32::from(*r) + 0.587 * f32::from(*g) + 0.114 * f32::from(*b)).round()
                    as u8
            })
            .collect()
    }

    /// The focal length in the pixels of the shot, where metadata gives one.
    fn focal(&self) -> Option<f64> {
        self.raw
            .focal_length_px
            .map(|focal| focal / self.step as f64)
    }

    /// The camera of a stored pose.
    pub(crate) fn camera(&self, pose: &CameraPose) -> Camera {
        let share = 1.0 / self.step as f64;
        Camera {
            rotation: pose.rotation,
            translation: pose.translation,
            focal: pose.focal_length_px * share,
            centre: pose.principal_point.map(|part| part * share),
        }
    }
}

/// The sums of the numbers of each square of `step` pixels in an image of `CHANNELS` bytes a pixel. The image is read chunk by chunk and never held, since it may be much larger than what is worked on.
async fn summed<const CHANNELS: usize>(
    context: &dyn StageContext,
    image: ContentAddress,
    [width, height]: [usize; 2],
    step: usize,
    number: impl Fn(u8) -> u32,
) -> Result<Vec<u32>, StageError> {
    if context.size(image).await? != (width * height * CHANNELS) as u64 {
        return Err(wrong(
            "an image or its mask has another size than its entry",
        ));
    }
    let (across, down) = (width / step, height / step);
    let mut sums = vec![0; across * down * CHANNELS];
    let (mut at, mut index) = (0, 0);
    while let Some(chunk) = context.read_chunk(image, index).await? {
        for byte in chunk.iter() {
            let (pixel, channel) = (at / CHANNELS, at % CHANNELS);
            let (x, y) = (pixel % width / step, pixel / width / step);
            if x < across && y < down {
                sums[(y * across + x) * CHANNELS + channel] += number(*byte);
            }
            at += 1;
        }
        index += 1;
    }
    Ok(sums)
}

pub(crate) async fn shot(
    context: &dyn StageContext,
    image: ArtefactRef<RawInput>,
    mask: ArtefactRef<MaskArtefact>,
    longest: usize,
) -> Result<Shot, StageError> {
    let raw = read_artefact(context, image).await?;
    let mask = read_artefact(context, mask).await?;
    if mask.image != raw.image {
        return Err(wrong("a mask belongs to another image"));
    }
    let (width, height) = (raw.width as usize, raw.height as usize);
    let decoded = context.decode(raw.image).await?;
    let decoded = decoded.map_err(|reason| {
        StageError::Diagnosed(Diagnostic {
            stage: StageKind::Reconstruction,
            reason,
            subject: Some(raw.display_name.clone()),
        })
    })?;
    let step = width.max(height).div_ceil(longest);
    let size = [width / step, height / step];
    let from = [width, height];
    let colours = summed::<3>(context, decoded, from, step, u32::from).await?;
    let covered = |own: u8| u32::from(own >= 128);
    let covered = summed::<1>(context, mask.coverage.address, from, step, covered).await?;
    let count = (step * step) as u32;
    let small = colours.iter().map(|sum| ((sum + count / 2) / count) as u8);
    let small = small.collect();
    let inside = covered.iter().map(|sum| 2 * sum >= count).collect();
    Ok(Shot {
        raw,
        size,
        step,
        pixels: small,
        mask: Mask {
            width: size[0],
            height: size[1],
            inside,
        },
    })
}

async fn shots(
    context: &dyn StageContext,
    views: &ReconstructionViews,
    longest: usize,
) -> Result<Vec<Shot>, StageError> {
    if views.images.len() != views.masks.len() {
        return Err(wrong("there is not one mask for each image"));
    }
    let mut all = Vec::new();
    for (image, mask) in views.images.iter().zip(&views.masks) {
        all.push(shot(context, *image, *mask, longest).await?);
    }
    Ok(all)
}

/// The features and the matches of one set of photographs, which registration and the route after it share.
#[derive(Clone, Default)]
pub struct Kept(Rc<RefCell<Option<Rc<Found>>>>);

struct Found {
    images: Vec<ContentAddress>,
    features: Vec<Features>,
    matches: Vec<Matches>,
    registration: RefCell<Option<Registration>>,
}

impl Kept {
    /// The registration of these photographs, if it ran already.
    fn registration(&self, shots: &[Shot]) -> Option<Registration> {
        self.of(shots)?.registration.borrow().clone()
    }

    fn of(&self, shots: &[Shot]) -> Option<Rc<Found>> {
        let own = shots.iter().map(|shot| &shot.raw.image);
        let found = self.0.borrow().clone()?;
        own.eq(&found.images).then_some(found)
    }

    /// Keeps the registration of the photographs whose matches are kept.
    pub(crate) fn register(&self, registration: &Registration) {
        if let Some(found) = self.0.borrow().as_ref() {
            *found.registration.borrow_mut() = Some(registration.clone());
        }
    }

    fn keep(&self, own: &Matched, features: Vec<Features>) {
        *self.0.borrow_mut() = Some(Rc::new(Found {
            images: own.shots.iter().map(|shot| shot.raw.image).collect(),
            features,
            matches: own.matches.clone(),
            registration: RefCell::new(None),
        }));
    }
}

/// What both routes with several views start from.
pub(crate) struct Matched {
    pub(crate) shots: Vec<Shot>,
    pub(crate) views: Vec<View>,
    pub(crate) matches: Vec<Matches>,
    pub(crate) focal_error: Option<f64>,
    pub(crate) poses: Option<Vec<Option<Camera>>>,
    pub(crate) depths: Vec<SensorDepth>,
}

impl Matched {
    pub(crate) async fn new(
        context: &dyn StageContext,
        host: &dyn Host,
        given: &ReconstructionViews,
        kept: &Kept,
    ) -> Result<Self, StageError> {
        let work = StageWork(context);
        let side = working_side(context.configuration().memory_tier, given.images.len());
        let shots = shots(context, given, side).await?;
        let before = kept.of(&shots);
        let mut features: Vec<Features> = Vec::new();
        if let Some(before) = &before {
            features.clone_from(&before.features);
        }
        for shot in shots.iter().skip(features.len()) {
            let grey: Vec<f32> = shot
                .grey()
                .iter()
                .map(|byte| f32::from(*byte) / 255.0)
                .collect();
            let outline = Outline::new(&shot.mask, &work).map_err(failed)?;
            features.push(
                detect(&grey, shot.size[0], shot.size[1], FEATURES, &work)
                    .map_err(failed)?
                    .on(&outline),
            );
        }
        // One guessed focal length makes the whole set a guess.
        let known = shots.iter().all(|shot| shot.raw.focal_length_px.is_some());
        let view = |(shot, features): (&Shot, &Features)| View {
            size: shot.size.map(|side| side as u32),
            focal: shot
                .focal()
                .unwrap_or(1.2 * shot.size[0].max(shot.size[1]) as f64),
            centre: shot.size.map(|side| side as f64 / 2.0),
            features: features.places.clone(),
        };
        let views: Vec<View> = shots.iter().zip(&features).map(view).collect();
        let run = host.run(context);
        let mut matches = Vec::new();
        if let Some(before) = &before {
            matches.clone_from(&before.matches);
        }
        for one in 0..shots.len() {
            for two in one + 1..shots.len() {
                if before.is_some() {
                    continue;
                }
                let found = match_views(&run, [one, two], [&features[one], &features[two]]).await?;
                matches.extend(verify(&views, &found));
                finish_unit(&work).map_err(failed)?;
            }
        }
        let mut priors: Vec<(usize, DepthPrior)> = Vec::new();
        for prior in &given.priors {
            let prior = read_artefact(context, *prior).await?;
            let view = shots.iter().position(|shot| shot.raw.image == prior.image);
            priors.push((
                view.ok_or_else(|| wrong("a prior belongs to no accepted image"))?,
                prior,
            ));
        }
        let mut poses: Vec<Option<Camera>> = vec![None; shots.len()];
        // What calibration or registration settled takes the place of what a sensor reports, also for a view that it left out, since each has its own frame.
        if given.poses.is_none() {
            for (view, prior) in &priors {
                poses[*view] = prior.pose.as_ref().map(|pose| shots[*view].camera(pose));
            }
        }
        if let Some(stored) = given.poses {
            for pose in read_artefact(context, stored).await?.views {
                if let Some(view) = shots.iter().position(|shot| shot.raw.image == pose.image) {
                    poses[view] = Some(shots[view].camera(&pose));
                }
            }
        }
        let mut depths = Vec::new();
        for (view, prior) in &priors {
            depths.push(depth(context, *view, prior).await?);
        }
        let poses = poses.iter().any(Option::is_some).then_some(poses);
        let own = Self {
            shots,
            views,
            matches,
            focal_error: (!known).then_some(FOCAL_ERROR),
            poses,
            depths,
        };
        if before.is_none() {
            kept.keep(&own, features);
        }
        Ok(own)
    }

    pub(crate) fn masks(&self) -> Vec<Mask> {
        self.shots.iter().map(|shot| shot.mask.clone()).collect()
    }

    pub(crate) fn log_registration(&self, host: &dyn Host, cameras: &[Option<Camera>]) {
        let placed = cameras.iter().flatten().count();
        let all = cameras.len();
        host.log(&format!("registration placed {placed} of {all} views"));
    }

    /// Tells the user what became of the priors.
    fn report(&self, host: &dyn Host, verdicts: &[DepthVerdict]) -> Vec<String> {
        let mut told = Vec::new();
        let mut tell = |report: String| {
            host.tell(&report);
            told.push(report);
        };
        for (depth, verdict) in self.depths.iter().zip(verdicts) {
            let name = &self.shots[depth.view].raw.display_name;
            match verdict {
                DepthVerdict::Unchecked => tell(format!(
                    "The depth of {name} was not used, because nothing found in the photos could check it."
                )),
                DepthVerdict::Disagrees => tell(format!(
                    "The depth of {name} was not used, because it disagrees with the photos."
                )),
                DepthVerdict::Used { discarded: 0 } => {}
                DepthVerdict::Used { discarded } => tell(format!(
                    "{discarded} depth readings of {name} were not used, because no other photo's depth confirms them."
                )),
            }
        }
        told
    }
}

async fn depth(
    context: &dyn StageContext,
    view: usize,
    prior: &DepthPrior,
) -> Result<SensorDepth, StageError> {
    let [height, width] = prior.depth.shape[..] else {
        return Err(wrong("a depth image has no two sides"));
    };
    let bytes = read_all(context, prior.depth.address).await?;
    if prior.depth.element != ElementType::F32 || bytes.len() as u64 != width * height * 4 {
        return Err(wrong("a depth image has another size than its shape"));
    }
    let sound = |depth: f32| {
        if depth.is_finite() && depth > 0.0 {
            depth
        } else {
            0.0
        }
    };
    let depths = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| sound(f32::from_le_bytes(*word)))
        .collect();
    // Only the intrinsics are the sensor's. The pose is that of the view.
    let camera = Camera {
        rotation: crate::linear::IDENTITY,
        translation: [0.0; 3],
        focal: prior.focal_length_px,
        centre: [width as f64 / 2.0, height as f64 / 2.0],
    };
    Ok(SensorDepth {
        view,
        map: DepthMap {
            camera,
            width: width as usize,
            height: height as usize,
            depths,
        },
    })
}

/// Declares a model with its identity and routes.
macro_rules! model {
    ($name:ident, $id:literal, $route:ident) => {
        impl Component for $name {
            fn info(&self) -> ComponentInfo {
                info($id, ComponentKind::ReconstructionModel)
            }
        }

        impl ReconstructionModel for $name {
            fn routes(&self) -> &[Route] {
                &[Route::$route]
            }

            // Nothing here draws random numbers that a seed could change.
            fn reconstruct<'a>(
                &'a self,
                context: &'a dyn StageContext,
                views: &'a ReconstructionViews,
                _: u64,
            ) -> ComponentFuture<'a, ReconstructionOutput> {
                Box::pin(self.solve(context, views))
            }
        }
    };
}

/// The measured route.
#[derive(Clone)]
pub struct MeasuredModel {
    /// The thresholds.
    pub limits: ReconLimits,
    /// The host.
    pub host: Rc<dyn Host>,
    /// What registration found out before the route began.
    pub kept: Kept,
}

model!(MeasuredModel, "measured-reconstruction", Measured);

impl MeasuredModel {
    async fn solve(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<ReconstructionOutput, StageError> {
        let own = Matched::new(context, self.host.as_ref(), views, &self.kept).await?;
        let greys: Vec<Vec<u8>> = own.shots.iter().map(Shot::grey).collect();
        let set = DenseSet {
            views: &own.views,
            matches: &own.matches,
            focal_error: own.focal_error,
            greys: &greys,
            masks: &own.masks(),
            depths: &own.depths,
            support: self.limits.support,
            steps: STEPS,
            registration: self.kept.registration(&own.shots),
        };
        let found = set
            .reconstruct(&self.host.run(context), &StageWork(context))
            .await?;
        own.log_registration(self.host.as_ref(), &found.registration.cameras);
        let placed = own.shots.iter().zip(&found.registration.cameras);
        let placed = placed.filter(|(_, camera)| camera.is_some());
        for ((shot, _), [low, high]) in placed.zip(&found.ranges) {
            let name = &shot.raw.display_name;
            self.host
                .log(&format!("depth search of {name} from {low} to {high}"));
        }
        let notices = own.report(self.host.as_ref(), &found.depths);
        publish(
            context,
            Route::Measured,
            &found.field,
            &found.measured,
            notices,
        )
        .await
    }
}

/// Silhouette carving, for small sets.
#[derive(Clone)]
pub struct CarvingModel {
    /// The thresholds.
    pub limits: ReconLimits,
    /// The host.
    pub host: Rc<dyn Host>,
    /// What registration found out before the route began.
    pub kept: Kept,
}

model!(CarvingModel, "silhouette-carving", SparseView);

impl CarvingModel {
    async fn solve(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<ReconstructionOutput, StageError> {
        let own = Matched::new(context, self.host.as_ref(), views, &self.kept).await?;
        let set = SmallSet {
            views: &own.views,
            matches: &own.matches,
            masks: &own.masks(),
            focal_error: own.focal_error,
            poses: own.poses.as_deref(),
            depths: &own.depths,
            // The contract hands a model no verdict on a sensor's scale, so the readings are scaled to the poses.
            accepted_scale: None,
            eligibility: self.limits.eligibility,
            support: self.limits.support,
            steps: STEPS,
        };
        let found = set.reconstruct(&StageWork(context)).map_err(failed)?;
        if found.posing.source != PoseSource::Prior {
            own.log_registration(self.host.as_ref(), &found.posing.cameras);
        }
        if found.posing.source == PoseSource::PriorReplaced {
            self.host.tell("The camera poses that the sensor gave were not used, because they disagree with the photos.");
        }
        let mut notices = own.report(self.host.as_ref(), &found.depths);
        self.host.tell(FILLED);
        notices.push(FILLED.to_owned());
        publish(
            context,
            Route::SparseView,
            &found.field,
            &found.measured,
            notices,
        )
        .await
    }
}

/// Silhouette inflation, for one photo.
#[derive(Clone, Copy, Debug, Default)]
pub struct InflationModel;

model!(InflationModel, "silhouette-inflation", SingleImage);

impl InflationModel {
    async fn solve(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<ReconstructionOutput, StageError> {
        let side = working_side(context.configuration().memory_tier, views.images.len()) / 2;
        let shots = shots(context, views, side).await?;
        let [shot] = shots.as_slice() else {
            return Err(wrong("the route takes one image"));
        };
        let field = inflate(&shot.mask, STEPS, &StageWork(context)).map_err(failed)?;
        // Nothing of an invented thickness is measured.
        publish(context, Route::SingleImage, &field, &[], Vec::new()).await
    }
}

/// Photometric stereo, for a relief.
#[derive(Clone, Copy, Debug)]
pub struct ReliefModel {
    /// The thresholds.
    pub limits: ReconLimits,
}

model!(ReliefModel, "photometric-stereo", Relief);

impl ReliefModel {
    async fn solve(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<ReconstructionOutput, StageError> {
        let side = working_side(context.configuration().memory_tier, views.images.len()) / 2;
        let shots = shots(context, views, side).await?;
        let first = shots
            .first()
            .ok_or_else(|| wrong("the route takes at least one image"))?;
        if shots.iter().any(|shot| shot.size != first.size) {
            return Err(failed(ReconError::Unfit("Every photo of a relief has to be taken from one place with one camera, and these differ in size.".to_owned())));
        }
        let inside =
            (0..first.mask.inside.len()).map(|at| shots.iter().all(|shot| shot.mask.inside[at]));
        let [width, height] = first.size;
        let stack = Stack {
            width,
            height,
            mask: inside.collect(),
            photos: shots.iter().map(|shot| brightness(&shot.pixels)).collect(),
        };
        let offer = offer(&stack, &self.limits.relief, &StageWork(context)).map_err(failed)?;
        let mut offer = offer;
        let count = offer.shapes.len();
        // Without a choice the model passes no shape on and asks which of them is right.
        let choices = match views.choices {
            Some(choices) => read_artefact(context, choices).await?.relief_shape,
            None => None,
        };
        let chosen = choices.and_then(|chosen| {
            std::mem::take(&mut offer.shapes)
                .into_iter()
                .nth(chosen as usize)
        });
        let Some(shape) = chosen else {
            let asked = Diagnostic {
                stage: StageKind::Reconstruction,
                reason: offer.notice.to_owned(),
                subject: Some(format!("{count} shapes")),
            };
            let question = Question::ReliefShape {
                shapes: count as u32,
            };
            return Err(StageError::Question(question, asked));
        };
        let bytes: Vec<u8> = shape
            .normals
            .iter()
            .flat_map(|part| part.to_le_bytes())
            .collect();
        let normals = array(
            context,
            &bytes,
            ElementType::F32,
            vec![height as u64, width as u64, 3],
        )
        .await?;
        let map = write_artefact(
            context,
            &NormalMap {
                image: first.raw.image,
                normals,
            },
        )
        .await?;
        // The photos measure slopes and no places, so nothing passes the support test.
        let tags = ProvenanceTags {
            solid: map.address(),
            regions: Vec::new(),
        };
        let provenance = write_artefact(context, &tags).await?;
        let notices = vec![offer.notice.to_owned()];
        Ok(ReconstructionOutput {
            report: Some(report(context, Route::Relief, notices).await?),
            ..ReconstructionOutput::of(ReconstructedShape::Relief(map), provenance)
        })
    }
}
