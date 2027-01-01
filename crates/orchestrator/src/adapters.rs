//! The adapters between the published networks of the Phase 1 component table and the contracts of their slots (`A-030`): what each network wants its input to look like, and what its output means.
//!
//! The arithmetic of a network is that of its graph, which an [`InferenceRuntime`] computes. A component loads the weights that its job names, one model at a time.

use std::cell::RefCell;
use std::rc::Rc;

use core_contracts::artefact::ArtefactRef;
use core_contracts::choices::RouteReport;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, InferenceRuntime, ReconstructionModel,
    ReconstructionViews, Segmenter, SegmenterImage, Tensor, contract_version,
};
use core_contracts::names::{ComponentKind, ElementType, Route, StageKind};
use core_contracts::schema::{
    ArrayRef, Click, Diagnostic, Grid, Mask, OccupancyField, ProvenanceTags,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, StageContext, StageError, read_all, read_artefact,
    write_artefact,
};

use crate::governor::quality;
use crate::survey::Survey;

pub(crate) fn wrong(what: impl Into<String>) -> StageError {
    StageError::Artefact(what.into())
}

fn info(id: &str, kind: ComponentKind) -> ComponentInfo {
    ComponentInfo {
        id: id.to_owned(),
        contract: contract_version(kind),
    }
}

pub(crate) fn unfit(stage: StageKind, reason: &str) -> StageError {
    StageError::Diagnosed(Diagnostic {
        stage,
        reason: reason.to_owned(),
        subject: None,
    })
}

pub(crate) async fn array(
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

/// Loads one weight, runs it on each of `inputs` in turn, and releases it before it returns (`A-081`).
///
/// # Errors
/// Returns why the weight cannot be loaded or run, or what `take` returns.
pub async fn infer(
    runtime: &dyn InferenceRuntime,
    context: &dyn StageContext,
    weight: &str,
    mut each: impl FnMut(usize) -> Option<Vec<(&'static str, Tensor)>>,
    mut take: impl FnMut(usize, Vec<(String, Tensor)>) -> Result<(), StageError>,
) -> Result<(), StageError> {
    let lease = context.model_slot(weight)?;
    let model = runtime.load(context, weight, lease).await?;
    for turn in 0.. {
        let Some(inputs) = each(turn) else { break };
        take(turn, model.run(context, &inputs).await?)?;
    }
    Ok(())
}

/// Runs a weight once.
pub(crate) async fn infer_once(
    runtime: &dyn InferenceRuntime,
    context: &dyn StageContext,
    weight: &str,
    inputs: Vec<(&'static str, Tensor)>,
) -> Result<Vec<(String, Tensor)>, StageError> {
    let mut inputs = Some(inputs);
    let mut found = Vec::new();
    let each = |_| inputs.take();
    let take = |_, outputs| {
        found = outputs;
        Ok(())
    };
    infer(runtime, context, weight, each, take).await?;
    Ok(found)
}

/// Takes the output with this name.
///
/// # Errors
/// Returns that the network gave none.
pub fn output(outputs: &mut Vec<(String, Tensor)>, name: &str) -> Result<Tensor, StageError> {
    let place = outputs.iter().position(|(own, _)| own == name);
    let place = place.ok_or_else(|| wrong(format!("the network gave no {name}")))?;
    Ok(outputs.swap_remove(place).1)
}

/// The part of an image that is resampled, in pixels from its corner. It may reach beyond the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub(crate) corner: [f64; 2],
    pub(crate) size: [f64; 2],
}

/// For each of `count` places the numbers of a line of `length` that it is made of, by a triangle filter that widens where the line shrinks. What lies beyond the line counts with its weight and adds nothing.
fn taps(
    corner: f64,
    size: f64,
    length: usize,
    count: usize,
    clamp: bool,
) -> Vec<Vec<(usize, f32)>> {
    let step = size / count as f64;
    let reach = step.max(1.0);
    let place = |at: usize| {
        let middle = corner + (at as f64 + 0.5) * step;
        let first = (middle - reach).floor() as i64;
        let last = (middle + reach).ceil() as i64;
        let near = (first..last).filter_map(|index| {
            let far = (index as f64 + 0.5 - middle).abs() / reach;
            (far < 1.0).then_some((index, 1.0 - far))
        });
        let near: Vec<(i64, f64)> = near.collect();
        let inside = |index: i64| index >= 0 && index < length as i64;
        // Where an image is only resized, its border is no edge of anything, and the weights inside add up to 1.
        let counted = near.iter().filter(|(index, _)| !clamp || inside(*index));
        let total: f64 = counted.map(|(_, weight)| weight).sum();
        near.into_iter()
            .filter(|(index, _)| inside(*index))
            .map(|(index, weight)| (index as usize, (weight / total) as f32))
            .collect()
    };
    (0..count).map(place).collect()
}

/// Resamples the part `frame` of one channel of an image to `to`, width first.
fn resampled(
    channel: &[f32],
    from: [usize; 2],
    frame: Frame,
    to: [usize; 2],
    clamp: bool,
) -> Vec<f32> {
    let across = taps(frame.corner[0], frame.size[0], from[0], to[0], clamp);
    let down = taps(frame.corner[1], frame.size[1], from[1], to[1], clamp);
    let lines = channel.chunks_exact(from[0]);
    let lines: Vec<f32> = lines
        .flat_map(|line| {
            let sum = |taps: &Vec<(usize, f32)>| -> f32 {
                taps.iter().map(|(at, weight)| line[*at] * weight).sum()
            };
            across.iter().map(sum).collect::<Vec<_>>()
        })
        .collect();
    let mut result = vec![0.0; to[0] * to[1]];
    for (target, taps) in result.chunks_exact_mut(to[0]).zip(&down) {
        for (at, weight) in taps {
            let line = &lines[at * to[0]..(at + 1) * to[0]];
            for (target, number) in target.iter_mut().zip(line) {
                *target += number * weight;
            }
        }
    }
    result
}

const fn whole([width, height]: [usize; 2]) -> Frame {
    Frame {
        corner: [0.0; 2],
        size: [width as f64, height as f64],
    }
}

/// How a network wants its image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Its height and width.
    pub side: usize,
    /// What is taken from each channel, whose numbers run from 0 to 1.
    pub mean: [f32; 3],
    /// What each channel is divided by then.
    pub deviation: [f32; 3],
}

/// The mean and deviation that networks trained on ImageNet expect.
const IMAGENET: ([f32; 3], [f32; 3]) = ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);

