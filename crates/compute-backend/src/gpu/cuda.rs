//! The CUDA backend. It loads the interface that the user's NVIDIA driver installs and hands it PTX as text, so no NVIDIA library or compiled kernel ships with the application (`A-128`).

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::{from_mut, null_mut};

use core_contracts::component::{BackendError, BackendRank, DeviceReport};
use libloading::Library;

use super::native::{Machine, NativeBackend, note};
use super::{Content, Pass, Program, Step};
use crate::kernel::{Operator, WeightPrecision};
use crate::meter::Meter;

/// The identifier of this backend.
pub const CUDA: &str = "cuda";

/// The driver's library by its name on this platform.
#[must_use]
pub const fn driver_library() -> &'static str {
    if cfg!(windows) {
        "nvcuda.dll"
    } else {
        "libcuda.so.1"
    }
}

const TEXT: &str = include_str!("steps.ptx");
const OUT_OF_MEMORY: c_int = 2;
const INVALID_CONTEXT: c_int = 201;
const CONTEXT_DESTROYED: c_int = 709;
const DEVICE_UNAVAILABLE: c_int = 46;
/// The first compute capability with the matrix instruction for FP16 that the text uses.
const MATRIX_CAPABILITY: c_int = 80;

type Handle = *mut c_void;

/// Declares the driver's functions as fields that are loaded by name.
macro_rules! driver {
    ($($field:ident = $symbol:literal: fn($($argument:ty),*),)+) => {
        struct Driver {
            $($field: unsafe extern "C" fn($($argument),*) -> c_int,)+
            /// Keeps the code of the functions loaded.
            _library: Library,
        }

        impl Driver {
            #[allow(unsafe_code)]
            fn load(name: &str) -> Result<Self, BackendError> {
                let missing = |error: libloading::Error| {
                    BackendError::Unavailable(format!("{name}: {error}"))
                };
                // SAFETY: loading the driver runs its initialiser, as every CUDA program does.
                let library = unsafe { Library::new(name) }.map_err(missing)?;
                Ok(Self {
                    $(
                        // SAFETY: the symbol has this signature in every version of the driver interface, whose versioned names never change.
                        $field: *unsafe { library.get($symbol) }.map_err(missing)?,
                    )+
                    _library: library,
                })
            }
        }
    };
}

driver! {
    init = b"cuInit\0": fn(c_uint),
    version = b"cuDriverGetVersion\0": fn(*mut c_int),
    count = b"cuDeviceGetCount\0": fn(*mut c_int),
    device = b"cuDeviceGet\0": fn(*mut c_int, c_int),
    name = b"cuDeviceGetName\0": fn(*mut c_char, c_int, c_int),
    attribute = b"cuDeviceGetAttribute\0": fn(*mut c_int, c_int, c_int),
    memory = b"cuDeviceTotalMem_v2\0": fn(*mut usize, c_int),
    create = b"cuCtxCreate_v2\0": fn(*mut Handle, c_uint, c_int),
    destroy = b"cuCtxDestroy_v2\0": fn(Handle),
    current = b"cuCtxSetCurrent\0": fn(Handle),
    synchronise = b"cuCtxSynchronize\0": fn(),
    module = b"cuModuleLoadDataEx\0": fn(*mut Handle, *const c_void, c_uint, *mut c_int, *mut *mut c_void),
    function = b"cuModuleGetFunction\0": fn(*mut Handle, Handle, *const c_char),
    allocate = b"cuMemAlloc_v2\0": fn(*mut u64, usize),
    free = b"cuMemFree_v2\0": fn(u64),
    upload = b"cuMemcpyHtoD_v2\0": fn(u64, *const c_void, usize),
    download = b"cuMemcpyDtoH_v2\0": fn(*mut c_void, u64, usize),
    launch = b"cuLaunchKernel\0": fn(Handle, c_uint, c_uint, c_uint, c_uint, c_uint, c_uint, c_uint, Handle, *mut *mut c_void, *mut *mut c_void),
}

fn error(code: c_int, call: &str, bytes: u64) -> BackendError {
    match code {
        OUT_OF_MEMORY => BackendError::AllocationFailed(bytes),
        INVALID_CONTEXT | CONTEXT_DESTROYED | DEVICE_UNAVAILABLE => BackendError::ContextLost,
        _ => BackendError::Opaque(format!("{call} returned {code}")),
    }
}

