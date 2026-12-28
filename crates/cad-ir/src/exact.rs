//! Exact export (`A-146`): the one trait that every exact kernel implements, and the stage that builds a part through it, judges and measures the result, and writes the file with its tags.

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ArtefactRef;
use core_contracts::component::PrintabilityAnalyser;
use core_contracts::ladder::Configuration;
use core_contracts::names::{ExportFormat, ProvenanceTag, StageKind, StepKind};
use core_contracts::schema::{
    BooleanOperation, BuildSettings, ExactKernelRecord, Export, ExportSidecar, Feature,
    FeatureOperation, GateDefect, GateVerdict, ParametricRepresentation, PrintabilityReport,
    Sketch, SketchCurve, SketchLoop,
};
use core_contracts::stage::{
    ExportInput, ExportOutput, ExportStage, PartExport, PeakEstimate, Progress, STAGE_CONTRACT,
    StageContext, StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use serde::{Deserialize, Serialize};
use solid_engine::gate::judge;
use solid_engine::mesh::{Mesh, Solid};
use solid_engine::settings::SolidLimits;
use solid_engine::stage::{Attempt, Batches, stage_error, write_solid};
use solid_engine::vector::{Vector, distance, dot, scale, unit};

use crate::check::{Cause, Failure, check};
use crate::edges::{Edge, along, nearest};
use crate::matching::{Face, Reach, declared_tags, file_tags, runs};
use crate::profile::{Curve, Profile};
use crate::settings::CadLimits;
use crate::surface::Surface;
use crate::sweep::{Axis, extruded_surfaces, revolved_surfaces};
use crate::turn::cos_sin;

/// The version of the messages between this crate and an exact kernel. A kernel of another major version is refused before it is given anything to do (`A-184`).
pub const BRIDGE: ContractVersion = ContractVersion::new(1, 0);

/// What an exact kernel states about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// The version of the bridge that it was built against.
    pub bridge: ContractVersion,
    /// What the export records of it.
    #[serde(flatten)]
    pub record: ExactKernelRecord,
}

/// Why an exact kernel did not do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelError {
    /// It is disabled, missing, or does not load.
    Unavailable(String),
    /// It refused the operation, for this reason of its own.
    Refused(String),
}

impl fmt::Display for KernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) | Self::Refused(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for KernelError {}

/// The result of a kernel call.
pub type KernelFuture<'a, T> = LocalFuture<'a, Result<T, KernelError>>;

/// How a profile moves to make a solid.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Motion {
    /// Along a vector.
    Straight(Vector),
    /// Round an axis.
    Round {
        /// A point on the axis.
        origin: Vector,
        /// Its unit direction.
        axis: Vector,
        /// The angle, at most 360 degrees.
        degrees: f64,
    },
}

/// A curve as every kernel takes it: points on it and nothing that would have to be derived.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Trace {
    /// A line between two points.
    Line([Vector; 2]),
    /// An arc from the first point through the second to the third.
    Arc([Vector; 3]),
    /// A whole circle.
    Circle {
        /// Its centre.
        centre: Vector,
        /// Its unit axis.
        axis: Vector,
        /// Its radius.
        radius: f64,
    },
}

impl From<&Curve> for Trace {
    fn from(curve: &Curve) -> Self {
        match *curve {
            Curve::Line { from, to } => Self::Line([from, to]),
            Curve::Arc {
                from,
                centre,
                axis,
                degrees,
                ..
            } if degrees >= 360.0 => Self::Circle {
                centre,
                axis,
                radius: distance(from, centre),
            },
            Curve::Arc { from, to, .. } => Self::Arc([from, curve.middle(), to]),
        }
    }
}

