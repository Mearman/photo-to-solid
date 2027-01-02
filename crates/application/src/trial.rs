//! What a test build does wrong on purpose, so that the parity suite sees how the application takes it. No build that ships has this module.
//!
//! A shell's adapter reads the trial afresh in every boundary, so a fault that names no attempt meets each of them.

use std::cell::Cell;
use std::future::pending;
use std::rc::Rc;

use cad_ir::exact::{
    Beside, Description, ExactKernel, ExactSolid, Identity, KernelError, KernelFuture, Operation,
    Tessellation,
};
use cad_ir::matching::Face;
use compute_backend::testing::{Faulty, Script};
use core_contracts::LocalFuture;
use core_contracts::component::ComputeBackend;
use core_contracts::ladder::Configuration;
use core_contracts::names::MemoryKind;
use core_contracts::schema::{
    Feature, FeatureOperation, ParametricRepresentation, SketchCurve, SketchLoop,
};
use core_contracts::stage::{
    Allocation, ReconstructedShape, ReconstructionInput, ReconstructionOutput, ReconstructionStage,
    SolidificationInput, SolidificationOutput, SolidificationStage, StageContext, StageDeclaration,
    StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use orchestrator::registry::{Body, DownloadError, Registry};
use orchestrator::worker::{Memory, Workshop};
use serde::Deserialize;
use solid_engine::extraction::extract;
use solid_engine::stage::{Attempt, SolidStage, read_shape, stage_error};

use crate::weights::Catalogue;
use crate::{Parts, assembled};

/// How an exact export goes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExactFault {
    /// The first operation ends the boundary.
    Crash,
    /// The first operation never ends.
    Hang,
    /// The kernel refuses the first operation.
    Refuse,
    /// The solid is finished and not valid.
    Invalid,
}

/// How the extracted surface of an organic shape is damaged, so that the gate refuses it and repair runs (`A-042`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Damage {
    /// One face is gone, which repair closes.
    Hole,
    /// A loose face stands far from the solid, which no repair may drop.
    Fin,
}

/// How the registry of the test answers for a weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Served {
    /// With a status that says the service is not there.
    Refuse,
    /// With bytes that are not those of the weight.
    Corrupt,
    /// With the weight.
    Serve,
}

/// The two weights of the component that stands in for the neural one: their identifiers, content, and digest. They hold no model, so no job that runs it gets a shape from it.
const WEIGHTS: [(&str, &[u8], &str); 2] = [
    (
        "trial/first@int8",
        b"trial weight one",
        "3d4ebc8a9504d484d5fb381de0593b647dc288ba266fc8246cc86b1694a63a4b",
    ),
    (
        "trial/second@int8",
        b"trial weight two",
        "ce12714fa373318949c953b4ca12589979ad3510b292b67a3a600be01b550fe2",
    ),
];

/// A feature that a part of the user gets besides its own, on an edge of its first extrusion.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Further {
    /// A rounded edge, whose radius is this share of the extrusion's depth.
    Fillet(f64),
    /// A bevelled edge, whose distance is this share of the extrusion's depth.
    Chamfer(f64),
}

/// The faults of one test. A field that is missing changes nothing.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Trial {
    /// The faults of the compute backend, in the words of [`Script`].
    pub backend: Option<String>,
    /// The most bytes that one boundary gets for its working memory at a time.
    pub memory: Option<u64>,
    /// Whether every run of reconstruction is refused memory, on every backend. [`Trial::memory`] cannot say this of one stage.
    pub reconstruction_exhausts: bool,
    /// Whether reconstruction never ends and completes no work, on every attempt.
    pub reconstruction_stalls: bool,
    /// Whether reconstruction is refused memory whenever it runs the stand-in neural component.
    pub weight_exhausts: bool,
    /// The damage to the surface of an organic shape.
    pub damaged: Option<Damage>,
    /// The fault of the exact kernel.
    pub exact: Option<ExactFault>,
    /// The features that every parametric part gets.
    pub further: Vec<Further>,
    /// How the registry answers for each of the two weights of the stand-in component, which then takes the place of what the build ships.
    pub weights: Option<[Served; 2]>,
}