fn check(code: c_int, call: &str) -> Result<(), BackendError> {
    if code == 0 {
        Ok(())
    } else {
        Err(error(code, call, 0))
    }
}

fn part(name: &str) -> &'static str {
    let mut parts = TEXT.split("//:").skip(1);
    let found = parts.find_map(|part| {
        let (own, body) = part.split_once('\n')?;
        (own == name).then_some(body)
    });
    found.unwrap_or_default()
}

/// Puts the values of `names` into a text.
fn fill(text: &str, names: &[(&str, &str)]) -> String {
    let mut text = text.to_owned();
    for (name, value) in names {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

fn entry(name: &str, body: &[&str]) -> String {
    let name = name.replace('-', "_");
    fill(part("entry"), &[("name", &name)]) + &body.concat() + part("end")
}

/// The body of the matrix instruction with its loads and stores.
fn matrix_product() -> String {
    let mut text = part("multiply-head").to_owned();
    // The two rows of the left matrix at both halves of the common side, then the column of the right one.
    let left = |row: &str| {
        format!(
            "add.u32 %r24, {row}, %r20;\n    mul.wide.u32 %d5, %r24, 2;\n    add.u64 %d6, %d5, 2;"
        )
    };
    let right = "mul.lo.u32 %r24, %r20, %r82;\n    add.u32 %r24, %r24, %r15;\n    mul.wide.u32 %d5, %r24, 2;\n    mul.wide.u32 %d6, %r82, 2;\n    add.u64 %d6, %d5, %d6;";
    let (upper, lower) = (left("%r13"), left("%r14"));
    let loads = [
        ("%r30", "0", "%q2", "%d1", upper.as_str()),
        ("%r31", "0", "%q3", "%d1", lower.as_str()),
        ("%r32", "8", "%q2", "%d1", upper.as_str()),
        ("%r33", "8", "%q3", "%d1", lower.as_str()),
        ("%r34", "0", "%q4", "%d2", right),
        ("%r35", "8", "%q4", "%d2", right),
    ];
    for (register, offset, inside, source, place) in loads {
        let names = [
            ("register", register),
            ("offset", offset),
            ("inside", inside),
            ("source", source),
            ("place", place),
        ];
        text += &fill(part("multiply-load"), &names);
    }
    text += part("multiply-tail");
    let stores = [
        ("%f10", "%r10", "%r22", "%q2"),
        ("%f11", "%r10", "%r23", "%q2"),
        ("%f12", "%r11", "%r22", "%q3"),
        ("%f13", "%r11", "%r23", "%q3"),
    ];
    for (value, row, column, inside) in stores {
        let names = [
            ("value", value),
            ("row", row),
            ("column", column),
            ("inside", inside),
        ];
        text += &fill(part("multiply-store"), &names);
    }
    text
}

/// The name of the matrix product with the matrix instruction, as the log gives it.
pub const MATRIX: &str = "multiply-mma";
/// The name of the matrix product without it.
pub const PLAIN: &str = "multiply-plain";

/// The PTX of every step for a device of this compute capability.
#[must_use]
pub fn ptx(capability: i32) -> String {
    let matrix = capability >= MATRIX_CAPABILITY;
    let target = if matrix { "sm_80" } else { "sm_60" };
    let unpack = |name, words, shift, code| {
        let names = [("words", words), ("shift", shift), ("code", code)];
        fill(part(name), &names)
    };
    let (row, store) = (part("row"), part("store-half"));
    let mut text = fill(part("head"), &[("target", target)]);
    let nibble = "and.b32 %r12, %r3, 1;\n    shl.b32 %r12, %r12, 2;\n    shr.u32 %r10, %r9, %r12;\n    and.b32 %r10, %r10, 15;";
    let byte = "mov.u32 %r10, %r9;";
    let int8 = unpack("unpack-blocks", "18", "0", byte);
    let int4 = unpack("unpack-blocks", "10", "1", nibble);
    let int8_fine = unpack("unpack-fine", "10", "0", byte);
    let int4_fine = unpack("unpack-fine", "6", "1", nibble);
    for (step, body) in [
        ("unpack-fp16", part("unpack-fp16")),
        ("unpack-int8", &int8),
        ("unpack-int4", &int4),
        ("unpack-int8-32", &int8_fine),
        ("unpack-int4-32", &int4_fine),
        ("gather-plain", part("gather-plain")),
        ("gather-dense", part("gather-dense")),
        ("gather-sparse", part("gather-sparse")),
        ("gather-image", part("gather-image")),
        ("halve", part("halve")),
    ] {
        text += &entry(step, &[row, body, store]);
    }
    for step in ["map", "combine", "blend", "quantise"] {
        text += &entry(step, &[part("place"), part(step)]);
    }
    for step in ["shares", "normalise", "summary"] {
        text += &entry(step, &[part("one-row"), part(step)]);
    }
    text += &entry("product", &[part("product")]);
    text += &entry("softmax", &[part("softmax")]);
    text += &entry("nearest", &[part("nearest")]);
    text += &entry("plane-cost", &[part("plane-cost")]);
    text += &entry("number", &[part("number")]);
    text += &entry(PLAIN, &[part("multiply-plain")]);
    if matrix {
        text += &entry(MATRIX, &[&matrix_product()]);
    }
    text
}

/// One NVIDIA GPU.
pub struct CudaMachine {
    driver: Driver,
    context: Handle,
    functions: BTreeMap<&'static str, Handle>,
    report: DeviceReport,
    memory: u64,
    matrix: bool,
}

const STEPS: [&str; 24] = [
    "unpack-fp16",
    "unpack-int8",
    "unpack-int4",
    "unpack-int8-32",
    "unpack-int4-32",
    "gather-plain",
    "gather-dense",
    "gather-sparse",
    "gather-image",
    "map",
    "combine",
    "blend",
    "quantise",
    "shares",
    "normalise",
    "summary",
    "product",
    "halve",
    "softmax",
    "nearest",
    "plane-cost",
    "number",
    PLAIN,
    MATRIX,
];

/// Device memory that is freed when this is dropped.
struct Memory<'a> {
    driver: &'a Driver,
    address: u64,
    _held: crate::meter::Held,
}

impl Drop for Memory<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the address came from the driver's allocator and is freed once.
        unsafe { (self.driver.free)(self.address) };
    }
}

