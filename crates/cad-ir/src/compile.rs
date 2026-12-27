//! The default compiler: every feature becomes a mesh, which the solid kernel joins to the part (`A-010`, `A-028`, `A-148`).

use std::rc::Rc;

use core_contracts::artefact::ArtefactRef;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ParametricCompiler, SolidKernel, contract_version,
};
use core_contracts::names::{ComponentKind, StageKind, StepKind};
use core_contracts::schema::{
    BooleanOperation, CompileAttempt, CompileReport, CompiledFace, Diagnostic, Feature,
    FeatureOperation, ParametricRepresentation, Sketch,
};
use core_contracts::stage::{StageContext, StageError, read_artefact, write_artefact};
use solid_engine::gate::judge;
use solid_engine::mesh::{Mesh, Solid};
use solid_engine::settings::GateLimits;
use solid_engine::stage::{Attempt, Batches, read_mesh, stage_error, write_mesh};
use solid_engine::vector::{Vector, dot, unit};

use crate::blend::{Blend, classify, tools};
use crate::check::{Cause, Failure, check};
use crate::profile::Profile;
use crate::settings::CadLimits;
use crate::surface::Surface;
use crate::sweep::{Axis, Swept, extruded, revolved};
use crate::turn::{Fineness, cos_sin};

/// The component that produced a representation, as far as a compilation needs it (`A-115`).
///
/// It is reached inside the fourth stage, so an implementation that needs a model takes the stage's model slot. A producer that would only repeat itself, as the tracing of a contour does, offers none, and a failed part is then not retried.
pub trait Proposer {
    /// Gives another representation in the place of one that failed with `error`, or `None` if it has none.
    fn repair<'a>(
        &'a self,
        context: &'a dyn StageContext,
        failed: &'a ParametricRepresentation,
        error: &'a Diagnostic,
    ) -> ComponentFuture<'a, Option<ParametricRepresentation>>;
}

/// A dimension that the user gave for a part whose producer may miss it (`A-095`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    /// The direction in which it is measured, in the units of the representation.
    pub direction: Vector,
    /// The length.
    pub length: f64,
    /// The largest relative error.
    pub error_max: f64,
}

/// The default compiler.
#[derive(Clone)]
pub struct MeshCompiler {
    /// The thresholds of compilation.
    pub limits: CadLimits,
    /// The tolerances of the topological gate.
    pub gate: GateLimits,
    /// What computes the Booleans.
    pub kernel: Rc<dyn SolidKernel>,
    /// What can answer a failure with another representation.
    pub proposer: Option<Rc<dyn Proposer>>,
    /// The dimension that the part must have.
    pub extent: Option<Extent>,
}

/// Why a build ended without a part.
enum Ended {
    /// The representation is at fault.
    Failed(Failure),
    /// The attempt itself cannot go on.
    Stopped(StageError),
}

