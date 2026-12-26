//! The fourth and the fifth stage: a shape becomes a judged and measured solid, and that becomes a file.

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ArtefactRef;
use core_contracts::component::{Exporter, PrintabilityAnalyser};
use core_contracts::ladder::{Configuration, MemoryTier};
use core_contracts::names::{ElementType, MemoryKind, Notice, ProvenanceTag, StageKind, StepKind};
use core_contracts::schema::{
    self, ArrayRef, BuildSettings, Diagnostic, GateDefect, GatePredicate, GateVerdict, Grid,
    ProvenanceTags,
};
use core_contracts::stage::{
    ExportInput, ExportOutput, ExportStage, PeakEstimate, Progress, ReconstructedShape,
    STAGE_CONTRACT, SolidificationInput, SolidificationOutput, SolidificationStage, StageContext,
    StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;

use crate::extraction::{Field, FieldKind, extract};
use crate::gate::{Judgement, judge};
use crate::mesh::{Mesh, Solid};
use crate::relief::{Normals, relief};
use crate::repair::{repair, thicken};
use crate::settings::SolidLimits;
use crate::sidecar::regions;
use crate::work::{EngineError, Work, room};

/// A running stage as the engine sees it.
pub struct Attempt<'a>(pub &'a dyn StageContext);

impl Work for Attempt<'_> {
    fn unit(&self) {
        self.0.work_unit_done();
    }

    fn stopped(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// How much the engine holds between two reports of progress at a memory tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Batches {
    /// The pairs of faces that are tested together.
    pub pairs: usize,
    /// The thickness samples that are taken together.
    pub samples: usize,
}

impl Batches {
    /// The batches at a tier. A lower one never leaves work out.
    #[must_use]
    pub const fn of(tier: MemoryTier) -> Self {
        let shift = match tier {
            MemoryTier::Minimum => 0,
            MemoryTier::Reduced => 2,
            MemoryTier::Balanced => 4,
            MemoryTier::Full => 6,
        };
        Self {
            pairs: (1 << 14) << shift,
            samples: (1 << 10) << shift,
        }
    }
}

/// The memory that the fourth stage plans for at a tier, in bytes.
const fn planned(tier: MemoryTier) -> u64 {
    match tier {
        MemoryTier::Minimum => 256 << 20,
        MemoryTier::Reduced => 512 << 20,
        MemoryTier::Balanced => 1 << 30,
        MemoryTier::Full => 2 << 30,
    }
}

/// The engine's error as a stage reports it.
#[must_use]
pub fn stage_error(error: EngineError) -> StageError {
    match error {
        EngineError::Stopped => StageError::Cancelled,
        EngineError::Memory(requested) => StageError::AllocationFailed { requested },
        EngineError::Input(reason) => diagnosed(reason),
    }
}

fn diagnosed(reason: String) -> StageError {
    StageError::Diagnosed(Diagnostic {
        stage: StageKind::Solidification,
        reason,
        subject: None,
    })
}

/// Reads an array of `N` bytes for each element.
async fn read_array<const N: usize, T>(
    context: &dyn StageContext,
    array: &ArrayRef,
    element: ElementType,
    read: impl Fn([u8; N]) -> T,
) -> Result<Vec<T>, StageError> {
    let wrong =
        || StageError::Artefact("an array has not the size or type that it states".to_owned());
    let count = array
        .shape
        .iter()
        .try_fold(1_u64, |count, side| count.checked_mul(*side));
    let count = count
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(wrong)?;
    let size = context.size(array.address).await?;
    if array.element != element || size != count as u64 * N as u64 {
        return Err(wrong());
    }
    let mut items = room(count).map_err(stage_error)?;
    let mut rest: Vec<u8> = Vec::new();
    let mut index = 0;
    while let Some(chunk) = context.read_chunk(array.address, index).await? {
        // An element may lie across two chunks.
        let missing = (N - rest.len()) % N;
        let (first, later) = chunk.split_at(missing.min(chunk.len()));
        rest.extend_from_slice(first);
        if let Ok(whole) = <[u8; N]>::try_from(rest.as_slice()) {
            items.push(read(whole));
            rest.clear();
        }
        let (whole, end) = later.as_chunks::<N>();
        items.extend(whole.iter().map(|bytes| read(*bytes)));
        rest.extend_from_slice(end);
        index += 1;
    }
    Ok(items)
}

