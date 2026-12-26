//! The OpenVINO path, bound through the runtime's C interface.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fmt::Write as _;
use std::ptr::null_mut;

use core_contracts::component::{BackendError, BackendRank, DeviceReport};
use libloading::Library;

use super::{Graph, NeuralBackend, Node, Runtime, count};
use crate::meter::Meter;

/// The identifier of this backend.
pub const OPENVINO: &str = "openvino";
/// The name of the runtime's library, which ships with the application.
pub const LIBRARY: &str = "libopenvino_c.so";
/// The runtime's name for neural accelerators. A device may add a number to it.
const ACCELERATOR: &str = "NPU";
const F16: c_int = 3;
const U8: c_int = 16;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Shape {
    rank: i64,
    sides: *mut i64,
}

#[repr(C)]
struct Devices {
    names: *mut *mut c_char,
    count: usize,
}

#[repr(C)]
struct Version {
    build: *const c_char,
    description: *const c_char,
}

macro_rules! interface {
    ($($field:ident = $symbol:literal: $kind:ty,)+) => {
        struct Interface {
            $($field: $kind,)+
            /// Keeps the code of the functions loaded.
            _library: Library,
        }

        impl Interface {
            #[allow(unsafe_code)]
            fn load(name: &str) -> Result<Self, BackendError> {
                let missing = |error: libloading::Error| {
                    BackendError::Unavailable(format!("{name}: {error}"))
                };
                // SAFETY: loading the runtime runs its initialisers, as every program that uses it does.
                let library = unsafe { Library::new(name) }.map_err(missing)?;
                Ok(Self {
                    $(
                        // SAFETY: the runtime's header declares the symbol with this signature.
                        $field: *unsafe { library.get::<$kind>($symbol) }.map_err(missing)?,
                    )+
                    _library: library,
                })
            }
        }
    };
}

interface! {
    create = b"ov_core_create\0": unsafe extern "C" fn(*mut Handle) -> c_int,
    free = b"ov_core_free\0": unsafe extern "C" fn(Handle),
    version = b"ov_get_openvino_version\0": unsafe extern "C" fn(*mut Version) -> c_int,
    version_free = b"ov_version_free\0": unsafe extern "C" fn(*mut Version),
    devices = b"ov_core_get_available_devices\0": unsafe extern "C" fn(Handle, *mut Devices) -> c_int,
    devices_free = b"ov_available_devices_free\0": unsafe extern "C" fn(*mut Devices),
    read = b"ov_core_read_model_from_memory_buffer\0": unsafe extern "C" fn(Handle, *const c_char, usize, Handle, *mut Handle) -> c_int,
    model_free = b"ov_model_free\0": unsafe extern "C" fn(Handle),
    compile = b"ov_core_compile_model\0": unsafe extern "C" fn(Handle, Handle, *const c_char, usize, *mut Handle, ...) -> c_int,
    compiled_free = b"ov_compiled_model_free\0": unsafe extern "C" fn(Handle),
    property = b"ov_compiled_model_get_property\0": unsafe extern "C" fn(Handle, *const c_char, *mut *mut c_char) -> c_int,
    text_free = b"ov_free\0": unsafe extern "C" fn(*const c_char),
    request = b"ov_compiled_model_create_infer_request\0": unsafe extern "C" fn(Handle, *mut Handle) -> c_int,
    request_free = b"ov_infer_request_free\0": unsafe extern "C" fn(Handle),
    set_input = b"ov_infer_request_set_input_tensor_by_index\0": unsafe extern "C" fn(Handle, usize, Handle) -> c_int,
    infer = b"ov_infer_request_infer\0": unsafe extern "C" fn(Handle) -> c_int,
    output = b"ov_infer_request_get_output_tensor_by_index\0": unsafe extern "C" fn(Handle, usize, *mut Handle) -> c_int,
    tensor = b"ov_tensor_create_from_host_ptr\0": unsafe extern "C" fn(c_int, Shape, *mut c_void, *mut Handle) -> c_int,
    tensor_data = b"ov_tensor_data\0": unsafe extern "C" fn(Handle, *mut *mut c_void) -> c_int,
    tensor_size = b"ov_tensor_get_byte_size\0": unsafe extern "C" fn(Handle, *mut usize) -> c_int,
    tensor_free = b"ov_tensor_free\0": unsafe extern "C" fn(Handle),
    last_error = b"ov_get_last_err_msg\0": unsafe extern "C" fn() -> *const c_char,
}