/// The pixels of an image for a segmenter.
struct Picture {
    size: [usize; 2],
    pixels: Vec<u8>,
}

impl Picture {
    async fn read(context: &dyn StageContext, image: &SegmenterImage) -> Result<Self, StageError> {
        let pixels = read_all(context, image.pixels.address).await?;
        let [height, width, 3] = image.pixels.shape[..] else {
            return Err(wrong("the pixels have no three channels"));
        };
        if image.pixels.element != ElementType::U8 || pixels.len() as u64 != width * height * 3 {
            return Err(wrong("the pixels have another size than their shape"));
        }
        Ok(Self {
            size: [width as usize, height as usize],
            pixels,
        })
    }

    /// The image as a network wants it.
    fn seen(&self, look: &Look) -> Tensor {
        let mut values = Vec::with_capacity(look.side * look.side * 3);
        for channel in 0..3 {
            let numbers = self.pixels.iter().skip(channel).step_by(3);
            let numbers: Vec<f32> = numbers.map(|own| f32::from(*own) / 255.0).collect();
            let small = resampled(&numbers, self.size, whole(self.size), [look.side; 2], true);
            let (mean, deviation) = (look.mean[channel], look.deviation[channel]);
            values.extend(small.into_iter().map(|own| (own - mean) / deviation));
        }
        let side = look.side as u64;
        Tensor {
            shape: vec![1, 3, side, side],
            values,
        }
    }

    /// Stores the mask of the pixels at which a map, resized to the image, is above `threshold`.
    async fn mask(
        &self,
        context: &dyn StageContext,
        image: &SegmenterImage,
        map: &[f32],
        side: usize,
        threshold: f32,
    ) -> Result<ArtefactRef<Mask>, StageError> {
        if map.len() != side * side {
            return Err(wrong("the network gave a mask of another size"));
        }
        let large = resampled(map, [side; 2], whole([side; 2]), self.size, true);
        let coverage: Vec<u8> = large
            .iter()
            .map(|own| if *own > threshold { 255 } else { 0 })
            .collect();
        let raw = read_artefact(context, image.image).await?;
        let shape = vec![self.size[1] as u64, self.size[0] as u64];
        let coverage = array(context, &coverage, ElementType::U8, shape).await?;
        let mask = Mask {
            image: raw.image,
            coverage,
        };
        write_artefact(context, &mask).await
    }
}

