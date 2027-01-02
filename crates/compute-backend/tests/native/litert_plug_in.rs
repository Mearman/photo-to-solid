//! A plug-in for LiteRT that stands in for a vendor's, with the interface of the runtime's external delegates. It takes the whole graph, computes each matrix product with the CPU backend, and the few other operators itself, with every number between them in FP16 as on an accelerator.
//!
//! The option `runtime` gives the path of the runtime's library, whose functions a delegate calls. With the option `declines` it takes no operator.

#![cfg(target_os = "android")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::Mutex;

use compute_backend::cpu::CpuBackend;
use compute_backend::half::{narrow, widen};
use compute_backend::kernel::{bytes, floats};
use core_contracts::component::{ComputeBackend as _, KernelCall};
use libloading::Library;

type Handle = *mut c_void;

const PRODUCT: c_int = 126;
const SLICE: c_int = 65;
const MULTIPLY: c_int = 18;
const SOFTMAX: c_int = 25;
const CONVOLUTION: c_int = 3;
const PAD: c_int = 34;
const TRANSPOSE: c_int = 39;
/// The number of an operator that a delegate brings.
const DELEGATE: c_int = 51;

/// A list as the runtime keeps it: the length, and then the numbers.
#[repr(C)]
struct List {
    size: c_int,
}

impl List {
    /// Copies the numbers.
    unsafe fn read(list: *const Self) -> Vec<c_int> {
        // SAFETY: the runtime puts as many numbers behind the length.
        unsafe { std::slice::from_raw_parts(list.add(1).cast(), (*list).size as usize) }.to_vec()
    }
}

/// What the runtime hands to the kernel of a delegate.
#[repr(C)]
struct Parameters {
    delegate: Handle,
    data: Handle,
    nodes: *const List,
    inputs: *const List,
    outputs: *const List,
}

/// What describes a delegate to the runtime.
#[repr(C)]
struct Builder {
    data: Handle,
    prepare: unsafe extern "C" fn(Handle, Handle, Handle) -> c_int,
    buffers: [Handle; 3],
    flags: i64,
}

macro_rules! functions {
    ($($field:ident = $symbol:literal: $kind:ty,)+) => {
        /// The runtime's functions.
        struct Functions {
            $($field: $kind,)+
            _library: Library,
        }

        impl Functions {
            unsafe fn load(path: &str) -> Self {
                // SAFETY: the runtime is loaded already, and its headers declare these functions.
                unsafe {
                    let library = Library::new(path).unwrap();
                    Self { $($field: *library.get::<$kind>($symbol).unwrap(),)+ _library: library }
                }
            }
        }
    };
}