/// The bytes that are gathered before they go to the store.
const GATHERED: usize = 1 << 20;

async fn write_array<const N: usize>(
    context: &dyn StageContext,
    element: ElementType,
    shape: Vec<u64>,
    items: impl Iterator<Item = [u8; N]>,
) -> Result<ArrayRef, StageError> {
    let mut writer = context.create().await?;
    let mut bytes = Vec::with_capacity(GATHERED + N);
    for item in items {
        bytes.extend_from_slice(&item);
        if bytes.len() >= GATHERED {
            writer.append(&bytes).await?;
            bytes.clear();
        }
    }
    writer.append(&bytes).await?;
    Ok(ArrayRef {
        address: writer.finish().await?,
        element,
        shape,
    })
}

/// Reads a stored mesh. Its faces all count as `inferred`, since the tags are an artefact of their own.
///
/// # Errors
/// Returns the store's refusal, or [`StageError::Artefact`] for arrays that are no mesh.
pub async fn read_mesh(
    context: &dyn StageContext,
    mesh: ArtefactRef<schema::Mesh>,
) -> Result<Mesh, StageError> {
    let mesh = read_artefact(context, mesh).await?;
    let triples = |array: &ArrayRef| matches!(array.shape[..], [_, 3]);
    if !triples(&mesh.positions) || !triples(&mesh.triangles) {
        return Err(StageError::Artefact(
            "an array of the mesh has another shape".to_owned(),
        ));
    }
    let numbers = read_array(
        context,
        &mesh.positions,
        ElementType::F64,
        f64::from_le_bytes,
    )
    .await?;
    let corners = read_array(
        context,
        &mesh.triangles,
        ElementType::U32,
        u32::from_le_bytes,
    )
    .await?;
    let mesh = Mesh::inferred(
        numbers.as_chunks::<3>().0.to_vec(),
        corners.as_chunks::<3>().0.to_vec(),
    );
    mesh.check()
        .map_err(|error| StageError::Artefact(error.to_string()))?;
    Ok(mesh)
}

/// Reads a solid that a fourth stage has stored, as [`read_mesh`] does.
///
/// # Errors
/// As for [`read_mesh`], and [`StageError::Artefact`] for a mesh that is not in the form that a file stores.
pub async fn read_solid(
    context: &dyn StageContext,
    solid: ArtefactRef<schema::Mesh>,
) -> Result<Solid, StageError> {
    let mesh = read_mesh(context, solid).await?;
    let numbers = mesh.positions.iter().flatten();
    if numbers
        .clone()
        .any(|number| f64::from(*number as f32).to_bits() != number.to_bits())
    {
        return Err(StageError::Artefact(
            "a vertex of the solid is not in the form that a file stores".to_owned(),
        ));
    }
    let positions = mesh
        .positions
        .iter()
        .map(|point| point.map(|part| part as f32));
    Solid::from_parts(positions.collect(), mesh.triangles, 0)
        .map_err(|error| StageError::Artefact(error.to_string()))
}

/// Stores a mesh. Its tags are an artefact of their own.
///
/// # Errors
/// Returns the store's refusal.
pub async fn write_mesh(
    context: &dyn StageContext,
    mesh: &Mesh,
) -> Result<ArtefactRef<schema::Mesh>, StageError> {
    write_parts(context, mesh.positions.iter().copied(), &mesh.triangles).await
}

/// Stores a solid.
///
/// # Errors
/// Returns the store's refusal.
pub async fn write_solid(
    context: &dyn StageContext,
    solid: &Solid,
) -> Result<ArtefactRef<schema::Mesh>, StageError> {
    let positions = solid.positions().iter().map(|point| point.map(f64::from));
    write_parts(context, positions, solid.triangles()).await
}

async fn write_parts(
    context: &dyn StageContext,
    positions: impl ExactSizeIterator<Item = [f64; 3]>,
    triangles: &[[u32; 3]],
) -> Result<ArtefactRef<schema::Mesh>, StageError> {
    let shape = vec![positions.len() as u64, 3];
    let numbers = positions.flatten().map(f64::to_le_bytes);
    let positions = write_array(context, ElementType::F64, shape, numbers).await?;
    let corners = triangles
        .iter()
        .flatten()
        .map(|vertex| vertex.to_le_bytes());
    let shape = vec![triangles.len() as u64, 3];
    let triangles = write_array(context, ElementType::U32, shape, corners).await?;
    let mesh = schema::Mesh {
        positions,
        triangles,
    };
    write_artefact(context, &mesh).await
}