/// The weights of a component that has this many.
///
/// # Errors
/// Returns that the job names another number of them.
pub fn weights<const COUNT: usize>(
    context: &dyn StageContext,
) -> Result<[String; COUNT], StageError> {
    let named = context.weights();
    let count = named.len();
    named
        .try_into()
        .map_err(|_| wrong(format!("the component has {COUNT} weights, not {count}")))
}

/// A network that masks an image without clicks.
pub struct MaskingModel {
    id: &'static str,
    look: Look,
    input: &'static str,
    output: &'static str,
    runtime: Rc<dyn InferenceRuntime>,
}

impl MaskingModel {
    /// `ormbg`, which takes the channels as they are.
    #[must_use]
    pub fn ormbg(runtime: Rc<dyn InferenceRuntime>) -> Self {
        Self {
            id: "ormbg",
            look: Look {
                side: 1024,
                mean: [0.0; 3],
                deviation: [1.0; 3],
            },
            input: "pixel_values",
            output: "alphas",
            runtime,
        }
    }

    /// `BiRefNet_lite`.
    #[must_use]
    pub fn birefnet_lite(runtime: Rc<dyn InferenceRuntime>) -> Self {
        Self {
            id: "birefnet-lite",
            look: Look {
                side: 1024,
                mean: IMAGENET.0,
                deviation: IMAGENET.1,
            },
            input: "input_image",
            output: "output_image",
            runtime,
        }
    }
}

impl MaskingModel {
    /// The same network on images of another side, as a synthetic one with its operators takes them.
    #[must_use]
    pub const fn at(mut self, side: usize) -> Self {
        self.look.side = side;
        self
    }
}

impl Component for MaskingModel {
    fn info(&self) -> ComponentInfo {
        info(self.id, ComponentKind::Segmenter)
    }
}

impl Segmenter for MaskingModel {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        _: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async move {
            let [weight] = weights(context)?;
            let picture = Picture::read(context, image).await?;
            let inputs = vec![(self.input, picture.seen(&self.look))];
            let runtime = self.runtime.as_ref();
            let mut outputs = infer_once(runtime, context, &weight, inputs).await?;
            let map = output(&mut outputs, self.output)?;
            // Both networks end in a logistic function, whose middle is one half.
            let side = self.look.side;
            picture.mask(context, image, &map.values, side, 0.5).await
        })
    }
}

/// The most clicks for which the converted decoder of `SAM 2.1 tiny` has steps.
pub const CLICKS_MAX: usize = 16;

/// `SAM 2.1 tiny`: an encoder that sees the image, and a decoder that sees the clicks.
pub struct ClickModel {
    runtime: Rc<dyn InferenceRuntime>,
    look: Look,
    /// The side of the masks that the decoder gives.
    masks: usize,
}

impl ClickModel {
    /// The model on a runtime.
    #[must_use]
    pub const fn new(runtime: Rc<dyn InferenceRuntime>) -> Self {
        Self {
            runtime,
            look: Look {
                side: 1024,
                mean: IMAGENET.0,
                deviation: IMAGENET.1,
            },
            masks: 256,
        }
    }

    /// The same networks on images of another side with masks of another one, as synthetic ones with their operators have them.
    #[must_use]
    pub const fn at(mut self, side: usize, masks: usize) -> Self {
        self.look.side = side;
        self.masks = masks;
        self
    }
}

impl Component for ClickModel {
    fn info(&self) -> ComponentInfo {
        info("sam2.1-tiny", ComponentKind::Segmenter)
    }
}

