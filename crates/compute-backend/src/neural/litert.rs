//! The LiteRT path. The runtime is built from source without its CPU kernels (`scripts/build_litert.py`), so it only passes a graph to a plug-in, which is a vendor's library with the interface of LiteRT's external delegates.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr::null_mut;

use core_contracts::component::{BackendError, BackendRank, DeviceReport};
use flatbuffers::{FlatBufferBuilder, WIPOffset};
use sha2::{Digest, Sha256};

use super::{ACCELERATOR, Graph, NeuralBackend, Node, Runtime, choose, count, interface};
use crate::meter::Meter;

/// The identifier of this backend.
pub const LITERT: &str = "litert";
/// The name of the runtime's library, which ships with the application.
pub const LIBRARY: &str = "liblitert.so";

// The numbers that LiteRT's schema gives to operators, to their options, and to types of numbers.
const PRODUCT: i32 = 126;
const SLICE: i32 = 65;
const MULTIPLY: i32 = 18;
const SOFTMAX: i32 = 25;
const CONVOLUTION: i32 = 3;
const PAD: i32 = 34;
const TRANSPOSE: i32 = 39;
const OPERATORS: [i32; 7] = [
    PRODUCT,
    SLICE,
    MULTIPLY,
    SOFTMAX,
    CONVOLUTION,
    PAD,
    TRANSPOSE,
];
const PRODUCT_OPTIONS: u8 = 101;
const SLICE_OPTIONS: u8 = 48;
const MULTIPLY_OPTIONS: u8 = 21;
const SOFTMAX_OPTIONS: u8 = 9;
const CONVOLUTION_OPTIONS: u8 = 1;
const PAD_OPTIONS: u8 = 22;
const TRANSPOSE_OPTIONS: u8 = 26;
/// The number of the padding with which a convolution adds no zeros itself.
const VALID: i8 = 1;
const F16: i8 = 1;
const I32: i8 = 2;

type Handle = *mut c_void;
type Step = unsafe extern "C" fn(Handle, Handle) -> c_int;
type Find = unsafe extern "C" fn(Handle, c_int, c_int) -> Handle;
type FindOwn = unsafe extern "C" fn(Handle, *const c_char, c_int) -> Handle;

interface! { Interface {
    version = b"TfLiteVersion\0": unsafe extern "C" fn() -> *const c_char,
    model = b"TfLiteModelCreate\0": unsafe extern "C" fn(*const c_void, usize) -> Handle,
    model_free = b"TfLiteModelDelete\0": unsafe extern "C" fn(Handle),
    options = b"TfLiteInterpreterOptionsCreate\0": unsafe extern "C" fn() -> Handle,
    options_free = b"TfLiteInterpreterOptionsDelete\0": unsafe extern "C" fn(Handle),
    add_delegate = b"TfLiteInterpreterOptionsAddDelegate\0": unsafe extern "C" fn(Handle, Handle),
    resolver = b"TfLiteInterpreterOptionsSetOpResolverExternal\0": unsafe extern "C" fn(Handle, Find, Option<FindOwn>, Handle),
    operator = b"TfLiteOperatorCreate\0": unsafe extern "C" fn(c_int, *const c_char, c_int, Handle) -> Handle,
    operator_free = b"TfLiteOperatorDelete\0": unsafe extern "C" fn(Handle),
    set_prepare = b"TfLiteOperatorSetPrepare\0": unsafe extern "C" fn(Handle, Step),
    set_invoke = b"TfLiteOperatorSetInvoke\0": unsafe extern "C" fn(Handle, Step),
    interpreter = b"TfLiteInterpreterCreateWithSelectedOps\0": unsafe extern "C" fn(Handle, Handle) -> Handle,
    interpreter_free = b"TfLiteInterpreterDelete\0": unsafe extern "C" fn(Handle),
    allocate = b"TfLiteInterpreterAllocateTensors\0": unsafe extern "C" fn(Handle) -> c_int,
    input = b"TfLiteInterpreterGetInputTensor\0": unsafe extern "C" fn(Handle, i32) -> Handle,
    invoke = b"TfLiteInterpreterInvoke\0": unsafe extern "C" fn(Handle) -> c_int,
    output = b"TfLiteInterpreterGetOutputTensor\0": unsafe extern "C" fn(Handle, i32) -> Handle,
    fill = b"TfLiteTensorCopyFromBuffer\0": unsafe extern "C" fn(Handle, *const c_void, usize) -> c_int,
    copy = b"TfLiteTensorCopyToBuffer\0": unsafe extern "C" fn(Handle, *mut c_void, usize) -> c_int,
}}

