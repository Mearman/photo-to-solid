//! The learned generator for small photo sets (`A-031`): one network turns each photograph into a memory, one paints three planes from the memory of up to four, and one gives for places in them how surely they are inside.

use std::rc::Rc;

use core_contracts::choices::RouteReport;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, InferenceRuntime, ReconstructionModel,
    ReconstructionViews, Tensor, contract_version,
};
use core_contracts::names::{ComponentKind, ElementType, Route, StageKind};
use core_contracts::schema::{Grid, OccupancyField, ProvenanceTags};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, StageContext, StageError, read_all, read_artefact,
    write_artefact,
};

use crate::adapters::{array, cut_out, features, infer, infer_once, output, unfit, weights, wrong};
use crate::governor::quality;

/// The share of an image that its object fills, as `training/render_parts.py` frames it.
const SHARE: f64 = 1.0 / 1.05;
/// Half the side of the field's cube, as a multiple of half the side of the cut-out square.
const REACH: f64 = 1.6;
/// What hides the memory of an absent view.
const MASKED: f32 = -1e4;

/// The sizes of the three networks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratorSizes {
    /// The side of an image.
    pub side: usize,
    /// The most views.
    pub views: usize,
    /// The places of the memory for each view.
    pub places: usize,
    /// The numbers of a place.
    pub width: usize,
    /// The channels, height, and width of a plane.
    pub plane: [usize; 3],
    /// The places of the field that the last network takes at once.
    pub samples: usize,
    /// The samples of the field along each axis, or `None` for the grid resolution of the attempt's quality tier (`A-003`).
    pub steps: Option<usize>,
}

impl GeneratorSizes {
    /// Those of the mobile checkpoint.
    pub const MOBILE: Self = Self {
        side: 256,
        views: 4,
        places: 64,
        width: 384,
        plane: [32, 64, 64],
        samples: 8192,
        steps: None,
    };
    /// Those of the desktop checkpoint.
    pub const DESKTOP: Self = Self {
        width: 768,
        ..Self::MOBILE
    };
}

/// The generator in the slot of small photo sets.
#[derive(Clone)]
pub struct GeneratorModel {
    /// The identifier of the checkpoint.
    pub id: String,
    /// What runs the networks.
    pub runtime: Rc<dyn InferenceRuntime>,
    /// Their sizes.
    pub sizes: GeneratorSizes,
}

impl Component for GeneratorModel {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.clone(),
            contract: contract_version(ComponentKind::ReconstructionModel),
        }
    }
}

impl GeneratorModel {
    /// The images of the views and the grid of the field in the frame of the first photograph, with one unit for each of its pixels and the middle of the object at a depth of zero.
    async fn seen(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        steps: usize,
    ) -> Result<(Vec<Tensor>, Grid), StageError> {
        let (mut images, mut grid) = (Vec::new(), None);
        for (image, mask) in views.images.iter().zip(&views.masks).take(self.sizes.views) {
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
            let empty = || unfit(StageKind::Reconstruction, "A photo's mask is empty.");
            let (seen, frame) =
                cut_out(&pixels, &inside, size, self.sizes.side, SHARE).ok_or_else(empty)?;
            grid.get_or_insert_with(|| {
                let half = frame.size[0] / 2.0 * REACH;
                let middle = [0, 1].map(|axis| frame.corner[axis] + frame.size[axis] / 2.0);
                Grid {
                    origin: [middle[0] - half, middle[1] - half, -half],
                    spacing: 2.0 * half / (steps - 1) as f64,
                }
            });
            images.push(seen);
        }
        let grid = grid.ok_or_else(|| wrong("the route takes at least one image"))?;
        Ok((images, grid))
    }