impl Segmenter for ClickModel {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async move {
            let [encoder, decoder] = weights(context)?;
            if clicks.is_empty() || clicks.len() > CLICKS_MAX {
                let reason = format!("Mark the object with 1 to {CLICKS_MAX} clicks.");
                return Err(unfit(StageKind::Ingestion, &reason));
            }
            let picture = Picture::read(context, image).await?;
            let inputs = vec![("pixel_values", picture.seen(&self.look))];
            let runtime = self.runtime.as_ref();
            let mut seen = infer_once(runtime, context, &encoder, inputs).await?;
            let count = clicks.len() as u64;
            // The network counts from the centre of the first pixel, and a click from its corner.
            let points = clicks.iter().flat_map(|click| {
                [0, 1].map(|axis| {
                    let share = click.point.position[axis] / picture.size[axis] as f64;
                    (share * self.look.side as f64 - 0.5) as f32
                })
            });
            let labels = clicks.iter().map(|click| f32::from(click.foreground));
            let mut inputs = vec![
                (
                    "input_points",
                    Tensor {
                        shape: vec![1, 1, count, 2],
                        values: points.collect(),
                    },
                ),
                (
                    "input_labels",
                    Tensor {
                        shape: vec![1, 1, count],
                        values: labels.collect(),
                    },
                ),
            ];
            for name in [
                "image_embeddings.0",
                "image_embeddings.1",
                "image_embeddings.2",
            ] {
                inputs.push((name, output(&mut seen, name)?));
            }
            let mut found = infer_once(runtime, context, &decoder, inputs).await?;
            let scores = output(&mut found, "iou_scores")?.values;
            let masks = output(&mut found, "pred_masks")?.values;
            // The network gives several masks and says how good it takes each to be. The first of equally good ones is taken.
            let better = |best: usize, own: usize| {
                if scores[own] > scores[best] {
                    own
                } else {
                    best
                }
            };
            let best = (0..scores.len()).reduce(better).unwrap_or(0);
            let area = self.masks * self.masks;
            let mask = masks.chunks_exact(area).nth(best);
            let mask = mask.ok_or_else(|| wrong("the network gave no mask"))?;
            picture.mask(context, image, mask, self.masks, 0.0).await
        })
    }
}

/// `TripoSR`: a network that turns a photograph into three planes of features, and one that turns the features of a place into a density.
pub struct TripoModel {
    runtime: Rc<dyn InferenceRuntime>,
    sizes: TripoSizes,
    surface_only: bool,
}

/// The sizes of what the two networks of `TripoSR` take and give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TripoSizes {
    /// The side of the image.
    pub side: usize,
    /// The channels, height, and width of a plane.
    pub plane: [usize; 3],
    /// The places for which the converted decoder computes the density at once.
    pub places: usize,
    /// The samples of the field along each axis, or `None` for the grid resolution of the attempt's quality tier (`A-003`).
    pub steps: Option<usize>,
}

impl TripoSizes {
    /// Those of the published networks.
    pub const PUBLISHED: Self = Self {
        side: 512,
        plane: [40, 64, 64],
        places: 8192,
        steps: None,
    };
}

/// The share of the image that the object fills.
const TRIPO_SHARE: f64 = 0.85;
/// The grey behind the object.
const TRIPO_GREY: f32 = 0.5;
/// Half the side of the cube in which the object lies.
const TRIPO_RADIUS: f64 = 0.87;
/// The density at the surface.
const TRIPO_DENSITY: f32 = 25.0;
/// The distance of the camera from the middle of the cube, and the tangent of half its angle of view, which is 40 degrees.
const TRIPO_CAMERA: (f64, f64) = (1.9, 0.363_970_234_266_202_4);

impl TripoModel {
    /// The model on a runtime.
    #[must_use]
    pub const fn new(runtime: Rc<dyn InferenceRuntime>) -> Self {
        Self {
            runtime,
            sizes: TripoSizes::PUBLISHED,
            surface_only: false,
        }
    }

    /// The same model, which computes the density only near the surface. The solid is the same but for loose parts less than two samples thick, and the samples elsewhere tell only on which side of the surface they lie.
    #[must_use]
    pub const fn surface_only(mut self) -> Self {
        self.surface_only = true;
        self
    }

    /// The same networks with other sizes, as synthetic ones with their operators have them.
    #[must_use]
    pub const fn at(mut self, sizes: TripoSizes) -> Self {
        self.sizes = sizes;
        self
    }
}

impl Component for TripoModel {
    fn info(&self) -> ComponentInfo {
        info("triposr", ComponentKind::ReconstructionModel)
    }
}

/// An object cut out of its photograph on grey, so that its longer side fills `share` of the image, as an image of one with colours from 0 to 1, or `None` where the mask is empty.
#[must_use]
pub fn cut_image(
    pixels: &[u8],
    inside: &[u8],
    size: [usize; 2],
    side: usize,
    share: f64,
) -> Option<Tensor> {
    cut_out(pixels, inside, size, side, share).map(|(image, _)| image)
}