impl Trial {
    /// Reads the faults from JSON.
    ///
    /// # Errors
    /// Returns what in the text is no fault.
    pub fn read(text: &str) -> Result<Self, String> {
        let trial: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if let Some(backend) = &trial.backend {
            Script::parse(backend)?;
        }
        Ok(trial)
    }

    /// What the application offers: the stand-in component where the trial says how its weights are served, and otherwise what the build ships.
    ///
    /// # Errors
    /// As [`Catalogue::read`].
    pub fn catalogue(&self, own: Catalogue) -> Result<Catalogue, String> {
        if self.weights.is_none() {
            return Ok(own);
        }
        let identifiers = WEIGHTS.map(|(identifier, ..)| identifier);
        let slots = serde_json::json!({"shipped": [{
            "id": "triposr", "slot": "single-image", "role": "alternative", "score": 1.0, "barred": [],
            "forms": [{"precision": "int8", "weights": identifiers, "peak": 268_435_456_u64}],
        }]});
        let chunks: serde_json::Map<String, serde_json::Value> = WEIGHTS
            .iter()
            .map(|(identifier, _, digest)| ((*identifier).to_owned(), serde_json::json!([digest])))
            .collect();
        let anchor = serde_json::json!({ "weights": chunks });
        Catalogue::read(&slots.to_string(), &anchor.to_string())
    }

    /// The registry of the stand-in weights, which `note` tells each request, or `None` where the trial names none.
    #[must_use]
    pub fn registry(&self, note: Rc<dyn Fn(&str)>) -> Option<TrialRegistry> {
        self.weights.map(|served| TrialRegistry { served, note })
    }

    /// The backends with a faulty one in front, which poses as a GPU.
    #[must_use]
    pub fn backends(&self, own: Vec<Rc<dyn ComputeBackend>>) -> Vec<Rc<dyn ComputeBackend>> {
        let script = self.backend.as_deref().map(Script::parse);
        let (Some(Ok(script)), Some(first)) = (script, own.first()) else {
            return own;
        };
        let faulty = Faulty::new(Rc::clone(first), &script, Rc::new(|_: &str| {}));
        std::iter::once(Rc::new(faulty) as Rc<dyn ComputeBackend>)
            .chain(own)
            .collect()
    }

    /// The stages with the faults in them.
    ///
    /// # Errors
    /// As [`workshop`].
    pub fn workshop(&self, mut parts: Parts) -> Result<Workshop, String> {
        if let Some(fault) = self.exact {
            parts.exact = Rc::new(FaultyKernel {
                inner: parts.exact,
                fault,
            });
        }
        let damaged = self.damaged;
        let mut shop = assembled(parts, move |stage| match damaged {
            Some(damage) => Rc::new(Damaged { stage, damage }),
            None => Rc::new(stage),
        })?;
        if self.reconstruction_exhausts {
            shop.stages.reconstruction = Rc::new(Exhausting(shop.stages.reconstruction));
        }
        if self.reconstruction_stalls {
            shop.stages.reconstruction = Rc::new(Stalling(shop.stages.reconstruction));
        }
        if self.weight_exhausts {
            shop.stages.reconstruction = Rc::new(Overweight(shop.stages.reconstruction));
        }
        if !self.further.is_empty() {
            shop.stages.reconstruction = Rc::new(Finished {
                inner: shop.stages.reconstruction,
                further: self.further.clone(),
            });
        }
        Ok(shop)
    }

    /// Working memory that ends where the trial says.
    #[must_use]
    pub fn memory(&self, inner: Rc<dyn Memory>) -> Rc<dyn Memory> {
        match self.memory {
            Some(limit) => Rc::new(Limited {
                inner,
                left: Rc::new(Cell::new(limit)),
            }),
            None => inner,
        }
    }
}

