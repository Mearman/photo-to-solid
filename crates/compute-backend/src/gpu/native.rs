//! What the native GPU backends share: the plan of a dispatch, the allocations, and the log.

use std::cell::RefCell;

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, Completion, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput, contract_version,
};
use core_contracts::names::ComponentKind;

use super::{Allowance, Program, Real};
use crate::kernel::{Kernel, Operator};
use crate::meter::Meter;

/// One open device of a native interface.
pub trait Machine {
    /// The device, as its driver names it.
    fn report(&self) -> DeviceReport;

    /// The largest buffer in bytes that a kernel may bind.
    fn largest_buffer(&self) -> u64;

    /// Runs the passes of `program` in order and returns the bytes of its output buffer. Each allocation is counted by `meter` before it is made, and the name of each pipeline or library kernel that ran is added to `ran`.
    ///
    /// # Errors
    /// Returns [`BackendError::ContextLost`] only for what the interface itself reports as a lost device.
    fn execute(
        &self,
        program: &Program<'_>,
        operator: Operator,
        meter: &Meter,
        ran: &mut Vec<String>,
    ) -> Result<Vec<u8>, BackendError>;
}

/// One dispatch for the log: the kernel, and the pipelines and library kernels that computed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatched {
    /// The kernel.
    pub kernel: String,
    /// The pipelines in the order in which they first ran.
    pub pipelines: Vec<String>,
}

/// A backend on a [`Machine`].
pub struct NativeBackend<M> {
    id: &'static str,
    open: Box<dyn Fn() -> Result<M, BackendError>>,
    machine: RefCell<M>,
    scratch: u64,
    meter: Meter,
    dispatched: RefCell<Vec<Dispatched>>,
}

impl<M: Machine> NativeBackend<M> {
    /// Opens a device with `open`, which is called again after a loss. `tile_min` bounds what lies between two steps.
    ///
    /// # Errors
    /// Returns why there is no device.
    pub fn new(
        id: &'static str,
        open: impl Fn() -> Result<M, BackendError> + 'static,
        tile_min: u64,
        meter: Meter,
    ) -> Result<Self, BackendError> {
        let machine = open()?;
        let granted = machine.largest_buffer();
        if granted < tile_min {
            return Err(BackendError::LimitTooLow {
                needed: tile_min,
                granted,
            });
        }
        Ok(Self {
            id,
            open: Box::new(open),
            machine: RefCell::new(machine),
            scratch: tile_min,
            meter,
            dispatched: RefCell::default(),
        })
    }

    /// Takes the log of what ran since the last call.
    #[must_use]
    pub fn take_dispatched(&self) -> Vec<Dispatched> {
        self.dispatched.take()
    }

    /// Reads from the open device.
    pub fn with_machine<T>(&self, read: impl FnOnce(&M) -> T) -> T {
        read(&self.machine.borrow())
    }

    fn allowance(&self) -> Allowance {
        Allowance {
            // Every device that these backends accept computes in FP16.
            real: Real::Half,
            buffer: self.machine.borrow().largest_buffer(),
            scratch: self.scratch,
        }
    }

    fn run(&self, call: &KernelCall<'_>) -> Result<KernelOutput, BackendError> {
        let program = Program::new(call, self.allowance())?;
        let unknown = || BackendError::UnknownKernel(call.kernel.to_owned());
        let operator = Kernel::find(call.kernel).ok_or_else(unknown)?.operator;
        let mut pipelines = Vec::new();
        let machine = self.machine.borrow();
        let read = machine.execute(&program, operator, &self.meter, &mut pipelines)?;
        let (bytes, number) = program.split(&read);
        self.dispatched.borrow_mut().push(Dispatched {
            kernel: call.kernel.to_owned(),
            pipelines,
        });
        Ok(KernelOutput {
            bytes,
            completion: Completion::Number(number),
        })
    }
}

/// Adds a name to a log that holds each one once.
pub(crate) fn note(ran: &mut Vec<String>, name: &str) {
    if !ran.iter().any(|known| known == name) {
        ran.push(name.to_owned());
    }
}

impl<M: Machine> Component for NativeBackend<M> {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.to_owned(),
            contract: contract_version(ComponentKind::ComputeBackend),
        }
    }
}

impl<M: Machine> ComputeBackend for NativeBackend<M> {
    fn kernels(&self) -> Vec<String> {
        Kernel::every().map(Kernel::name).collect()
    }

    fn device(&self) -> DeviceReport {
        self.machine.borrow().report()
    }

    fn largest_buffer(&self) -> Option<u64> {
        Some(self.machine.borrow().largest_buffer())
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        let program = Program::new(call, self.allowance());
        program.map_or(0, |program| program.footprint())
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        let opened = (self.open)().map(|machine| {
            self.machine.replace(machine);
        });
        Box::pin(std::future::ready(opened))
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(std::future::ready(self.run(&call)))
    }
}