/// Writes the graph in the runtime's own format: a text that names its constants by their place in a second buffer.
struct Writer {
    layers: String,
    edges: String,
    constants: Vec<u8>,
    next: usize,
}

fn port(id: usize, precision: &str, shape: &[u64]) -> String {
    let sides: String = shape
        .iter()
        .map(|side| format!("<dim>{side}</dim>"))
        .collect();
    format!("<port id=\"{id}\" precision=\"{precision}\">{sides}</port>")
}

impl Writer {
    /// Adds a layer and returns its number. Each input is a layer with its precision and shape.
    fn layer(
        &mut self,
        kind: &str,
        data: &str,
        inputs: &[(usize, &str, &[u64])],
        output: Option<(&str, &[u64])>,
    ) -> usize {
        let id = self.next;
        self.next += 1;
        let mut ports = String::new();
        for (place, (source, precision, shape)) in inputs.iter().enumerate() {
            ports += &port(place, precision, shape);
            // The output of a layer comes after its inputs, whose number the source's text no longer tells, so every output has the number 9.
            let _ = writeln!(
                self.edges,
                "<edge from-layer=\"{source}\" from-port=\"9\" to-layer=\"{id}\" to-port=\"{place}\"/>"
            );
        }
        let inputs = if ports.is_empty() {
            ports
        } else {
            format!("<input>{ports}</input>")
        };
        let output = output.map_or(String::new(), |(precision, shape)| {
            format!("<output>{}</output>", port(9, precision, shape))
        });
        let _ = writeln!(
            self.layers,
            "<layer id=\"{id}\" name=\"n{id}\" type=\"{kind}\" version=\"opset1\"><data {data}/>{inputs}{output}</layer>"
        );
        id
    }

    fn constant(&mut self, kind: &str, precision: &str, shape: &[u64], bytes: &[u8]) -> usize {
        self.constants
            .resize(self.constants.len().next_multiple_of(8), 0);
        let sides: Vec<_> = shape.iter().map(u64::to_string).collect();
        let data = format!(
            "element_type=\"{kind}\" shape=\"{}\" offset=\"{}\" size=\"{}\"",
            sides.join(","),
            self.constants.len(),
            bytes.len()
        );
        self.constants.extend_from_slice(bytes);
        self.layer("Const", &data, &[], Some((precision, shape)))
    }

    fn list(&mut self, values: &[i64]) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        self.constant("i64", "I64", &[values.len() as u64], &bytes)
    }
}

