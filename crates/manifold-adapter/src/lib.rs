//! Solid Booleans by `manifold` 4.0.0 (`A-028`): the vendored C++ library on native hosts, and the module of the package `manifold-3d` in browsers.

use core_contracts::artefact::ArtefactRef;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, SolidKernel, contract_version,
};
use core_contracts::names::ComponentKind;
use core_contracts::schema::{self, BooleanOperation};
use core_contracts::stage::StageContext;
use solid_engine::mesh::Mesh;
use solid_engine::stage::{read_mesh, stage_error, write_mesh};
use solid_engine::work::EngineError;

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(not(target_family = "wasm"))]
pub use native::Manifold;
#[cfg(target_family = "wasm")]
pub use web::Manifold;

impl Component for Manifold {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "manifold".to_owned(),
            contract: contract_version(ComponentKind::SolidKernel),
        }
    }
}

impl SolidKernel for Manifold {
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        operation: BooleanOperation,
        left: ArtefactRef<schema::Mesh>,
        right: ArtefactRef<schema::Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<schema::Mesh>> {
        Box::pin(async move {
            let left = read_mesh(context, left).await?;
            let right = read_mesh(context, right).await?;
            let result = self
                .combine(operation, &left, &right)
                .map_err(stage_error)?;
            // The library reports nothing until it returns, so the whole call is one work unit.
            context.work_unit_done();
            write_mesh(context, &result).await
        })
    }
}

/// What the library is asked to do, with nothing left out.
fn checked(result: Mesh) -> Result<Mesh, EngineError> {
    result.check()?;
    Ok(result)
}

/// The library's own words for a mesh that it refuses.
fn refused(status: impl std::fmt::Display) -> EngineError {
    EngineError::Input(format!("the solid kernel refused the solid: {status}"))
}