/// The `measured` flag of each of `count` faces, samples, or pixels, or nothing if none is.
fn flags(tags: &ProvenanceTags, count: usize) -> Result<Vec<bool>, StageError> {
    let measured = |tag: ProvenanceTag| tag == ProvenanceTag::Measured;
    if !tags
        .regions
        .iter()
        .any(|region| measured(region.tag) && region.faces > 0)
    {
        return Ok(Vec::new());
    }
    let mut flags = room(count).map_err(stage_error)?;
    flags.resize(count, false);
    for region in &tags.regions {
        let end = region.first_face.checked_add(region.faces);
        let range = end.and_then(|end| {
            Some(usize::try_from(region.first_face).ok()?..usize::try_from(end).ok()?)
        });
        let own = range.and_then(|range| flags.get_mut(range));
        let own = own.ok_or_else(|| {
            StageError::Artefact("a tag names a part that the shape does not have".to_owned())
        })?;
        own.fill(measured(region.tag));
    }
    Ok(flags)
}

/// The default fourth stage.
#[derive(Clone)]
pub struct SolidStage {
    /// The thresholds of the engine.
    pub limits: SolidLimits,
    /// What measures printability.
    pub analyser: Rc<dyn PrintabilityAnalyser>,
}

/// A solid with what the gate said of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Judged {
    /// The solid, rounded as a file stores it.
    pub solid: Solid,
    /// The gate's judgement, with what repair could not keep in place.
    pub judgement: Judgement,
}

impl SolidStage {
    async fn field(
        &self,
        context: &dyn StageContext,
        kind: FieldKind,
        grid: Grid,
        array: ArrayRef,
        tags: &ProvenanceTags,
    ) -> Result<Field, StageError> {
        let [depth, height, width] = array.shape[..] else {
            return Err(StageError::Artefact("the field is no grid".to_owned()));
        };
        let samples = read_array(context, &array, ElementType::F32, f32::from_le_bytes).await?;
        Ok(Field {
            kind,
            origin: grid.origin,
            spacing: grid.spacing,
            size: [width as usize, height as usize, depth as usize],
            measured: flags(tags, samples.len())?,
            samples,
        })
    }

    /// Reads the shape and turns it into a mesh in its own units.
    async fn mesh(
        &self,
        context: &dyn StageContext,
        input: &SolidificationInput,
    ) -> Result<Mesh, StageError> {
        let work = &Attempt(context);
        let tags = read_artefact(context, input.provenance).await?;
        let shape = match input.shape {
            ReconstructedShape::SignedDistance(shape) => shape.address(),
            ReconstructedShape::Occupancy(shape) => shape.address(),
            ReconstructedShape::Relief(shape) => shape.address(),
            ReconstructedShape::Parametric(_) => {
                return Err(diagnosed(
                    "this build has no compiler for parametric parts".to_owned(),
                ));
            }
        };
        if tags.solid != shape {
            return Err(StageError::Artefact(
                "the tags describe another shape".to_owned(),
            ));
        }
        let field = match input.shape {
            ReconstructedShape::SignedDistance(shape) => {
                let stored = read_artefact(context, shape).await?;
                let kind = FieldKind::SignedDistance;
                self.field(context, kind, stored.grid, stored.distances, &tags)
                    .await?
            }
            ReconstructedShape::Occupancy(shape) => {
                let stored = read_artefact(context, shape).await?;
                let kind = FieldKind::Occupancy;
                self.field(context, kind, stored.grid, stored.occupancies, &tags)
                    .await?
            }
            ReconstructedShape::Relief(shape) => {
                let stored = read_artefact(context, shape).await?;
                let [height, width, 3] = stored.normals.shape[..] else {
                    return Err(StageError::Artefact(
                        "the normal map is no image".to_owned(),
                    ));
                };
                let numbers = read_array(
                    context,
                    &stored.normals,
                    ElementType::F32,
                    f32::from_le_bytes,
                );
                let numbers = numbers.await?;
                let (values, _) = numbers.as_chunks::<3>();
                let normals = Normals {
                    size: [width as usize, height as usize],
                    values: values.to_vec(),
                    measured: flags(&tags, values.len())?,
                };
                context.step(StepKind::Stage, Some("integration")).await?;
                let tier = context.configuration().quality_tier;
                relief(&normals, tier, work).map_err(stage_error)?.field
            }
            // Refused above.
            ReconstructedShape::Parametric(_) => return Err(StageError::Cancelled),
        };
        context.step(StepKind::Stage, Some("extraction")).await?;
        extract(&field, work).map_err(stage_error)
    }