fn write(graph: &Graph) -> (String, Vec<u8>) {
    let mut writer = Writer {
        layers: String::new(),
        edges: String::new(),
        constants: Vec::new(),
        next: 0,
    };
    let mut placed: Vec<usize> = Vec::new();
    let four: &[u64] = &[4];
    for (node, shape) in &graph.0 {
        let source = |of: usize| (placed[of], "FP16", graph.0[of].1.as_slice());
        let output = Some(("FP16", shape.as_slice()));
        let id = match node {
            Node::Weights | Node::Activations => {
                let sides: Vec<_> = shape.iter().map(u64::to_string).collect();
                let data = format!("shape=\"{}\" element_type=\"f16\"", sides.join(","));
                writer.layer("Parameter", &data, &[], output)
            }
            Node::Product { sides, turned } => {
                let data = format!(
                    "transpose_a=\"{}\" transpose_b=\"{}\"",
                    turned[0], turned[1]
                );
                writer.layer(
                    "MatMul",
                    &data,
                    &[source(sides[0]), source(sides[1])],
                    output,
                )
            }
            Node::Part { of, index } => {
                let index = *index as i64;
                let sides = graph.0[*of].1.iter().map(|side| *side as i64);
                let mut end: Vec<_> = sides.collect();
                end[1] = index + 1;
                let from = writer.list(&[0, index, 0, 0]);
                let to = writer.list(&end);
                let steps = writer.list(&[1; 4]);
                let none = "0,0,0,0";
                let data = format!(
                    "begin_mask=\"{none}\" end_mask=\"{none}\" new_axis_mask=\"{none}\" shrink_axis_mask=\"{none}\" ellipsis_mask=\"{none}\""
                );
                let inputs = [
                    source(*of),
                    (from, "I64", four),
                    (to, "I64", four),
                    (steps, "I64", four),
                ];
                writer.layer("StridedSlice", &data, &inputs, output)
            }
            Node::Scale { of, by } => {
                let by = crate::half::narrow(*by).to_le_bytes();
                let by = writer.constant("f16", "FP16", &[1], &by);
                let inputs = [source(*of), (by, "FP16", &[1])];
                writer.layer("Multiply", "auto_broadcast=\"numpy\"", &inputs, output)
            }
            Node::Softmax { of } => {
                let data = format!("axis=\"{}\"", shape.len() - 1);
                writer.layer("SoftMax", &data, &[source(*of)], output)
            }
        };
        placed.push(id);
    }
    let last = placed.last().copied().unwrap_or_default();
    writer.layer("Result", "", &[(last, "FP16", graph.output())], None);
    let text = format!(
        "<?xml version=\"1.0\"?>\n<net name=\"kernel\" version=\"11\">\n<layers>\n{}</layers>\n<edges>\n{}</edges>\n</net>\n",
        writer.layers, writer.edges
    );
    (text, writer.constants)
}

/// A device that the harness lists as an accelerator although it is another one, so that the choice can be tested without the hardware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandIn {
    /// The name under which it is listed.
    pub name: String,
    /// The device that it is.
    pub device: String,
}

/// An open OpenVINO runtime.
pub struct OpenVinoRuntime {
    interface: Interface,
    core: Handle,
    /// The name of the chosen device in the list, and the one that the runtime compiles for.
    chosen: (String, String),
    version: String,
    /// The compiled models by their text, each with the constants, which the runtime shares and does not copy.
    compiled: RefCell<BTreeMap<String, (Handle, Vec<u8>)>>,
}

impl OpenVinoRuntime {
    /// Opens the runtime's library `name` and chooses a neural accelerator, or the processor where the list has none.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the runtime's own message.
    #[allow(unsafe_code)]
    pub fn open(name: &str, stand_in: Option<&StandIn>) -> Result<Self, BackendError> {
        let interface = Interface::load(name)?;
        let mut core = null_mut();
        // SAFETY: the pointer is to a local. The core belongs to the value that is made from it.
        let code = unsafe { (interface.create)(&raw mut core) };
        if code != 0 {
            return Err(BackendError::Unavailable(format!(
                "ov_core_create returned {code}"
            )));
        }
        let mut runtime = Self {
            interface,
            core,
            chosen: Default::default(),
            version: String::new(),
            compiled: RefCell::default(),
        };
        let mut version = Version {
            build: null_mut(),
            description: null_mut(),
        };
        let mut devices = Devices {
            names: null_mut(),
            count: 0,
        };
        let mut listed = Vec::new();
        // SAFETY: both structures are filled by the runtime, read while its texts are alive, and given back once.
        unsafe {
            let code = (runtime.interface.version)(&raw mut version);
            runtime.check(code, "ov_get_openvino_version")?;
            runtime.version = CStr::from_ptr(version.build).to_string_lossy().into_owned();
            (runtime.interface.version_free)(&raw mut version);
            let code = (runtime.interface.devices)(core, &raw mut devices);
            runtime.check(code, "ov_core_get_available_devices")?;
            for index in 0..devices.count {
                let name = CStr::from_ptr(*devices.names.add(index));
                let name = name.to_string_lossy().into_owned();
                listed.push((name.clone(), name));
            }
            (runtime.interface.devices_free)(&raw mut devices);
        }
        listed.extend(stand_in.map(|own| (own.name.clone(), own.device.clone())));
        let accelerator = listed
            .iter()
            .find(|(name, _)| name.starts_with(ACCELERATOR));
        let chosen = accelerator.or_else(|| listed.iter().find(|(name, _)| name == "CPU"));
        let chosen = chosen.cloned();
        runtime.chosen = chosen.ok_or_else(|| {
            BackendError::Unavailable("ov_core_get_available_devices found no device".to_owned())
        })?;
        Ok(runtime)
    }