impl From<Failure> for Ended {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// A part while its features are applied.
#[derive(Default)]
struct Part {
    mesh: Mesh,
    /// Every surface that a feature has declared, with the number of its face among the part's declared ones.
    surfaces: Vec<Surface>,
    numbers: Vec<u64>,
}

/// How a feature's own solid is made.
enum Shape {
    Sweep(Swept, BooleanOperation),
    Blend(Blend, Vec<Vector>),
}

/// A point in the units of a sketch, as an axis in space.
fn axis_of(profile: &Profile, origin: [f64; 2], direction: [f64; 2]) -> Option<Axis> {
    Some(Axis {
        origin: profile.frame.point(origin),
        direction: unit(profile.frame.direction(direction))?,
    })
}

/// The solid of one feature. `size` is the diagonal of the part, by which all tolerances go.
fn shape(
    feature: &Feature,
    limits: &CadLimits,
    fineness: &Fineness,
    size: f64,
) -> Result<Shape, String> {
    let profile = |sketch: &Sketch| Profile::of(sketch);
    Ok(match &feature.operation {
        FeatureOperation::Extrusion {
            sketch,
            depth,
            boolean,
        } => Shape::Sweep(extruded(&profile(sketch)?, *depth, fineness)?, *boolean),
        FeatureOperation::Revolution {
            sketch,
            axis_origin,
            axis_direction,
            angle_degrees,
            boolean,
        } => {
            let profile = profile(sketch)?;
            let axis = axis_of(&profile, *axis_origin, *axis_direction)
                .ok_or("its axis has no direction")?;
            let reach = limits.edge_min * size;
            let swept = revolved(&profile, &axis, *angle_degrees, fineness, reach)?;
            Shape::Sweep(swept, *boolean)
        }
        FeatureOperation::Fillet { edges, radius } => {
            Shape::Blend(Blend::Round(*radius), edges.clone())
        }
        FeatureOperation::Chamfer { edges, distance } => {
            Shape::Blend(Blend::Flat(*distance), edges.clone())
        }
    })
}

/// The diagonal of all that the part's features add, which the part itself cannot exceed by more than a fillet.
fn estimated(part: &ParametricRepresentation, limits: &CadLimits) -> Result<f64, Failure> {
    let coarse = Fineness {
        chord: f64::INFINITY,
        cosine: 0.0,
    };
    let mut whole = Mesh::default();
    for feature in &part.features {
        let adds = matches!(
            feature.operation,
            FeatureOperation::Extrusion {
                boolean: BooleanOperation::Union,
                ..
            } | FeatureOperation::Revolution {
                boolean: BooleanOperation::Union,
                ..
            }
        );
        if !adds {
            continue;
        }
        let made = shape(feature, limits, &coarse, 0.0);
        let made = made.map_err(|reason| Failure::of(Cause::Refused, feature, reason))?;
        if let Shape::Sweep(swept, _) = made {
            let first = whole.positions.len() as u32;
            whole.positions.extend(swept.mesh.positions);
            let corners = swept.mesh.triangles.into_iter();
            whole
                .triangles
                .extend(corners.map(|corners| corners.map(|corner| corner + first)));
        }
    }
    let size = whole.diagonal();
    if !(size.is_finite() && size > 0.0) {
        return Err(Failure::whole(
            Cause::NotFinite,
            "a coordinate of the part is not finite",
        ));
    }
    Ok(size)
}

impl MeshCompiler {
    /// Joins `tool` to the part through the kernel.
    async fn combined(
        &self,
        context: &dyn StageContext,
        feature: &Feature,
        operation: BooleanOperation,
        part: &Mesh,
        tool: &Mesh,
    ) -> Result<Mesh, Ended> {
        let refused = |error: StageError| match error {
            StageError::Diagnosed(diagnostic) => {
                Ended::Failed(Failure::of(Cause::Refused, feature, diagnostic.reason))
            }
            error => Ended::Stopped(error),
        };
        let part = write_mesh(context, part).await.map_err(Ended::Stopped)?;
        let tool = write_mesh(context, tool).await.map_err(Ended::Stopped)?;
        let joined = self.kernel.boolean(context, operation, part, tool).await;
        let joined = joined.map_err(refused)?;
        read_mesh(context, joined).await.map_err(Ended::Stopped)
    }