type Create = unsafe extern "C" fn(
    *const *const c_char,
    *const *const c_char,
    usize,
    Option<unsafe extern "C" fn(*const c_char)>,
) -> Handle;

interface! { Delegates {
    create = b"tflite_plugin_create_delegate\0": Create,
    destroy = b"tflite_plugin_destroy_delegate\0": unsafe extern "C" fn(Handle),
}}

/// An operator takes no part in preparing a graph, since every shape is in the model.
extern "C" fn prepared(_context: Handle, _node: Handle) -> c_int {
    0
}

/// An operator that no plug-in took ends the run, so an accelerator is never reported for work that it did not do.
extern "C" fn left_over(_context: Handle, _node: Handle) -> c_int {
    1
}

/// Gives the runtime the operator with this number out of the list that it passes on.
#[allow(unsafe_code)]
unsafe extern "C" fn find(list: Handle, kind: c_int, _version: c_int) -> Handle {
    let Some(place) = OPERATORS.iter().position(|own| *own == kind) else {
        return null_mut();
    };
    // SAFETY: the list has an operator for each number.
    unsafe { (*list.cast::<[Handle; OPERATORS.len()]>())[place] }
}

/// A model names no operator by a text.
extern "C" fn find_none(_list: Handle, _name: *const c_char, _version: c_int) -> Handle {
    null_mut()
}

/// A plug-in that passes graphs to a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlugIn {
    /// The device's name, which begins with `NPU` for a neural accelerator.
    pub name: String,
    /// The plug-in's library, as the dynamic linker finds it.
    pub library: String,
    /// The options that the vendor defines, each with its value.
    pub options: Vec<(String, String)>,
}

type Table<'a> = WIPOffset<flatbuffers::TableFinishedWIPOffset>;

/// The place of a table's field with this number.
const fn field(number: u16) -> u16 {
    4 + 2 * number
}

