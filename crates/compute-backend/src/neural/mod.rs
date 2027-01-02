//! The paths to neural accelerators (`A-129`). A runtime takes a graph and FP16 inputs, so each kernel is a small graph whose weights are an input like the activations. The backend unpacks quantised weights to FP16 before it hands a tile over.

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod core_ml;
#[cfg(target_os = "android")]
pub mod litert;
#[cfg(any(windows, all(target_os = "linux", feature = "fault-injection")))]
pub mod onnx;
#[cfg(target_os = "linux")]
pub mod openvino;
pub mod providers;
#[cfg(windows)]
pub mod windows_ml;

use std::cell::RefCell;

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, Completion, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput, contract_version,
};
use core_contracts::names::ComponentKind;
use orchestrator::neural::WINDOW_WORDS;

use crate::half;
use crate::kernel::{Checked, Kernel, Operator, WeightPrecision, bytes, floats, words};
use crate::meter::Meter;

/// Declares the functions of a runtime's library as fields that are loaded by name.
///
/// The library stays loaded until the process ends. A runtime may leave threads and callbacks behind that Windows calls later, and code that is unloaded under them ends the process.
#[cfg(not(target_vendor = "apple"))]
macro_rules! interface {
    ($name:ident { $($field:ident = $symbol:literal: $kind:ty,)+ }) => {
        struct $name {
            $($field: $kind,)+
        }

        impl $name {
            #[allow(unsafe_code)]
            fn load(name: &str) -> Result<Self, BackendError> {
                let missing = |error: libloading::Error| {
                    BackendError::Unavailable(format!("{name}: {error}"))
                };
                // SAFETY: loading a runtime runs its initialisers, as every program that uses it does.
                let library = unsafe { libloading::Library::new(name) }.map_err(missing)?;
                let library = std::mem::ManuallyDrop::new(library);
                Ok(Self {
                    $(
                        // SAFETY: the runtime's header declares the symbol with this signature, and the library is never unloaded.
                        $field: *unsafe { library.get::<$kind>($symbol) }.map_err(missing)?,
                    )+
                })
            }
        }
    };
}
#[cfg(not(target_vendor = "apple"))]
use interface;

/// How the name of a neural accelerator begins in a list of devices.
#[cfg(not(target_vendor = "apple"))]
const ACCELERATOR: &str = "NPU";

/// Takes the first neural accelerator out of a list of devices with their names, or the first processor where the list has none.
#[cfg(not(target_vendor = "apple"))]
fn choose<T>(mut listed: Vec<(String, T)>) -> Option<(String, T)> {
    let first = |kind: &str| listed.iter().position(|(name, _)| name.starts_with(kind));
    let chosen = first(ACCELERATOR).or_else(|| first("CPU"))?;
    Some(listed.swap_remove(chosen))
}

/// A device that the harness lists as an accelerator although it is another one, so that the choice can be tested without the hardware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandIn {
    /// The name under which it is listed.
    pub name: String,
    /// The device that it is.
    pub device: String,
}

/// What one node of a graph computes. Each has the numbers of the nodes that it reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Node {
    /// The weights.
    Weights,
    /// The activations.
    Activations,
    /// A matrix product over the last two axes, with either side turned.
    Product {
        /// The left and the right matrix.
        sides: [usize; 2],
        /// Whether each is turned first.
        turned: [bool; 2],
    },
    /// One index of the second axis, which stays with the length 1.
    Part {
        /// The source.
        of: usize,
        /// The index.
        index: u64,
    },
    /// Every number times a constant.
    Scale {
        /// The source.
        of: usize,
        /// The constant.
        by: f32,
    },
    /// Softmax over the last axis.
    Softmax {
        /// The source.
        of: usize,
    },
    /// The convolution of the images with the weights, both of which have the channels before the lines and columns.
    Convolution(Slide),
}

/// How a convolution moves over an image. Each pair is down and across.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slide {
    /// The steps between the places of the output.
    pub strides: [u64; 2],
    /// The steps between the numbers of the kernel.
    pub dilations: [u64; 2],
    /// The zeros above and to the left of the image.
    pub before: [u64; 2],
    /// The zeros below and to the right of it.
    pub after: [u64; 2],
}

