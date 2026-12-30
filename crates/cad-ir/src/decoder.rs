//! The learned decoder of parts (`A-068`): a network that looks at up to four photographs, and one that gives the next token of a part, whose scores the grammar masks (`A-085`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::choices::{Placement, RouteReport, UserChoices};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, InferenceRuntime, ReconstructionModel,
    ReconstructionViews, Tensor, contract_version,
};
use core_contracts::ladder::Configuration;
use core_contracts::names::{ComponentKind, Route, StageKind, ViewStatus};
use core_contracts::schema::{
    CameraPose, CameraPoses, Diagnostic, FeatureOperation, ParametricRepresentation, ProvenanceTags,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, STAGE_CONTRACT, SolidificationInput,
    SolidificationOutput, SolidificationStage, StageContext, StageDeclaration, StageError,
    read_all, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use measured_recon::camera::Camera;
use measured_recon::linear::{Draws, IDENTITY, Matrix, Vector, add, apply, multiply, scale};
use measured_recon::placing::{self, Surface, place, quaternion};
use measured_recon::work::StageWork;
use orchestrator::adapters::{cut_image, infer, output, weights};
use solid_engine::mesh::Mesh;
use solid_engine::stage::SolidStage;

use crate::check::{Cause, Failure};
use crate::compile::{Extent, MeshCompiler, Proposer};
use crate::exact::moved;
use crate::grammar::{Decoding, Grammar, GrammarError};
use crate::parts::{ContourParts, Photo, compare, refused, used};
use crate::settings::CadLimits;

/// The share of an image that its object fills, as `training/photographs.py` cuts it out.
const SHARE: f64 = 1.0 / 1.05;
/// What hides a place that holds nothing.
const MASKED: f32 = -1e4;
/// The decoder's axes run to the right, up, and towards the camera, whose own run to the right, down, and into the scene.
const FACING: Matrix = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
/// An odd number whose multiples lie far apart: 2 to the power of 32, divided by the golden ratio.
const SPREAD: u32 = 0x9E37_79B9;
/// The axis of a decoded part along which the user gives its depth (`A-095`).
const DEPTH_AXIS: Vector = [0.0, 0.0, 1.0];
/// How far in front of an unposed camera the part is placed first, as a multiple of the focal length in pixels, so that one unit there is about one pixel.
const AWAY: f64 = 1.0;

/// The sizes of the two networks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderSizes {
    /// The side of an image.
    pub side: usize,
    /// The most views.
    pub views: usize,
    /// The places of the memory for each view.
    pub places: usize,
    /// The layers of the decoder.
    pub layers: usize,
    /// The numbers of a place.
    pub width: usize,
    /// The most tokens of a part, with its start and end.
    pub longest: usize,
}

impl DecoderSizes {
    /// Those of the mobile checkpoint.
    pub const MOBILE: Self = Self {
        side: 256,
        views: 4,
        places: 64,
        layers: 6,
        width: 384,
        longest: 384,
    };
    /// Those of the desktop checkpoint.
    pub const DESKTOP: Self = Self {
        layers: 8,
        width: 768,
        ..Self::MOBILE
    };
}

/// The decoder in the slot of parametric parts.
#[derive(Clone)]
pub struct DecoderModel {
    /// The identifier of the checkpoint.
    pub id: String,
    /// What runs the networks.
    pub runtime: Rc<dyn InferenceRuntime>,
    /// Their sizes.
    pub sizes: DecoderSizes,
    /// The tokens.
    pub grammar: Rc<Grammar>,
    /// The thresholds of compilation.
    pub limits: CadLimits,
    /// Reads the photographs and the user's depth, and compiles, as the route of Phase 1 does.
    pub parts: ContourParts,
}

/// What the first network left of the views, and what the second one keeps between tokens.
struct Memory {
    keys: Vec<f32>,
    values: Vec<f32>,
    unseen: Vec<f32>,
}

/// The second network while it tells a part.
struct Telling<'a> {
    decoding: Decoding<'a>,
    keys: Vec<f32>,
    values: Vec<f32>,
    before: Vec<f32>,
    last: usize,
    place: usize,
    failed: Option<StageError>,
}

fn wrong(what: impl Into<String>) -> StageError {
    StageError::Artefact(what.into())
}

fn lost(error: GrammarError) -> StageError {
    wrong(error.0)
}

/// A tensor with a single 1.
fn one_hot(length: usize, at: usize) -> Tensor {
    let mut values = vec![0.0; length];
    values[at] = 1.0;
    Tensor {
        shape: vec![1, length as u64],
        values,
    }
}