/// Writes the graph as a model of LiteRT's schema.
fn write(graph: &Graph) -> Vec<u8> {
    let mut file = FlatBufferBuilder::new();
    // The first buffer is empty by convention, and stands for a tensor without content.
    let mut contents: Vec<Vec<u8>> = vec![Vec::new()];
    let mut tensors: Vec<(Vec<i32>, i8, u32)> = Vec::new();
    let mut operators: Vec<(i32, Vec<i32>, i32)> = Vec::new();
    let mut turned_sides = Vec::new();
    let mut slides = Vec::new();
    let sides = |shape: &[u64]| -> Vec<i32> { shape.iter().map(|side| *side as i32).collect() };
    let mut constant = |tensors: &mut Vec<_>, shape: Vec<i32>, kind: i8, bytes: Vec<u8>| -> i32 {
        contents.push(bytes);
        tensors.push((shape, kind, contents.len() as u32 - 1));
        tensors.len() as i32 - 1
    };
    let numbers = |values: &[i32]| -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    };
    // The tensor of each node.
    let mut placed: Vec<i32> = Vec::new();
    for (node, shape) in &graph.0 {
        let taken = match node {
            Node::Weights | Node::Activations => None,
            Node::Product { sides, turned } => {
                turned_sides.push(*turned);
                Some((PRODUCT, vec![placed[sides[0]], placed[sides[1]]]))
            }
            Node::Part { of, index } => {
                let from = numbers(&[0, *index as i32, 0, 0]);
                let size = numbers(&sides(shape));
                let from = constant(&mut tensors, vec![4], I32, from);
                let size = constant(&mut tensors, vec![4], I32, size);
                Some((SLICE, vec![placed[*of], from, size]))
            }
            Node::Scale { of, by } => {
                let by = crate::half::narrow(*by).to_le_bytes().to_vec();
                let by = constant(&mut tensors, vec![1], F16, by);
                Some((MULTIPLY, vec![placed[*of], by]))
            }
            Node::Softmax { of } => Some((SOFTMAX, vec![placed[*of]])),
            Node::Convolution(slide) => {
                slides.push(*slide);
                let mut moved = |kind: i32, from: i32, by: (Vec<i32>, Vec<i32>), to: Vec<u64>| {
                    let given = constant(&mut tensors, by.0, I32, numbers(&by.1));
                    tensors.push((sides(&to), F16, 0));
                    let own = tensors.len() as i32 - 1;
                    operators.push((kind, vec![from, given], own));
                    own
                };
                // This runtime has the channels last, in the images and in the kernels.
                let last = || (vec![4], vec![0, 2, 3, 1]);
                let [weights, image] = [&graph.0[0].1, &graph.0[1].1];
                let turned = |shape: &[u64]| vec![shape[0], shape[2], shape[3], shape[1]];
                let weights = moved(TRANSPOSE, placed[0], last(), turned(weights));
                let mut wide = turned(image);
                let image = moved(TRANSPOSE, placed[1], last(), wide.clone());
                let ([top, left], [bottom, right]) = (slide.before, slide.after);
                wide[1] += top + bottom;
                wide[2] += left + right;
                let around = [0, 0, top, bottom, left, right, 0, 0].map(|side| side as i32);
                let image = moved(PAD, image, (vec![4, 2], around.to_vec()), wide);
                tensors.push((sides(&turned(shape)), F16, 0));
                let output = tensors.len() as i32 - 1;
                operators.push((CONVOLUTION, vec![image, weights], output));
                let first = constant(&mut tensors, vec![4], I32, numbers(&[0, 3, 1, 2]));
                Some((TRANSPOSE, vec![output, first]))
            }
        };
        tensors.push((sides(shape), F16, 0));
        let own = tensors.len() as i32 - 1;
        placed.push(own);
        if let Some((kind, inputs)) = taken {
            operators.push((kind, inputs, own));
        }
    }

    let mut turned_sides = turned_sides.into_iter();
    let mut slides = slides.into_iter();
    let operators: Vec<Table<'_>> = operators
        .into_iter()
        .map(|(kind, inputs, output)| {
            let options = file.start_table();
            let options_kind = match kind {
                PRODUCT => {
                    let [left, right] = turned_sides.next().unwrap_or_default();
                    file.push_slot(field(0), left, false);
                    file.push_slot(field(1), right, false);
                    PRODUCT_OPTIONS
                }
                SOFTMAX => {
                    file.push_slot(field(0), 1.0f32, 0.0);
                    SOFTMAX_OPTIONS
                }
                CONVOLUTION => {
                    file.push_slot(field(0), VALID, 0);
                    if let Some(slide) = slides.next() {
                        let ([down, across], [apart, aside]) = (slide.strides, slide.dilations);
                        file.push_slot(field(1), across as i32, 0);
                        file.push_slot(field(2), down as i32, 0);
                        file.push_slot(field(4), aside as i32, 1);
                        file.push_slot(field(5), apart as i32, 1);
                    }
                    CONVOLUTION_OPTIONS
                }
                PAD => PAD_OPTIONS,
                TRANSPOSE => TRANSPOSE_OPTIONS,
                SLICE => SLICE_OPTIONS,
                _ => MULTIPLY_OPTIONS,
            };
            let options = file.end_table(options);
            let inputs = file.create_vector(&inputs);
            let outputs = file.create_vector(&[output]);
            let code = OPERATORS.iter().position(|own| *own == kind);
            let table = file.start_table();
            file.push_slot(field(0), code.unwrap_or_default() as u32, 0);
            file.push_slot_always(field(1), inputs);
            file.push_slot_always(field(2), outputs);
            file.push_slot(field(3), options_kind, 0);
            file.push_slot_always(field(4), options);
            file.end_table(table)
        })
        .collect();
    let operators = file.create_vector(&operators);
    let tensors: Vec<Table<'_>> = tensors
        .into_iter()
        .map(|(shape, kind, buffer)| {
            let shape = file.create_vector(&shape);
            let table = file.start_table();
            file.push_slot_always(field(0), shape);
            file.push_slot(field(1), kind, 0);
            file.push_slot(field(2), buffer, 0);
            file.end_table(table)
        })
        .collect();
    let tensors = file.create_vector(&tensors);
    let inputs = file.create_vector(&placed[..2]);
    let outputs = file.create_vector(&placed[placed.len() - 1..]);
    let part = file.start_table();
    file.push_slot_always(field(0), tensors);
    file.push_slot_always(field(1), inputs);
    file.push_slot_always(field(2), outputs);
    file.push_slot_always(field(3), operators);
    let part = file.end_table(part);
    let parts = file.create_vector(&[part]);
    let codes: Vec<Table<'_>> = OPERATORS
        .iter()
        .map(|kind| {
            let table = file.start_table();
            // Numbers up to 126 also stand in the field that older readers take.
            file.push_slot(field(0), *kind as i8, 0);
            file.push_slot(field(3), *kind, 0);
            file.end_table(table)
        })
        .collect();
    let codes = file.create_vector(&codes);
    let buffers: Vec<Table<'_>> = contents
        .into_iter()
        .map(|bytes| {
            let bytes = (!bytes.is_empty()).then(|| file.create_vector(&bytes));
            let table = file.start_table();
            if let Some(bytes) = bytes {
                file.push_slot_always(field(0), bytes);
            }
            file.end_table(table)
        })
        .collect();
    let buffers = file.create_vector(&buffers);
    let model = file.start_table();
    // The version of the schema.
    file.push_slot(field(0), 3u32, 0);
    file.push_slot_always(field(1), codes);
    file.push_slot_always(field(2), parts);
    file.push_slot_always(field(4), buffers);
    let model = file.end_table(model);
    file.finish(model, Some("TFL3"));
    file.finished_data().to_vec()
}

