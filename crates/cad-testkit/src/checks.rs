//! Checks that run the same way in a native build and in WebAssembly.

use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::digest::Sha256;
use cad_ir::canonical::stored;
use cad_ir::compile::MeshCompiler;
use cad_ir::contour::{Region, STEPS, bytes, doubled_area, simplified, trace};
use cad_ir::settings::CadLimits;
use clipper_adapter::{Clipper, Join, Operation, Paths};
use core_contracts::artefact::{ContentAddress, decode};
use core_contracts::component::{ParametricCompiler, SolidKernel};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::schema::{CompileReport, ParametricRepresentation};
use serde::{Deserialize, Serialize};
use solid_engine::mesh::Mesh;
use solid_engine::settings::SolidLimits;
use solid_engine::stage::read_mesh;
use solid_testkit::Counter;
use solid_testkit::context::{Memory, finish};

use crate::parts::{Known, known};
use crate::{Checked, ensure, raster};

/// The project's thresholds, from the text of `configs/limits.json`.
///
/// # Errors
/// Returns the first threshold that is missing.
pub fn limits(text: &str) -> Checked<(CadLimits, SolidLimits)> {
    let limits = Limits::parse(text).map_err(|error| error.to_string())?;
    let cad = CadLimits::read(&limits).map_err(|error| error.to_string())?;
    Ok((cad, solid_testkit::limits(text)?))
}

/// The surroundings of a compilation.
#[must_use]
pub fn memory() -> Memory {
    Memory::new(MemoryTier::Balanced, QualityTier::Balanced, 1 << 20)
}

/// A default compiler on `kernel`, without a proposer.
#[must_use]
pub fn compiler(
    (limits, solid): (CadLimits, SolidLimits),
    kernel: Rc<dyn SolidKernel>,
) -> MeshCompiler {
    MeshCompiler {
        limits,
        gate: solid.gate,
        kernel,
        proposer: None,
        extent: None,
    }
}

/// Compiles a part, and gives the report with the mesh if there is one.
///
/// # Errors
/// Returns the error of a compiler that did not even report.
pub fn compiled(
    compiler: &dyn ParametricCompiler,
    memory: &Memory,
    part: &ParametricRepresentation,
) -> Checked<(CompileReport, Option<Mesh>)> {
    let part = memory.store(part)?;
    let report = finish(compiler.compile(memory, part))?.map_err(|error| error.to_string())?;
    let report = memory.load(report)?;
    let mesh = match report.solid {
        Some(solid) => Some(finish(read_mesh(memory, solid))?.map_err(|error| error.to_string())?),
        None => None,
    };
    Ok((report, mesh))
}

/// Compiles a part that must compile.
///
/// # Errors
/// Returns the reason if it does not.
pub fn mesh_of(
    compiler: &dyn ParametricCompiler,
    part: &ParametricRepresentation,
) -> Checked<Mesh> {
    let (report, mesh) = compiled(compiler, &memory(), part)?;
    mesh.ok_or_else(|| format!("{:?}", report.attempts))
}

/// The extents of a mesh.
fn extents(mesh: &Mesh) -> [f64; 3] {
    mesh.bounds().map_or([0.0; 3], |[low, high]| {
        std::array::from_fn(|axis| high[axis] - low[axis])
    })
}

/// What is compared between builds: the topology and the measures of a compiled part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// The number of vertices less that of edges plus that of faces.
    pub euler: i64,
    /// The number of faces on each declared face, by its number.
    pub declared: Vec<u64>,
    /// The volume.
    pub volume: f64,
    /// The extents.
    pub extents: [f64; 3],
}

/// The compiled parts by name.
pub type Outcomes = BTreeMap<String, Outcome>;

/// Holds a compiled mesh against what is known of its part.
///
/// # Errors
/// Returns the first difference.
pub fn agrees(known: &Known, mesh: &Mesh, limits: &CadLimits) -> Checked {
    let size = mesh.diagonal();
    let name = known.name;
    // A blend's own facets miss it by a chord, and so do those of the edge on which it runs.
    let volume_error = 2.0 * known.area * limits.tess_chord_max * size;
    let volume = mesh.volume();
    ensure((volume - known.volume).abs() <= volume_error, || {
        format!(
            "{name}: a volume of {volume} where {} is right",
            known.volume
        )
    })?;
    for (found, right) in extents(mesh).into_iter().zip(known.extents) {
        ensure(
            (found - right).abs() <= 2.0 * limits.tess_chord_max * size,
            || format!("{name}: an extent of {found} where {right} is right"),
        )?;
    }
    Ok(())
}

/// Compiles every known part, holds it against its measures, and gives the outcomes.
///
/// # Errors
/// Returns the first difference.
pub fn compile_all(compiler: &MeshCompiler) -> Checked<Outcomes> {
    let mut outcomes = Outcomes::new();
    for known in known() {
        let memory = memory();
        let (report, mesh) = compiled(compiler, &memory, &known.part)?;
        let mesh = mesh.ok_or_else(|| format!("{}: {:?}", known.name, report.attempts))?;
        agrees(&known, &mesh, &compiler.limits)?;
        let count: usize = known.part.face_counts().iter().sum();
        let mut declared = vec![0; count];
        for run in &report.faces {
            let number = run
                .declared
                .and_then(|number| declared.get_mut(number as usize));
            *number.ok_or_else(|| format!("{}: a face lies on no declared one", known.name))? +=
                run.faces;
        }
        let faces = mesh.triangles.len() as i64;
        outcomes.insert(
            known.name.to_owned(),
            Outcome {
                euler: mesh.positions.len() as i64 - faces * 3 / 2 + faces,
                declared,
                volume: mesh.volume(),
                extents: extents(&mesh),
            },
        );
    }
    Ok(outcomes)
}

