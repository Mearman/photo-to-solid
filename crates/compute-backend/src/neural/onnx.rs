//! ONNX Runtime through its C interface, which Windows ML brings along, and the graphs in the format of ONNX. Test builds have this for Linux too, where the same interface runs the same graphs.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};

use core_contracts::component::{BackendError, BackendRank, DeviceReport};

use super::providers::{Catalogue, Registered, register};
use super::{ACCELERATOR, Graph, Node, Runtime, StandIn, choose, count, interface};

/// The version of the C interface from which a program can register a provider's library and choose a device.
const INTERFACE: u32 = 22;
const F16: i64 = 10;
const I64: i64 = 7;
const NEURAL_DEVICE: c_int = 2;

type Handle = *mut c_void;
/// What a call returns: nothing, or an error that the caller gives back.
type Status = *mut c_void;
/// One unit of a path in the form that the operating system takes.
#[cfg(windows)]
type Unit = u16;
#[cfg(not(windows))]
type Unit = u8;

#[repr(C)]
struct Base {
    interface: unsafe extern "system" fn(u32) -> *const *const c_void,
    version: unsafe extern "system" fn() -> *const c_char,
}

interface! { Entry {
    base = b"OrtGetApiBase\0": unsafe extern "system" fn() -> *const Base,
}}

/// Declares functions of the interface by their place in its table, which never changes for a function that a version has.
macro_rules! table {
    ($($field:ident = $place:literal: fn($($argument:ty),*) $(-> $result:ty)?,)+) => {
        struct Table {
            $($field: unsafe extern "system" fn($($argument),*) $(-> $result)?,)+
        }

        impl Table {
            /// Reads the functions out of a table of at least [`INTERFACE`].
            #[allow(unsafe_code)]
            unsafe fn new(table: *const *const c_void) -> Self {
                Self {
                    $(
                        // SAFETY: the interface's header gives the function at this place this signature, and a pointer to a function has the size of any other.
                        $field: unsafe {
                            std::mem::transmute::<
                                *const c_void,
                                unsafe extern "system" fn($($argument),*) $(-> $result)?,
                            >(*table.add($place))
                        },
                    )+
                }
            }
        }
    };
}

table! {
    message = 2: fn(Status) -> *const c_char,
    environment = 3: fn(c_int, *const c_char, *mut Handle) -> Status,
    session = 8: fn(Handle, *const c_void, usize, Handle, *mut Handle) -> Status,
    run = 9: fn(Handle, Handle, *const *const c_char, *const Handle, usize, *const *const c_char, usize, *mut Handle) -> Status,
    options = 10: fn(*mut Handle) -> Status,
    tensor = 49: fn(Handle, *mut c_void, usize, *const i64, usize, c_int, *mut Handle) -> Status,
    threads = 24: fn(Handle, c_int) -> Status,
    data = 51: fn(Handle, *mut *mut c_void) -> Status,
    elements = 64: fn(Handle, *mut usize) -> Status,
    shape = 65: fn(Handle, *mut Handle) -> Status,
    memory = 69: fn(c_int, c_int, *mut Handle) -> Status,
    environment_free = 92: fn(Handle),
    status_free = 93: fn(Status),
    memory_free = 94: fn(Handle),
    session_free = 95: fn(Handle),
    value_free = 96: fn(Handle),
    shape_free = 99: fn(Handle),
    options_free = 100: fn(Handle),
    configure = 130: fn(Handle, *const c_char, *const c_char) -> Status,
    register = 301: fn(Handle, *const c_char, *const Unit) -> Status,
    devices = 303: fn(Handle, *mut *const Handle, *mut usize) -> Status,
    append = 304: fn(Handle, Handle, *const Handle, usize, *const *const c_char, *const *const c_char, usize) -> Status,
    kind = 307: fn(Handle) -> c_int,
    provider = 312: fn(Handle) -> *const c_char,
    hardware = 316: fn(Handle) -> Handle,
}

/// Writes one field of a message in the format of protocol buffers.
fn field(target: &mut Vec<u8>, number: u64, value: Value<'_>) {
    fn varint(target: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            target.push(value as u8 | 0x80);
            value >>= 7;
        }
        target.push(value as u8);
    }
    match value {
        Value::Number(value) => {
            varint(target, number << 3);
            // A negative number takes the bits of its two's complement.
            varint(target, value as u64);
        }
        Value::Bytes(bytes) => {
            varint(target, number << 3 | 2);
            varint(target, bytes.len() as u64);
            target.extend_from_slice(bytes);
        }
    }
}