impl CudaMachine {
    /// Opens the first device through the driver library `name`.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the driver's own result, and [`BackendError::Pipeline`] if it refuses the PTX.
    #[allow(unsafe_code)]
    pub fn open(name: &str) -> Result<Self, BackendError> {
        let driver = Driver::load(name)?;
        let absent = |code: c_int, call: &str| match code {
            0 => Ok(()),
            _ => Err(BackendError::Unavailable(format!("{call} returned {code}"))),
        };
        let (mut version, mut count, mut device) = (0, 0, 0);
        let (mut major, mut minor, mut memory) = (0, 0, 0);
        let mut text = [0 as c_char; 256];
        // SAFETY: every pointer is to a local that outlives the call, and the text has the length that is given.
        unsafe {
            absent((driver.init)(0), "cuInit")?;
            absent((driver.version)(&raw mut version), "cuDriverGetVersion")?;
            absent((driver.count)(&raw mut count), "cuDeviceGetCount")?;
            if count == 0 {
                let reason = "cuDeviceGetCount found no device".to_owned();
                return Err(BackendError::Unavailable(reason));
            }
            absent((driver.device)(&raw mut device, 0), "cuDeviceGet")?;
            let length = text.len() as c_int - 1;
            absent(
                (driver.name)(text.as_mut_ptr(), length, device),
                "cuDeviceGetName",
            )?;
            // Attributes 75 and 76 are the two parts of the compute capability.
            absent(
                (driver.attribute)(&raw mut major, 75, device),
                "cuDeviceGetAttribute",
            )?;
            absent(
                (driver.attribute)(&raw mut minor, 76, device),
                "cuDeviceGetAttribute",
            )?;
            absent((driver.memory)(&raw mut memory, device), "cuDeviceTotalMem")?;
        }
        // SAFETY: the driver ends the name with a zero, and the last byte is one in any case.
        let device_name = unsafe { CStr::from_ptr(text.as_ptr()) };
        let capability = major * 10 + minor;
        let mut machine = Self {
            report: DeviceReport {
                rank: BackendRank::VendorGpu,
                device: format!("{} (sm_{capability})", device_name.to_string_lossy()),
                version: Some(format!("CUDA driver {version}")),
                software: false,
            },
            context: null_mut(),
            functions: BTreeMap::new(),
            memory: memory as u64,
            matrix: capability >= MATRIX_CAPABILITY,
            driver,
        };
        // SAFETY: as above. The context belongs to this value, which destroys it.
        let code = unsafe { (machine.driver.create)(&raw mut machine.context, 0, device) };
        absent(code, "cuCtxCreate")?;
        machine.load(capability)?;
        Ok(machine)
    }