    #[allow(unsafe_code)]
    fn check(&self, code: c_int, call: &str) -> Result<(), BackendError> {
        if code == 0 {
            return Ok(());
        }
        // SAFETY: the runtime owns the text, which stays until its next error.
        let said = unsafe {
            let said = (self.interface.last_error)();
            if said.is_null() {
                String::new()
            } else {
                CStr::from_ptr(said).to_string_lossy().into_owned()
            }
        };
        Err(BackendError::Opaque(format!(
            "{call} returned {code}: {said}"
        )))
    }

    /// A tensor over memory of the caller, which must outlive it.
    #[allow(unsafe_code)]
    fn tensor(
        &self,
        kind: c_int,
        shape: &[u64],
        data: *mut c_void,
    ) -> Result<Tensor<'_>, BackendError> {
        let mut sides: Vec<i64> = shape.iter().map(|side| *side as i64).collect();
        let shape = Shape {
            rank: sides.len() as i64,
            sides: sides.as_mut_ptr(),
        };
        let mut handle = null_mut();
        // SAFETY: the runtime copies the shape, and the caller's memory has its size.
        let code = unsafe { (self.interface.tensor)(kind, shape, data, &raw mut handle) };
        self.check(code, "ov_tensor_create_from_host_ptr")?;
        Ok(Tensor(&self.interface, handle))
    }

    #[allow(unsafe_code)]
    fn compiled(&self, graph: &Graph) -> Result<Handle, BackendError> {
        let (text, mut constants) = write(graph);
        if let Some((known, _)) = self.compiled.borrow().get(&text) {
            return Ok(*known);
        }
        let refused = |error: BackendError| BackendError::Pipeline(error.to_string());
        // A graph without constants still needs a buffer that is not empty.
        constants.resize(constants.len().max(8), 0);
        let size = [constants.len() as u64];
        let blob = self.tensor(U8, &size, constants.as_mut_ptr().cast())?;
        let device = CString::new(self.chosen.1.as_str());
        let device = device.map_err(|error| BackendError::Pipeline(error.to_string()))?;
        let (mut model, mut compiled) = (null_mut(), null_mut());
        // SAFETY: the texts outlive the calls, the model is given back once, and the constants stay in place until the compiled model is given back.
        unsafe {
            let bytes = text.as_ptr().cast();
            let read = self.interface.read;
            let code = read(self.core, bytes, text.len(), blob.1, &raw mut model);
            self.check(code, "ov_core_read_model_from_memory_buffer")
                .map_err(refused)?;
            let compile = self.interface.compile;
            let code = compile(self.core, model, device.as_ptr(), 0, &raw mut compiled);
            (self.interface.model_free)(model);
            self.check(code, "ov_core_compile_model").map_err(refused)?;
        }
        self.compiled
            .borrow_mut()
            .insert(text, (compiled, constants));
        Ok(compiled)
    }

    /// The device that a compiled model runs on, as the runtime tells it, or its name in the list if it is a stand-in.
    #[allow(unsafe_code)]
    fn executed(&self, compiled: Handle) -> Result<String, BackendError> {
        let mut text = null_mut();
        // SAFETY: the runtime makes the text, which is read and given back once.
        let device = unsafe {
            let key = c"EXECUTION_DEVICES".as_ptr();
            let code = (self.interface.property)(compiled, key, &raw mut text);
            self.check(code, "ov_compiled_model_get_property")?;
            let device = CStr::from_ptr(text).to_string_lossy().into_owned();
            (self.interface.text_free)(text);
            device
        };
        let (listed, own) = &self.chosen;
        Ok(if device == *own {
            listed.clone()
        } else {
            device
        })
    }
}