enum Value<'a> {
    Number(i64),
    Bytes(&'a [u8]),
}

/// A message made of fields.
fn message(fields: &[(u64, Value<'_>)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (number, value) in fields {
        let value = match value {
            Value::Number(value) => Value::Number(*value),
            Value::Bytes(bytes) => Value::Bytes(bytes),
        };
        field(&mut bytes, *number, value);
    }
    bytes
}

/// An attribute that is a list of whole numbers.
fn whole(name: &str, numbers: impl Iterator<Item = i64>) -> Vec<u8> {
    let mut attribute = message(&[(1, Value::Bytes(name.as_bytes()))]);
    for number in numbers {
        field(&mut attribute, 8, Value::Number(number));
    }
    field(&mut attribute, 20, Value::Number(7));
    attribute
}

/// The name of a node's output in the model.
fn named(node: usize) -> String {
    format!("n{node}")
}

/// A graph under construction in the format of ONNX.
#[derive(Default)]
struct Writer {
    /// The fields of the graph's message so far.
    graph: Vec<u8>,
    constants: usize,
}

impl Writer {
    fn constant(&mut self, kind: i64, sides: &[i64], bytes: &[u8]) -> String {
        self.constants += 1;
        let name = format!("c{}", self.constants);
        let mut tensor = Vec::new();
        for side in sides {
            field(&mut tensor, 1, Value::Number(*side));
        }
        field(&mut tensor, 2, Value::Number(kind));
        field(&mut tensor, 8, Value::Bytes(name.as_bytes()));
        field(&mut tensor, 9, Value::Bytes(bytes));
        field(&mut self.graph, 5, Value::Bytes(&tensor));
        name
    }

    fn list(&mut self, values: &[i64]) -> String {
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        self.constant(I64, &[values.len() as i64], &bytes)
    }

    fn node(&mut self, kind: &str, inputs: &[&str], output: &str, attributes: &[Vec<u8>]) {
        let mut node = Vec::new();
        for input in inputs {
            field(&mut node, 1, Value::Bytes(input.as_bytes()));
        }
        field(&mut node, 2, Value::Bytes(output.as_bytes()));
        field(&mut node, 4, Value::Bytes(kind.as_bytes()));
        for attribute in attributes {
            field(&mut node, 5, Value::Bytes(attribute));
        }
        field(&mut self.graph, 1, Value::Bytes(&node));
    }

    /// Declares an input, under the field 11, or an output, under the field 12.
    fn declare(&mut self, number: u64, name: &str, shape: &[u64]) {
        let mut sides = Vec::new();
        for side in shape {
            let side = message(&[(1, Value::Number(*side as i64))]);
            field(&mut sides, 1, Value::Bytes(&side));
        }
        let tensor = message(&[(1, Value::Number(F16)), (2, Value::Bytes(&sides))]);
        let kind = message(&[(1, Value::Bytes(&tensor))]);
        let value = message(&[(1, Value::Bytes(name.as_bytes())), (2, Value::Bytes(&kind))]);
        field(&mut self.graph, number, Value::Bytes(&value));
    }
}

/// Writes the graph as a model of ONNX's format 8 with version 17 of its operators, which every version of Windows ML reads.
fn write(graph: &Graph) -> Vec<u8> {
    let mut writer = Writer::default();
    let last = graph.0.len() - 1;
    for (place, (node, shape)) in graph.0.iter().enumerate() {
        let own = named(place);
        match node {
            Node::Weights | Node::Activations => writer.declare(11, &own, shape),
            Node::Product { sides, turned } => {
                let mut names = [String::new(), String::new()];
                for side in [0, 1] {
                    names[side] = named(sides[side]);
                    if turned[side] {
                        let axes = graph.0[sides[side]].1.len() as i64;
                        let order = (0..axes - 2).chain([axes - 1, axes - 2]);
                        let order = whole("perm", order);
                        let turned = format!("{own}t{side}");
                        writer.node("Transpose", &[&names[side]], &turned, &[order]);
                        names[side] = turned;
                    }
                }
                writer.node("MatMul", &[&names[0], &names[1]], &own, &[]);
            }
            Node::Part { of, index } => {
                let from = writer.list(&[*index as i64]);
                let to = writer.list(&[*index as i64 + 1]);
                let axis = writer.list(&[1]);
                writer.node("Slice", &[&named(*of), &from, &to, &axis], &own, &[]);
            }
            Node::Scale { of, by } => {
                let by = crate::half::narrow(*by).to_le_bytes();
                let by = writer.constant(F16, &[1], &by);
                writer.node("Mul", &[&named(*of), &by], &own, &[]);
            }
            Node::Softmax { of } => {
                let axis = message(&[
                    (1, Value::Bytes(b"axis")),
                    (3, Value::Number(shape.len() as i64 - 1)),
                    // The attribute is a whole number.
                    (20, Value::Number(2)),
                ]);
                writer.node("Softmax", &[&named(*of)], &own, &[axis]);
            }
            Node::Convolution(slide) => {
                let sides = |sides: &[[u64; 2]]| sides.concat().into_iter().map(|side| side as i64);
                let attributes = [
                    whole("strides", sides(&[slide.strides])),
                    whole("dilations", sides(&[slide.dilations])),
                    whole("pads", sides(&[slide.before, slide.after])),
                ];
                writer.node("Conv", &[&named(1), &named(0)], &own, &attributes);
            }
        }
    }
    writer.declare(12, &named(last), graph.output());
    field(&mut writer.graph, 2, Value::Bytes(b"kernel"));
    let operators = message(&[(2, Value::Number(17))]);
    message(&[
        (1, Value::Number(8)),
        (7, Value::Bytes(&writer.graph)),
        (8, Value::Bytes(&operators)),
    ])
}

/// What a runtime runs a graph on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Device {
    /// The runtime's own handle, which lives as long as its environment.
    handle: Handle,
    neural: bool,
}