/// Holds outcomes against those of another build: equal topology, and lengths within `tolerance` of the part's diagonal.
///
/// # Errors
/// Returns the first difference.
pub fn same_outcomes(found: &Outcomes, right: &Outcomes, tolerance: f64) -> Checked {
    ensure(found.keys().eq(right.keys()), || {
        "the builds compiled other parts".to_owned()
    })?;
    for ((name, found), right) in found.iter().zip(right.values()) {
        ensure(
            found.euler == right.euler && found.declared == right.declared,
            || format!("{name}: the topology {found:?} where the other build has {right:?}"),
        )?;
        let size = right
            .extents
            .iter()
            .map(|side| side * side)
            .sum::<f64>()
            .sqrt();
        let sides = found.extents.iter().zip(&right.extents);
        let far = sides.map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        ensure(far <= tolerance * size, || {
            format!("{name}: the extents differ by {far}")
        })?;
        // A surface that is off by the tolerance everywhere changes the volume by no more than this share of the box round it.
        let apart = (found.volume - right.volume).abs();
        ensure(apart <= tolerance * size.powi(3), || {
            format!("{name}: the volumes differ by {apart}")
        })?;
    }
    Ok(())
}

/// The address under which a representation is stored.
///
/// # Errors
/// Returns the reason why it cannot be stored.
pub fn address(part: &ParametricRepresentation) -> Checked<ContentAddress> {
    memory().put(&stored(part).map_err(|error| error.to_string())?)
}

/// Reads each text as a representation and gives the address of its canonical form.
///
/// # Errors
/// Returns the first text that is none.
pub fn canonical(texts: &[String]) -> Checked<Vec<String>> {
    let addresses = texts.iter().map(|text| {
        let part: ParametricRepresentation =
            decode(text.as_bytes()).map_err(|error| error.to_string())?;
        Ok(address(&part)?.to_string())
    });
    addresses.collect()
}

/// Traces the known raster.
///
/// # Errors
/// Returns the tracer's refusal.
pub fn traced() -> Checked<Vec<Region>> {
    trace(&raster::part().raster(), &Counter::new()).map_err(|error| error.to_string())
}

/// The digest of the known raster's contours, as they are traced and simplified by one pixel.
///
/// # Errors
/// Returns the tracer's refusal.
pub fn contour_digest() -> Checked<String> {
    let regions = traced()?;
    let mut all = bytes(&regions);
    for region in &regions {
        for points in std::iter::once(&region.outer).chain(&region.holes) {
            all.extend(
                simplified(points, STEPS)
                    .iter()
                    .flatten()
                    .flat_map(|part| part.to_le_bytes()),
            );
        }
    }
    let digest = artefact_store::digest::Digest::digest(&Sha256, &all);
    let digest = finish(digest)??;
    Ok(ContentAddress::from_digest(digest).to_string())
}

fn area(paths: &Paths) -> f64 {
    let doubled: i128 = paths.iter().map(|path| doubled_area(path)).sum();
    doubled as f64 / 2.0 / (STEPS * STEPS) as f64
}

/// Offsets the traced contours outwards and inwards, and holds the areas against what a ball that rolls along the shape covers.
///
/// # Errors
/// Returns the first difference.
pub fn contour_offset(clipper: &Clipper) -> Checked {
    let regions = traced()?;
    let main = regions
        .iter()
        .max_by_key(|region| doubled_area(&region.outer));
    let main = main.ok_or("nothing was traced")?;
    let paths: Paths = std::iter::once(&main.outer)
        .chain(&main.holes)
        .cloned()
        .collect();
    let [covered, hole] = raster::areas();
    let round = std::f64::consts::PI * raster::ROUND;
    // The outline of the two bars with the round end, and that of the hole.
    let around = 80.0 - 10.0 + round + 40.0 + 60.0 + 30.0 + 100.0;
    let hole_around = 64.0;
    for offset in [3.0_f64, -3.0] {
        let moved = clipper
            .offset(
                &paths,
                offset * STEPS as f64,
                Join::Round(STEPS as f64 / 32.0),
            )
            .map_err(|refusal| refusal.to_string())?;
        let moved = clipper
            .combine(Operation::Union, &moved, &Paths::new())
            .map_err(|refusal| refusal.to_string())?;
        let square = offset.powi(2);
        let disc = std::f64::consts::PI * square;
        let straight = covered - hole + offset * (around + hole_around);
        // Outwards the three corners give a quarter disc each and the round end half a one, while the notch and the four corners of the hole each count a square twice. Inwards it is the other way round, but for the round end.
        let right = if offset > 0.0 {
            straight + 0.75 * disc + 0.5 * disc - 5.0 * square
        } else {
            straight + 3.0 * square + 0.5 * disc - 0.25 * disc - disc
        };
        let found = area(&moved);
        // The tracer rounds each corner of the raster off by less than half a pixel, and the arcs by less than a chord.
        let allowed = 0.02 * (around + hole_around) + 10.0 * 0.25;
        ensure((found - right).abs() <= allowed, || {
            format!("offset by {offset} the area is {found} where {right} is right")
        })?;
    }
    Ok(())
}