    /// Puts the lowest corner at the origin, rounds, and judges.
    async fn judged(&self, context: &dyn StageContext, mesh: &Mesh) -> Result<Judged, StageError> {
        const AS_IT_LIES: [f64; 4] = [1.0, 0.0, 0.0, 0.0];
        let work = &Attempt(context);
        context.step(StepKind::Stage, Some("rounding")).await?;
        let placed = mesh.placed(AS_IT_LIES, 1.0).map_err(stage_error)?;
        let solid = Solid::round(&placed, work).map_err(stage_error)?;
        context.step(StepKind::Stage, Some("gate")).await?;
        let batch = Batches::of(context.configuration().memory_tier).pairs;
        let judgement = judge(&solid, &self.limits.gate, batch, work).map_err(stage_error)?;
        if context.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        Ok(Judged { solid, judgement })
    }

    /// Repairs what the gate refused (`A-042`).
    async fn repaired(
        &self,
        context: &dyn StageContext,
        mesh: &Mesh,
        refused: Judged,
    ) -> Result<Judged, StageError> {
        context.step(StepKind::Stage, Some("repair")).await?;
        let before: Vec<_> = refused
            .judgement
            .defects
            .iter()
            .map(|defect| defect.detail.as_str())
            .collect();
        let before = before.join("; ");
        let kept = |detail: String| GateDefect {
            predicate: GatePredicate::SurfaceKept,
            detail: format!("{detail} Before the repair: {before}"),
        };
        let repaired = match repair(mesh, &self.limits, &Attempt(context)) {
            Ok(repaired) => repaired,
            Err(EngineError::Input(reason)) => {
                let mut refused = refused;
                refused.judgement.defects.push(kept(format!("{reason}.")));
                return Ok(refused);
            }
            Err(error) => return Err(stage_error(error)),
        };
        let mut judged = self.judged(context, &repaired.mesh).await?;
        if let Some([x, y, z]) = repaired.moved {
            judged.judgement.defects.push(kept(format!(
                "Repair would move the surface too far, for example at ({x}, {y}, {z})."
            )));
        }
        Ok(judged)
    }

    /// Rounds and judges a mesh that lies as it will be built, and repairs it if it fails (`A-042`).
    ///
    /// # Errors
    /// Returns a diagnosis for a mesh that cannot be worked on, or the refusal of the host.
    pub async fn settle(
        &self,
        context: &dyn StageContext,
        mesh: &Mesh,
    ) -> Result<Judged, StageError> {
        let judged = self.judged(context, mesh).await?;
        if judged.judgement.defects.is_empty() {
            return Ok(judged);
        }
        self.repaired(context, mesh, judged).await
    }

    async fn solidify(
        &self,
        context: &dyn StageContext,
        input: &SolidificationInput,
    ) -> Result<SolidificationOutput, StageError> {
        let shape = match input.shape {
            ReconstructedShape::SignedDistance(shape) => shape.address(),
            ReconstructedShape::Occupancy(shape) => shape.address(),
            ReconstructedShape::Relief(shape) => shape.address(),
            ReconstructedShape::Parametric(shape) => shape.address(),
        };
        // The host answers now whether the stage may hold what it planned, before it reads anything.
        let tier = context.configuration().memory_tier;
        drop(context.allocate(
            MemoryKind::Heap,
            planned(tier).min(context.size(shape).await?),
        )?);
        let mesh = self.mesh(context, input).await?;
        self.solidify_mesh(context, input, mesh).await
    }