/// An open ONNX Runtime.
pub struct OnnxRuntime {
    /// The name of the chosen device, and the device under that name or the one that a stand-in names.
    chosen: (String, Option<Device>),
    version: Option<String>,
    registered: Registered,
    sessions: RefCell<BTreeMap<Vec<u8>, Handle>>,
    environment: Handle,
    table: Table,
}

/// The path of a library as the runtime takes it.
fn native(path: &str) -> Vec<Unit> {
    #[cfg(windows)]
    let units = path.encode_utf16();
    #[cfg(not(windows))]
    let units = path.bytes();
    units.chain([0]).collect()
}

impl OnnxRuntime {
    /// Opens the runtime's library, registers the installed providers of the catalogue, and chooses a neural accelerator, or the processor where no provider has one.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the runtime's own message.
    #[allow(unsafe_code)]
    pub fn open(
        library: &str,
        catalogue: &dyn Catalogue,
        stand_in: Option<&StandIn>,
    ) -> Result<Self, BackendError> {
        let entry = Entry::load(library)?;
        // SAFETY: the library keeps both structures for as long as it is loaded, and it is never unloaded.
        let (table, version) = unsafe {
            let base = &*(entry.base)();
            let version = CStr::from_ptr((base.version)())
                .to_string_lossy()
                .into_owned();
            let table = (base.interface)(INTERFACE);
            if table.is_null() {
                let reason = format!("{library} {version} has no interface {INTERFACE}");
                return Err(BackendError::Unavailable(reason));
            }
            (Table::new(table), version)
        };
        let mut runtime = Self {
            chosen: Default::default(),
            version: None,
            registered: Registered::default(),
            sessions: RefCell::default(),
            environment: null_mut(),
            table,
        };
        let unavailable = |error: BackendError| BackendError::Unavailable(error.to_string());
        // Only errors are logged.
        let level = 3;
        let name = c"photo-to-solid".as_ptr();
        // SAFETY: the name outlives the call, and the environment is given back when the value is dropped.
        let status =
            unsafe { (runtime.table.environment)(level, name, &raw mut runtime.environment) };
        runtime.check(status, "CreateEnv").map_err(unavailable)?;

        // One process has one environment, so an earlier value may have registered a provider already.
        let known = runtime.devices().map_err(unavailable)?;
        let mut add = |name: &str, path: &str| {
            if known.iter().any(|(own, _)| own == name) {
                return Ok(());
            }
            let text = CString::new(name);
            let text = text.map_err(|error| BackendError::Opaque(error.to_string()))?;
            let path = native(path);
            // SAFETY: both texts end with a zero and outlive the call.
            let status = unsafe {
                (runtime.table.register)(runtime.environment, text.as_ptr(), path.as_ptr())
            };
            runtime.check(status, "RegisterExecutionProviderLibrary")
        };
        let registered = register(catalogue, &mut add)?;
        let mut listed = Vec::new();
        for (provider, device) in runtime.devices().map_err(unavailable)? {
            // A GPU stays free for the backends that come after this one (`A-056`).
            if device.neural {
                listed.push((format!("{ACCELERATOR} through {provider}"), Some(device)));
            } else if provider == "CPUExecutionProvider" {
                listed.push(("CPU".to_owned(), Some(device)));
            }
        }
        if let Some(StandIn { name, device }) = stand_in {
            let own = listed.iter().find(|(name, _)| name == device);
            listed.push((name.clone(), own.and_then(|(_, device)| *device)));
        }
        runtime.chosen = choose(listed)
            .ok_or_else(|| BackendError::Unavailable("GetEpDevices found no device".to_owned()))?;
        // The version of a hardware provider counts beside the runtime's (`A-080`).
        let used = registered.present.iter().find(|provider| {
            let name = format!("{ACCELERATOR} through {}", provider.name);
            name == runtime.chosen.0
        });
        runtime.version = match used {
            None => Some(format!("ONNX Runtime {version}")),
            Some(provider) => provider
                .version
                .as_ref()
                .map(|own| format!("ONNX Runtime {version}, {} {own}", provider.name)),
        };
        runtime.registered = registered;
        Ok(runtime)
    }

