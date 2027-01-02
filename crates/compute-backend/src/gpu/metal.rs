//! The Metal backend. Its matrix products run on the GPU's matrix units, and Metal Performance Shaders computes those of dense convolution (`A-128`).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use core_contracts::component::{BackendError, BackendRank, DeviceReport};
use objc2::AllocAnyThread as _;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBuffer, MTLCommandBuffer, MTLCommandBufferError, MTLCommandBufferStatus, MTLCommandEncoder,
    MTLCommandQueue, MTLCompileOptions, MTLComputeCommandEncoder, MTLComputePipelineState,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLGPUFamily, MTLLanguageVersion, MTLLibrary,
    MTLResourceOptions, MTLSize,
};
use objc2_metal_performance_shaders::{
    MPSDataType, MPSMatrix, MPSMatrixDescriptor, MPSMatrixMultiplication, MPSSupportsMTLDevice,
};

use super::native::{Machine, NativeBackend, note};
use super::translate;
use super::{Content, Pass, Program, Step};
use crate::kernel::Operator;
use crate::meter::{Held, Meter};

/// The identifier of this backend.
pub const METAL: &str = "metal";
/// The name of the library kernel that computes the products of dense convolution, as the log gives it.
pub const LIBRARY: &str = "MPSMatrixMultiplication";

type Device = Retained<ProtocolObject<dyn MTLDevice>>;
type Queue = Retained<ProtocolObject<dyn MTLCommandQueue>>;
type Pipeline = Retained<ProtocolObject<dyn MTLComputePipelineState>>;
type Buffer = Retained<ProtocolObject<dyn MTLBuffer>>;
type Commands = Retained<ProtocolObject<dyn MTLCommandBuffer>>;
type Encoder = Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>;

/// The interface to the GPU's matrix units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixPath {
    /// SIMD-group matrices, which every GPU here has.
    SimdGroup,
    /// Tensor operations, which run on the neural accelerators of GPUs from M5 and A19.
    Tensor,
}

impl MatrixPath {
    /// The name that the log gives a product on this path.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SimdGroup => "simd-group",
            Self::Tensor => "tensor",
        }
    }

    /// The path for a GPU of this generation: tensor operations from the tenth Apple family on, the first with neural accelerators in its cores.
    #[must_use]
    pub const fn for_generation(neural_accelerators: bool) -> Self {
        if neural_accelerators {
            Self::Tensor
        } else {
            Self::SimdGroup
        }
    }
}

/// One Apple GPU.
pub struct MetalMachine {
    device: Device,
    queue: Queue,
    /// Every other step, with the threads of one of its groups.
    steps: BTreeMap<Step, (Pipeline, [u32; 3])>,
    multiply: Pipeline,
    path: MatrixPath,
}

fn unavailable(reason: &str) -> BackendError {
    BackendError::Unavailable(reason.to_owned())
}

/// The default device, or the reason why the system gives none.
fn device() -> Result<Device, BackendError> {
    MTLCreateSystemDefaultDevice()
        .ok_or_else(|| unavailable("MTLCreateSystemDefaultDevice returned no device"))
}

/// Whether the cores of the GPU have neural accelerators, as its driver reports by its family.
#[must_use]
pub fn has_neural_accelerators() -> bool {
    device().is_ok_and(|device| device.supportsFamily(MTLGPUFamily::Apple10))
}

/// Whether the default GPU supports Metal 4, and with it tensor operations.
#[must_use]
pub fn supports_tensors() -> bool {
    device().is_ok_and(|device| device.supportsFamily(MTLGPUFamily::Metal4))
}

fn pipeline(
    device: &Device,
    text: &str,
    function: &str,
    language: MTLLanguageVersion,
) -> Result<Pipeline, BackendError> {
    let refused = |error: &dyn std::fmt::Display| BackendError::Pipeline(error.to_string());
    let options = MTLCompileOptions::new();
    options.setLanguageVersion(language);
    let text = NSString::from_str(text);
    let library = device.newLibraryWithSource_options_error(&text, Some(&options));
    let library = library.map_err(|error| refused(&error))?;
    let function = library.newFunctionWithName(&NSString::from_str(function));
    let function = function.ok_or_else(|| refused(&"the library lacks the function"))?;
    let made = device.newComputePipelineStateWithFunction_error(&function);
    made.map_err(|error| refused(&error))
}

