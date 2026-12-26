//! The choice of one implementation for each component contract (`A-007`).

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use core_contracts::component::{
    CalibrationSolver, Component, ComputeBackend, Exporter, InferenceRuntime, ParametricCompiler,
    PrintabilityAnalyser, ReconstructionModel, Segmenter, SolidKernel, contract_version,
};
use core_contracts::names::ComponentKind;
use core_contracts::version::VersionMismatch;

/// The identifier of the wanted implementation for each contract that should not use its default.
pub type Selection = BTreeMap<ComponentKind, String>;

/// Why a component cannot be offered or chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComponentError {
    /// It was built against another major version of its contract.
    Version(VersionMismatch),
    /// Two implementations of one contract share an identifier.
    Duplicate(ComponentKind, String),
    /// No implementation with this identifier is offered.
    Unknown(ComponentKind, String),
    /// Nothing is offered for the contract.
    Unfilled(ComponentKind),
}

impl fmt::Display for ComponentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(mismatch) => mismatch.fmt(f),
            Self::Duplicate(kind, id) => write!(f, "two {kind} components are called {id}"),
            Self::Unknown(kind, id) => write!(f, "no {kind} component is called {id}"),
            Self::Unfilled(kind) => write!(f, "no {kind} component is offered"),
        }
    }
}

impl std::error::Error for ComponentError {}

/// The implementations offered for one contract. The first one is the default.
struct Slot<T: ?Sized> {
    kind: ComponentKind,
    offered: Vec<Rc<T>>,
}

impl<T: Component + ?Sized> Slot<T> {
    const fn new(kind: ComponentKind) -> Self {
        Self {
            kind,
            offered: Vec::new(),
        }
    }

    fn offer(&mut self, component: Rc<T>) -> Result<(), ComponentError> {
        let info = component.info();
        contract_version(self.kind)
            .check(self.kind.name(), info.contract)
            .map_err(ComponentError::Version)?;
        if self.offered.iter().any(|other| other.info().id == info.id) {
            return Err(ComponentError::Duplicate(self.kind, info.id));
        }
        self.offered.push(component);
        Ok(())
    }

    fn choose(&self, selection: &Selection) -> Result<Rc<T>, ComponentError> {
        let Some(id) = selection.get(&self.kind) else {
            let default = self.offered.first().cloned();
            return default.ok_or(ComponentError::Unfilled(self.kind));
        };
        let chosen = self.offered.iter().find(|other| other.info().id == *id);
        chosen
            .cloned()
            .ok_or_else(|| ComponentError::Unknown(self.kind, id.clone()))
    }
}

/// Declares the catalogue and the chosen set from one list of contracts.
macro_rules! catalogue {
    ($($(#[$meta:meta])* $field:ident: $contract:ident,)+) => {
        /// Every implementation that this build offers.
        pub struct Catalogue {
            $($field: Slot<dyn $contract>,)+
        }

        impl Default for Catalogue {
            fn default() -> Self {
                Self { $($field: Slot::new(ComponentKind::$contract),)+ }
            }
        }

        impl Catalogue {
            $(
                $(#[$meta])*
                ///
                /// # Errors
                /// Returns [`ComponentError`] for another major contract version or a repeated identifier.
                pub fn $field(&mut self, component: Rc<dyn $contract>) -> Result<(), ComponentError> {
                    self.$field.offer(component)
                }
            )+

            /// What `selection`, or else the default, gives for each contract by itself, for a build that does not offer every one.
            #[must_use]
            pub fn choices(&self, selection: &Selection) -> Choices {
                Choices { $($field: self.$field.choose(selection),)+ }
            }

            /// Fills every contract with the implementation that `selection` names, or else with its default.
            ///
            /// # Errors
            /// Returns [`ComponentError`] if a named implementation, or any for a contract, is not offered.
            pub fn resolve(&self, selection: &Selection) -> Result<Components, ComponentError> {
                let choices = self.choices(selection);
                Ok(Components { $($field: choices.$field?,)+ })
            }
        }

        /// The implementation chosen for each contract, or why there is none.
        pub struct Choices {
            $(#[doc = concat!("The choice of a `", stringify!($contract), "`.")] pub $field: Result<Rc<dyn $contract>, ComponentError>,)+
        }

        /// One implementation for each contract.
        #[derive(Clone)]
        pub struct Components {
            $(#[doc = concat!("The chosen `", stringify!($contract), "`.")] pub $field: Rc<dyn $contract>,)+
        }
    };
}

impl Catalogue {
    /// The compute backend that `selection` names, or else the default, for a caller that needs no other contract.
    ///
    /// # Errors
    /// Returns [`ComponentError`] if a named backend, or any, is not offered.
    pub fn chosen_compute_backend(
        &self,
        selection: &Selection,
    ) -> Result<Rc<dyn ComputeBackend>, ComponentError> {
        self.compute_backend.choose(selection)
    }
}

catalogue! {
    /// Offers a segmenter.
    segmenter: Segmenter,
    /// Offers a calibration solver.
    calibration_solver: CalibrationSolver,
    /// Offers a reconstruction model.
    reconstruction_model: ReconstructionModel,
    /// Offers an inference runtime.
    inference_runtime: InferenceRuntime,
    /// Offers a parametric compiler.
    parametric_compiler: ParametricCompiler,
    /// Offers a solid kernel.
    solid_kernel: SolidKernel,
    /// Offers a printability analyser.
    printability_analyser: PrintabilityAnalyser,
    /// Offers an exporter.
    exporter: Exporter,
    /// Offers a compute backend.
    compute_backend: ComputeBackend,
}