    async fn made(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<ReconstructionOutput, StageError> {
        let sizes = self.sizes;
        let [channels, height, width] = sizes.plane;
        let (resolution, _) = quality(context.configuration().quality_tier);
        let steps = sizes.steps.unwrap_or(resolution as usize);
        let [eye, painter, decoder] = weights(context)?;
        let runtime = self.runtime.as_ref();
        let (images, grid) = self.seen(context, views, steps).await?;
        let row = sizes.places * sizes.width;
        let mut memory = vec![0.0; sizes.views * row];
        let mut unseen = vec![MASKED; sizes.views * sizes.places];
        unseen[..images.len() * sizes.places].fill(0.0);
        let each = |view: usize| {
            let mut mark = vec![0.0; sizes.views];
            let image = images.get(view)?.clone();
            mark[view] = 1.0;
            let view = Tensor {
                shape: vec![1, sizes.views as u64],
                values: mark,
            };
            Some(vec![("image", image), ("view", view)])
        };
        let take = |view: usize, mut outputs: Vec<(String, Tensor)>| {
            let found = output(&mut outputs, "memory")?.values;
            if found.len() != row {
                return Err(wrong("the network gave a memory of another size"));
            }
            memory[view * row..(view + 1) * row].copy_from_slice(&found);
            context.work_unit_done();
            Ok(())
        };
        infer(runtime, context, &eye, each, take).await?;
        let places = (sizes.views * sizes.places) as u64;
        let inputs = vec![
            (
                "memory",
                Tensor {
                    shape: vec![1, places, sizes.width as u64],
                    values: memory,
                },
            ),
            (
                "unseen",
                Tensor {
                    shape: vec![1, 1, 1, places],
                    values: unseen,
                },
            ),
        ];
        let mut found = infer_once(runtime, context, &painter, inputs).await?;
        let planes = output(&mut found, "planes")?.values;
        let area = channels * height * width;
        if planes.len() != area * 3 {
            return Err(wrong("the network gave planes of another size"));
        }
        context.work_unit_done();
        let count = steps * steps * steps;
        let along = |at: usize| 2.0 * at as f64 / (steps - 1) as f64 - 1.0;
        let axes = |sample: usize| {
            [
                sample % steps,
                sample / steps % steps,
                sample / (steps * steps),
            ]
        };
        let each = |turn: usize| {
            let first = turn * sizes.samples;
            if first >= count {
                return None;
            }
            let mut values = Vec::with_capacity(sizes.samples * channels * 3);
            for sample in first..first + sizes.samples {
                // The last turn repeats the last place, whose further values are left out.
                let [x, y, z] = axes(sample.min(count - 1)).map(along);
                let pairs = [[x, y], [x, z], [y, z]];
                for (plane, pair) in planes.chunks_exact(area).zip(pairs) {
                    features(plane, [height, width], pair, &mut values);
                }
            }
            let shape = vec![sizes.samples as u64, channels as u64 * 3];
            Some(vec![("features", Tensor { shape, values })])
        };
        let mut occupancies: Vec<u8> = Vec::with_capacity(count * 4);
        let take = |_: usize, mut outputs: Vec<(String, Tensor)>| {
            let scores = output(&mut outputs, "score")?.values;
            let done = occupancies.len() / 4;
            for (at, score) in scores.iter().take(count - done).enumerate() {
                // The field is closed: nothing reaches the border of its cube.
                let border = axes(done + at).iter().any(|at| [0, steps - 1].contains(at));
                let occupancy = if border {
                    0.0
                } else {
                    1.0 / (1.0 + (-score).exp())
                };
                occupancies.extend(occupancy.to_le_bytes());
            }
            context.work_unit_done();
            Ok(())
        };
        infer(runtime, context, &decoder, each, take).await?;
        let shape = vec![steps as u64; 3];
        let occupancies = array(context, &occupancies, ElementType::F32, shape).await?;
        let field = write_artefact(context, &OccupancyField { grid, occupancies }).await?;
        // Nothing of a generated shape is measured, even where a photograph shows it (`A-040`).
        let tags = ProvenanceTags {
            solid: field.address(),
            regions: Vec::new(),
        };
        let provenance = write_artefact(context, &tags).await?;
        let report = RouteReport {
            route: Some(Route::SparseView),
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

impl ReconstructionModel for GeneratorModel {
    fn routes(&self) -> &[Route] {
        &[Route::SparseView]
    }

    // Nothing here draws random numbers that a seed could change.
    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(self.made(context, views))
    }
}