    /// Applies one feature, whose first declared face has the number `first`.
    async fn apply(
        &self,
        context: &dyn StageContext,
        feature: &Feature,
        first: u64,
        part: &mut Part,
        size: f64,
    ) -> Result<(), Ended> {
        let limits = &self.limits;
        let refused = |reason: String| Failure::of(Cause::Refused, feature, reason);
        let fineness = Fineness::new(limits.tess_chord_max, limits.tess_angle_max, size);
        let made = shape(feature, limits, &fineness, size).map_err(refused)?;
        // The feature's own solid is one work unit, and each call of the kernel reports its own.
        context.work_unit_done();
        let mut steps = Vec::new();
        match made {
            Shape::Sweep(swept, boolean) => {
                part.numbers
                    .extend(first..first + swept.surfaces.len() as u64);
                part.surfaces.extend(swept.surfaces);
                steps.push((boolean, swept.mesh));
            }
            Shape::Blend(blend, points) => {
                let tools = tools(&part.mesh, &part.surfaces, &points, blend, limits, size);
                for tool in tools.map_err(refused)? {
                    for (surface, point) in tool.surfaces {
                        part.numbers.push(first + point as u64);
                        part.surfaces.push(surface);
                    }
                    steps.push((tool.operation, tool.mesh));
                }
            }
        }
        let mut changed = 0.0;
        for (operation, tool) in steps {
            if context.is_cancelled() {
                return Err(Ended::Stopped(StageError::Cancelled));
            }
            let before = part.mesh.volume();
            part.mesh = if part.mesh.triangles.is_empty() {
                tool
            } else {
                self.combined(context, feature, operation, &part.mesh, &tool)
                    .await?
            };
            changed += (part.mesh.volume() - before).abs();
        }
        if part
            .mesh
            .positions
            .iter()
            .flatten()
            .any(|part| !part.is_finite())
        {
            let reason = "it gives a coordinate that is not finite";
            return Err(Failure::of(Cause::NotFinite, feature, reason).into());
        }
        if part.mesh.triangles.is_empty() {
            return Err(Failure::of(Cause::Empty, feature, "it leaves nothing of the part").into());
        }
        if changed <= limits.volume_min * size.powi(3) {
            return Err(Failure::of(Cause::NoEffect, feature, "it changes nothing").into());
        }
        Ok(())
    }

    /// Applies every feature in order. Each is named in the attempt marker before anything is done for it (`A-019`).
    async fn features(
        &self,
        context: &dyn StageContext,
        representation: &ParametricRepresentation,
        size: f64,
    ) -> Result<Part, Ended> {
        let mut part = Part::default();
        let mut first = 0;
        for feature in &representation.features {
            if context.is_cancelled() {
                return Err(Ended::Stopped(StageError::Cancelled));
            }
            let named = context.step(StepKind::ParametricCompile, Some(&feature.name));
            named.await.map_err(Ended::Stopped)?;
            self.apply(context, feature, first, &mut part, size).await?;
            first += feature.faces() as u64;
        }
        Ok(part)
    }

    /// Checks the finished part (`A-023`).
    fn finished(&self, context: &dyn StageContext, part: &Mesh) -> Result<(), Ended> {
        let size = part.diagonal();
        if part.volume() <= self.limits.volume_min * size.powi(3) {
            return Err(
                Failure::whole(Cause::TooSmall, "the part encloses hardly any volume").into(),
            );
        }
        if let Some(extent) = self.extent {
            let along = part
                .positions
                .iter()
                .map(|point| dot(*point, extent.direction));
            let ends = along.fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], at| {
                [low.min(at), high.max(at)]
            });
            let length = ends[1] - ends[0];
            if (length - extent.length).abs() > extent.error_max * extent.length {
                let reason = format!(
                    "the part is {length} long where the user gave {}",
                    extent.length
                );
                return Err(Failure::whole(Cause::Extent, reason).into());
            }
        }
        let work = &Attempt(context);
        let judged = part
            .placed([1.0, 0.0, 0.0, 0.0], 1.0)
            .and_then(|placed| Solid::round(&placed, work))
            .and_then(|solid| {
                let batch = Batches::of(context.configuration().memory_tier).pairs;
                judge(&solid, &self.gate, batch, work)
            });
        let judged = judged.map_err(|error| Ended::Stopped(stage_error(error)))?;
        if context.is_cancelled() {
            return Err(Ended::Stopped(StageError::Cancelled));
        }
        match judged.defects.first() {
            None => Ok(()),
            Some(defect) => {
                let reason = format!(
                    "the part did not pass the topological gate: {}",
                    defect.detail
                );
                Err(Failure::whole(Cause::Gate, reason).into())
            }
        }
    }

    async fn build(
        &self,
        context: &dyn StageContext,
        representation: &ParametricRepresentation,
    ) -> Result<Part, Ended> {
        check(representation, &self.limits)?;
        let curved = representation.features.iter().any(Feature::is_faceted);
        let mut size = estimated(representation, &self.limits)?;
        // The tolerances go by the finished part, which cuts can only make smaller, so a part that shrank is made again more finely.
        loop {
            let part = self.features(context, representation, size).await?;
            let actual = part.mesh.diagonal();
            if !curved || size <= actual * (1.0 + self.limits.edge_min) {
                self.finished(context, &part.mesh)?;
                return Ok(part);
            }
            size = actual;
        }
    }

    /// Stores the compiled mesh, with the faces that lie on one declared surface next to each other.
    async fn store(
        &self,
        context: &dyn StageContext,
        part: Part,
    ) -> Result<(ArtefactRef<core_contracts::schema::Mesh>, Vec<CompiledFace>), StageError> {
        let Part {
            mut mesh,
            surfaces,
            numbers,
        } = part;
        let reach = 2.0 * self.limits.tess_chord_max * mesh.diagonal();
        let [cosine, _] = cos_sin(self.limits.tess_angle_max);
        let classes = classify(&mesh, &surfaces, reach, cosine);
        let class = |face: usize| classes[face].map(|class| numbers[class as usize]);
        let mut order: Vec<usize> = (0..classes.len()).collect();
        order.sort_by_key(|face| (class(*face), *face));
        let mut faces: Vec<CompiledFace> = Vec::new();
        for (at, face) in order.iter().enumerate() {
            let declared = class(*face);
            match faces.last_mut() {
                Some(run) if run.declared == declared => run.faces += 1,
                _ => faces.push(CompiledFace {
                    declared,
                    first_face: at as u64,
                    faces: 1,
                }),
            }
        }
        mesh.triangles = order.iter().map(|face| mesh.triangles[*face]).collect();
        Ok((write_mesh(context, &mesh).await?, faces))
    }
}