/// One operation on the solid that a kernel holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    /// Sweep a profile and join the result.
    Sweep {
        /// The outer loop and then the holes, each a closed run of curves.
        loops: Vec<Vec<Trace>>,
        /// How the profile moves.
        motion: Motion,
        /// How the result joins what is there. The first one stands alone.
        boolean: BooleanOperation,
    },
    /// Round edges.
    Fillet {
        /// The kernel's numbers of the edges.
        edges: Vec<u32>,
        /// The radius.
        radius: f64,
    },
    /// Bevel edges.
    Chamfer {
        /// The kernel's numbers of the edges.
        edges: Vec<u32>,
        /// The distance along both faces.
        distance: f64,
    },
}

/// An edge between two faces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Beside {
    /// The edge.
    pub edge: Edge,
    /// The outward normals of both faces at the middle of the edge.
    pub normals: [Vector; 2],
}

/// What a kernel says of the solid that it holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Description {
    /// Whether the solid is one valid shape by the kernel's own test.
    pub valid: bool,
    /// The largest tolerance of any vertex, edge, or face.
    pub tolerance: f64,
    /// The enclosed volume.
    pub volume: f64,
    /// The faces, in the kernel's order.
    pub faces: Vec<Face>,
}

/// Triangles for an exact solid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tessellation {
    /// The vertices. Faces may each bring their own along a shared edge.
    pub positions: Vec<Vector>,
    /// The triangles, anticlockwise when seen from outside.
    pub triangles: Vec<[u32; 3]>,
    /// The number of the face of each triangle, in the order of [`Description::faces`].
    pub faces: Vec<u32>,
}

/// A solid under construction inside an exact kernel. Dropping it releases all that the kernel holds for it.
pub trait ExactSolid {
    /// Does one operation.
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()>;

    /// Every edge between two faces.
    fn edges(&self) -> KernelFuture<'_, Vec<Beside>>;

    /// Checks and measures the solid.
    fn describe(&self) -> KernelFuture<'_, Description>;

    /// Divides the solid into triangles no farther from it than `chord` and turning no more than `degrees` from one to the next.
    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation>;

    /// Writes the solid as a STEP file in millimetres.
    fn write(&self) -> KernelFuture<'_, Vec<u8>>;

    /// Reads a STEP file back and describes its faces in the order in which the file lists them.
    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>>;
}

/// An exact kernel, which is loaded only when this is asked for a solid (`A-097`).
pub trait ExactKernel {
    /// Loads the kernel, if it is not loaded yet, and starts an empty solid.
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)>;
}

/// The kernel of a user who has turned exact export off, or of a build without one (`A-147`).
#[derive(Clone, Debug)]
pub struct Absent(pub String);

impl ExactKernel for Absent {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        Box::pin(std::future::ready(Err(KernelError::Unavailable(
            self.0.clone(),
        ))))
    }
}