    #[allow(unsafe_code)]
    fn load(&mut self, capability: c_int) -> Result<(), BackendError> {
        let refused = |reason: String| BackendError::Pipeline(reason);
        let text = CString::new(ptx(capability)).map_err(|error| refused(error.to_string()))?;
        let mut log = [0u8; 4096];
        // Options 5 and 6 are the buffer for the compiler's errors and its size.
        let mut options: [c_int; 2] = [5, 6];
        let mut values = [log.as_mut_ptr().cast::<c_void>(), log.len() as *mut c_void];
        let mut module = null_mut();
        // SAFETY: the text ends with a zero, and both arrays have the two entries that are announced.
        let code = unsafe {
            (self.driver.module)(
                &raw mut module,
                text.as_ptr().cast(),
                2,
                options.as_mut_ptr(),
                values.as_mut_ptr(),
            )
        };
        if code != 0 {
            let said = String::from_utf8_lossy(&log);
            let said = said.trim_end_matches('\0');
            return Err(refused(format!(
                "cuModuleLoadDataEx returned {code}: {said}"
            )));
        }
        for step in STEPS {
            if step == MATRIX && !self.matrix {
                continue;
            }
            let name = CString::new(step.replace('-', "_"));
            let name = name.map_err(|error| refused(error.to_string()))?;
            let mut function = null_mut();
            // SAFETY: the module is loaded and lives as long as the context, and the name ends with a zero.
            let code = unsafe { (self.driver.function)(&raw mut function, module, name.as_ptr()) };
            if code != 0 {
                return Err(refused(format!(
                    "cuModuleGetFunction {step} returned {code}"
                )));
            }
            self.functions.insert(step, function);
        }
        Ok(())
    }

    /// Ends the context, as a reset of the driver does.
    #[allow(unsafe_code)]
    pub fn lose(&self) {
        // SAFETY: the context is this value's own. Later calls return that it is destroyed, and so does the second call when this value is dropped.
        unsafe { (self.driver.destroy)(self.context) };
    }