/// The graph of a two-dimensional convolution, or `None` where it starts inside its image, which no runtime's own operator does.
fn convolution(call: &Checked<'_>) -> Option<Graph> {
    let window: [u32; WINDOW_WORDS] = words(call.neighbours).try_into().ok()?;
    let [height, width, across, down, right, apart, aside, top, left] = window;
    let [rows, channels] = [call.rows, call.columns].map(u64::from);
    let kernel = [call.shape[0], call.shape[1]].map(u64::from);
    let input = [height, width].map(u64::from);
    let output = [call.shape[2] / across, across].map(u64::from);
    let strides = [down, right].map(u64::from);
    let dilations = [apart, aside].map(u64::from);
    let mut before = [0; 2];
    let mut after = [0; 2];
    for (axis, start) in [top, left].map(u32::cast_signed).into_iter().enumerate() {
        before[axis] = u64::try_from(-i64::from(start)).ok()?;
        let reach = (output[axis] - 1) * strides[axis] + dilations[axis] * (kernel[axis] - 1) + 1;
        after[axis] = reach.saturating_sub(input[axis] + before[axis]);
        // What is left of the image behind the last place must be too short for another one.
        let rest = (input[axis] + before[axis]).saturating_sub(reach);
        if rest >= strides[axis] {
            return None;
        }
    }
    let slide = Slide {
        strides,
        dilations,
        before,
        after,
    };
    Some(Graph(vec![
        (Node::Weights, vec![rows, channels, kernel[0], kernel[1]]),
        (Node::Activations, vec![1, channels, input[0], input[1]]),
        (
            Node::Convolution(slide),
            vec![1, rows, output[0], output[1]],
        ),
    ]))
}

/// A kernel as nodes in the order in which they are computed, each with its shape. The last one is the output.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph(pub Vec<(Node, Vec<u64>)>);

impl Graph {
    /// The graph of a call, or `None` if it is none that the neural paths take.
    #[must_use]
    pub fn new(call: &Checked<'_>) -> Option<Self> {
        let [rows, columns, positions] = [call.rows, call.columns, call.positions].map(u64::from);
        let plain = [false, false];
        match call.kernel.operator {
            Operator::MatrixProduct => Some(Self(vec![
                (Node::Weights, vec![rows, columns]),
                (Node::Activations, vec![columns, positions]),
                (
                    Node::Product {
                        sides: [0, 1],
                        turned: plain,
                    },
                    vec![rows, positions],
                ),
            ])),
            Operator::Attention => {
                let size = u64::from(call.shape[0]);
                let heads = rows / size;
                let part = vec![heads, 1, size, positions];
                let scores = vec![heads, 1, positions, positions];
                let by = 1.0 / (size as f32).sqrt();
                let product = |sides, turned| Node::Product { sides, turned };
                Some(Self(vec![
                    (Node::Weights, vec![heads, 3, size, columns]),
                    (Node::Activations, vec![1, 1, columns, positions]),
                    (product([0, 1], plain), vec![heads, 3, size, positions]),
                    (Node::Part { of: 2, index: 0 }, part.clone()),
                    (Node::Part { of: 2, index: 1 }, part.clone()),
                    (Node::Part { of: 2, index: 2 }, part.clone()),
                    (Node::Scale { of: 3, by }, part.clone()),
                    (product([6, 4], [true, false]), scores.clone()),
                    (Node::Softmax { of: 7 }, scores),
                    (product([5, 8], [false, true]), part),
                ]))
            }
            Operator::Convolution => convolution(call),
            _ => None,
        }
    }

    /// The shape of the output.
    #[must_use]
    pub fn output(&self) -> &[u64] {
        self.0.last().map_or(&[], |(_, shape)| shape)
    }
}

/// The numbers in an array of this shape.
#[must_use]
pub fn count(shape: &[u64]) -> usize {
    shape.iter().product::<u64>() as usize
}

/// One open runtime with its device.
pub trait Runtime {
    /// The device that the path chose, and the version of the runtime or provider that comes from outside the build.
    fn report(&self) -> DeviceReport;