functions! {
    plan = b"TfLiteOpaqueContextGetExecutionPlan\0": unsafe extern "C" fn(Handle, *mut *const List) -> c_int,
    node = b"TfLiteOpaqueContextGetNodeAndRegistration\0": unsafe extern "C" fn(Handle, c_int, *mut Handle, *mut Handle) -> c_int,
    replace = b"TfLiteOpaqueContextReplaceNodeSubsetsWithDelegateKernels\0": unsafe extern "C" fn(Handle, Handle, *const List, Handle) -> c_int,
    tensor = b"TfLiteOpaqueContextGetOpaqueTensor\0": unsafe extern "C" fn(Handle, c_int) -> Handle,
    ranks = b"TfLiteOpaqueTensorNumDims\0": unsafe extern "C" fn(Handle) -> i32,
    side = b"TfLiteOpaqueTensorDim\0": unsafe extern "C" fn(Handle, i32) -> i32,
    data = b"TfLiteOpaqueTensorData\0": unsafe extern "C" fn(Handle) -> Handle,
    size = b"TfLiteOpaqueTensorByteSize\0": unsafe extern "C" fn(Handle) -> usize,
    inputs = b"TfLiteOpaqueNodeInputs\0": unsafe extern "C" fn(Handle, *mut *const c_int, *mut c_int) -> c_int,
    outputs = b"TfLiteOpaqueNodeOutputs\0": unsafe extern "C" fn(Handle, *mut *const c_int, *mut c_int) -> c_int,
    options = b"TfLiteOpaqueNodeGetBuiltinData\0": unsafe extern "C" fn(Handle) -> Handle,
    kept = b"TfLiteOpaqueNodeGetUserData\0": unsafe extern "C" fn(Handle) -> Handle,
    kind = b"TfLiteOperatorGetBuiltInCode\0": unsafe extern "C" fn(Handle) -> c_int,
    operator = b"TfLiteOperatorCreate\0": unsafe extern "C" fn(c_int, *const c_char, c_int, Handle) -> Handle,
    init = b"TfLiteOperatorSetInitWithData\0": unsafe extern "C" fn(Handle, unsafe extern "C" fn(Handle, Handle, *const c_char, usize) -> Handle) -> c_int,
    free = b"TfLiteOperatorSetFreeWithData\0": unsafe extern "C" fn(Handle, unsafe extern "C" fn(Handle, Handle, Handle)) -> c_int,
    prepare = b"TfLiteOperatorSetPrepareWithData\0": unsafe extern "C" fn(Handle, unsafe extern "C" fn(Handle, Handle, Handle) -> c_int) -> c_int,
    invoke = b"TfLiteOperatorSetInvokeWithData\0": unsafe extern "C" fn(Handle, unsafe extern "C" fn(Handle, Handle, Handle) -> c_int) -> c_int,
    delegate = b"TfLiteOpaqueDelegateCreate\0": unsafe extern "C" fn(*const Builder) -> Handle,
    delegate_free = b"TfLiteOpaqueDelegateDelete\0": unsafe extern "C" fn(Handle),
}

/// What a delegate keeps for as long as it lives.
struct PlugIn {
    functions: Functions,
    declines: bool,
}

/// The address of each living delegate with that of its [`PlugIn`].
static DELEGATES: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

/// One operator of the graph with the numbers of its tensors.
struct Step {
    kind: c_int,
    turned: [bool; 2],
    /// The steps of a convolution down and across, and those of its kernel.
    steps: [usize; 4],
    inputs: Vec<c_int>,
    output: c_int,
}

/// A tensor in FP16 with its shape.
#[derive(Clone)]
struct Values {
    shape: Vec<usize>,
    numbers: Vec<u16>,
}

/// The kernel that takes the place of the graph.
struct Program {
    steps: Vec<Step>,
    shapes: BTreeMap<c_int, Vec<usize>>,
}

/// Swaps the last two axes.
fn turn(values: &Values) -> Values {
    let axes = values.shape.len();
    let [rows, columns] = [values.shape[axes - 2], values.shape[axes - 1]];
    let mut shape = values.shape.clone();
    shape.swap(axes - 2, axes - 1);
    let matrices = values.numbers.chunks_exact(rows * columns);
    let numbers = matrices.flat_map(|matrix| {
        (0..columns)
            .flat_map(move |column| (0..rows).map(move |row| matrix[row * columns + column]))
    });
    Values {
        shape,
        numbers: numbers.collect(),
    }
}

/// The matrix products over the last two axes, each through the CPU backend. A single matrix on the right serves every one on the left.
fn product(left: &Values, right: &Values) -> Vec<u16> {
    let [rows, columns] = left.shape[left.shape.len() - 2..] else {
        panic!("the left side is no matrix");
    };
    let positions = right.shape[right.shape.len() - 1];
    let backend = CpuBackend::new();
    let sides = right.numbers.chunks_exact(columns * positions);
    let mut output = Vec::new();
    for (matrix, side) in left.numbers.chunks_exact(rows * columns).zip(sides.cycle()) {
        // Each row of weights in the project's format fills whole words.
        let mut weights = Vec::new();
        for row in matrix.chunks_exact(columns) {
            weights.extend(row.iter().flat_map(|value| value.to_le_bytes()));
            weights.resize(weights.len().next_multiple_of(4), 0);
        }
        let side: Vec<f32> = side.iter().map(|value| widen(*value)).collect();
        let call = KernelCall {
            kernel: "matmul-fp16",
            inputs: &[&bytes(&side), &weights, &[]],
            parameters: &[rows as u32, columns as u32, positions as u32, 0, 0, 0],
            output_bytes: (rows * positions * 4) as u64,
            submission: 1,
        };
        let computed = pollster::block_on(backend.dispatch(call)).unwrap();
        output.extend(floats(&computed.bytes).into_iter().map(narrow));
    }
    output
}