    #[allow(unsafe_code)]
    fn memory(&self, bytes: u64, meter: &Meter) -> Result<Memory<'_>, BackendError> {
        let held = meter.take(bytes)?;
        let mut address = 0;
        // SAFETY: the pointer is to a local, and the size is not 0.
        let code = unsafe { (self.driver.allocate)(&raw mut address, bytes as usize) };
        if code != 0 {
            return Err(error(code, "cuMemAlloc", bytes));
        }
        Ok(Memory {
            driver: &self.driver,
            address,
            _held: held,
        })
    }

    #[allow(unsafe_code)]
    fn launch(&self, pass: &Pass, buffers: &[Memory<'_>]) -> Result<&'static str, BackendError> {
        let [first, second, ..] = pass.parameters;
        let columns = pass.parameters[2];
        let (step, block, grid) = match pass.step {
            Step::Multiply if self.matrix => {
                (MATRIX, 32, [columns.div_ceil(8), first.div_ceil(16)])
            }
            Step::Multiply => (PLAIN, 64, [columns.div_ceil(64), first]),
            Step::Softmax => ("softmax", 64, [first.div_ceil(64), 1]),
            Step::Nearest => ("nearest", 64, pass.groups),
            Step::PlaneCost => ("plane-cost", 64, pass.groups),
            Step::Number => ("number", 1, [1, 1]),
            Step::Halve => ("halve", 64, [second.div_ceil(64), first]),
            Step::Unpack(WeightPrecision::Fp16) => ("unpack-fp16", 64, pass.groups),
            Step::Unpack(WeightPrecision::Int8) => ("unpack-int8", 64, pass.groups),
            // Words that are read as they are need no such step.
            Step::Unpack(WeightPrecision::Fp32) => {
                let reason = "words that are read as they are have no step".to_owned();
                return Err(BackendError::Pipeline(reason));
            }
            Step::Unpack(WeightPrecision::Int4) => ("unpack-int4", 64, pass.groups),
            Step::Unpack(WeightPrecision::Int8Fine) => ("unpack-int8-32", 64, pass.groups),
            Step::Unpack(WeightPrecision::Int4Fine) => ("unpack-int4-32", 64, pass.groups),
            Step::Gather(Operator::DenseConvolution) => ("gather-dense", 64, pass.groups),
            Step::Gather(Operator::SparseConvolution) => ("gather-sparse", 64, pass.groups),
            Step::Gather(Operator::Convolution) => ("gather-image", 64, pass.groups),
            Step::Gather(_) => ("gather-plain", 64, pass.groups),
            Step::Numbers(Operator::Product) => ("product", 64, [columns.div_ceil(64), first]),
            // A thread takes one number, or one row, by its place along the first axis.
            Step::Numbers(_) => (pass.step.name(), 64, [first.div_ceil(64), 1]),
        };
        let function = self.functions.get(step).copied();
        let function = function.ok_or_else(|| BackendError::Pipeline(format!("no step {step}")))?;
        let mut addresses =
            [pass.sources[0], pass.sources[1], pass.target].map(|index| buffers[index].address);
        let mut parameters = pass.parameters;
        let mut arguments: Vec<Handle> = Vec::new();
        arguments.extend(addresses.iter_mut().map(|address| from_mut(address).cast()));
        arguments.extend(parameters.iter_mut().map(|word| from_mut(word).cast()));
        // SAFETY: the function takes three addresses and eight words, which the driver copies before it returns.
        let code = unsafe {
            (self.driver.launch)(
                function,
                grid[0],
                grid[1],
                1,
                block,
                1,
                1,
                0,
                null_mut(),
                arguments.as_mut_ptr(),
                null_mut(),
            )
        };
        check(code, "cuLaunchKernel")?;
        Ok(step)
    }
}

impl Drop for CudaMachine {
    fn drop(&mut self) {
        if !self.context.is_null() {
            self.lose();
        }
    }
}

impl Machine for CudaMachine {
    fn report(&self) -> DeviceReport {
        self.report.clone()
    }

    fn largest_buffer(&self) -> u64 {
        self.memory
    }

    #[allow(unsafe_code)]
    fn execute(
        &self,
        program: &Program<'_>,
        _: Operator,
        meter: &Meter,
        ran: &mut Vec<String>,
    ) -> Result<Vec<u8>, BackendError> {
        // SAFETY: the context is this value's own or was destroyed, which the call reports.
        let code = unsafe { (self.driver.current)(self.context) };
        check(code, "cuCtxSetCurrent")?;
        let mut buffers = Vec::new();
        for content in &program.buffers {
            let memory = self.memory(content.bytes(), meter)?;
            if let Content::Given(bytes) = content {
                // SAFETY: the allocation is at least as large as the bytes.
                let code = unsafe {
                    (self.driver.upload)(memory.address, bytes.as_ptr().cast(), bytes.len())
                };
                check(code, "cuMemcpyHtoD")?;
            }
            buffers.push(memory);
        }
        for pass in &program.passes {
            note(ran, self.launch(pass, &buffers)?);
        }
        // SAFETY: the call takes nothing.
        let code = unsafe { (self.driver.synchronise)() };
        check(code, "cuCtxSynchronize")?;
        let size = program.buffers[program.output].bytes();
        // The copy that the processor reads counts like the one that other interfaces need.
        let _copy = meter.take(size)?;
        let mut output = vec![0u8; size as usize];
        let source = buffers[program.output].address;
        // SAFETY: both sides have this size.
        let code =
            unsafe { (self.driver.download)(output.as_mut_ptr().cast(), source, output.len()) };
        check(code, "cuMemcpyDtoH")?;
        Ok(output)
    }
}

/// Opens the CUDA backend through the driver library `name`, which is [`driver_library`] outside tests.
///
/// # Errors
/// As for [`CudaMachine::open`].
pub fn backend(
    name: &str,
    tile_min: u64,
    meter: Meter,
) -> Result<NativeBackend<CudaMachine>, BackendError> {
    let name = name.to_owned();
    NativeBackend::new(CUDA, move || CudaMachine::open(&name), tile_min, meter)
}