/// A registry that answers as a trial says, without a network.
pub struct TrialRegistry {
    served: [Served; 2],
    note: Rc<dyn Fn(&str)>,
}

struct Answer(Option<Vec<u8>>);

impl Body for Answer {
    fn media_type(&self) -> Option<String> {
        Some("application/octet-stream".to_owned())
    }

    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>> {
        Box::pin(std::future::ready(Ok(self.0.take())))
    }
}

impl Registry for TrialRegistry {
    fn open<'a>(
        &'a self,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>> {
        (self.note)(&format!("request {weight}"));
        let found = WEIGHTS
            .iter()
            .zip(self.served)
            .find(|((identifier, ..), _)| *identifier == weight);
        let answer = match found {
            Some((_, Served::Refuse)) => Err(DownloadError::Status(503)),
            Some((_, Served::Corrupt)) => Ok(b"not the weight".to_vec()),
            Some(((_, content, _), Served::Serve)) => Ok(content.to_vec()),
            None => Err(DownloadError::Status(404)),
        };
        let answer = answer.map(|bytes| Box::new(Answer(Some(bytes))) as Box<dyn Body>);
        Box::pin(std::future::ready(answer))
    }
}

struct Limited {
    inner: Rc<dyn Memory>,
    left: Rc<Cell<u64>>,
}

struct Counted {
    inner: Box<dyn Allocation>,
    bytes: u64,
    left: Rc<Cell<u64>>,
}

impl Allocation for Counted {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        self.inner.bytes()
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.left.set(self.left.get() + self.bytes);
    }
}

impl Memory for Limited {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        let left = self.left.get().checked_sub(bytes)?;
        let inner = self.inner.allocate(kind, bytes)?;
        self.left.set(left);
        Some(Box::new(Counted {
            inner,
            bytes,
            left: Rc::clone(&self.left),
        }))
    }
}

struct FaultyKernel {
    inner: Rc<dyn ExactKernel>,
    fault: ExactFault,
}

impl ExactKernel for FaultyKernel {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        Box::pin(async move {
            let (identity, inner) = self.inner.open().await?;
            let fault = self.fault;
            let solid: Box<dyn ExactSolid + '_> = Box::new(FaultySolid { inner, fault });
            Ok((identity, solid))
        })
    }
}

struct FaultySolid<'a> {
    inner: Box<dyn ExactSolid + 'a>,
    fault: ExactFault,
}

impl ExactSolid for FaultySolid<'_> {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        match self.fault {
            ExactFault::Crash => std::process::abort(),
            ExactFault::Hang => Box::pin(pending()),
            ExactFault::Refuse => Box::pin(std::future::ready(Err(KernelError::Refused(
                "the test wants no solid".to_owned(),
            )))),
            ExactFault::Invalid => self.inner.apply(operation),
        }
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        self.inner.edges()
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        Box::pin(async move {
            let mut description = self.inner.describe().await?;
            description.valid &= self.fault != ExactFault::Invalid;
            Ok(description)
        })
    }

    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation> {
        self.inner.tessellate(chord, degrees)
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        self.inner.write()
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        self.inner.read(file)
    }
}

/// Reconstruction that no memory is enough for.
struct Exhausting(Rc<dyn ReconstructionStage>);

impl ReconstructionStage for Exhausting {
    fn contract(&self) -> ContractVersion {
        self.0.contract()
    }

    fn declare(&self, input: &ReconstructionInput, own: &Configuration) -> StageDeclaration {
        self.0.declare(input, own)
    }

    fn run<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a ReconstructionInput,
    ) -> LocalFuture<'a, Result<ReconstructionOutput, StageError>> {
        let refused = StageError::AllocationFailed { requested: 1 << 30 };
        Box::pin(std::future::ready(Err(refused)))
    }
}