/// The index of the second axis at which the slice begins, whose length the shape of the output gives.
fn part(from: &Values, start: usize, shape: &[usize]) -> Vec<u16> {
    let inner: usize = from.shape[2..].iter().product();
    let taken = from.numbers.chunks_exact(from.shape[1] * inner);
    let taken = taken.flat_map(|outer| &outer[start * inner..(start + shape[1]) * inner]);
    taken.copied().collect()
}

/// Puts the axes in this order.
fn reorder(from: &Values, order: [usize; 4]) -> Vec<u16> {
    let sides = order.map(|axis| from.shape[axis]);
    let count = from.numbers.len();
    let places = (0..count).map(|index| {
        let mut rest = index;
        let mut place = [0; 4];
        for axis in (0..4).rev() {
            place[order[axis]] = rest % sides[axis];
            rest /= sides[axis];
        }
        (0..4).fold(0, |sum, axis| sum * from.shape[axis] + place[axis])
    });
    places.map(|place| from.numbers[place]).collect()
}

/// Adds lines and columns of zeros around images whose channels are last.
fn pad(from: &Values, top: usize, left: usize, shape: &[usize]) -> Vec<u16> {
    let mut wide = vec![0; shape.iter().product()];
    let run = from.shape[2] * from.shape[3];
    for (line, numbers) in from.numbers.chunks_exact(run).enumerate() {
        let start = ((top + line) * shape[2] + left) * shape[3];
        wide[start..start + run].copy_from_slice(numbers);
    }
    wide
}

/// A convolution of one image whose channels are last, without zeros around it.
fn convolve(image: &Values, kernels: &Values, steps: [usize; 4], shape: &[usize]) -> Vec<u16> {
    let [down, across, apart, aside] = steps;
    let [wide, channels] = [image.shape[2], image.shape[3]];
    let [high, broad] = [kernels.shape[1], kernels.shape[2]];
    let places = (0..shape[1]).flat_map(|line| (0..shape[2]).map(move |column| (line, column)));
    let numbers = places.flat_map(|(line, column)| {
        let kernels = kernels.numbers.chunks_exact(high * broad * channels);
        kernels.map(move |kernel| {
            let mut sum = 0.0;
            for (index, weight) in kernel.iter().enumerate() {
                let (cell, channel) = (index / channels, index % channels);
                let line = line * down + cell / broad * apart;
                let column = column * across + cell % broad * aside;
                let number = image.numbers[(line * wide + column) * channels + channel];
                sum += widen(*weight) * widen(number);
            }
            narrow(sum)
        })
    });
    numbers.collect()
}

fn softmax(from: &Values) -> Vec<u16> {
    let rows = from.numbers.chunks_exact(from.shape[from.shape.len() - 1]);
    rows.flat_map(|row| {
        let row: Vec<f32> = row.iter().map(|value| widen(*value)).collect();
        let largest = row.iter().copied().fold(f32::MIN, f32::max);
        let powers: Vec<f32> = row.iter().map(|value| (value - largest).exp()).collect();
        let sum: f32 = powers.iter().sum();
        powers.into_iter().map(move |power| narrow(power / sum))
    })
    .collect()
}