/// The same part turned and scaled about the origin.
#[must_use]
pub fn moved(
    part: &ParametricRepresentation,
    rotation: [f64; 4],
    factor: f64,
) -> Option<ParametricRepresentation> {
    let norm = rotation.iter().map(|part| part * part).sum::<f64>();
    if !(norm.is_finite() && norm > 0.0 && factor.is_finite() && factor > 0.0) {
        return None;
    }
    let turn = |[x, y, z]: Vector| {
        let [w, i, j, k] = rotation;
        let twice = 2.0 / norm;
        let cross = |[a, b, c]: Vector| [j * c - k * b, k * a - i * c, i * b - j * a];
        // The vector plus twice the scalar part times one cross product and twice the next.
        let [once, again] = {
            let once = cross([x, y, z]);
            [once, cross(once)]
        };
        std::array::from_fn(|axis| [x, y, z][axis] + twice * (w * once[axis] + again[axis]))
    };
    let place = |point: Vector| scale(turn(point), factor);
    let flat = |[x, y]: [f64; 2]| [x * factor, y * factor];
    let sketch = |sketch: &Sketch| {
        let stored = |stored: &SketchLoop| match stored {
            SketchLoop::Circle { centre, radius } => SketchLoop::Circle {
                centre: flat(*centre),
                radius: radius * factor,
            },
            SketchLoop::Path { start, curves } => SketchLoop::Path {
                start: flat(*start),
                curves: curves
                    .iter()
                    .map(|curve| match curve {
                        SketchCurve::Line { to } => SketchCurve::Line { to: flat(*to) },
                        SketchCurve::Arc { through, to } => SketchCurve::Arc {
                            through: flat(*through),
                            to: flat(*to),
                        },
                    })
                    .collect(),
            },
        };
        Sketch {
            origin: place(sketch.origin),
            x_axis: turn(sketch.x_axis),
            normal: turn(sketch.normal),
            outer: stored(&sketch.outer),
            inner: sketch.inner.iter().map(stored).collect(),
        }
    };
    let features = part.features.iter().map(|feature| Feature {
        name: feature.name.clone(),
        operation: match &feature.operation {
            FeatureOperation::Extrusion {
                sketch: profile,
                depth,
                boolean,
            } => FeatureOperation::Extrusion {
                sketch: sketch(profile),
                depth: depth * factor,
                boolean: *boolean,
            },
            FeatureOperation::Revolution {
                sketch: profile,
                axis_origin,
                axis_direction,
                angle_degrees,
                boolean,
            } => FeatureOperation::Revolution {
                sketch: sketch(profile),
                axis_origin: flat(*axis_origin),
                axis_direction: *axis_direction,
                angle_degrees: *angle_degrees,
                boolean: *boolean,
            },
            FeatureOperation::Fillet { edges, radius } => FeatureOperation::Fillet {
                edges: edges.iter().map(|point| place(*point)).collect(),
                radius: radius * factor,
            },
            FeatureOperation::Chamfer { edges, distance } => FeatureOperation::Chamfer {
                edges: edges.iter().map(|point| place(*point)).collect(),
                distance: distance * factor,
            },
        },
    });
    Some(ParametricRepresentation {
        features: features.collect(),
    })
}

/// Joins the pieces of the faces along their common edges, and drops the triangles that have lost a side.
///
/// Each face brings its own vertices along an edge, which may lie `reach` apart from those of its neighbour. Two of one face are joined only if they are the same point, as at a seam or a pole, so that an edge that is too short still reaches the gate.
#[must_use]
pub fn welded(tessellation: &Tessellation, reach: f64) -> (Mesh, Vec<u32>) {
    type Cell = [i64; 3];
    let cell = |point: Vector| -> Cell { point.map(|part| (part / reach).floor() as i64) };
    let mut owners = vec![u32::MAX; tessellation.positions.len()];
    for (corners, face) in tessellation.triangles.iter().zip(&tessellation.faces) {
        for corner in corners {
            owners[*corner as usize] = *face;
        }
    }
    let mut cells: BTreeMap<Cell, Vec<u32>> = BTreeMap::new();
    let mut positions: Vec<Vector> = Vec::new();
    // The faces that have a vertex in each joined one.
    let mut faces: Vec<Vec<u32>> = Vec::new();
    let mut vertices = Vec::with_capacity(tessellation.positions.len());
    for (point, owner) in tessellation.positions.iter().zip(owners) {
        let home = cell(*point);
        let near = (0..27).filter_map(|at| {
            let beside = [at % 3 - 1, at / 3 % 3 - 1, at / 9 - 1];
            cells.get(&std::array::from_fn(|axis| home[axis] + beside[axis]))
        });
        let known = near.flatten().copied().find(|vertex| {
            let vertex = *vertex as usize;
            let apart = distance(positions[vertex], *point);
            apart == 0.0 || (apart <= reach && !faces[vertex].contains(&owner))
        });
        let vertex = known.unwrap_or_else(|| {
            let vertex = positions.len() as u32;
            positions.push(*point);
            faces.push(Vec::new());
            cells.entry(home).or_default().push(vertex);
            vertex
        });
        faces[vertex as usize].push(owner);
        vertices.push(vertex);
    }
    let joined = tessellation.triangles.iter().zip(&tessellation.faces);
    let joined = joined
        .map(|(corners, face)| (corners.map(|corner| vertices[corner as usize]), *face))
        .filter(|([a, b, c], _)| a != b && b != c && c != a);
    let (triangles, faces) = joined.unzip();
    (Mesh::inferred(positions, triangles), faces)
}

