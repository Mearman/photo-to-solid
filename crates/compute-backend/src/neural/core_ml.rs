//! The Core ML path. It writes each graph as a small ML program, lets the system compile it, and asks the compute plan which device each operation prefers.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;

use block2::RcBlock;
use core_contracts::component::{BackendError, BackendRank, DeviceReport};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread as _, ClassType as _, Message as _};
use objc2_core_ml::{
    MLAllComputeDevices, MLComputeDeviceProtocol, MLComputePlan, MLComputeUnits,
    MLDictionaryFeatureProvider, MLFeatureProvider as _, MLGPUComputeDevice, MLModel,
    MLModelConfiguration, MLMultiArray, MLMultiArrayDataType, MLNeuralEngineComputeDevice,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

use super::{Graph, NeuralBackend, Node, Runtime, count};
use crate::meter::Meter;

/// The identifier of this backend.
pub const CORE_ML: &str = "core-ml";
/// The names of the devices, as the reports give them.
pub const NEURAL_ENGINE: &str = "Neural Engine";
const GPU: &str = "GPU";
const CPU: &str = "CPU";

/// The operator set of the ML program, that of macOS 14 and iOS 17, and the model format that goes with it.
const OPERATORS: &str = "CoreML7";
const FORMAT: u64 = 8;

/// A message of the protocol buffer format in which Core ML reads a model.
#[derive(Clone, Default)]
struct Wire(Vec<u8>);

impl Wire {
    fn number(mut self, field: u64, value: u64) -> Self {
        self.varint(field << 3);
        self.varint(value);
        self
    }

    fn bytes(mut self, field: u64, bytes: &[u8]) -> Self {
        self.varint(field << 3 | 2);
        self.varint(bytes.len() as u64);
        self.0.extend_from_slice(bytes);
        self
    }

    fn text(self, field: u64, text: &str) -> Self {
        self.bytes(field, text.as_bytes())
    }

    fn message(self, field: u64, message: &Self) -> Self {
        self.bytes(field, &message.0)
    }

    /// An entry of a map from texts to messages.
    fn entry(self, field: u64, key: &str, value: &Self) -> Self {
        self.message(field, &Self::default().text(1, key).message(2, value))
    }

    /// Several numbers in one field.
    fn packed(self, field: u64, values: &[u64]) -> Self {
        let mut packed = Self::default();
        for value in values {
            packed.varint(*value);
        }
        self.bytes(field, &packed.0)
    }

    fn varint(&mut self, mut value: u64) {
        while value > 0x7f {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }
}

/// The element types of ML programs that are used here.
#[derive(Clone, Copy)]
enum Element {
    Bool = 1,
    Text = 2,
    Half = 10,
    Integer = 23,
}

fn array_type(element: Element, shape: &[u64]) -> Wire {
    let mut tensor = Wire::default()
        .number(1, element as u64)
        .number(2, shape.len() as u64);
    for side in shape {
        let constant = Wire::default().number(1, *side);
        tensor = tensor.message(3, &Wire::default().message(1, &constant));
    }
    Wire::default().message(1, &tensor)
}

fn named(name: &str, kind: &Wire) -> Wire {
    Wire::default().text(1, name).message(2, kind)
}

/// A value of a type, whose content is the field of `TensorValue` that `field` numbers.
fn value(kind: &Wire, field: u64, content: &Wire) -> Wire {
    let tensor = Wire::default().message(field, content);
    let immediate = Wire::default().message(1, &tensor);
    Wire::default().message(2, kind).message(3, &immediate)
}

fn text(content: &str) -> Wire {
    let list = Wire::default().text(1, content);
    value(&array_type(Element::Text, &[]), 4, &list)
}

fn switch(on: bool) -> Wire {
    let list = Wire::default().packed(1, &[u64::from(on)]);
    value(&array_type(Element::Bool, &[]), 3, &list)
}

fn integers(shape: &[u64], values: &[i64]) -> Wire {
    let values: Vec<_> = values.iter().map(|value| *value as u64).collect();
    let list = Wire::default().packed(1, &values);
    value(&array_type(Element::Integer, shape), 2, &list)
}

fn half(number: f32) -> Wire {
    let list = Wire::default().bytes(1, &crate::half::narrow(number).to_le_bytes());
    value(&array_type(Element::Half, &[]), 7, &list)
}

/// The name of a node in the program.
fn name(index: usize, last: usize) -> String {
    match index {
        0 => "weights".to_owned(),
        1 => "activations".to_owned(),
        _ if index == last => "result".to_owned(),
        _ => format!("n{index}"),
    }
}

/// The arguments of an operation with the names of its parameters.
type Arguments = Vec<(&'static str, Wire)>;

/// Writes the graph as a model.
fn write(graph: &Graph) -> Vec<u8> {
    let last = graph.0.len() - 1;
    let mut block = Wire::default().text(2, &name(last, last));
    let mut function = Wire::default();
    let mut description = Wire::default();
    // An argument is the name of another node or a value.
    let of = |index: usize| {
        let binding = Wire::default().text(1, &name(index, last));
        Wire::default().message(1, &binding)
    };
    let mut constants = 0;
    for (index, (node, shape)) in graph.0.iter().enumerate() {
        let own = name(index, last);
        let feature = || {
            let mut array = Wire::default();
            array = array.packed(1, shape);
            // 65552 stands for FP16.
            array = array.number(2, 65_552);
            let kind = Wire::default().message(5, &array);
            Wire::default().text(1, &own).message(3, &kind)
        };
        if index == last {
            description = description.message(10, &feature());
        }
        let (kind, sources, values): (&str, Arguments, Arguments) = match node {
            Node::Weights | Node::Activations => {
                function = function.message(1, &named(&own, &array_type(Element::Half, shape)));
                description = description.message(1, &feature());
                continue;
            }
            Node::Product { sides, turned } => (
                "matmul",
                vec![("x", of(sides[0])), ("y", of(sides[1]))],
                vec![
                    ("transpose_x", switch(turned[0])),
                    ("transpose_y", switch(turned[1])),
                ],
            ),
            Node::Part { of: source, index } => {
                let index = *index as i64;
                let sides = graph.0[*source].1.iter().map(|side| *side as i64);
                let mut end: Vec<_> = sides.collect();
                end[1] = index + 1;
                (
                    "slice_by_index",
                    vec![("x", of(*source))],
                    vec![
                        ("begin", integers(&[4], &[0, index, 0, 0])),
                        ("end", integers(&[4], &end)),
                    ],
                )
            }
            Node::Scale { of: source, by } => {
                ("mul", vec![("x", of(*source))], vec![("y", half(*by))])
            }
            Node::Softmax { of: source } => (
                "softmax",
                vec![("x", of(*source))],
                vec![("axis", integers(&[], &[shape.len() as i64 - 1]))],
            ),
            Node::Convolution(slide) => {
                let pair = |sides: [u64; 2]| integers(&[2], &sides.map(|side| side as i64));
                let [[top, left], [bottom, right]] = [slide.before, slide.after];
                let around = [top, bottom, left, right].map(|side| side as i64);
                (
                    "conv",
                    vec![("x", of(1)), ("weight", of(0))],
                    vec![
                        ("strides", pair(slide.strides)),
                        ("pad_type", text("custom")),
                        ("pad", integers(&[4], &around)),
                        ("dilations", pair(slide.dilations)),
                        ("groups", integers(&[], &[1])),
                    ],
                )
            }
        };
        let mut operation = Wire::default().text(1, kind);
        for (parameter, source) in &sources {
            operation = operation.entry(2, parameter, source);
        }
        for (parameter, given) in &values {
            // The type of a value is its second field, which a constant repeats as the type of its output.
            let constant = format!("c{constants}");
            constants += 1;
            let kind = match (node, *parameter) {
                (Node::Product { .. }, _) => array_type(Element::Bool, &[]),
                (Node::Part { .. }, _) => array_type(Element::Integer, &[4]),
                (Node::Scale { .. }, _) => array_type(Element::Half, &[]),
                (Node::Convolution(_), "pad") => array_type(Element::Integer, &[4]),
                (Node::Convolution(_), "pad_type") => array_type(Element::Text, &[]),
                (Node::Convolution(_), "strides" | "dilations") => {
                    array_type(Element::Integer, &[2])
                }
                _ => array_type(Element::Integer, &[]),
            };
            let made = Wire::default()
                .text(1, "const")
                .message(3, &named(&constant, &kind))
                .entry(5, "name", &text(&constant))
                .entry(5, "val", given);
            block = block.message(3, &made);
            let binding = Wire::default().text(1, &constant);
            let argument = Wire::default().message(1, &binding);
            operation = operation.entry(2, parameter, &argument);
        }
        operation = operation
            .message(3, &named(&own, &array_type(Element::Half, shape)))
            .entry(5, "name", &text(&own));
        block = block.message(3, &operation);
    }
    let function = function.text(2, OPERATORS).entry(3, OPERATORS, &block);
    let program = Wire::default().number(1, 1).entry(2, "main", &function);
    Wire::default()
        .number(1, FORMAT)
        .message(2, &description)
        .message(502, &program)
        .0
}

struct Compiled {
    model: Retained<MLModel>,
    device: String,
    /// The folder that the system compiled the model into, which is removed with it.
    folder: PathBuf,
}

impl Drop for Compiled {
    fn drop(&mut self) {
        // A folder that the system still holds stays in the temporary directory, which the system clears.
        drop(std::fs::remove_dir_all(&self.folder));
    }
}

/// The open Core ML interface.
pub struct CoreMlRuntime {
    /// The accelerator, or the processor where the host has none.
    device: &'static str,
    compiled: RefCell<BTreeMap<Vec<u8>, Compiled>>,
}

fn failed(call: &str) -> impl Fn(Retained<NSError>) -> BackendError {
    let call = call.to_owned();
    move |error| BackendError::Opaque(format!("{call}: {error}"))
}

/// The name of a device of the compute plan.
fn device_name(device: &ProtocolObject<dyn MLComputeDeviceProtocol>) -> &'static str {
    let device: &AnyObject = device.as_ref();
    if device.class().name() == MLNeuralEngineComputeDevice::class().name() {
        NEURAL_ENGINE
    } else if device.class().name() == MLGPUComputeDevice::class().name() {
        GPU
    } else {
        CPU
    }
}

impl CoreMlRuntime {
    /// Opens the interface and looks for a Neural Engine among the system's compute devices.
    ///
    /// # Errors
    /// Returns [`BackendError::Unavailable`] if the system lists no compute device at all.
    #[allow(unsafe_code)]
    pub fn open() -> Result<Self, BackendError> {
        // SAFETY: the call takes nothing and returns a list that is retained.
        let devices = unsafe { MLAllComputeDevices() };
        if devices.is_empty() {
            let reason = "MLAllComputeDevices returned no device".to_owned();
            return Err(BackendError::Unavailable(reason));
        }
        let engine = devices
            .iter()
            .any(|device| device_name(&device) == NEURAL_ENGINE);
        Ok(Self {
            device: if engine { NEURAL_ENGINE } else { CPU },
            compiled: RefCell::default(),
        })
    }

    #[allow(unsafe_code, deprecated)]
    fn compile(&self, text: &[u8]) -> Result<Compiled, BackendError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let refused = |error: &dyn std::fmt::Display| BackendError::Pipeline(error.to_string());
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = format!("photo-to-solid-{}-{number}.mlmodel", std::process::id());
        let file = std::env::temp_dir().join(file);
        std::fs::write(&file, text).map_err(|error| refused(&error))?;
        let source = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
        // SAFETY: the file is complete and stays until the call returns.
        let folder = unsafe { MLModel::compileModelAtURL_error(&source) };
        drop(std::fs::remove_file(&file));
        let folder = folder.map_err(|error| refused(&error))?;
        // SAFETY: a new configuration has no other user.
        let configuration = unsafe { MLModelConfiguration::new() };
        // The GPU stays free for the backends that come after this one (`A-056`).
        let units = MLComputeUnits::CPUAndNeuralEngine;
        // SAFETY: as above.
        unsafe { configuration.setComputeUnits(units) };
        // SAFETY: the folder holds what the system has just compiled.
        let model =
            unsafe { MLModel::modelWithContentsOfURL_configuration_error(&folder, &configuration) };
        let model = model.map_err(|error| refused(&error))?;
        let device = self.planned(&folder, &configuration)?;
        let path = folder.path().map(|path| PathBuf::from(path.to_string()));
        Ok(Compiled {
            model,
            device,
            folder: path.unwrap_or_default(),
        })
    }

    /// The devices that the compute plan prefers for the operations, with the operations of each.
    #[allow(unsafe_code)]
    fn planned(
        &self,
        folder: &NSURL,
        configuration: &MLModelConfiguration,
    ) -> Result<String, BackendError> {
        let (sender, plans) = channel();
        let handler = RcBlock::new(move |plan: *mut MLComputePlan, error: *mut NSError| {
            // SAFETY: the system passes a valid object or null for each.
            let (plan, error) = unsafe { (Retained::retain(plan), error.as_ref()) };
            let result = plan.ok_or_else(|| error.map(ToString::to_string).unwrap_or_default());
            drop(sender.send(result));
        });
        // SAFETY: the system keeps the block for as long as it needs it, and calls it once.
        unsafe {
            MLComputePlan::loadContentsOfURL_configuration_completionHandler(
                folder,
                configuration,
                &handler,
            );
        }
        let plan = plans.recv().map_err(|error| error.to_string());
        let plan = plan.and_then(|plan| plan);
        let plan = plan.map_err(|error| BackendError::Opaque(format!("MLComputePlan: {error}")))?;
        let mut used: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        // SAFETY: the plan and every part of it are retained while they are read.
        unsafe {
            let function = plan.modelStructure().program().and_then(|program| {
                program
                    .functions()
                    .objectForKey(&NSString::from_str("main"))
            });
            let missing = || BackendError::Opaque("the compute plan has no program".to_owned());
            for operation in function.ok_or_else(missing)?.block().operations() {
                // A constant is no work, and the plan names no device for it.
                if let Some(usage) = plan.computeDeviceUsageForMLProgramOperation(&operation) {
                    let device = device_name(&usage.preferredComputeDevice());
                    let name = operation.operatorName().to_string();
                    used.entry(device).or_default().push(name);
                }
            }
        }
        let used = used.into_iter();
        let used: Vec<_> = used
            .map(|(device, names)| format!("{device}: {}", names.join(" ")))
            .collect();
        Ok(used.join("; "))
    }
}

#[allow(unsafe_code)]
fn multi_array(shape: &[u64], values: &mut [u16]) -> Result<Retained<MLMultiArray>, BackendError> {
    let numbers = |sides: &[u64]| {
        let sides: Vec<_> = sides.iter().map(|side| NSNumber::new_u64(*side)).collect();
        NSArray::from_retained_slice(&sides)
    };
    let steps: Vec<u64> = (1..=shape.len())
        .map(|axis| shape[axis..].iter().product())
        .collect();
    // SAFETY: the values have the size that the shape gives and outlive the prediction, the only use of the array.
    let array = unsafe {
        MLMultiArray::initWithDataPointer_shape_dataType_strides_deallocator_error(
            MLMultiArray::alloc(),
            NonNull::from(values).cast::<c_void>(),
            &numbers(shape),
            MLMultiArrayDataType::Float16,
            &numbers(&steps),
            None,
        )
    };
    array.map_err(failed("MLMultiArray"))
}

/// Copies an array whose rows the system may have padded.
#[allow(unsafe_code, deprecated)]
fn read(array: &MLMultiArray, shape: &[u64]) -> Result<Vec<u16>, BackendError> {
    // SAFETY: the array is finished, and nothing writes to it any more.
    let (kind, strides, data) = unsafe { (array.dataType(), array.strides(), array.dataPointer()) };
    if kind != MLMultiArrayDataType::Float16 || strides.len() != shape.len() {
        return Err(BackendError::Opaque(
            "the output has another type".to_owned(),
        ));
    }
    let strides: Vec<_> = strides.iter().map(|stride| stride.as_usize()).collect();
    let mut values = Vec::with_capacity(count(shape));
    let mut place = vec![0u64; shape.len()];
    for _ in 0..count(shape) {
        let at: usize = place
            .iter()
            .zip(&strides)
            .map(|(index, stride)| *index as usize * stride)
            .sum();
        // SAFETY: every index is below its side, so the element lies in the array.
        values.push(unsafe { data.cast::<u16>().add(at).read() });
        for (index, side) in place.iter_mut().zip(shape).rev() {
            *index += 1;
            if *index < *side {
                break;
            }
            *index = 0;
        }
    }
    Ok(values)
}

impl Runtime for CoreMlRuntime {
    fn report(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::Neural,
            device: self.device.to_owned(),
            // Core ML changes only with the operating system, whose version the key of a measurement holds.
            version: Some("part of the system".to_owned()),
            software: self.device == CPU,
        }
    }

    #[allow(unsafe_code)]
    fn infer(
        &self,
        graph: &Graph,
        inputs: [&mut [u16]; 2],
    ) -> Result<(Vec<u16>, String), BackendError> {
        objc2::rc::autoreleasepool(|_| {
            let text = write(graph);
            if !self.compiled.borrow().contains_key(&text) {
                let compiled = self.compile(&text)?;
                self.compiled.borrow_mut().insert(text.clone(), compiled);
            }
            let compiled = self.compiled.borrow();
            let compiled = &compiled[&text];
            let [weights, activations] = inputs;
            let weights = multi_array(&graph.0[0].1, weights)?;
            let activations = multi_array(&graph.0[1].1, activations)?;
            let names = ["weights", "activations"].map(NSString::from_str);
            let arrays: [Retained<AnyObject>; 2] = [
                weights.retain().into_super().into_super(),
                activations.retain().into_super().into_super(),
            ];
            let features = NSDictionary::from_retained_objects(&[&*names[0], &*names[1]], &arrays);
            // SAFETY: each key is a string and each object an array, which the provider accepts.
            let features = unsafe {
                MLDictionaryFeatureProvider::initWithDictionary_error(
                    MLDictionaryFeatureProvider::alloc(),
                    &features,
                )
            };
            let features = features.map_err(failed("MLDictionaryFeatureProvider"))?;
            // SAFETY: the model is loaded, and the arrays outlive the call.
            let outputs = unsafe {
                compiled
                    .model
                    .predictionFromFeatures_error(ProtocolObject::from_ref(&*features))
            };
            let outputs = outputs.map_err(failed("predictionFromFeatures"))?;
            // SAFETY: the outputs are retained while they are read.
            let output = unsafe {
                outputs
                    .featureValueForName(&NSString::from_str("result"))
                    .and_then(|value| value.multiArrayValue())
            };
            let output =
                output.ok_or_else(|| BackendError::Opaque("there is no output".to_owned()))?;
            Ok((read(&output, graph.output())?, compiled.device.clone()))
        })
    }
}

/// Opens the Core ML path.
///
/// # Errors
/// As for [`CoreMlRuntime::open`].
pub fn backend(meter: Meter) -> Result<NeuralBackend<CoreMlRuntime>, BackendError> {
    NeuralBackend::new(CORE_ML, CoreMlRuntime::open, meter)
}