/// A model that the plug-in took, with everything that it holds on to.
struct Compiled {
    interpreter: Handle,
    delegate: Handle,
    model: Handle,
    /// The runtime reads the model in place, and its constants need the alignment of the largest number.
    _bytes: Vec<u128>,
}

/// An open LiteRT runtime with its plug-in.
pub struct LiteRtRuntime {
    interface: Interface,
    delegates: Delegates,
    plug_in: PlugIn,
    version: Option<String>,
    /// The operators that a model may name. The interpreters read them for as long as they live.
    operators: [Handle; OPERATORS.len()],
    compiled: RefCell<BTreeMap<Vec<u8>, Compiled>>,
}

/// The path of the library that holds this function.
#[allow(unsafe_code)]
fn library_of(function: *const c_void) -> Option<PathBuf> {
    // SAFETY: the structure holds only pointers and is filled by the call, whose text belongs to the loaded library.
    unsafe {
        let mut found: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(function, &raw mut found) == 0 || found.dli_fname.is_null() {
            return None;
        }
        let name = CStr::from_ptr(found.dli_fname).to_str().ok()?;
        Some(PathBuf::from(name))
    }
}

impl LiteRtRuntime {
    /// Opens the runtime's library and the plug-in for a neural accelerator, or the one for the processor where no accelerator's opens.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] with the dynamic linker's own message for each library that is missing.
    #[allow(unsafe_code)]
    pub fn open(library: &str, plug_ins: &[PlugIn]) -> Result<Self, BackendError> {
        let interface = Interface::load(library)?;
        let mut missing = String::new();
        let mut listed = Vec::new();
        for plug_in in plug_ins {
            match Delegates::load(&plug_in.library) {
                Ok(delegates) => listed.push((plug_in.name.clone(), (plug_in, delegates))),
                Err(error) => missing += &format!(" {error}"),
            }
        }
        let (_, (plug_in, delegates)) = choose(listed)
            .ok_or_else(|| BackendError::Unavailable(format!("LiteRT has no plug-in.{missing}")))?;
        // SAFETY: the text belongs to the library.
        let own = unsafe { CStr::from_ptr((interface.version)()) };
        // The interface of a plug-in tells no version, so the content of its library stands for one. A library that cannot be read has none, which keeps the path off (`A-080`).
        let bytes = library_of(delegates.create as *const c_void);
        let version = bytes
            .and_then(|path| std::fs::read(path).ok())
            .map(|bytes| {
                let digest = Sha256::digest(&bytes);
                let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
                format!("LiteRT {}, plug-in {digest}", own.to_string_lossy())
            });
        let operators = OPERATORS.map(|kind| {
            // SAFETY: the operator is given back when this value is dropped, and both functions live as long as the program.
            unsafe {
                let operator = (interface.operator)(kind, std::ptr::null(), 1, null_mut());
                (interface.set_prepare)(operator, prepared);
                (interface.set_invoke)(operator, left_over);
                operator
            }
        });
        Ok(Self {
            interface,
            delegates,
            plug_in: plug_in.clone(),
            version,
            operators,
            compiled: RefCell::default(),
        })
    }

