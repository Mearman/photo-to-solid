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
    StageContext, StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use orchestrator::worker::{Memory, Workshop};
use serde::Deserialize;

use crate::{Parts, workshop};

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
    /// The fault of the exact kernel.
    pub exact: Option<ExactFault>,
    /// The features that every parametric part gets.
    pub further: Vec<Further>,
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
        let mut shop = workshop(parts)?;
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
    fn a_word_that_is_no_fault_is_refused() {
        assert!(Trial::read(r#"{"exact": "melt"}"#).is_err());
        assert!(Trial::read(r#"{"backend": "cpu;melt"}"#).is_err());
        let trial = Trial::read(r#"{"exact": "hang", "further": [{"fillet": 0.2}]}"#).unwrap();
        assert_eq!(trial.exact, Some(ExactFault::Hang));
        assert_eq!(trial.further, [Further::Fillet(0.2)]);
    }
}