impl MetalMachine {
    /// Opens the default GPU. `path` forces an interface to the matrix units; without it, the GPU's generation decides.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the system's result, and [`BackendError::Pipeline`] if a shader does not compile.
    pub fn open(path: Option<MatrixPath>) -> Result<Self, BackendError> {
        let device = device()?;
        #[allow(unsafe_code)]
        // SAFETY: the call only reads the device.
        let supported = unsafe { MPSSupportsMTLDevice(Some(&device)) };
        if !supported {
            return Err(unavailable("MPSSupportsMTLDevice returned false"));
        }
        let queue = device.newCommandQueue();
        let queue = queue.ok_or_else(|| unavailable("newCommandQueue returned nothing"))?;
        let family = device.supportsFamily(MTLGPUFamily::Apple10);
        let path = path.unwrap_or(MatrixPath::for_generation(family));
        let mut steps = BTreeMap::new();
        for step in Step::ALL.iter().filter(|step| **step != Step::Multiply) {
            let (text, function, threads) = translate::metal(*step)?;
            let made = pipeline(&device, &text, &function, MTLLanguageVersion::Version3_0)?;
            steps.insert(*step, (made, threads));
        }
        let mut parts = include_str!("multiply.metal").split("//:");
        let text = parts.find_map(|part| part.strip_prefix(path.name()));
        let language = match path {
            MatrixPath::SimdGroup => MTLLanguageVersion::Version3_0,
            MatrixPath::Tensor => MTLLanguageVersion::Version4_0,
        };
        let multiply = pipeline(&device, text.unwrap_or_default(), "multiply", language)?;
        Ok(Self {
            device,
            queue,
            steps,
            multiply,
            path,
        })
    }

    /// The interface to the matrix units that this machine uses.
    #[must_use]
    pub const fn path(&self) -> MatrixPath {
        self.path
    }

    #[allow(unsafe_code)]
    fn buffer(&self, content: &Content<'_>, meter: &Meter) -> Result<(Buffer, Held), BackendError> {
        let bytes = content.bytes();
        let held = meter.take(bytes)?;
        let options = MTLResourceOptions::StorageModeShared;
        let made = self
            .device
            .newBufferWithLength_options(bytes as usize, options)
            .ok_or(BackendError::AllocationFailed(bytes))?;
        if let Content::Given(given) = content {
            // SAFETY: the buffer is new and at least as long, and nothing else reads or writes it yet.
            unsafe {
                let target = made.contents().cast::<u8>().as_ptr();
                std::ptr::copy_nonoverlapping(given.as_ptr(), target, given.len());
            }
        }
        Ok((made, held))
    }

    #[allow(unsafe_code)]
    fn encode(&self, encoder: &Encoder, pass: &Pass, buffers: &[(Buffer, Held)]) {
        let [rows, _, columns, ..] = pass.parameters;
        let size = |[width, height, depth]: [u32; 3]| MTLSize {
            width: width as usize,
            height: height as usize,
            depth: depth as usize,
        };
        let (pipeline, groups, threads) = match pass.step {
            Step::Multiply => {
                let (high, wide) = match self.path {
                    MatrixPath::SimdGroup => (8, 8),
                    MatrixPath::Tensor => (64, 32),
                };
                let groups = [columns.div_ceil(wide), rows.div_ceil(high)];
                let threads = match self.path {
                    MatrixPath::SimdGroup => 32,
                    MatrixPath::Tensor => 128,
                };
                (&self.multiply, groups, [threads, 1, 1])
            }
            step => {
                let (pipeline, threads) = &self.steps[&step];
                (pipeline, pass.groups, *threads)
            }
        };
        encoder.setComputePipelineState(pipeline);
        let bound = [pass.sources[0], pass.sources[1], pass.target];
        // SAFETY: the parameters are copied before the call returns, the buffers live until the commands have finished, and each index is one that the shader declares.
        unsafe {
            let parameters = NonNull::from(&pass.parameters).cast::<c_void>();
            encoder.setBytes_length_atIndex(parameters, size_of_val(&pass.parameters), 0);
            for (index, buffer) in (1..).zip(bound) {
                encoder.setBuffer_offset_atIndex(Some(&buffers[buffer].0), 0, index);
            }
            let blocks = pass.step == Step::Multiply && self.path == MatrixPath::SimdGroup;
            let rows = [Operator::Softmax, Operator::Normalise, Operator::Summary];
            let by_rows = rows.map(Step::Numbers).contains(&pass.step);
            // Each keeps up to three numbers for each of 64 cells or threads between its threads.
            if blocks || by_rows || pass.step == Step::Softmax {
                for index in 0..3 {
                    encoder.setThreadgroupMemoryLength_atIndex(64 * 4, index);
                }
            }
            if pass.step == Step::Nearest {
                // Three words for each of 64 threads, which Metal pads to four.
                encoder.setThreadgroupMemoryLength_atIndex(64 * 16, 0);
            }
        }
        let [across, down] = groups;
        encoder.dispatchThreadgroups_threadsPerThreadgroup(size([across, down, 1]), size(threads));
    }