    /// Runs a graph on FP16 weights and activations. Returns the FP16 output and the device that ran it, as the runtime itself reports.
    ///
    /// # Errors
    /// Returns [`BackendError::Opaque`] if the runtime does not report success, since none of them reports a lost context.
    fn infer(
        &self,
        graph: &Graph,
        inputs: [&mut [u16]; 2],
    ) -> Result<(Vec<u16>, String), BackendError>;
}

/// A backend on a [`Runtime`].
pub struct NeuralBackend<R> {
    id: &'static str,
    open: Box<dyn Fn() -> Result<R, BackendError>>,
    runtime: RefCell<R>,
    meter: Meter,
    ran: RefCell<Vec<(String, String)>>,
}

impl<R: Runtime> NeuralBackend<R> {
    /// Opens a runtime with `open`.
    ///
    /// # Errors
    /// Returns why there is none.
    pub fn new(
        id: &'static str,
        open: impl Fn() -> Result<R, BackendError> + 'static,
        meter: Meter,
    ) -> Result<Self, BackendError> {
        Ok(Self {
            id,
            runtime: RefCell::new(open()?),
            open: Box::new(open),
            meter,
            ran: RefCell::default(),
        })
    }

    /// Takes each kernel that ran since the last call, with the device that the runtime reported for it.
    #[must_use]
    pub fn take_ran(&self) -> Vec<(String, String)> {
        self.ran.take()
    }

    fn run(&self, call: &KernelCall<'_>) -> Result<KernelOutput, BackendError> {
        let checked = Checked::new(call)?;
        let unknown = || BackendError::UnknownKernel(call.kernel.to_owned());
        let graph = Graph::new(&checked).ok_or_else(unknown)?;
        let _held = self.meter.take(self.footprint(call))?;
        let columns = checked.weight_columns();
        let mut weights = Vec::with_capacity(columns as usize * checked.weight_rows() as usize);
        let precision = checked.kernel.precision;
        let mut row = vec![0.0; columns as usize];
        for stored in checked
            .weights
            .chunks_exact(precision.row_bytes(columns) as usize)
        {
            crate::weights::unpack_row(precision, stored, &mut row);
            weights.extend(row.iter().map(|value| half::narrow(*value)));
        }
        let activations = floats(checked.activations).into_iter();
        let mut activations: Vec<u16> = activations.map(half::narrow).collect();
        let runtime = self.runtime.borrow();
        let (output, device) = runtime.infer(&graph, [&mut weights, &mut activations])?;
        let output: Vec<f32> = output.into_iter().map(half::widen).collect();
        let output = bytes(&output);
        if output.len() as u64 != call.output_bytes {
            let reason = "the runtime returned an output of another size".to_owned();
            return Err(BackendError::Opaque(reason));
        }
        self.ran.borrow_mut().push((call.kernel.to_owned(), device));
        Ok(KernelOutput {
            bytes: output,
            completion: Completion::Status,
        })
    }
}

impl<R: Runtime> Component for NeuralBackend<R> {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.to_owned(),
            contract: contract_version(ComponentKind::ComputeBackend),
        }
    }
}

impl<R: Runtime> ComputeBackend for NeuralBackend<R> {
    fn kernels(&self) -> Vec<String> {
        let taken = Kernel::every().filter(|kernel| {
            let operators = [
                Operator::Attention,
                Operator::MatrixProduct,
                Operator::Convolution,
            ];
            operators.contains(&kernel.operator)
        });
        taken.map(Kernel::name).collect()
    }

    fn device(&self) -> DeviceReport {
        self.runtime.borrow().report()
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    /// The buffers that the path requests: both inputs in FP16, and the output in FP16 and as it is returned.
    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        Checked::new(call).map_or(0, |checked| {
            let half = WeightPrecision::Fp16.row_bytes(checked.weight_columns());
            u64::from(checked.weight_rows()) * half
                + checked.activations.len() as u64 / 2
                + call.output_bytes * 3 / 2
        })
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        let opened = (self.open)().map(|runtime| {
            self.runtime.replace(runtime);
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