/// The stage that writes exact files.
#[derive(Clone)]
pub struct ExactStage {
    /// The thresholds of compilation.
    pub cad: CadLimits,
    /// The thresholds of the gate and the report.
    pub solid: SolidLimits,
    /// The kernel.
    pub kernel: Rc<dyn ExactKernel>,
    /// What measures printability.
    pub analyser: Rc<dyn PrintabilityAnalyser>,
}

/// The surfaces of a feature's declared faces, in the coordinates of the part.
fn surfaces(feature: &Feature, reach: f64) -> Result<Vec<Surface>, String> {
    Ok(match &feature.operation {
        FeatureOperation::Extrusion { sketch, depth, .. } => {
            extruded_surfaces(&Profile::of(sketch)?, *depth)
        }
        FeatureOperation::Revolution {
            sketch,
            axis_origin,
            axis_direction,
            angle_degrees,
            ..
        } => {
            let profile = Profile::of(sketch)?;
            let axis = round_axis(&profile, *axis_origin, *axis_direction)?;
            revolved_surfaces(&profile, &axis, *angle_degrees, reach)
        }
        // A blend's own surface is the kernel's. It lies on none that a sketch declares, so it is `inferred`.
        FeatureOperation::Fillet { .. } | FeatureOperation::Chamfer { .. } => {
            vec![Surface::Other; feature.faces()]
        }
    })
}

fn round_axis(profile: &Profile, origin: [f64; 2], direction: [f64; 2]) -> Result<Axis, String> {
    let direction = unit(profile.frame.direction(direction)).ok_or("its axis has no direction")?;
    Ok(Axis {
        origin: profile.frame.point(origin),
        direction,
    })
}

impl ExactStage {
    /// What the user is told when the exact file cannot be made (`A-064`): the failure, and what a mesh would lose.
    fn refused(part: &ParametricRepresentation, failure: &Failure, step: &str) -> StageError {
        let mut diagnostic = failure.diagnostic(StageKind::Export, Some(step));
        let lost = part.faceted_features();
        let lost = match lost.as_slice() {
            [] => "a mesh in its place would have no STEP file".to_owned(),
            lost => format!(
                "a mesh in its place would have no STEP file and only approximate the curved surfaces of {}",
                lost.join(", ")
            ),
        };
        diagnostic.reason = format!("{}; {lost}", diagnostic.reason);
        StageError::Diagnosed(diagnostic)
    }

    /// The operation of a feature on the solid as it is now.
    async fn operation(
        &self,
        feature: &Feature,
        solid: &dyn ExactSolid,
        size: f64,
    ) -> Result<Operation, String> {
        let loops = |profile: &Profile| {
            let traces = |outline: &Vec<(Curve, usize)>| {
                outline
                    .iter()
                    .map(|(curve, _)| Trace::from(curve))
                    .collect()
            };
            profile.loops.iter().map(traces).collect()
        };
        Ok(match &feature.operation {
            FeatureOperation::Extrusion {
                sketch,
                depth,
                boolean,
            } => {
                let profile = Profile::of(sketch)?;
                Operation::Sweep {
                    loops: loops(&profile),
                    motion: Motion::Straight(scale(profile.frame.normal, *depth)),
                    boolean: *boolean,
                }
            }
            FeatureOperation::Revolution {
                sketch,
                axis_origin,
                axis_direction,
                angle_degrees,
                boolean,
            } => {
                let profile = Profile::of(sketch)?;
                let axis = round_axis(&profile, *axis_origin, *axis_direction)?;
                Operation::Sweep {
                    loops: loops(&profile),
                    motion: Motion::Round {
                        origin: axis.origin,
                        axis: axis.direction,
                        degrees: *angle_degrees,
                    },
                    boolean: *boolean,
                }
            }
            FeatureOperation::Fillet { edges, radius } => Operation::Fillet {
                edges: self.chosen(edges, solid, size).await?,
                radius: *radius,
            },
            FeatureOperation::Chamfer { edges, distance } => Operation::Chamfer {
                edges: self.chosen(edges, solid, size).await?,
                distance: *distance,
            },
        })
    }