/// The cut-out image, with the square of the photograph that it shows.
pub(crate) fn cut_out(
    pixels: &[u8],
    inside: &[u8],
    size: [usize; 2],
    side_seen: usize,
    share: f64,
) -> Option<(Tensor, Frame)> {
    let mut low = [usize::MAX; 2];
    let mut high = [0; 2];
    for at in (0..inside.len()).filter(|at| inside[*at] >= 128) {
        for (axis, place) in [at % size[0], at / size[0]].into_iter().enumerate() {
            low[axis] = low[axis].min(place);
            high[axis] = high[axis].max(place + 1);
        }
    }
    if high == [0; 2] {
        return None;
    }
    let sides = [0, 1].map(|axis| (high[axis] - low[axis]) as f64);
    let side = sides[0].max(sides[1]) / share;
    let frame = Frame {
        corner: [0, 1].map(|axis| (low[axis] + high[axis]) as f64 / 2.0 - side / 2.0),
        size: [side; 2],
    };
    let covered = |at: usize| f32::from(u8::from(inside[at] >= 128));
    let to = [side_seen; 2];
    let alpha: Vec<f32> = (0..inside.len()).map(covered).collect();
    let alpha = resampled(&alpha, size, frame, to, false);
    let mut values = Vec::with_capacity(side_seen * side_seen * 3);
    for channel in 0..3 {
        let own = (0..inside.len())
            .map(|at| f32::from(pixels[at * 3 + channel]) / 255.0 * covered(at))
            .collect::<Vec<_>>();
        let own = resampled(&own, size, frame, to, false);
        let mixed = own.iter().zip(&alpha);
        values.extend(mixed.map(|(own, alpha)| own + (1.0 - alpha) * TRIPO_GREY));
    }
    let side = side_seen as u64;
    let shape = vec![1, 3, side, side];
    Some((Tensor { shape, values }, frame))
}

/// The features of a place, whose coordinates run from -1 to 1, in one plane.
pub(crate) fn features(
    plane: &[f32],
    [height, width]: [usize; 2],
    [across, down]: [f64; 2],
    target: &mut Vec<f32>,
) {
    let place = |at: f64, side: usize| {
        let at = ((at + 1.0) * side as f64 - 1.0) / 2.0;
        let low = at.floor();
        (low as i64, (at - low) as f32)
    };
    let ((x, right), (y, below)) = (place(across, width), place(down, height));
    let corners = [
        (y, x, (1.0 - below) * (1.0 - right)),
        (y, x + 1, (1.0 - below) * right),
        (y + 1, x, below * (1.0 - right)),
        (y + 1, x + 1, below * right),
    ];
    for channel in plane.chunks_exact(height * width) {
        let part = |(y, x, weight): &(i64, i64, f32)| {
            let inside = (0..height as i64).contains(y) && (0..width as i64).contains(x);
            // What lies beyond the plane is 0.
            if inside {
                channel[*y as usize * width + *x as usize] * weight
            } else {
                0.0
            }
        };
        target.push(corners.iter().map(part).sum());
    }
}

/// The sample of the field at `at`, whose axes run to the right, down, and into the scene, in the network's own frame: towards the camera, to its right, and up.
fn towards_network(at: [usize; 3], steps: usize) -> [f64; 3] {
    let [right, down, into] = at.map(|index| 2.0 * index as f64 / (steps - 1) as f64 - 1.0);
    [-into, right, -down]
}

