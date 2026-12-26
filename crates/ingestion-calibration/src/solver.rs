//! The default calibration solver.

use std::collections::BTreeMap;

use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::{
    CalibrationEvidence, CalibrationSolver, Component, ComponentFuture, ComponentInfo,
    contract_version,
};
use core_contracts::names::{ComponentKind, ElementType};
use core_contracts::schema::{
    ArrayRef, CalibrationResult, CalibrationSignal, DepthPrior, Mask, RawInput, SignalDecision,
    SignalReading, SignalVerdict,
};
use core_contracts::stage::{StageContext, StageError, read_all, read_artefact, write_artefact};

use crate::conditions::AcceptedConditions;
use crate::geometry::Shape;
use crate::masking::Rows;
use crate::priors::{Coverage, DepthView, depth};
use crate::settings::Settings;
use crate::signals::{Rules, Scene, TargetView, measurement, refused, target};
use crate::support::QualifiedSensors;

/// The default solver.
#[derive(Clone, Debug)]
pub struct DefaultSolver {
    /// The thresholds.
    pub settings: Settings,
    /// The accepted capture conditions.
    pub conditions: AcceptedConditions,
    /// The depth sensors whose records count in this build.
    pub sensors: QualifiedSensors,
}

/// The identifier of [`DefaultSolver`].
pub const DEFAULT: &str = "signals";

/// One physical target: its family, its identifier, and its declared side as bits, so that it can be compared.
pub(crate) type TargetKey = (String, u32, u64);

/// Gathers every photograph of each target.
pub(crate) fn targets(signals: &[CalibrationSignal]) -> BTreeMap<TargetKey, Vec<TargetView>> {
    let mut found: BTreeMap<TargetKey, Vec<TargetView>> = BTreeMap::new();
    for signal in signals {
        if let SignalReading::Target {
            family,
            identifier,
            side_millimetres,
            corners,
            contrast,
            ..
        } = &signal.reading
        {
            let key = (family.clone(), *identifier, side_millimetres.to_bits());
            found.entry(key).or_default().push(TargetView {
                image: corners[0].image,
                corners: corners.each_ref().map(|corner| corner.position),
                contrast: *contrast,
            });
        }
    }
    found
}

/// The size of a two-dimensional array, if it has one that this machine can address.
fn plane(array: &ArrayRef, element: ElementType) -> Result<[usize; 2], StageError> {
    let shape = match array.shape[..] {
        [height, width] if array.element == element => {
            (usize::try_from(height), usize::try_from(width))
        }
        _ => {
            return Err(StageError::Artefact(format!(
                "{} is no plane of {element}",
                array.address
            )));
        }
    };
    match shape {
        (Ok(height), Ok(width)) if height.checked_mul(width).is_some() => Ok([height, width]),
        _ => Err(StageError::Artefact(format!(
            "{} is too large",
            array.address
        ))),
    }
}

/// Reads a mask at the size of a depth image. A reading lies on the object only if every pixel of the photograph that it covers does.
async fn coverage(
    context: &dyn StageContext,
    mask: &Mask,
    [height, width]: [usize; 2],
) -> Result<Coverage, StageError> {
    let [rows, columns] = plane(&mask.coverage, ElementType::U8)?;
    let mut inside = vec![height > 0 && width > 0 && rows > 0 && columns > 0; height * width];
    let mut lines = Rows::new(context, mask.coverage.address);
    for row in 0..rows {
        let line = lines.take(columns).await?;
        for column in 0..columns {
            if line[column] == 0 && !inside.is_empty() {
                inside[row * height / rows * width + column * width / columns] = false;
            }
        }
    }
    Ok(Coverage {
        width,
        height,
        inside,
    })
}

async fn depth_view(
    context: &dyn StageContext,
    prior: DepthPrior,
    masks: &[Mask],
) -> Result<Option<DepthView>, StageError> {
    let Some(mask) = masks.iter().find(|mask| mask.image == prior.image) else {
        return Ok(None);
    };
    let size = plane(&prior.depth, ElementType::F32)?;
    let bytes = read_all(context, prior.depth.address).await?;
    let (readings, rest) = bytes.as_chunks::<4>();
    if readings.len() != size[0] * size[1] || !rest.is_empty() {
        return Err(StageError::Artefact(format!(
            "{} has another size than it states",
            prior.depth.address
        )));
    }
    Ok(Some(DepthView {
        readings: readings
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect(),
        mask: coverage(context, mask, size).await?,
        prior,
    }))
}

async fn shape(
    context: &dyn StageContext,
    evidence: &CalibrationEvidence,
) -> Result<Option<Shape>, StageError> {
    let Some(mesh) = evidence.object else {
        return Ok(None);
    };
    let mesh = read_artefact(context, mesh).await?;
    let positions = read_all(context, mesh.positions.address).await?;
    let triangles = read_all(context, mesh.triangles.address).await?;
    let (numbers, _) = positions.as_chunks::<8>();
    let numbers: Vec<_> = numbers
        .iter()
        .map(|bytes| f64::from_le_bytes(*bytes))
        .collect();
    let (indices, _) = triangles.as_chunks::<4>();
    let indices: Vec<_> = indices
        .iter()
        .map(|bytes| u32::from_le_bytes(*bytes))
        .collect();
    Ok(Some(Shape {
        vertices: numbers.as_chunks::<3>().0.to_vec(),
        triangles: indices.as_chunks::<3>().0.to_vec(),
    }))
}