/// The part moved by a vector.
fn shifted(mut part: ParametricRepresentation, by: &Vector) -> ParametricRepresentation {
    for feature in &mut part.features {
        match &mut feature.operation {
            FeatureOperation::Extrusion { sketch, .. }
            | FeatureOperation::Revolution { sketch, .. } => {
                sketch.origin = add(&sketch.origin, by);
            }
            FeatureOperation::Fillet { edges, .. } | FeatureOperation::Chamfer { edges, .. } => {
                for edge in edges {
                    *edge = add(edge, by);
                }
            }
        }
    }
    part
}

/// A part in the frame of its cameras.
struct Settled {
    part: ParametricRepresentation,
    cameras: Vec<(ContentAddress, Camera)>,
}

impl DecoderModel {
    /// The memory of the views, in order.
    async fn memory(
        &self,
        context: &dyn StageContext,
        weight: &str,
        photos: &[&Photo],
    ) -> Result<Memory, StageError> {
        let sizes = self.sizes;
        let mut images = Vec::with_capacity(photos.len());
        for photo in photos {
            let decoded = context.decode(photo.raw.image).await?;
            let decoded = decoded.map_err(refused)?;
            let pixels = read_all(context, decoded).await?;
            if pixels.len() != photo.coverage.len() * 3 {
                return Err(wrong("an image has another size than its mask"));
            }
            let image = cut_image(&pixels, &photo.coverage, photo.size(), sizes.side, SHARE);
            images.push(image.ok_or_else(|| {
                refused(format!(
                    "Nothing is marked as the part in {}.",
                    photo.raw.display_name
                ))
            })?);
        }
        let row = sizes.places * sizes.width;
        let whole = sizes.layers * sizes.views * row;
        let mut memory = Memory {
            keys: vec![0.0; whole],
            values: vec![0.0; whole],
            unseen: vec![MASKED; sizes.views * sizes.places],
        };
        memory.unseen[..photos.len() * sizes.places].fill(0.0);
        let each = |view: usize| {
            let image = images.get(view)?.clone();
            Some(vec![("image", image), ("view", one_hot(sizes.views, view))])
        };
        let take = |view: usize, mut outputs: Vec<(String, Tensor)>| {
            for (name, target) in [("keys", &mut memory.keys), ("values", &mut memory.values)] {
                let found = output(&mut outputs, name)?.values;
                if found.len() != sizes.layers * row {
                    return Err(wrong("the network gave a memory of another size"));
                }
                for (layer, numbers) in found.chunks_exact(row).enumerate() {
                    let start = (layer * sizes.views + view) * row;
                    target[start..start + row].copy_from_slice(numbers);
                }
            }
            context.work_unit_done();
            Ok(())
        };
        infer(self.runtime.as_ref(), context, weight, each, take).await?;
        Ok(memory)
    }