impl ReconstructionModel for TripoModel {
    fn routes(&self) -> &[Route] {
        &[Route::SingleImage]
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let TripoSizes {
                side,
                plane: [channels, height, width],
                places,
                ..
            } = self.sizes;
            let steps = self.steps(context);
            let [planes, decoder] = weights(context)?;
            let ([image], [mask]) = (views.images.as_slice(), views.masks.as_slice()) else {
                return Err(wrong("the route takes one image"));
            };
            let raw = read_artefact(context, *image).await?;
            let mask = read_artefact(context, *mask).await?;
            let decoded = context.decode(raw.image).await?;
            let decoded = decoded.map_err(|reason| unfit(StageKind::Reconstruction, &reason))?;
            let pixels = read_all(context, decoded).await?;
            let inside = read_all(context, mask.coverage.address).await?;
            let size = [raw.width as usize, raw.height as usize];
            if inside.len() != size[0] * size[1] || pixels.len() != inside.len() * 3 {
                return Err(wrong(
                    "an image or its mask has another size than its entry",
                ));
            }
            let empty = || unfit(StageKind::Reconstruction, "The photo's mask is empty.");
            let (seen, frame) =
                cut_out(&pixels, &inside, size, side, TRIPO_SHARE).ok_or_else(empty)?;
            drop((pixels, inside));
            let runtime = self.runtime.as_ref();
            let mut found = infer_once(runtime, context, &planes, vec![("image", seen)]).await?;
            let planes = output(&mut found, "triplane")?.values;
            let area = channels * height * width;
            if planes.len() != area * 3 {
                return Err(wrong("the network gave planes of another size"));
            }
            let survey = RefCell::new(match self.surface_only {
                true => Survey::new(steps, TRIPO_DENSITY, None),
                false => Survey::whole(steps),
            });
            let each = |_| {
                let mut survey = survey.borrow_mut();
                let asked = survey.next(places).to_vec();
                let last = *asked.last()?;
                let mut values = Vec::with_capacity(places * channels * 3);
                // A turn with fewer places than the network takes repeats its last one, whose further densities are left out.
                let padded = asked.into_iter().chain(std::iter::repeat(last));
                for sample in padded.take(places) {
                    let [x, y, z] = towards_network(survey.axes(sample), steps);
                    let pairs = [[x, y], [x, z], [y, z]];
                    for (plane, pair) in planes.chunks_exact(area).zip(pairs) {
                        features(plane, [height, width], pair, &mut values);
                    }
                }
                let shape = vec![places as u64, channels as u64 * 3];
                Some(vec![("features", Tensor { shape, values })])
            };
            let take = |_, mut outputs: Vec<(String, Tensor)>| {
                let densities = output(&mut outputs, "density")?.values;
                if densities.len() != places {
                    return Err(wrong("the network gave densities of other places"));
                }
                survey.borrow_mut().learn(&densities);
                Ok(())
            };
            infer(runtime, context, &decoder, each, take).await?;
            let survey = survey.into_inner();
            let occupancies: Vec<u8> = survey
                .finish()
                .flat_map(|density| (density / (density + TRIPO_DENSITY)).to_le_bytes())
                .collect();
            self.publish(context, &occupancies, steps, frame).await
        })
    }
}

impl TripoModel {
    /// The samples of the field along each axis in an attempt.
    fn steps(&self, context: &dyn StageContext) -> usize {
        let (resolution, _) = quality(context.configuration().quality_tier);
        self.sizes.steps.unwrap_or(resolution as usize)
    }

    /// Stores the field in the frame of the photograph, with one unit for each of its pixels and the middle of the object at a depth of zero, as every model for one photograph does.
    async fn publish(
        &self,
        context: &dyn StageContext,
        occupancies: &[u8],
        steps: usize,
        frame: Frame,
    ) -> Result<ReconstructionOutput, StageError> {
        let (distance, slope) = TRIPO_CAMERA;
        let unit = frame.size[0] / (2.0 * distance * slope);
        let radius = TRIPO_RADIUS * unit;
        let middle = [0, 1].map(|axis| frame.corner[axis] + frame.size[axis] / 2.0);
        let grid = Grid {
            origin: [middle[0] - radius, middle[1] - radius, -radius],
            spacing: 2.0 * radius / (steps - 1) as f64,
        };
        let shape = vec![steps as u64; 3];
        let occupancies = array(context, occupancies, ElementType::F32, shape).await?;
        let field = OccupancyField { grid, occupancies };
        let field = write_artefact(context, &field).await?;
        // Nothing of a generated shape is measured.
        let tags = ProvenanceTags {
            solid: field.address(),
            regions: Vec::new(),
        };
        let provenance = write_artefact(context, &tags).await?;
        let report = RouteReport {
            route: Some(Route::SingleImage),
            manual: false,
            components: Vec::new(),
            views: Vec::new(),
            notices: Vec::new(),
        };
        Ok(ReconstructionOutput {
            report: Some(write_artefact(context, &report).await?),
            ..ReconstructionOutput::of(ReconstructedShape::Occupancy(field), provenance)
        })
    }
}
