//! The inference runtime and the components that run on it.

use std::cell::RefCell;
use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::model::StoredModels;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, InferenceRuntime, LoadedModel, Tensor,
    contract_version,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::model_slot::{ModelLease, SlotEvent};
use core_contracts::names::ComponentKind;
use core_contracts::stage::{StageContext, StageError};
use core_contracts::version::ContractVersion;
use orchestrator::components::{Catalogue, ComponentError, Selection};
use orchestrator::inference::GraphRuntime;
use recon_testkit::networks::TestEngine;
use solid_testkit::context::{Memory, finish};

use crate::bench::limit;

/// Another runtime, which gives the first input back whatever the graph says, and notes what it loads.
struct Echo {
    contract: ContractVersion,
    loaded: Rc<RefCell<Vec<String>>>,
}

struct Echoed(ModelLease);

impl Component for Echo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "another-runtime".to_owned(),
            contract: self.contract,
        }
    }
}

impl InferenceRuntime for Echo {
    fn load<'a>(
        &'a self,
        _: &'a dyn StageContext,
        weight: &'a str,
        lease: ModelLease,
    ) -> ComponentFuture<'a, Box<dyn LoadedModel + 'a>> {
        self.loaded.borrow_mut().push(weight.to_owned());
        let model: Box<dyn LoadedModel + 'a> = Box::new(Echoed(lease));
        Box::pin(std::future::ready(Ok(model)))
    }
}

impl LoadedModel for Echoed {
    fn lease(&self) -> &ModelLease {
        &self.0
    }

    fn run<'a>(
        &'a self,
        _: &'a dyn StageContext,
        inputs: &'a [(&'a str, Tensor)],
    ) -> ComponentFuture<'a, Vec<(String, Tensor)>> {
        let given = inputs.first().map(|(_, tensor)| tensor.clone());
        let given = given.ok_or_else(|| StageError::Artefact("no input".to_owned()));
        Box::pin(std::future::ready(
            given.map(|tensor| vec![("out".to_owned(), tensor)]),
        ))
    }
}

/// A weight file whose graph doubles eight numbers and adds one.
fn doubling() -> Vec<u8> {
    let graph = serde_json::json!({
        "inputs": [{"name": "in", "shape": [2, 4], "value": 0}],
        "outputs": [{"name": "out", "shape": [2, 4], "value": 1}],
        "steps": [{
            "op": "map", "to": 1, "shape": [2, 4],
            "source": 0, "function": "line", "low": 2.0, "high": 1.0, "rows": 2,
        }],
    });
    let mut text = graph.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let tensor = compute_backend::weights::Tensor {
        name: orchestrator::graph::TENSOR.to_owned(),
        precision: compute_backend::kernel::WeightPrecision::Fp32,
        rows: 1,
        columns: text.len() as u32 / 4,
        offset: 0,
    };
    let version = compute_backend::weights::VERSION;
    compute_backend::weights::write(&[(tensor, text.as_slice())], version).unwrap()
}

/// Surroundings in which a component may read one weight.
fn given(weight: &str, file: &[u8]) -> Memory {
    let chunk = limit("store_chunk_max", "bytes") as usize;
    let memory = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, chunk);
    memory.give_weight(weight, file);
    memory
}

pub fn graph_runtime() -> Rc<dyn InferenceRuntime> {
    let engine = TestEngine::new(&[Rc::new(CpuBackend::new())], 16 << 20, None);
    Rc::new(GraphRuntime::new(engine, Rc::new(StoredModels)))
}

/// The runtime behind a component is the one that the configuration names, and the component is the same.
pub fn swap_runtime() {
    let loaded = Rc::new(RefCell::new(Vec::new()));
    let own = contract_version(ComponentKind::InferenceRuntime);
    let echo = |contract| {
        Rc::new(Echo {
            contract,
            loaded: Rc::clone(&loaded),
        })
    };
    let mut catalogue = Catalogue::default();
    catalogue.inference_runtime(graph_runtime()).unwrap();
    catalogue.inference_runtime(echo(own)).unwrap();
    let later = ContractVersion::new(own.major + 1, 0);
    let refused = catalogue.inference_runtime(echo(later));
    assert!(matches!(refused, Err(ComponentError::Version(_))));
    let numbers: Vec<f32> = (0..8).map(|number| number as f32).collect();
    let through = |selection: &Selection| {
        let runtime = catalogue.choices(selection).inference_runtime.unwrap();
        let memory = given("numbers", &doubling());
        let outputs = finish(async {
            let lease = memory.model_slot("numbers")?;
            let model = runtime.load(&memory, "numbers", lease).await?;
            let shape = vec![2, 4];
            let values = numbers.clone();
            model
                .run(&memory, &[("in", Tensor { shape, values })])
                .await
        });
        let outputs = outputs.unwrap().unwrap();
        let events = ["numbers"; 2].map(str::to_owned);
        let [one, two] = events;
        assert_eq!(
            memory.loads(),
            [SlotEvent::Loaded(one), SlotEvent::Released(two)]
        );
        assert_eq!(outputs[0].0, "out");
        outputs[0].1.values.clone()
    };
    let doubled: Vec<f32> = numbers.iter().map(|number| number * 2.0 + 1.0).collect();
    assert_eq!(through(&Selection::default()), doubled);
    assert!(loaded.borrow().is_empty());
    let other = [(
        ComponentKind::InferenceRuntime,
        "another-runtime".to_owned(),
    )];
    assert_eq!(through(&other.into()), numbers);
    assert_eq!(*loaded.borrow(), ["numbers"]);
}