    /// Hands a model to the plug-in.
    #[allow(unsafe_code)]
    fn compile(&self, bytes: &[u8]) -> Result<Compiled, BackendError> {
        let refused = |call: &str| BackendError::Pipeline(format!("{call} returned nothing"));
        let mut aligned = vec![0u128; bytes.len().div_ceil(size_of::<u128>())];
        let text = |text: &String| {
            CString::new(text.as_str()).map_err(|error| BackendError::Pipeline(error.to_string()))
        };
        let names = self.plug_in.options.iter().map(|(name, _)| text(name));
        let names: Vec<CString> = names.collect::<Result<_, _>>()?;
        let values = self.plug_in.options.iter().map(|(_, value)| text(value));
        let values: Vec<CString> = values.collect::<Result<_, _>>()?;
        let names: Vec<_> = names.iter().map(|text| text.as_ptr()).collect();
        let values: Vec<_> = values.iter().map(|text| text.as_ptr()).collect();
        let mut compiled = Compiled {
            interpreter: null_mut(),
            delegate: null_mut(),
            model: null_mut(),
            _bytes: Vec::new(),
        };
        // SAFETY: the copy has the size of the model. The texts outlive the call that reads them. Every handle is checked, and given back by `discard`.
        unsafe {
            let target = aligned.as_mut_ptr().cast::<u8>();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
            compiled.model = (self.interface.model)(target.cast(), bytes.len());
            compiled._bytes = aligned;
            if compiled.model.is_null() {
                return Err(refused("TfLiteModelCreate"));
            }
            let create = self.delegates.create;
            compiled.delegate = create(names.as_ptr(), values.as_ptr(), names.len(), None);
            if compiled.delegate.is_null() {
                self.discard(&compiled);
                return Err(refused("tflite_plugin_create_delegate"));
            }
            let options = (self.interface.options)();
            // The list is only read until the interpreter exists.
            let list = (&raw const self.operators).cast_mut().cast();
            (self.interface.resolver)(options, find, Some(find_none), list);
            (self.interface.add_delegate)(options, compiled.delegate);
            compiled.interpreter = (self.interface.interpreter)(compiled.model, options);
            (self.interface.options_free)(options);
            if compiled.interpreter.is_null() {
                self.discard(&compiled);
                return Err(refused("TfLiteInterpreterCreateWithSelectedOps"));
            }
            let status = (self.interface.allocate)(compiled.interpreter);
            if status != 0 {
                self.discard(&compiled);
                let call = "TfLiteInterpreterAllocateTensors";
                return Err(BackendError::Pipeline(format!("{call} returned {status}")));
            }
        }
        Ok(compiled)
    }

