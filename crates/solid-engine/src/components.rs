//! The default printability analyser and exporter behind their contracts (`A-007`).

use core_contracts::artefact::ArtefactRef;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, Exporter, PrintabilityAnalyser, PrinterThresholds,
    contract_version,
};
use core_contracts::names::{ComponentKind, ExportFormat};
use core_contracts::schema::{
    CalibrationResult, Export, GateVerdict, Mesh, PrintabilityReport, ProvenanceTags,
};
use core_contracts::stage::{StageContext, StageError, read_artefact, write_artefact};

use crate::analysis;
use crate::export::write_file;
use crate::settings::SolidLimits;
use crate::sidecar;
use crate::stage::{Attempt, Batches, read_solid, stage_error};

/// The analyser that casts rays.
#[derive(Clone, Copy, Debug)]
pub struct RayCastAnalyser {
    /// The thresholds of the engine.
    pub limits: SolidLimits,
}

impl Component for RayCastAnalyser {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "ray-cast-analyser".to_owned(),
            contract: contract_version(ComponentKind::PrintabilityAnalyser),
        }
    }
}

impl PrintabilityAnalyser for RayCastAnalyser {
    fn analyse<'a>(
        &'a self,
        context: &'a dyn StageContext,
        solid: ArtefactRef<Mesh>,
        calibration: ArtefactRef<CalibrationResult>,
        thresholds: PrinterThresholds,
    ) -> ComponentFuture<'a, ArtefactRef<PrintabilityReport>> {
        Box::pin(async move {
            let calibration = read_artefact(context, calibration).await?;
            let report = analysis::analyse(
                solid,
                &read_solid(context, solid).await?,
                calibration.scale().is_some(),
                &thresholds,
                &self.limits,
                Batches::of(context.configuration().memory_tier).samples,
                &Attempt(context),
            )
            .map_err(stage_error)?;
            if context.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            write_artefact(context, &report).await
        })
    }
}

/// The exporter that writes 3MF and binary STL.
#[derive(Clone, Copy, Debug)]
pub struct FileExporter {
    /// The thresholds of the engine.
    pub limits: SolidLimits,
}

impl Component for FileExporter {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "file-exporter".to_owned(),
            contract: contract_version(ComponentKind::Exporter),
        }
    }
}

impl Exporter for FileExporter {
    fn formats(&self) -> &[ExportFormat] {
        &[ExportFormat::ThreeMf, ExportFormat::Stl]
    }

    fn export<'a>(
        &'a self,
        context: &'a dyn StageContext,
        format: ExportFormat,
        solid: ArtefactRef<Mesh>,
        _verdict: ArtefactRef<GateVerdict>,
        provenance: ArtefactRef<ProvenanceTags>,
    ) -> ComponentFuture<'a, ArtefactRef<Export>> {
        Box::pin(async move {
            // The tags are read whole, so they have to fit into one chunk of the buffer.
            if context.size(provenance.address()).await? > context.chunk_size() {
                return Err(StageError::Artefact(
                    "the tags of the solid are in too many pieces to be exported".to_owned(),
                ));
            }
            let tags = read_artefact(context, provenance).await?;
            let buffer = self.limits.export_buffer_max;
            let (file, size, facets) = write_file(context, format, solid, buffer).await?;
            let sidecar =
                sidecar::describe(format, (file, size), context.chunk_size(), facets, &tags)
                    .map_err(|error| StageError::Artefact(error.to_string()))?;
            let export = Export {
                format,
                file,
                sidecar: write_artefact(context, &sidecar).await?.address(),
                kernel: None,
            };
            write_artefact(context, &export).await
        })
    }
}