    /// The part that the network tells: its likeliest token each time, or with draws a chance one.
    async fn told(
        &self,
        context: &dyn StageContext,
        weight: &str,
        memory: &Memory,
        draws: Option<Draws>,
    ) -> Result<ParametricRepresentation, StageError> {
        let sizes = self.sizes;
        let held = sizes.layers * sizes.longest * sizes.width;
        let start = self.grammar.word("start");
        let telling = RefCell::new(Telling {
            decoding: self.grammar.begin(),
            keys: vec![0.0; held],
            values: vec![0.0; held],
            before: vec![MASKED; sizes.longest],
            last: start.ok_or_else(|| wrong("the grammar has no start"))?,
            place: 0,
            failed: None,
        });
        let draws = RefCell::new(draws);
        let tensor = |shape: &[usize], values: &[f32]| Tensor {
            shape: shape.iter().map(|side| *side as u64).collect(),
            values: values.to_vec(),
        };
        let across = [sizes.layers, 1, sizes.views * sizes.places, sizes.width];
        let own = [sizes.layers, 1, sizes.longest, sizes.width];
        let each = |_: usize| {
            let now = telling.borrow();
            if now.decoding.is_done() || now.failed.is_some() {
                return None;
            }
            Some(vec![
                ("word", one_hot(self.grammar.vocabulary(), now.last)),
                ("place", one_hot(sizes.longest, now.place)),
                ("keys", tensor(&own, &now.keys)),
                ("values", tensor(&own, &now.values)),
                ("before", tensor(&[1, 1, 1, sizes.longest], &now.before)),
                ("cross_keys", tensor(&across, &memory.keys)),
                ("cross_values", tensor(&across, &memory.values)),
                (
                    "unseen",
                    tensor(&[1, 1, 1, memory.unseen.len()], &memory.unseen),
                ),
            ])
        };
        let take = |_: usize, mut outputs: Vec<(String, Tensor)>| {
            let mut now = telling.borrow_mut();
            let now = &mut *now;
            let scores = output(&mut outputs, "scores")?.values;
            for (name, target) in [("new_keys", &mut now.keys), ("new_values", &mut now.values)] {
                let found = output(&mut outputs, name)?.values;
                if found.len() != sizes.layers * sizes.width {
                    return Err(wrong("the network left a place of another size"));
                }
                for (layer, numbers) in found.chunks_exact(sizes.width).enumerate() {
                    let start = (layer * sizes.longest + now.place) * sizes.width;
                    target[start..start + sizes.width].copy_from_slice(numbers);
                }
            }
            now.before[now.place] = 0.0;
            let token = chosen(&now.decoding, &scores, draws.borrow_mut().as_mut());
            let token = token.ok_or_else(|| wrong("no token may follow"))?;
            now.decoding.take(token).map_err(lost)?;
            now.last = token;
            now.place += 1;
            context.work_unit_done();
            if now.decoding.counted() > self.limits.features_max {
                let reason = format!(
                    "the decoder told more than {} features",
                    self.limits.features_max
                );
                now.failed = Some(failed(Cause::TooManyFeatures, reason));
            } else if now.place + 1 >= sizes.longest && !now.decoding.is_done() {
                let reason = format!("the decoder told no end within {} tokens", sizes.longest);
                now.failed = Some(failed(Cause::Invalid, reason));
            }
            Ok(())
        };
        infer(self.runtime.as_ref(), context, weight, each, take).await?;
        let telling = telling.into_inner();
        match telling.failed {
            Some(error) => Err(error),
            None => Ok(telling.decoding.part()),
        }
    }

    /// Puts a part into the frame of the poses where these fix its place, and otherwise the camera into the frame of the part, whose size then follows from the depth that the user gave along its third axis (`A-095`).
    fn settled(
        &self,
        context: &dyn StageContext,
        photos: &[Photo],
        primary: usize,
        part: &ParametricRepresentation,
        mesh: &Mesh,
        depth: Option<f64>,
    ) -> Result<Settled, StageError> {
        let photo = &photos[primary];
        let turned: Vec<Vector> = mesh
            .positions
            .iter()
            .map(|corner| apply(&FACING, corner))
            .collect();
        let surface = Surface {
            corners: &turned,
            faces: &mesh.triangles,
        };
        let search = |camera: &Camera, away: f64| {
            let found = place(surface, camera, &photo.mask(), away, &StageWork(context));
            found.map_err(|error| refused(error.to_string()))
        };
        let unfit = || refused("The decoded part has no size.");
        let Some(depth) = depth else {
            let (Some(camera), Some(middle)) = (photo.camera, self.parts.middle(photos)) else {
                return Err(wrong("the part has neither a depth nor a place"));
            };
            let (placement, _) = search(&camera, camera.place(&middle)[2])?;
            let turn = multiply(&matrix(&placement), &FACING);
            let own = moved(part, quaternion(&turn), placement.scale).ok_or_else(unfit)?;
            let cameras = photos
                .iter()
                .filter_map(|photo| Some((photo.raw.image, photo.camera?)));
            return Ok(Settled {
                part: shifted(own, &placement.translation),
                cameras: cameras.collect(),
            });
        };
        let bounds = mesh.bounds().ok_or_else(unfit)?;
        let factor = depth / (bounds[1][2] - bounds[0][2]);
        let own = moved(part, [1.0, 0.0, 0.0, 0.0], factor).ok_or_else(unfit)?;
        let camera = Camera {
            rotation: IDENTITY,
            translation: [0.0; 3],
            focal: photo.focal(),
            centre: photo.centre(),
        };
        let (placement, _) = search(&camera, AWAY * photo.focal())?;
        // The camera sees the same if the part and its distance grow together.
        let seen = Camera {
            rotation: multiply(&matrix(&placement), &FACING),
            translation: scale(&placement.translation, factor / placement.scale),
            ..camera
        };
        Ok(Settled {
            part: own,
            cameras: vec![(photo.raw.image, seen)],
        })
    }