/// A fourth stage that gets the surface of an organic shape damaged, which no field can give.
struct Damaged {
    stage: SolidStage,
    damage: Damage,
}

impl SolidificationStage for Damaged {
    fn contract(&self) -> ContractVersion {
        self.stage.contract()
    }

    fn declare(&self, input: &SolidificationInput, own: &Configuration) -> StageDeclaration {
        self.stage.declare(input, own)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
    ) -> LocalFuture<'a, Result<SolidificationOutput, StageError>> {
        Box::pin(async move {
            let field = read_shape(context, input.shape).await?;
            let mut mesh = extract(&field, &Attempt(context)).map_err(stage_error)?;
            match self.damage {
                Damage::Hole => {
                    mesh.triangles.pop();
                    mesh.measured.pop();
                }
                Damage::Fin => {
                    let reach = mesh.diagonal();
                    let [x, y, z] = mesh.positions.first().copied().unwrap_or_default();
                    let first = u32::try_from(mesh.positions.len()).unwrap_or(u32::MAX);
                    mesh.positions.extend([
                        [x + reach, y, z],
                        [x + reach, y + reach, z],
                        [x + reach, y, z + reach],
                    ]);
                    mesh.triangles.push([first, first + 1, first + 2]);
                    mesh.measured.push(false);
                }
            }
            self.stage.solidify_mesh(context, input, mesh).await
        })
    }
}

/// Reconstruction in which only the stand-in neural component exhausts memory.
struct Overweight(Rc<dyn ReconstructionStage>);

impl ReconstructionStage for Overweight {
    fn contract(&self) -> ContractVersion {
        self.0.contract()
    }

    fn declare(&self, input: &ReconstructionInput, own: &Configuration) -> StageDeclaration {
        self.0.declare(input, own)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ReconstructionInput,
    ) -> LocalFuture<'a, Result<ReconstructionOutput, StageError>> {
        if context.component() == Some("triposr") {
            let refused = StageError::AllocationFailed { requested: 1 << 30 };
            return Box::pin(std::future::ready(Err(refused)));
        }
        self.0.run(context, input)
    }
}

/// Reconstruction that never ends.
struct Stalling(Rc<dyn ReconstructionStage>);

impl ReconstructionStage for Stalling {
    fn contract(&self) -> ContractVersion {
        self.0.contract()
    }

    fn declare(&self, input: &ReconstructionInput, own: &Configuration) -> StageDeclaration {
        self.0.declare(input, own)
    }

    fn run<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a ReconstructionInput,
    ) -> LocalFuture<'a, Result<ReconstructionOutput, StageError>> {
        Box::pin(pending())
    }
}

/// Adds features to the parts that reconstruction gives.
struct Finished {
    inner: Rc<dyn ReconstructionStage>,
    further: Vec<Further>,
}

/// The depth of a part's first extrusion, and the middle of the edge that each corner of its outline sweeps.
fn swept(part: &ParametricRepresentation) -> Option<(f64, Vec<[f64; 3]>)> {
    let first = part.features.first()?;
    let FeatureOperation::Extrusion { sketch, depth, .. } = &first.operation else {
        return None;
    };
    let SketchLoop::Path { curves, .. } = &sketch.outer else {
        return None;
    };
    let ([a, b, c], [x, y, z]) = (sketch.normal, sketch.x_axis);
    let across = [b * z - c * y, c * x - a * z, a * y - b * x];
    let middle = |curve: &SketchCurve| -> [f64; 3] {
        let (SketchCurve::Line { to } | SketchCurve::Arc { to, .. }) = curve;
        std::array::from_fn(|axis| {
            sketch.origin[axis]
                + to[0] * sketch.x_axis[axis]
                + to[1] * across[axis]
                + depth / 2.0 * sketch.normal[axis]
        })
    };
    Some((*depth, curves.iter().map(middle).collect()))
}