impl Component for MeshCompiler {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "mesh-compiler".to_owned(),
            contract: contract_version(ComponentKind::ParametricCompiler),
        }
    }
}

impl ParametricCompiler for MeshCompiler {
    fn compile<'a>(
        &'a self,
        context: &'a dyn StageContext,
        representation: ArtefactRef<ParametricRepresentation>,
    ) -> ComponentFuture<'a, ArtefactRef<CompileReport>> {
        Box::pin(async move {
            let mut reference = representation;
            let mut part = read_artefact(context, reference).await?;
            let mut report = CompileReport {
                attempts: Vec::new(),
                solid: None,
                faces: Vec::new(),
                faceted_features: Vec::new(),
            };
            loop {
                let failure = match self.build(context, &part).await {
                    Ok(built) => {
                        let (solid, faces) = self.store(context, built).await?;
                        report.solid = Some(solid);
                        report.faces = faces;
                        report.faceted_features = part.faceted_features();
                        None
                    }
                    Err(Ended::Stopped(error)) => return Err(error),
                    Err(Ended::Failed(failure)) => {
                        let last = part.features.last().map(|feature| feature.name.as_str());
                        // Nothing was attempted of a part that was refused before its first feature.
                        let early = [Cause::TooManyFeatures, Cause::Invalid, Cause::Empty];
                        let last = last.filter(|_| !early.contains(&failure.cause));
                        Some(failure.diagnostic(StageKind::Solidification, last))
                    }
                };
                report.attempts.push(CompileAttempt {
                    representation: reference,
                    error: failure.clone(),
                });
                let (Some(error), Some(proposer)) = (failure, &self.proposer) else {
                    break;
                };
                if report.attempts.len() > self.limits.repair_retries_max {
                    break;
                }
                // The proposer is no step of the compiler, so its death is not laid to a feature.
                context.step(StepKind::Stage, Some("proposal")).await?;
                let Some(next) = proposer.repair(context, &part, &error).await? else {
                    break;
                };
                reference = write_artefact(context, &next).await?;
                part = next;
            }
            context.step(StepKind::Stage, Some("compiled")).await?;
            write_artefact(context, &report).await
        })
    }
}