    /// The kernel's numbers of the edges that the points name, by the same rule as in the mesh compiler.
    async fn chosen(
        &self,
        points: &[Vector],
        solid: &dyn ExactSolid,
        size: f64,
    ) -> Result<Vec<u32>, String> {
        let edges = solid.edges().await.map_err(|error| error.to_string())?;
        let reach = self.cad.tess_chord_max * size;
        let [blunt, turn] = cos_sin(2.0 * self.cad.tess_angle_max);
        // A smooth change from one face to the next is no edge that a point could name.
        let sharp = edges.into_iter().filter(
            |Beside {
                 normals: [a, b], ..
             }| dot(*a, *b) < blunt,
        );
        let edges: Vec<Edge> = sharp.map(|beside| beside.edge).collect();
        let first = points
            .iter()
            .map(|point| nearest(&edges, *point, reach, turn));
        let first = first.collect::<Result<Vec<_>, _>>()?;
        let all = along(&edges, &first, reach, turn);
        Ok(all.into_iter().map(|at| edges[at].number).collect())
    }

    async fn export(
        &self,
        context: &dyn StageContext,
        input: &PartExport,
    ) -> Result<ExportOutput, StageError> {
        let given = read_artefact(context, input.part).await?;
        let tags = read_artefact(context, input.provenance).await?;
        if tags.solid != input.part.address() {
            return Err(StageError::Artefact(
                "the tags describe another part".to_owned(),
            ));
        }
        let settings = match input.settings {
            Some(settings) => read_artefact(context, settings).await?,
            None => BuildSettings {
                rotation: [1.0, 0.0, 0.0, 0.0],
                thresholds: self.solid.printer,
            },
        };
        let calibration = read_artefact(context, input.calibration).await?;
        let refuse = |failure: Failure, step: &str| Self::refused(&given, &failure, step);
        let Some(factor) = calibration.scale() else {
            let reason = "the part has no scale, so no STEP file can be written in millimetres";
            return Err(refuse(Failure::whole(Cause::Invalid, reason), "scale"));
        };
        check(&given, &self.cad).map_err(|failure| refuse(failure, "check"))?;
        let part = moved(&given, settings.rotation, factor).ok_or_else(|| {
            let reason = "the build orientation is no rotation";
            refuse(Failure::whole(Cause::Invalid, reason), "check")
        })?;

        context
            .step(StepKind::ExactExport, Some("loading the exact kernel"))
            .await?;
        let opened = self.kernel.open().await;
        let (identity, mut solid) = match opened {
            Ok(opened) => opened,
            Err(KernelError::Unavailable(reason)) => return Err(StageError::NoExactFile(reason)),
            Err(KernelError::Refused(reason)) => {
                return Err(refuse(Failure::whole(Cause::Refused, reason), "loading"));
            }
        };
        if let Err(mismatch) = BRIDGE.check("exact-kernel-bridge", identity.bridge) {
            return Err(StageError::NoExactFile(mismatch.to_string()));
        }

        let mut declared = Vec::new();
        let (mut volume, mut size) = (0.0, 0.0);
        for feature in &part.features {
            if context.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            // The marker names the feature before the kernel hears of it (`A-019`).
            context
                .step(StepKind::ExactExport, Some(&feature.name))
                .await?;
            let failed =
                |cause, reason: String| refuse(Failure::of(cause, feature, reason), &feature.name);
            let operation = self.operation(feature, solid.as_ref(), size).await;
            let operation = operation.map_err(|reason| failed(Cause::Refused, reason))?;
            let applied = solid.apply(&operation).await;
            applied.map_err(|error| failed(Cause::Refused, error.to_string()))?;
            let after = solid.describe().await;
            let after = after.map_err(|error| failed(Cause::Refused, error.to_string()))?;
            size = size_of(&after.faces);
            if after.faces.is_empty() {
                return Err(failed(
                    Cause::Empty,
                    "it leaves nothing of the part".to_owned(),
                ));
            }
            if (after.volume - volume).abs() <= self.cad.volume_min * size.powi(3) {
                return Err(failed(Cause::NoEffect, "it changes nothing".to_owned()));
            }
            volume = after.volume;
            declared.extend(
                surfaces(feature, self.cad.edge_min * size)
                    .map_err(|reason| failed(Cause::Refused, reason))?,
            );
        }

        let whole = |step: &'static str| {
            move |error: KernelError| (Failure::whole(Cause::Refused, error.to_string()), step)
        };
        let told = |(failure, step): (Failure, &str)| refuse(failure, step);
        context.step(StepKind::ExactExport, Some("gate")).await?;
        let description = solid
            .describe()
            .await
            .map_err(whole("gate"))
            .map_err(told)?;
        let size = size_of(&description.faces);
        let reach = Reach {
            length: self.cad.edge_min * size,
            size,
        };
        let gate = |reason: String| refuse(Failure::whole(Cause::Gate, reason), "gate");
        if !description.valid {
            return Err(gate(
                "the exact solid is no valid shape by the kernel's own test".to_owned(),
            ));
        }
        if description.tolerance > reach.length {
            return Err(gate(format!(
                "a vertex, edge, or face of the exact solid has a tolerance of {}, and {} is allowed",
                description.tolerance, reach.length
            )));
        }
        let declared: Vec<_> = declared
            .into_iter()
            .enumerate()
            .map(|(index, surface)| (surface, tags.tag(index as u64)))
            .collect();
        let own = declared_tags(&description.faces, &declared, reach);
        let chord = self.cad.tess_chord_max * size;
        let tessellated = solid.tessellate(chord, self.cad.tess_angle_max).await;
        let tessellated = tessellated.map_err(whole("gate")).map_err(told)?;
        let (mut mesh, faces) = welded(&tessellated, reach.length / 2.0);
        for (measured, face) in mesh.measured.iter_mut().zip(&faces) {
            *measured = own.get(*face as usize) == Some(&ProvenanceTag::Measured);
        }
        let judged = self.judged(context, input, &mesh, &settings).await?;
        let (verdict, report) = judged.map_err(|defect| {
            let GateDefect { predicate, detail } = defect;
            gate(format!(
                "its tessellation failed the gate's test {predicate:?}: {detail}"
            ))
        })?;