    /// Turns the status of a call into an error with the runtime's own message.
    #[allow(unsafe_code)]
    fn check(&self, status: Status, call: &str) -> Result<(), BackendError> {
        if status.is_null() {
            return Ok(());
        }
        // SAFETY: the text belongs to the status, which is given back once after the text is copied.
        let said = unsafe {
            let said = CStr::from_ptr((self.table.message)(status));
            let said = said.to_string_lossy().into_owned();
            (self.table.status_free)(status);
            said
        };
        Err(BackendError::Opaque(format!("{call}: {said}")))
    }

    /// Every device with the name of the provider that offers it.
    #[allow(unsafe_code)]
    fn devices(&self) -> Result<Vec<(String, Device)>, BackendError> {
        let (mut first, mut count) = (null(), 0);
        // SAFETY: the runtime keeps the list until a provider is added, and it is copied before that.
        unsafe {
            let status = (self.table.devices)(self.environment, &raw mut first, &raw mut count);
            self.check(status, "GetEpDevices")?;
            let found = (0..count).map(|index| {
                let handle = *first.add(index);
                let provider = CStr::from_ptr((self.table.provider)(handle));
                let kind = (self.table.kind)((self.table.hardware)(handle));
                let neural = kind == NEURAL_DEVICE;
                let provider = provider.to_string_lossy().into_owned();
                (provider, Device { handle, neural })
            });
            Ok(found.collect())
        }
    }

    #[allow(unsafe_code)]
    fn session(&self, model: &[u8]) -> Result<Handle, BackendError> {
        if let Some(known) = self.sessions.borrow().get(model) {
            return Ok(*known);
        }
        let refused = |error: BackendError| BackendError::Pipeline(error.to_string());
        let (name, device) = &self.chosen;
        let device = device.ok_or_else(|| {
            BackendError::Pipeline(format!("the runtime has no device for {name}"))
        })?;
        let (mut options, mut session) = (null_mut(), null_mut());
        // SAFETY: the options are given back once, after the session that copies them exists, and the runtime copies the model.
        unsafe {
            self.check(
                (self.table.options)(&raw mut options),
                "CreateSessionOptions",
            )
            .map_err(refused)?;
            let made = (|| {
                // Without a number the runtime binds a thread to each processor of the computer, also to those that this process may not use.
                let threads = std::thread::available_parallelism().map_or(1, |own| own.get());
                let status = (self.table.threads)(options, threads as c_int);
                self.check(status, "SetIntraOpNumThreads")?;
                let handle = device.handle;
                let append = self.table.append;
                let status = append(
                    options,
                    self.environment,
                    &raw const handle,
                    1,
                    null(),
                    null(),
                    0,
                );
                self.check(status, "SessionOptionsAppendExecutionProvider_V2")?;
                if device.neural {
                    // Otherwise the processor would take what the accelerator cannot run, and the path would report the accelerator all the same.
                    let key = c"session.disable_cpu_ep_fallback".as_ptr();
                    let status = (self.table.configure)(options, key, c"1".as_ptr());
                    self.check(status, "AddSessionConfigEntry")?;
                }
                let bytes = model.as_ptr().cast();
                let create = self.table.session;
                let status = create(
                    self.environment,
                    bytes,
                    model.len(),
                    options,
                    &raw mut session,
                );
                self.check(status, "CreateSessionFromArray")
            })();
            (self.table.options_free)(options);
            made.map_err(refused)?;
        }
        self.sessions.borrow_mut().insert(model.to_vec(), session);
        Ok(session)
    }
}