/// The scale that a signal gives by itself, whether it is accepted yet or not.
const fn factor(decision: &SignalDecision) -> Option<f64> {
    match decision {
        SignalDecision::Accepted {
            millimetres_per_unit,
        } => Some(*millimetres_per_unit),
        SignalDecision::Provisional {
            millimetres_per_unit,
        } => *millimetres_per_unit,
        SignalDecision::Refused { .. } => None,
    }
}

/// Whether two scales differ by more than `most`, as a share of their mean. Two scales that each lie within half of `most` of the true one never do.
#[must_use]
pub fn disagree(a: f64, b: f64, most: f64) -> bool {
    (a - b).abs() / f64::midpoint(a, b) > most
}

/// Compares every pair of signals and settles the scale (`A-036`). Where all agree, it is that of the first accepted one, since each is within the tolerance of the others and a mean would be a scale that no signal gave.
#[must_use]
pub fn settle(verdicts: Vec<SignalVerdict>, conflict_max: f64) -> CalibrationResult {
    if verdicts.is_empty() {
        return CalibrationResult::Uncalibrated;
    }
    let factors: Vec<_> = verdicts
        .iter()
        .map(|verdict| factor(&verdict.decision))
        .collect();
    let mut pairs = Vec::new();
    for (index, a) in factors.iter().enumerate() {
        for (other, b) in factors.iter().enumerate().skip(index + 1) {
            if let (Some(a), Some(b)) = (a, b)
                && disagree(*a, *b, conflict_max)
            {
                pairs.push([index as u32, other as u32]);
            }
        }
    }
    if !pairs.is_empty() {
        return CalibrationResult::Conflicting { verdicts, pairs };
    }
    let accepted = |verdict: &SignalVerdict| match verdict.decision {
        SignalDecision::Accepted {
            millimetres_per_unit,
        } => Some((verdict.signal, millimetres_per_unit)),
        _ => None,
    };
    let accepted: Vec<_> = verdicts.iter().filter_map(accepted).collect();
    match accepted.first() {
        None => CalibrationResult::Unsettled { verdicts },
        Some((_, millimetres_per_unit)) => CalibrationResult::Calibrated {
            millimetres_per_unit: *millimetres_per_unit,
            signals: accepted.iter().map(|(signal, _)| *signal).collect(),
            verdicts,
        },
    }
}

impl DefaultSolver {
    fn rules(&self) -> Rules<'_> {
        Rules {
            settings: &self.settings,
            conditions: &self.conditions,
            sensors: &self.sensors,
        }
    }

    async fn decide(
        &self,
        context: &dyn StageContext,
        references: &[ArtefactRef<CalibrationSignal>],
        evidence: &CalibrationEvidence,
    ) -> Result<CalibrationResult, StageError> {
        let mut signals = Vec::with_capacity(references.len());
        for reference in references {
            signals.push(read_artefact(context, *reference).await?);
        }
        let mut images: Vec<RawInput> = Vec::new();
        for image in &evidence.images {
            images.push(read_artefact(context, *image).await?);
        }
        let mut masks: Vec<Mask> = Vec::new();
        for mask in &evidence.masks {
            masks.push(read_artefact(context, *mask).await?);
        }
        let poses = match evidence.poses {
            Some(poses) => Some(read_artefact(context, poses).await?),
            None => None,
        };
        let scene = Scene::new(poses.as_ref(), &images, shape(context, evidence).await?);
        let targets = targets(&signals);
        let mut verdicts = Vec::with_capacity(signals.len());
        for (reference, signal) in references.iter().zip(&signals) {
            if context.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            let decision = match &signal.reading {
                SignalReading::Measurement {
                    millimetres,
                    endpoints,
                } => measurement(self.rules(), &scene, *millimetres, endpoints),
                SignalReading::Target {
                    family,
                    identifier,
                    side_millimetres,
                    corners,
                    ..
                } => {
                    let key = (family.clone(), *identifier, side_millimetres.to_bits());
                    if corners
                        .iter()
                        .any(|corner| corner.image != corners[0].image)
                    {
                        refused("the corners of the target lie in several photos")
                    } else {
                        target(
                            self.rules(),
                            &scene,
                            family,
                            *side_millimetres,
                            targets.get(&key).map_or(&[], Vec::as_slice),
                        )
                    }
                }
                SignalReading::Depth { prior } => {
                    let prior = read_artefact(context, *prior).await?;
                    self.judge_depth(context, prior, &masks, &scene).await?
                }
            };
            verdicts.push(SignalVerdict {
                signal: *reference,
                decision,
            });
            context.work_unit_done();
        }
        Ok(settle(verdicts, self.settings.scale_conflict_max))
    }

    async fn judge_depth(
        &self,
        context: &dyn StageContext,
        prior: DepthPrior,
        masks: &[Mask],
        scene: &Scene,
    ) -> Result<SignalDecision, StageError> {
        let image: ContentAddress = prior.image;
        Ok(match depth_view(context, prior, masks).await? {
            None => refused("the depth prior belongs to no accepted photo"),
            Some(view) => depth(
                &self.settings,
                &self.sensors,
                &view,
                scene.cameras.get(&image),
                scene.object.as_ref(),
            ),
        })
    }
}

impl Component for DefaultSolver {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: DEFAULT.to_owned(),
            contract: contract_version(ComponentKind::CalibrationSolver),
        }
    }
}

impl CalibrationSolver for DefaultSolver {
    fn solve<'a>(
        &'a self,
        context: &'a dyn StageContext,
        signals: &'a [ArtefactRef<CalibrationSignal>],
        evidence: &'a CalibrationEvidence,
    ) -> ComponentFuture<'a, ArtefactRef<CalibrationResult>> {
        Box::pin(async move {
            let result = self.decide(context, signals, evidence).await?;
            write_artefact(context, &result).await
        })
    }
}
