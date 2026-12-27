//! Which features of two views show the same place, computed by the kernel [`orchestrator::stereo::NEAREST`] on whichever backend is enabled.

use std::ops::Range;

use core_contracts::LocalFuture;
use core_contracts::stage::{StageContext, StageError};
use orchestrator::compute::{Layer, Network, Run};
use orchestrator::stereo::{DESCRIPTOR_BYTES, NEAREST_OUTPUTS, nearest_layer};

use crate::sift::Features;
use crate::tracks::Matches;

/// The share of the second nearest distance that the nearest may reach, the `ratioThreshold` of upstream.
const RATIO_MAX: f32 = 0.8;

/// The descriptors of one view against those of another, as the runner of kernels takes them.
struct Search {
    layers: [Layer; 1],
    candidates: Vec<u8>,
    queries: Vec<u8>,
}

impl Network for Search {
    fn layers(&self) -> &[Layer] {
        &self.layers
    }

    fn input(&self) -> &[u8] {
        &self.candidates
    }

    fn weights<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: usize,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let range = rows.start as usize * DESCRIPTOR_BYTES..rows.end as usize * DESCRIPTOR_BYTES;
        target.copy_from_slice(&self.queries[range]);
        Box::pin(std::future::ready(Ok(())))
    }
}

/// For each descriptor of `own` the nearest one of `others`, if it is clearly nearer than the second nearest.
async fn nearest(
    run: &Run<'_>,
    own: &Features,
    others: &Features,
) -> Result<Vec<Option<u32>>, StageError> {
    let search = Search {
        layers: [nearest_layer(
            own.places.len() as u32,
            others.places.len() as u32,
        )],
        candidates: others.descriptors.concat(),
        queries: own.descriptors.concat(),
    };
    let output = run.compute(&search).await?;
    let numbers = output
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| f32::from_le_bytes(*word));
    let numbers: Vec<f32> = numbers.collect();
    let (rows, _) = numbers.as_chunks::<{ NEAREST_OUTPUTS as usize }>();
    // The kernel gives squared distances.
    let clear = |row: &[f32; NEAREST_OUTPUTS as usize]| {
        (row[1] < RATIO_MAX * RATIO_MAX * row[2]).then_some(row[0] as u32)
    };
    Ok(rows.iter().map(clear).collect())
}

/// The matches of two views whose features are each other's nearest.
///
/// # Errors
/// Returns what [`Run::compute`] does.
pub async fn match_views(
    run: &Run<'_>,
    views: [usize; 2],
    features: [&Features; 2],
) -> Result<Matches, StageError> {
    let mut pairs = Vec::new();
    if features.iter().all(|own| !own.places.is_empty()) {
        let there = nearest(run, features[0], features[1]).await?;
        let back = nearest(run, features[1], features[0]).await?;
        for (own, other) in (0u32..).zip(&there) {
            if let Some(other) = other
                && back[*other as usize] == Some(own)
            {
                pairs.push([own, *other]);
            }
        }
    }
    Ok(Matches { views, pairs })
}