    /// Gives back what a model holds, its interpreter first.
    #[allow(unsafe_code)]
    fn discard(&self, compiled: &Compiled) {
        // SAFETY: each handle is given back once, and none is used after the ones that depend on it.
        unsafe {
            if !compiled.interpreter.is_null() {
                (self.interface.interpreter_free)(compiled.interpreter);
            }
            if !compiled.delegate.is_null() {
                (self.delegates.destroy)(compiled.delegate);
            }
            (self.interface.model_free)(compiled.model);
        }
    }
}

impl Drop for LiteRtRuntime {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        for compiled in std::mem::take(self.compiled.get_mut()).values() {
            self.discard(compiled);
        }
        for operator in &self.operators {
            // SAFETY: no interpreter is left that reads the operator.
            unsafe { (self.interface.operator_free)(*operator) };
        }
    }
}

impl Runtime for LiteRtRuntime {
    fn report(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::Neural,
            device: self.plug_in.name.clone(),
            version: self.version.clone(),
            software: !self.plug_in.name.starts_with(ACCELERATOR),
        }
    }

    #[allow(unsafe_code)]
    fn infer(
        &self,
        graph: &Graph,
        inputs: [&mut [u16]; 2],
    ) -> Result<(Vec<u16>, String), BackendError> {
        let model = write(graph);
        if !self.compiled.borrow().contains_key(&model) {
            let compiled = self.compile(&model)?;
            self.compiled.borrow_mut().insert(model.clone(), compiled);
        }
        let compiled = self.compiled.borrow();
        let Some(Compiled { interpreter, .. }) = compiled.get(&model) else {
            return Err(BackendError::Opaque("the model is gone".to_owned()));
        };
        let check = |status: c_int, call: &str| match status {
            0 => Ok(()),
            _ => Err(BackendError::Opaque(format!("{call} returned {status}"))),
        };
        let mut output = vec![0u16; count(graph.output())];
        // SAFETY: the interpreter lives as long as this value, and each copy states the size of its own memory, which the runtime compares with the tensor's.
        unsafe {
            for (index, input) in inputs.into_iter().enumerate() {
                let tensor = (self.interface.input)(*interpreter, index as i32);
                let status =
                    (self.interface.fill)(tensor, input.as_ptr().cast(), size_of_val(input));
                check(status, "TfLiteTensorCopyFromBuffer")?;
            }
            check(
                (self.interface.invoke)(*interpreter),
                "TfLiteInterpreterInvoke",
            )?;
            let tensor = (self.interface.output)(*interpreter, 0);
            let size = size_of_val(output.as_slice());
            let status = (self.interface.copy)(tensor, output.as_mut_ptr().cast(), size);
            check(status, "TfLiteTensorCopyToBuffer")?;
        }
        // Every operator that the plug-in leaves over fails, so the run was the plug-in's alone.
        Ok((output, self.plug_in.name.clone()))
    }
}

/// Opens the LiteRT path through the runtime's library, which is [`LIBRARY`] beside the application, with the plug-ins that the application or its host has.
///
/// # Errors
/// As for [`LiteRtRuntime::open`].
pub fn backend(
    library: &str,
    plug_ins: Vec<PlugIn>,
    meter: Meter,
) -> Result<NeuralBackend<LiteRtRuntime>, BackendError> {
    let library = library.to_owned();
    let open = move || LiteRtRuntime::open(&library, &plug_ins);
    NeuralBackend::new(LITERT, open, meter)
}
