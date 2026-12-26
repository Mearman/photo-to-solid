//! A component for every contract that refuses to work, for tests of what is chosen.

use std::cell::RefCell;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::{
    BackendError, BackendRank, CalibrationEvidence, CalibrationSolver, Component, ComponentFuture,
    ComponentInfo, ComputeBackend, DeviceReport, Exporter, InferenceRuntime, KernelCall,
    KernelOutput, LoadedModel, ParametricCompiler, PrintabilityAnalyser, PrinterThresholds,
    ReconstructionModel, ReconstructionViews, Segmenter, SegmenterImage, SolidKernel,
};
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{ComponentKind, ExportFormat, Route};
use core_contracts::schema::{
    BooleanOperation, CalibrationResult, CalibrationSignal, Click, CompileReport, Export,
    GateVerdict, Mask, Mesh, ParametricRepresentation, PrintabilityReport, ProvenanceTags,
};
use core_contracts::stage::{ReconstructionOutput, StageContext, StageError};
use core_contracts::version::ContractVersion;
use orchestrator::components::{Catalogue, ComponentError};

/// What the mocks note, line by line.
pub type Log = Rc<RefCell<Vec<String>>>;

/// A component of every kind that only logs its identifier and refuses to work.
pub struct MockComponent {
    /// The name by which it is chosen.
    pub id: &'static str,
    /// The contract version that it claims.
    pub contract: ContractVersion,
    /// Where it notes each call.
    pub log: Log,
}

impl MockComponent {
    fn called<T>(&self, kind: ComponentKind) -> Result<T, StageError> {
        self.log.borrow_mut().push(format!("{} {kind}", self.id));
        Err(StageError::Cancelled)
    }
}

impl Component for MockComponent {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.to_owned(),
            contract: self.contract,
        }
    }
}

impl Segmenter for MockComponent {
    fn segment<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a SegmenterImage,
        _: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async { self.called(ComponentKind::Segmenter) })
    }
}

impl CalibrationSolver for MockComponent {
    fn solve<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a [ArtefactRef<CalibrationSignal>],
        _: &'a CalibrationEvidence,
    ) -> ComponentFuture<'a, ArtefactRef<CalibrationResult>> {
        Box::pin(async { self.called(ComponentKind::CalibrationSolver) })
    }
}

impl ReconstructionModel for MockComponent {
    fn routes(&self) -> &[Route] {
        &[]
    }

    fn reconstruct<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: &'a ReconstructionViews,
        _: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async { self.called(ComponentKind::ReconstructionModel) })
    }
}

impl InferenceRuntime for MockComponent {
    fn load<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ContentAddress,
        _: ModelLease,
    ) -> ComponentFuture<'a, Box<dyn LoadedModel + 'a>> {
        Box::pin(async { self.called(ComponentKind::InferenceRuntime) })
    }
}

impl ParametricCompiler for MockComponent {
    fn compile<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ArtefactRef<ParametricRepresentation>,
    ) -> ComponentFuture<'a, ArtefactRef<CompileReport>> {
        Box::pin(async { self.called(ComponentKind::ParametricCompiler) })
    }
}

impl SolidKernel for MockComponent {
    fn boolean<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: BooleanOperation,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<Mesh>> {
        Box::pin(async { self.called(ComponentKind::SolidKernel) })
    }
}

impl PrintabilityAnalyser for MockComponent {
    fn analyse<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<CalibrationResult>,
        _: PrinterThresholds,
    ) -> ComponentFuture<'a, ArtefactRef<PrintabilityReport>> {
        Box::pin(async { self.called(ComponentKind::PrintabilityAnalyser) })
    }
}

impl Exporter for MockComponent {
    fn formats(&self) -> &[ExportFormat] {
        &[]
    }

    fn export<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ExportFormat,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<GateVerdict>,
        _: ArtefactRef<ProvenanceTags>,
    ) -> ComponentFuture<'a, ArtefactRef<Export>> {
        Box::pin(async { self.called(ComponentKind::Exporter) })
    }
}

impl ComputeBackend for MockComponent {
    fn kernels(&self) -> Vec<String> {
        Vec::new()
    }

    fn device(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::Cpu,
            device: "mock".to_owned(),
            version: None,
            software: false,
        }
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, _: &KernelCall<'_>) -> u64 {
        0
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(async move {
            let _: Result<(), _> = self.called(ComponentKind::ComputeBackend);
            Err(BackendError::UnknownKernel(call.kernel.to_owned()))
        })
    }
}

/// Offers a mock for one contract.
///
/// # Errors
/// Returns the catalogue's refusal.
pub fn offer(
    catalogue: &mut Catalogue,
    kind: ComponentKind,
    component: Rc<MockComponent>,
) -> Result<(), ComponentError> {
    match kind {
        ComponentKind::Segmenter => catalogue.segmenter(component),
        ComponentKind::CalibrationSolver => catalogue.calibration_solver(component),
        ComponentKind::ReconstructionModel => catalogue.reconstruction_model(component),
        ComponentKind::InferenceRuntime => catalogue.inference_runtime(component),
        ComponentKind::ParametricCompiler => catalogue.parametric_compiler(component),
        ComponentKind::SolidKernel => catalogue.solid_kernel(component),
        ComponentKind::PrintabilityAnalyser => catalogue.printability_analyser(component),
        ComponentKind::Exporter => catalogue.exporter(component),
        ComponentKind::ComputeBackend => catalogue.compute_backend(component),
    }
}