        context
            .step(StepKind::ExactExport, Some("writing the STEP file"))
            .await?;
        let file = solid
            .write()
            .await
            .map_err(whole("writing"))
            .map_err(told)?;
        if context.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        let read = solid
            .read(&file)
            .await
            .map_err(whole("reading back"))
            .map_err(told)?;
        if read.is_empty() {
            let reason = "the STEP file holds no face when it is read back";
            return Err(refuse(Failure::whole(Cause::Empty, reason), "reading back"));
        }
        let solid_faces: Vec<_> = description.faces.iter().copied().zip(own).collect();
        let regions = runs(&file_tags(&read, &solid_faces, reach));
        let mut writer = context.create().await?;
        writer.append(&file).await?;
        let address = writer.finish().await?;
        let sidecar = ExportSidecar {
            format: input.format,
            file: address,
            size: file.len() as u64,
            chunk_size: context.chunk_size(),
            facets: read.len() as u64,
            regions,
        };
        let export = Export {
            format: input.format,
            file: address,
            sidecar: write_artefact(context, &sidecar).await?.address(),
            kernel: Some(identity.record),
        };
        Ok(ExportOutput {
            export: write_artefact(context, &export).await?,
            verdict: Some(verdict),
            report: Some(report),
        })
    }

    /// Judges the tessellation of the exact solid and measures it, as the fourth stage does with a mesh. The inner error is the first defect of a solid that did not pass.
    async fn judged(
        &self,
        context: &dyn StageContext,
        input: &PartExport,
        mesh: &Mesh,
        settings: &BuildSettings,
    ) -> Result<Result<Judged, GateDefect>, StageError> {
        let work = &Attempt(context);
        let placed = mesh
            .placed([1.0, 0.0, 0.0, 0.0], 1.0)
            .map_err(stage_error)?;
        let solid = Solid::round(&placed, work).map_err(stage_error)?;
        let batch = Batches::of(context.configuration().memory_tier).pairs;
        let judgement = judge(&solid, &self.solid.gate, batch, work).map_err(stage_error)?;
        if context.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        if let Some(defect) = judgement.defects.into_iter().next() {
            return Ok(Err(defect));
        }
        let stored = write_solid(context, &solid).await?;
        let verdict = GateVerdict {
            solid: stored,
            defects: Vec::new(),
            tested_pairs: judgement.tested_pairs,
        };
        context
            .step(StepKind::ExactExport, Some("printability report"))
            .await?;
        let analysed =
            self.analyser
                .analyse(context, stored, input.calibration, settings.thresholds);
        let report = analysed.await?;
        if read_artefact(context, report).await?.solid != stored {
            return Err(StageError::Artefact(
                "the printability report describes another solid".to_owned(),
            ));
        }
        let verdict = write_artefact(context, &verdict).await?;
        Ok(Ok((verdict, report)))
    }
}