impl Finished {
    async fn finish(
        &self,
        context: &dyn StageContext,
        mut output: ReconstructionOutput,
    ) -> Result<ReconstructionOutput, StageError> {
        let ReconstructedShape::Parametric(own) = output.shape else {
            return Ok(output);
        };
        let mut part = read_artefact(context, own).await?;
        let Some((depth, edges)) = swept(&part) else {
            return Ok(output);
        };
        for (at, (further, edge)) in self.further.iter().zip(edges).enumerate() {
            let edges = vec![edge];
            let (name, operation) = match *further {
                Further::Fillet(share) => {
                    let radius = share * depth;
                    ("fillet", FeatureOperation::Fillet { edges, radius })
                }
                Further::Chamfer(share) => {
                    let distance = share * depth;
                    ("chamfer", FeatureOperation::Chamfer { edges, distance })
                }
            };
            part.features.push(Feature {
                name: format!("{name} {}", at + 1),
                operation,
            });
        }
        // The tags name the shape that they belong to.
        let mut tags = read_artefact(context, output.provenance).await?;
        let part = write_artefact(context, &part).await?;
        tags.solid = part.address();
        output.provenance = write_artefact(context, &tags).await?;
        output.shape = ReconstructedShape::Parametric(part);
        Ok(output)
    }
}

impl ReconstructionStage for Finished {
    fn contract(&self) -> ContractVersion {
        self.inner.contract()
    }

    fn declare(&self, input: &ReconstructionInput, own: &Configuration) -> StageDeclaration {
        self.inner.declare(input, own)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ReconstructionInput,
    ) -> LocalFuture<'a, Result<ReconstructionOutput, StageError>> {
        Box::pin(async move {
            let output = self.inner.run(context, input).await?;
            self.finish(context, output).await
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct Plenty;

    struct Nothing;

    impl Allocation for Nothing {
        fn bytes(&mut self) -> Option<&mut [u8]> {
            None
        }
    }

    impl Memory for Plenty {
        fn allocate(&self, _: MemoryKind, _: u64) -> Option<Box<dyn Allocation>> {
            Some(Box::new(Nothing))
        }
    }

    #[test]
    fn memory_ends_at_the_limit_and_comes_back() {
        let trial = Trial::read(r#"{"memory": 100}"#).unwrap();
        let memory = trial.memory(Rc::new(Plenty));
        let first = memory.allocate(MemoryKind::Heap, 60);
        assert!(first.is_some());
        assert!(memory.allocate(MemoryKind::Heap, 60).is_none());
        drop(first);
        assert!(memory.allocate(MemoryKind::Heap, 60).is_some());
    }

    #[test]
    fn the_stand_in_component_has_digests_for_its_weights() {
        let trial = Trial::read(r#"{"weights": ["refuse", "serve"]}"#).unwrap();
        let catalogue = trial.catalogue(Catalogue::default()).unwrap();
        assert_eq!(catalogue.anchors().len(), 2);
        let registry = trial.registry(Rc::new(|_: &str| {})).unwrap();
        let refused = pollster::block_on(registry.open("trial/first@int8"));
        assert!(matches!(refused, Err(DownloadError::Status(503))));
        let mut served = pollster::block_on(registry.open("trial/second@int8")).unwrap();
        let bytes = pollster::block_on(served.next()).unwrap();
        assert_eq!(bytes.as_deref(), Some(WEIGHTS[1].1));
    }

    #[test]
    fn a_word_that_is_no_fault_is_refused() {
        assert!(Trial::read(r#"{"exact": "melt"}"#).is_err());
        assert!(Trial::read(r#"{"backend": "cpu;melt"}"#).is_err());
        let trial = Trial::read(r#"{"exact": "hang", "further": [{"fillet": 0.2}]}"#).unwrap();
        assert_eq!(trial.exact, Some(ExactFault::Hang));
        assert_eq!(trial.further, [Further::Fillet(0.2)]);
    }
}
