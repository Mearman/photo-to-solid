//! Backends for tests of neural networks, which watch what they are asked for.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::kernel::WeightPrecision;
use compute_backend::model::StoredModels;
use compute_backend::weights::{Header, Tensor, VERSION, write};
use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, BackendRank, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput,
};
use core_contracts::names::StageKind;
use core_contracts::stage::StageContext;
use orchestrator::compute::{Note, Run, Surroundings};
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::graph::{Graph, TENSOR};
use orchestrator::inference::{Engine, GraphRuntime};

use crate::Checked;
use crate::registering::{Still, TILE_BYTES};

/// The application's runtime for converted weights, on the CPU.
#[must_use]
pub fn graph_runtime() -> GraphRuntime {
    let engine = TestEngine::new(&[Rc::new(CpuBackend::new())], TILE_BYTES, None);
    GraphRuntime::new(engine, Rc::new(StoredModels))
}

/// A weight file that holds the steps of a network, given as JSON, and no tensor.
///
/// # Errors
/// Returns why the file cannot be written.
pub fn steps_alone(graph: &str) -> Checked<Vec<u8>> {
    let mut text = graph.as_bytes().to_vec();
    text.resize(text.len().next_multiple_of(4), b' ');
    let tensor = Tensor {
        name: TENSOR.to_owned(),
        precision: WeightPrecision::Fp32,
        rows: 1,
        columns: text.len() as u32 / 4,
        offset: 0,
    };
    write(&[(tensor, text.as_slice())], VERSION).map_err(|error| error.to_string())
}

/// The steps that a weight file holds, for each set of sizes that its network takes.
///
/// # Errors
/// Returns why the file holds none.
pub fn graphs(file: &[u8]) -> Checked<Vec<Graph>> {
    let length = Header::length(file).map_err(|error| error.to_string())? as usize;
    let start = file.get(..length).ok_or("the file ends in its header")?;
    let header = Header::read(start, file.len() as u64).map_err(|error| error.to_string())?;
    let own = header.tensors.iter().filter(|tensor| {
        let rest = tensor.name.strip_prefix(TENSOR);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    });
    own.map(|tensor| {
        let start = tensor.offset as usize;
        Graph::read(&file[start..start + tensor.columns as usize * 4])
    })
    .collect()
}

/// What backends were asked for.
#[derive(Debug, Default)]
pub struct Asked {
    /// The dispatches of each kernel, under the identifier of the backend and the kernel's name.
    pub ran: RefCell<BTreeMap<(String, String), u64>>,
    /// The largest single buffer of any dispatch in bytes.
    pub largest: Cell<u64>,
    /// The largest tile of weights of any dispatch in bytes.
    pub weights: Cell<u64>,
    /// Why runs left their device for the processor.
    pub left: RefCell<Vec<String>>,
}

/// A backend that notes each call before it passes it on, and grants no more than it is told to.
struct Watched {
    inner: Rc<dyn ComputeBackend>,
    granted: Option<u64>,
    asked: Rc<Asked>,
}

impl Component for Watched {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl ComputeBackend for Watched {
    fn kernels(&self) -> Vec<String> {
        self.inner.kernels()
    }

    fn device(&self) -> DeviceReport {
        self.inner.device()
    }

    fn largest_buffer(&self) -> Option<u64> {
        let own = self.inner.largest_buffer();
        match (own, self.granted) {
            (Some(own), Some(granted)) => Some(own.min(granted)),
            (own, granted) => own.or(granted),
        }
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        self.inner.footprint(call)
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        self.inner.reacquire()
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        let name = (self.info().id, call.kernel.to_owned());
        *self.asked.ran.borrow_mut().entry(name).or_default() += 1;
        let inputs = call.inputs.iter().map(|input| input.len() as u64);
        let largest = inputs.chain([call.output_bytes, self.asked.largest.get()]);
        self.asked.largest.set(largest.max().unwrap_or_default());
        let weights = call.inputs.get(1).map_or(0, |weights| weights.len() as u64);
        self.asked
            .weights
            .set(self.asked.weights.get().max(weights));
        self.inner.dispatch(call)
    }
}

/// Runs networks on watched backends.
pub struct TestEngine {
    dispatcher: Dispatcher,
    tile_bytes: Box<dyn Fn(core_contracts::ladder::MemoryTier) -> u64>,
    note: Box<dyn Fn(Note)>,
    /// What the backends were asked for.
    pub asked: Rc<Asked>,
}

impl TestEngine {
    /// An engine on these backends, all of whose kernels are enabled, with tiles of `tile_bytes` and buffers of at most `granted` bytes on each device.
    #[must_use]
    pub fn new(
        backends: &[Rc<dyn ComputeBackend>],
        tile_bytes: u64,
        granted: Option<u64>,
    ) -> Rc<Self> {
        let asked = Rc::new(Asked::default());
        let dispatcher = Dispatcher::default();
        for inner in backends {
            let watched = Watched {
                granted,
                inner: Rc::clone(inner),
                asked: Rc::clone(&asked),
            };
            dispatcher.add(Rc::new(watched), &Permission::All);
        }
        let told = Rc::clone(&asked);
        Rc::new(Self {
            dispatcher,
            tile_bytes: Box::new(move |_| tile_bytes),
            note: Box::new(move |note| {
                if let Note::OnCpu(reason) = note {
                    told.left.borrow_mut().push(reason);
                }
            }),
            asked,
        })
    }

    /// Whether every kernel ran on a backend of this rank.
    #[must_use]
    pub fn ran_only_on(&self, id: &str) -> bool {
        let ran = self.asked.ran.borrow();
        !ran.is_empty() && ran.keys().all(|(backend, _)| backend == id)
    }

    /// The rank of the first enabled backend for a kernel.
    #[must_use]
    pub fn rank(&self, kernel: &str) -> Option<BackendRank> {
        let backend = self.dispatcher.route(kernel)?;
        Some(backend.device().rank)
    }
}

impl Engine for TestEngine {
    fn run<'a>(&'a self, context: &'a dyn StageContext) -> Run<'a> {
        self.dispatcher.next_stage();
        let around = Surroundings {
            stage: StageKind::Reconstruction,
            dispatcher: &self.dispatcher,
            clock: &Still,
            report: &|_| {},
            note: self.note.as_ref(),
            throughput: 1e9,
            tile_bytes: self.tile_bytes.as_ref(),
            chunk_max: None,
        };
        Run::new(context, around)
    }
}