/// The verdict and the report of a solid that passed.
type Judged = (ArtefactRef<GateVerdict>, ArtefactRef<PrintabilityReport>);

/// The diagonal of the bounds of all faces.
fn size_of(faces: &[Face]) -> f64 {
    let mut whole = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    for Face { bounds, .. } in faces {
        for axis in 0..3 {
            whole[0][axis] = whole[0][axis].min(bounds[0][axis]);
            whole[1][axis] = whole[1][axis].max(bounds[1][axis]);
        }
    }
    distance(whole[0], whole[1])
}

impl ExportStage for ExactStage {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &ExportInput, _: &Configuration) -> StageDeclaration {
        StageDeclaration {
            peak: PeakEstimate {
                bytes: EXACT_MEMORY,
                derivation:
                    "the exact kernel's own code and heap for a part of a few hundred faces"
                        .to_owned(),
            },
            work: EXACT_MEMORY,
            progress: Progress::Deadline,
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ExportInput,
    ) -> LocalFuture<'a, Result<ExportOutput, StageError>> {
        Box::pin(async move {
            match input {
                // Organic surfaces have no exact form, and no kernel is loaded to find that out (`A-097`).
                ExportInput::Solid(_) => Err(StageError::NoExactFile(
                    "only a parametric part has an exact form".to_owned(),
                )),
                ExportInput::Part(input) => {
                    context.admit(EXACT_MEMORY)?;
                    self.export(context, input).await
                }
            }
        })
    }
}

/// The memory that an exact export plans for, in bytes. The measurements that the kernels' suites record replace this figure once they exceed it.
pub const EXACT_MEMORY: u64 = 512 << 20;

/// The export stage of a build with an exact kernel: exact files go to one stage and printable ones to the other.
#[derive(Clone)]
pub struct EitherStage {
    /// Writes 3MF and STL files.
    pub printable: Rc<dyn ExportStage>,
    /// Writes STEP files.
    pub exact: Rc<dyn ExportStage>,
}

impl EitherStage {
    fn stage(&self, input: &ExportInput) -> &dyn ExportStage {
        match input.format() {
            ExportFormat::Step => self.exact.as_ref(),
            ExportFormat::ThreeMf | ExportFormat::Stl => self.printable.as_ref(),
        }
    }
}

impl ExportStage for EitherStage {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, input: &ExportInput, configuration: &Configuration) -> StageDeclaration {
        self.stage(input).declare(input, configuration)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ExportInput,
    ) -> LocalFuture<'a, Result<ExportOutput, StageError>> {
        self.stage(input).run(context, input)
    }
}