unsafe extern "C" fn prepare_delegate(context: Handle, delegate: Handle, data: Handle) -> c_int {
    // SAFETY: the runtime passes on what the builder gave it, and the lists live during this call.
    unsafe {
        let own = &*data.cast::<PlugIn>();
        let functions = &own.functions;
        let mut plan = std::ptr::null();
        if own.declines {
            return 0;
        }
        assert_eq!((functions.plan)(context, &raw mut plan), 0);
        for number in List::read(plan) {
            let (mut node, mut operator) = (null_mut(), null_mut());
            assert_eq!(
                (functions.node)(context, number, &raw mut node, &raw mut operator),
                0
            );
            if ![
                PRODUCT,
                SLICE,
                MULTIPLY,
                SOFTMAX,
                CONVOLUTION,
                PAD,
                TRANSPOSE,
            ]
            .contains(&(functions.kind)(operator))
            {
                return 0;
            }
        }
        let kernel = (functions.operator)(DELEGATE, c"stand-in".as_ptr(), 1, data);
        (functions.init)(kernel, init);
        (functions.free)(kernel, free);
        (functions.prepare)(kernel, prepare);
        (functions.invoke)(kernel, invoke);
        (functions.replace)(context, kernel, plan, delegate)
    }
}

unsafe extern "C" fn init(
    data: Handle,
    context: Handle,
    parameters: *const c_char,
    _size: usize,
) -> Handle {
    // SAFETY: a delegate's kernel gets this structure in place of bytes, and every node belongs to the graph.
    unsafe {
        let functions = &(*data.cast::<PlugIn>()).functions;
        let parameters = &*parameters.cast::<Parameters>();
        let mut program = Program {
            steps: Vec::new(),
            shapes: BTreeMap::new(),
        };
        let list = |read: unsafe extern "C" fn(Handle, *mut *const c_int, *mut c_int) -> c_int,
                    node| {
            let (mut first, mut count) = (std::ptr::null(), 0);
            assert_eq!(read(node, &raw mut first, &raw mut count), 0);
            std::slice::from_raw_parts(first, count as usize).to_vec()
        };
        for number in List::read(parameters.nodes) {
            let (mut node, mut operator) = (null_mut(), null_mut());
            assert_eq!(
                (functions.node)(context, number, &raw mut node, &raw mut operator),
                0
            );
            let kind = (functions.kind)(operator);
            // The options of a product begin with whether each side is turned.
            let turned = if kind == PRODUCT {
                *(functions.options)(node).cast::<[bool; 2]>()
            } else {
                [false; 2]
            };
            // The options of a convolution are whole numbers: the padding, the steps across and down, a function, and the steps of the kernel across and down.
            let steps = if kind == CONVOLUTION {
                let given = *(functions.options)(node).cast::<[c_int; 6]>();
                [given[2], given[1], given[5], given[4]].map(|step| step as usize)
            } else {
                [0; 4]
            };
            let inputs = list(functions.inputs, node);
            let output = list(functions.outputs, node)[0];
            for number in inputs.iter().copied().chain([output]) {
                let tensor = (functions.tensor)(context, number);
                let ranks = 0..(functions.ranks)(tensor);
                let shape = ranks.map(|axis| (functions.side)(tensor, axis) as usize);
                program.shapes.insert(number, shape.collect());
            }
            program.steps.push(Step {
                kind,
                turned,
                steps,
                inputs,
                output,
            });
        }
        Box::into_raw(Box::new(program)).cast()
    }
}

unsafe extern "C" fn free(_data: Handle, _context: Handle, program: Handle) {
    // SAFETY: the runtime gives back once what `init` returned.
    drop(unsafe { Box::from_raw(program.cast::<Program>()) });
}

unsafe extern "C" fn prepare(_data: Handle, _context: Handle, _node: Handle) -> c_int {
    0
}