/// A value of the runtime that is given back when it is dropped.
struct Owned<'a> {
    handle: Handle,
    free: unsafe extern "system" fn(Handle),
    _runtime: &'a OnnxRuntime,
}

impl Drop for Owned<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the function belongs to the kind of this handle, which is given back once.
        unsafe { (self.free)(self.handle) };
    }
}

impl Drop for OnnxRuntime {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: every session is given back once, and the environment after them.
        unsafe {
            for session in self.sessions.get_mut().values() {
                (self.table.session_free)(*session);
            }
            if !self.environment.is_null() {
                (self.table.environment_free)(self.environment);
            }
        }
    }
}

impl Runtime for OnnxRuntime {
    fn report(&self) -> DeviceReport {
        let software = !self.chosen.0.starts_with(ACCELERATOR);
        let mut device = self.chosen.0.clone();
        if software {
            for (name, reason) in &self.registered.missing {
                device += &format!("; {name}: {reason}");
            }
        }
        DeviceReport {
            rank: BackendRank::Neural,
            device,
            version: self.version.clone(),
            software,
        }
    }

    #[allow(unsafe_code)]
    fn infer(
        &self,
        graph: &Graph,
        inputs: [&mut [u16]; 2],
    ) -> Result<(Vec<u16>, String), BackendError> {
        let session = self.session(&write(graph))?;
        let own = |handle, free| Owned {
            handle,
            free,
            _runtime: self,
        };
        let mut memory = null_mut();
        // The plain allocator and the plain kind of memory.
        // SAFETY: the pointer is to a local.
        let status = unsafe { (self.table.memory)(0, 0, &raw mut memory) };
        self.check(status, "CreateCpuMemoryInfo")?;
        let memory = own(memory, self.table.memory_free);
        let mut held = Vec::new();
        for (input, (_, shape)) in inputs.into_iter().zip(&graph.0) {
            let sides: Vec<i64> = shape.iter().map(|side| *side as i64).collect();
            let (data, size) = (input.as_mut_ptr().cast(), size_of_val(input));
            let mut tensor = null_mut();
            // SAFETY: the runtime copies the shape. The memory of the input outlives the only run that reads it.
            let status = unsafe {
                let create = self.table.tensor;
                create(
                    memory.handle,
                    data,
                    size,
                    sides.as_ptr(),
                    sides.len(),
                    F16 as c_int,
                    &raw mut tensor,
                )
            };
            self.check(status, "CreateTensorWithDataAsOrtValue")?;
            held.push(own(tensor, self.table.value_free));
        }
        let output_name = named(graph.0.len() - 1);
        let output_name = CString::new(output_name);
        let output_name = output_name.map_err(|error| BackendError::Opaque(error.to_string()))?;
        let names = [c"n0".as_ptr(), c"n1".as_ptr()];
        let values: Vec<Handle> = held.iter().map(|value| value.handle).collect();
        let mut output = null_mut();
        // SAFETY: every text and value outlives the calls. The output is copied before it is given back, with the size that the runtime gives.
        unsafe {
            let outputs = [output_name.as_ptr()];
            let run = self.table.run;
            let status = run(
                session,
                null_mut(),
                names.as_ptr(),
                values.as_ptr(),
                2,
                outputs.as_ptr(),
                1,
                &raw mut output,
            );
            self.check(status, "Run")?;
            let output = own(output, self.table.value_free);
            let (mut shape, mut elements, mut data) = (null_mut(), 0, null_mut());
            self.check(
                (self.table.shape)(output.handle, &raw mut shape),
                "GetTensorTypeAndShape",
            )?;
            let shape = own(shape, self.table.shape_free);
            let status = (self.table.elements)(shape.handle, &raw mut elements);
            self.check(status, "GetTensorShapeElementCount")?;
            if elements != count(graph.output()) {
                let reason = format!("the output has {elements} numbers");
                return Err(BackendError::Opaque(reason));
            }
            self.check(
                (self.table.data)(output.handle, &raw mut data),
                "GetTensorMutableData",
            )?;
            let values = std::slice::from_raw_parts(data.cast::<u16>(), elements).to_vec();
            Ok((values, self.chosen.0.clone()))
        }
    }
}