    /// Does what the stage does with the mesh of a shape: scales and turns it, rounds, judges, and repairs or rebuilds it, and measures and stores the result.
    ///
    /// # Errors
    /// As for the stage.
    pub async fn solidify_mesh(
        &self,
        context: &dyn StageContext,
        input: &SolidificationInput,
        mesh: Mesh,
    ) -> Result<SolidificationOutput, StageError> {
        let settings = match input.settings {
            Some(settings) => read_artefact(context, settings).await?,
            None => BuildSettings {
                rotation: [1.0, 0.0, 0.0, 0.0],
                thresholds: self.limits.printer,
            },
        };
        let (factor, wall) = match read_artefact(context, input.calibration).await?.scale() {
            Some(scale) => (scale, Some(settings.thresholds.wall_min)),
            None => (1.0, None),
        };
        let mesh = mesh
            .placed(settings.rotation, factor)
            .map_err(stage_error)?;
        let mut notices = Vec::new();
        if matches!(input.shape, ReconstructedShape::Relief(_)) {
            notices.push(Notice::ReliefOnly);
        }
        let judged = if input.thicken {
            notices.push(Notice::ThickenedRebuild);
            context.step(StepKind::Stage, Some("rebuild")).await?;
            let shell =
                thicken(&mesh, &self.limits, wall, &Attempt(context)).map_err(stage_error)?;
            self.judged(context, &shell).await?
        } else {
            self.settle(context, &mesh).await?
        };

        let solid = write_solid(context, &judged.solid).await?;
        let verdict = GateVerdict {
            solid,
            defects: judged.judgement.defects,
            tested_pairs: judged.judgement.tested_pairs,
        };
        let provenance = ProvenanceTags {
            solid: solid.address(),
            regions: regions(
                judged.solid.measured() as u64,
                judged.solid.triangles().len() as u64,
            ),
        };
        // The analyser reads the stored solid, so this copy need not stay.
        drop(judged.solid);
        context.step(StepKind::Stage, Some("analysis")).await?;
        let analysed =
            self.analyser
                .analyse(context, solid, input.calibration, settings.thresholds);
        let mut report = analysed.await?;
        if !notices.is_empty() {
            let mut told = read_artefact(context, report).await?;
            told.notices.append(&mut notices);
            report = write_artefact(context, &told).await?;
        }
        Ok(SolidificationOutput {
            solid,
            verdict: write_artefact(context, &verdict).await?,
            report,
            provenance: write_artefact(context, &provenance).await?,
            compilation: None,
        })
    }
}

impl SolidificationStage for SolidStage {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &SolidificationInput, configuration: &Configuration) -> StageDeclaration {
        let bytes = planned(configuration.memory_tier);
        StageDeclaration {
            peak: PeakEstimate {
                bytes,
                derivation: format!(
                    "the field, two copies of the mesh, and the trees over it at the memory tier {}",
                    configuration.memory_tier.name()
                ),
            },
            // One multiply-accumulate for each byte of the plan, since every pass is linear in what is held.
            work: bytes,
            progress: Progress::WorkUnits {
                expected: bytes >> 20,
            },
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
    ) -> LocalFuture<'a, Result<SolidificationOutput, StageError>> {
        Box::pin(self.solidify(context, input))
    }
}

/// The default export stage, which leaves the file to its exporter.
#[derive(Clone)]
pub struct FileStage {
    /// The thresholds of the engine.
    pub limits: SolidLimits,
    /// What writes the file.
    pub exporter: Rc<dyn Exporter>,
}

impl ExportStage for FileStage {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &ExportInput, _: &Configuration) -> StageDeclaration {
        StageDeclaration {
            peak: PeakEstimate {
                bytes: self.limits.export_buffer_max,
                derivation: "the buffer of a printable export, whatever the size of the file"
                    .to_owned(),
            },
            work: self.limits.export_buffer_max,
            progress: Progress::Deadline,
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ExportInput,
    ) -> LocalFuture<'a, Result<ExportOutput, StageError>> {
        Box::pin(async move {
            if !self.exporter.formats().contains(&input.format) {
                return Err(StageError::Diagnosed(Diagnostic {
                    stage: StageKind::Export,
                    reason: format!("the exporter does not write {}", input.format),
                    subject: None,
                }));
            }
            let exported = self.exporter.export(
                context,
                input.format,
                input.solid,
                input.verdict,
                input.provenance,
            );
            Ok(ExportOutput {
                export: exported.await?,
            })
        })
    }
}