unsafe extern "C" fn invoke(data: Handle, context: Handle, node: Handle) -> c_int {
    // SAFETY: the runtime keeps the memory of the graph's inputs, constants, and outputs during this call, and tells the size of each.
    unsafe {
        let functions = &(*data.cast::<PlugIn>()).functions;
        let program = &*(functions.kept)(node).cast::<Program>();
        let read = |number: c_int| {
            let tensor = (functions.tensor)(context, number);
            let first = (functions.data)(tensor).cast::<u8>();
            std::slice::from_raw_parts(first, (functions.size)(tensor))
        };
        let mut known: BTreeMap<c_int, Values> = BTreeMap::new();
        for step in &program.steps {
            let value = |number: c_int| {
                known.get(&number).cloned().unwrap_or_else(|| {
                    let pairs = read(number).as_chunks::<2>().0.iter();
                    Values {
                        shape: program.shapes[&number].clone(),
                        numbers: pairs.map(|pair| u16::from_le_bytes(*pair)).collect(),
                    }
                })
            };
            let shape = program.shapes[&step.output].clone();
            let first = value(step.inputs[0]);
            let numbers = match step.kind {
                PRODUCT => {
                    let sides = [first, value(step.inputs[1])];
                    let [left, right] = [0, 1].map(|side| match step.turned[side] {
                        true => turn(&sides[side]),
                        false => sides[side].clone(),
                    });
                    product(&left, &right)
                }
                SLICE => {
                    let starts = read(step.inputs[1]).as_chunks::<4>().0;
                    part(&first, i32::from_le_bytes(starts[1]) as usize, &shape)
                }
                MULTIPLY => {
                    let by = widen(value(step.inputs[1]).numbers[0]);
                    let numbers = first.numbers.iter();
                    numbers.map(|number| narrow(widen(*number) * by)).collect()
                }
                TRANSPOSE => {
                    let order = read(step.inputs[1]).as_chunks::<4>().0;
                    let axis = |index: usize| i32::from_le_bytes(order[index]) as usize;
                    reorder(&first, [0, 1, 2, 3].map(axis))
                }
                PAD => {
                    let around = read(step.inputs[1]).as_chunks::<4>().0;
                    let [top, left] = [2, 4].map(|at| i32::from_le_bytes(around[at]) as usize);
                    pad(&first, top, left, &shape)
                }
                CONVOLUTION => convolve(&first, &value(step.inputs[1]), step.steps, &shape),
                _ => softmax(&first),
            };
            assert_eq!(numbers.len(), shape.iter().product::<usize>());
            known.insert(step.output, Values { shape, numbers });
        }
        let last = program.steps.last().unwrap().output;
        let tensor = (functions.tensor)(context, last);
        let numbers = &known[&last].numbers;
        assert_eq!((functions.size)(tensor), size_of_val(numbers.as_slice()));
        let target = (functions.data)(tensor).cast::<u16>();
        std::ptr::copy_nonoverlapping(numbers.as_ptr(), target, numbers.len());
    }
    0
}

/// Makes a delegate from options, each a name and a value.
///
/// # Safety
/// Both lists hold `count` texts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tflite_plugin_create_delegate(
    names: *const *const c_char,
    values: *const *const c_char,
    count: usize,
    _report: Option<unsafe extern "C" fn(*const c_char)>,
) -> Handle {
    // SAFETY: the caller gives as many names and values as it says, and the runtime copies the builder.
    unsafe {
        let text = |list: *const *const c_char, index| CStr::from_ptr(*list.add(index)).to_str();
        let options = (0..count).map(|index| {
            let [name, value] = [names, values].map(|list| text(list, index).unwrap());
            (name, value)
        });
        let options: BTreeMap<&str, &str> = options.collect();
        let functions = Functions::load(options["runtime"]);
        let create = functions.delegate;
        let declines = options["declines"] == "true";
        let own = Box::into_raw(Box::new(PlugIn {
            functions,
            declines,
        }));
        let delegate = create(&Builder {
            data: own.cast(),
            prepare: prepare_delegate,
            buffers: [null_mut(); 3],
            flags: 0,
        });
        let mut delegates = DELEGATES.lock().unwrap();
        delegates.insert(delegate as usize, own as usize);
        delegate
    }
}

/// Gives a delegate back.
///
/// # Safety
/// No interpreter uses the delegate any more.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tflite_plugin_destroy_delegate(delegate: Handle) {
    let own = DELEGATES.lock().unwrap().remove(&(delegate as usize));
    if let Some(own) = own {
        // SAFETY: the delegate is one that the function above made, and with its entry gone both are given back only here.
        unsafe {
            let own = Box::from_raw(own as *mut PlugIn);
            (own.functions.delegate_free)(delegate);
        }
    }
}