    /// The dimension that the part must have: the user's depth along its third axis, unless cameras that look from crossing directions fix its size.
    async fn extent(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<Option<Extent>, StageError> {
        let Some(choices) = views.choices else {
            return Ok(None);
        };
        let choices = read_artefact(context, choices).await?;
        let Some(length) = choices.extrusion_depth else {
            return Ok(None);
        };
        let photos = ContourParts::photos(context, views, &choices).await?;
        Ok(self.parts.middle(&photos).is_none().then_some(Extent {
            direction: DEPTH_AXIS,
            length,
            error_max: self.parts.limits.scale_error,
        }))
    }

    /// Decodes a part from the views. The first decode takes the likeliest tokens, and every later one draws them.
    async fn make(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        attempt: u32,
    ) -> Result<(ParametricRepresentation, ReconstructionOutput), StageError> {
        let [eye, step] = weights(context)?;
        let choices = match views.choices {
            Some(choices) => read_artefact(context, choices).await?,
            None => UserChoices::default(),
        };
        let photos = ContourParts::photos(context, views, &choices).await?;
        let primary = ContourParts::primary(&photos)?;
        let posed = photos[primary].camera.is_some() && self.parts.middle(&photos).is_some();
        let mut notices = Vec::new();
        let depth = if posed {
            None
        } else {
            let asked = self
                .parts
                .depth(context, views, &choices, &DEPTH_AXIS, &mut notices);
            Some(asked.await?.0)
        };
        let rest = (0..photos.len()).filter(|at| *at != primary);
        let order: Vec<usize> = std::iter::once(primary).chain(rest).collect();
        let (seen, left) = order.split_at(order.len().min(self.sizes.views));
        let looked: Vec<&Photo> = seen.iter().map(|at| &photos[*at]).collect();
        let memory = self.memory(context, &eye, &looked).await?;
        // Neighbouring seeds would begin with much the same draws.
        let draws = (attempt > 0).then(|| Draws::new(attempt.wrapping_mul(SPREAD)));
        let part = self.told(context, &step, &memory, draws).await?;
        let mut uses: Vec<_> = looked
            .iter()
            .map(|photo| used(photo, ViewStatus::Conditioned, None))
            .collect();
        uses.extend(left.iter().map(|at| {
            let reason = format!("The part was decoded from {} other photos.", looked.len());
            used(&photos[*at], ViewStatus::Unused, Some(reason))
        }));
        // A part without a solid keeps the decoder's own frame, and its compilation says what is wrong.
        let settled = match self.parts.built(context, &part).await? {
            Ok(mesh) => {
                let settled = self.settled(context, &photos, primary, &part, &mesh, depth)?;
                if posed {
                    let placed = self.parts.built(context, &settled.part).await?;
                    for (own, photo) in uses.iter_mut().zip(&looked) {
                        let (Ok(mesh), Some(camera)) = (&placed, &photo.camera) else {
                            continue;
                        };
                        own.diagnostic =
                            compare(mesh, camera, photo).mismatch(&self.parts.limits.route);
                    }
                }
                settled
            }
            Err(_) => Settled {
                part,
                cameras: Vec::new(),
            },
        };
        let stored = write_artefact(context, &settled.part).await?;
        // A network made every surface, whatever the photographs show of it (`A-040`).
        let tags = ProvenanceTags {
            solid: stored.address(),
            regions: Vec::new(),
        };
        let report = RouteReport {
            route: None,
            manual: false,
            components: Vec::new(),
            views: uses,
            notices,
        };
        let poses = (!settled.cameras.is_empty()).then(|| poses(&photos, &settled.cameras));
        let poses = match poses {
            Some(poses) => Some(write_artefact(context, &poses).await?),
            None => None,
        };
        let provenance = write_artefact(context, &tags).await?;
        let output = ReconstructionOutput {
            poses,
            report: Some(write_artefact(context, &report).await?),
            ..ReconstructionOutput::of(ReconstructedShape::Parametric(stored), provenance)
        };
        Ok((settled.part, output))
    }
}

fn poses(photos: &[Photo], cameras: &[(ContentAddress, Camera)]) -> CameraPoses {
    let images = photos.iter().map(|photo| photo.raw.image);
    CameraPoses {
        unregistered: images
            .filter(|image| !cameras.iter().any(|(own, _)| own == image))
            .collect(),
        views: cameras
            .iter()
            .map(|(image, camera)| CameraPose {
                image: *image,
                rotation: camera.rotation,
                translation: camera.translation,
                focal_length_px: camera.focal,
                principal_point: camera.centre,
                reprojection_error_px: None,
            })
            .collect(),
    }
}

fn failed(cause: Cause, reason: String) -> StageError {
    StageError::Diagnosed(Failure::whole(cause, reason).diagnostic(StageKind::Reconstruction, None))
}

/// The rotation of a placement as a matrix.
fn matrix(placement: &Placement) -> Matrix {
    let turn = Placement {
        scale: 1.0,
        translation: [0.0; 3],
        ..*placement
    };
    let columns = IDENTITY.map(|axis| placing::moved(&turn, &axis));
    std::array::from_fn(|row| columns.map(|column| column[row]))
}

/// The token that comes next: the likeliest that may stand there, or one drawn by how likely each is.
fn chosen(decoding: &Decoding<'_>, scores: &[f32], draws: Option<&mut Draws>) -> Option<usize> {
    let open: Vec<(usize, f64)> = scores
        .iter()
        .enumerate()
        .filter(|(token, _)| decoding.allows(*token))
        .map(|(token, score)| (token, f64::from(*score)))
        .collect();
    let most = open.iter().copied().reduce(|best, own| {
        if own.1.total_cmp(&best.1).is_gt() {
            own
        } else {
            best
        }
    })?;
    let Some(draws) = draws else {
        return Some(most.0);
    };
    let share = |score: f64| (score - most.1).exp();
    let total: f64 = open.iter().map(|(_, score)| share(*score)).sum();
    let mut left = draws.share() * total;
    for (token, score) in &open {
        left -= share(*score);
        if left <= 0.0 {
            return Some(*token);
        }
    }
    Some(most.0)
}

impl Component for DecoderModel {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.clone(),
            contract: contract_version(ComponentKind::ReconstructionModel),
        }
    }
}