struct Tensor<'a>(&'a Interface, Handle);

impl Drop for Tensor<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the tensor is given back once.
        unsafe { (self.0.tensor_free)(self.1) };
    }
}

struct Request<'a>(&'a Interface, Handle);

impl Drop for Request<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the request is given back once.
        unsafe { (self.0.request_free)(self.1) };
    }
}

impl Drop for OpenVinoRuntime {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: each compiled model and the core are given back once, the core last.
        unsafe {
            for (compiled, _) in self.compiled.get_mut().values() {
                (self.interface.compiled_free)(*compiled);
            }
            (self.interface.free)(self.core);
        }
    }
}

impl Runtime for OpenVinoRuntime {
    fn report(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::Neural,
            device: self.chosen.0.clone(),
            version: Some(format!("OpenVINO {}", self.version)),
            software: !self.chosen.0.starts_with(ACCELERATOR),
        }
    }

    #[allow(unsafe_code)]
    fn infer(
        &self,
        graph: &Graph,
        inputs: [&mut [u16]; 2],
    ) -> Result<(Vec<u16>, String), BackendError> {
        let compiled = self.compiled(graph)?;
        let mut request = null_mut();
        // SAFETY: the compiled model lives as long as this value.
        let code = unsafe { (self.interface.request)(compiled, &raw mut request) };
        self.check(code, "ov_compiled_model_create_infer_request")?;
        let request = Request(&self.interface, request);
        let mut held = Vec::new();
        for ((index, input), (_, shape)) in inputs.into_iter().enumerate().zip(&graph.0) {
            let tensor = self.tensor(F16, shape, input.as_mut_ptr().cast())?;
            // SAFETY: the tensor and its memory outlive the request's only run.
            let code = unsafe { (self.interface.set_input)(request.1, index, tensor.1) };
            self.check(code, "ov_infer_request_set_input_tensor_by_index")?;
            held.push(tensor);
        }
        let (mut output, mut data, mut size) = (null_mut(), null_mut(), 0);
        // SAFETY: the output belongs to the request, which outlives the copy, and has the size that the runtime gives.
        unsafe {
            let code = (self.interface.infer)(request.1);
            self.check(code, "ov_infer_request_infer")?;
            let code = (self.interface.output)(request.1, 0, &raw mut output);
            self.check(code, "ov_infer_request_get_output_tensor_by_index")?;
            let output = Tensor(&self.interface, output);
            let code = (self.interface.tensor_size)(output.1, &raw mut size);
            self.check(code, "ov_tensor_get_byte_size")?;
            if size != 2 * count(graph.output()) {
                return Err(BackendError::Opaque(format!("the output has {size} bytes")));
            }
            let code = (self.interface.tensor_data)(output.1, &raw mut data);
            self.check(code, "ov_tensor_data")?;
            let values = std::slice::from_raw_parts(data.cast::<u16>(), size / 2).to_vec();
            Ok((values, self.executed(compiled)?))
        }
    }
}

/// Opens the OpenVINO path through the runtime's library `name`, which is [`LIBRARY`] beside the application.
///
/// # Errors
/// As for [`OpenVinoRuntime::open`].
pub fn backend(
    name: &str,
    stand_in: Option<StandIn>,
    meter: Meter,
) -> Result<NeuralBackend<OpenVinoRuntime>, BackendError> {
    let name = name.to_owned();
    let open = move || OpenVinoRuntime::open(&name, stand_in.as_ref());
    NeuralBackend::new(OPENVINO, open, meter)
}