    /// Lets the library multiply two matrices of a dense convolution.
    #[allow(unsafe_code)]
    fn encode_library(&self, commands: &Commands, pass: &Pass, buffers: &[(Buffer, Held)]) {
        let [rows, depth, columns, stride, place, ..] = pass.parameters.map(|word| word as usize);
        let matrix = |index: usize, rows, columns, row_bytes, kind, offset| {
            // SAFETY: the plan of the dispatch gives each buffer room for a matrix of this shape from this offset.
            unsafe {
                let descriptor =
                    MPSMatrixDescriptor::matrixDescriptorWithRows_columns_rowBytes_dataType(
                        rows, columns, row_bytes, kind,
                    );
                MPSMatrix::initWithBuffer_offset_descriptor(
                    MPSMatrix::alloc(),
                    &buffers[index].0,
                    offset,
                    &descriptor,
                )
            }
        };
        let half = MPSDataType::Float16;
        let left = matrix(pass.sources[0], rows, depth, depth * 2, half, 0);
        let right = matrix(pass.sources[1], depth, columns, columns * 2, half, 0);
        let single = MPSDataType::Float32;
        let result = matrix(pass.target, rows, columns, stride * 4, single, place * 4);
        // SAFETY: the shapes of the three matrices agree, and the command buffer is open and has no open encoder.
        unsafe {
            let product = MPSMatrixMultiplication::initWithDevice_transposeLeft_transposeRight_resultRows_resultColumns_interiorColumns_alpha_beta(
                MPSMatrixMultiplication::alloc(),
                &self.device,
                false,
                false,
                rows,
                columns,
                depth,
                1.0,
                0.0,
            );
            product.encodeToCommandBuffer_leftMatrix_rightMatrix_resultMatrix(
                commands, &left, &right, &result,
            );
        }
    }
}

/// What the end of the commands means.
fn ended(commands: &Commands, bytes: u64) -> Result<(), BackendError> {
    if commands.status() == MTLCommandBufferStatus::Completed {
        return Ok(());
    }
    let Some(error) = commands.error() else {
        return Err(BackendError::Opaque(
            "the commands did not finish".to_owned(),
        ));
    };
    let code = MTLCommandBufferError(error.code() as usize);
    Err(match code {
        MTLCommandBufferError::OutOfMemory => BackendError::AllocationFailed(bytes),
        MTLCommandBufferError::AccessRevoked | MTLCommandBufferError::DeviceRemoved => {
            BackendError::ContextLost
        }
        _ => BackendError::Opaque(error.to_string()),
    })
}

impl Machine for MetalMachine {
    fn report(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::NativeGpu,
            device: format!("{} with MPS", self.device.name()),
            // The driver changes only with the operating system, whose version the key of a measurement holds.
            version: Some("part of the system".to_owned()),
            software: false,
        }
    }

    fn largest_buffer(&self) -> u64 {
        self.device.maxBufferLength() as u64
    }

    #[allow(unsafe_code)]
    fn execute(
        &self,
        program: &Program<'_>,
        operator: Operator,
        meter: &Meter,
        ran: &mut Vec<String>,
    ) -> Result<Vec<u8>, BackendError> {
        objc2::rc::autoreleasepool(|_| {
            let mut buffers = Vec::new();
            for content in &program.buffers {
                buffers.push(self.buffer(content, meter)?);
            }
            let nothing = |call: &str| BackendError::Opaque(format!("{call} returned nothing"));
            let commands = self.queue.commandBuffer();
            let commands = commands.ok_or_else(|| nothing("commandBuffer"))?;
            let mut open: Option<Encoder> = None;
            for pass in &program.passes {
                if pass.step == Step::Multiply && operator == Operator::DenseConvolution {
                    if let Some(encoder) = open.take() {
                        encoder.endEncoding();
                    }
                    self.encode_library(&commands, pass, &buffers);
                    note(ran, LIBRARY);
                    continue;
                }
                let encoder = match open.take() {
                    Some(encoder) => encoder,
                    None => commands
                        .computeCommandEncoder()
                        .ok_or_else(|| nothing("computeCommandEncoder"))?,
                };
                self.encode(&encoder, pass, &buffers);
                open = Some(encoder);
                match pass.step {
                    Step::Multiply => note(ran, &format!("multiply-{}", self.path.name())),
                    step => note(ran, step.name()),
                }
            }
            if let Some(encoder) = open {
                encoder.endEncoding();
            }
            commands.commit();
            commands.waitUntilCompleted();
            ended(&commands, program.footprint())?;
            let (output, _) = &buffers[program.output];
            let size = program.buffers[program.output].bytes();
            let _copy = meter.take(size)?;
            // SAFETY: the commands have finished, so nothing writes the buffer any more, and it is this long.
            let read = unsafe {
                std::slice::from_raw_parts(output.contents().cast::<u8>().as_ptr(), size as usize)
            };
            Ok(read.to_vec())
        })
    }
}

/// Opens the Metal backend.
///
/// # Errors
/// As for [`MetalMachine::open`].
pub fn backend(
    path: Option<MatrixPath>,
    tile_min: u64,
    meter: Meter,
) -> Result<NativeBackend<MetalMachine>, BackendError> {
    NativeBackend::new(METAL, move || MetalMachine::open(path), tile_min, meter)
}