impl ReconstructionModel for DecoderModel {
    fn routes(&self) -> &[Route] {
        &[]
    }

    // The first decode takes the likeliest tokens, so a seed changes nothing.
    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move { Ok(self.make(context, views, 0).await?.1) })
    }
}

/// Answers a failed compilation with another decode of the same views (`A-115`).
pub struct Redecoder {
    /// The decoder that told the failed part.
    pub model: DecoderModel,
    /// What it saw.
    pub views: ReconstructionViews,
    /// The decodes so far, the first one left out.
    pub attempts: Cell<u32>,
}

impl Proposer for Redecoder {
    fn repair<'a>(
        &'a self,
        context: &'a dyn StageContext,
        _: &'a ParametricRepresentation,
        _: &'a Diagnostic,
    ) -> ComponentFuture<'a, Option<ParametricRepresentation>> {
        Box::pin(async move {
            self.attempts.set(self.attempts.get() + 1);
            let made = self
                .model
                .make(context, &self.views, self.attempts.get())
                .await;
            match made {
                Ok((part, _)) => Ok(Some(part)),
                Err(StageError::Diagnosed(_)) => Ok(None),
                Err(error) => Err(error),
            }
        })
    }
}

/// The fourth stage of a build with a decoder. Where the job names the decoder for this stage too, a part that does not compile is decoded again from the photographs that the stage gets.
#[derive(Clone)]
pub struct DecodedStage {
    /// The stage for every other shape.
    pub stage: SolidStage,
    /// The compiler of the parts.
    pub compiler: MeshCompiler,
    /// The decoder.
    pub model: DecoderModel,
}

impl SolidificationStage for DecodedStage {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, input: &SolidificationInput, own: &Configuration) -> StageDeclaration {
        self.stage.declare(input, own)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
    ) -> LocalFuture<'a, Result<SolidificationOutput, StageError>> {
        if context.component() != Some(self.model.id.as_str()) {
            return self.stage.run(context, input);
        }
        let views = ReconstructionViews {
            images: input.images.clone(),
            masks: input.masks.clone(),
            poses: input.poses,
            priors: Vec::new(),
            choices: input.choices,
            calibration: Some(input.calibration),
        };
        Box::pin(async move {
            let compiler = MeshCompiler {
                extent: self.model.extent(context, &views).await?,
                proposer: Some(Rc::new(Redecoder {
                    model: self.model.clone(),
                    views,
                    attempts: Cell::new(0),
                })),
                ..self.compiler.clone()
            };
            let stage = SolidStage {
                compiler: Some(Rc::new(compiler)),
                ..self.stage.clone()
            };
            stage.run(context, input).await
        })
    }
}
