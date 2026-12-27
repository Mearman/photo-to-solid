//! Runs a converted weight on stored inputs: `run_weight WEIGHT FOLDER WORKERS`.
//!
//! The folder holds each input as `NAME.f32` with its shape in `NAME.shape`, sides separated by spaces, and gets each output as `NAME.out.f32`. It prints the kernels that ran and the largest memory that the run held.

use std::path::Path;
use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::cpu::steal::StealOrder;
use compute_backend::model::StoredModels;
use core_contracts::component::{InferenceRuntime, Tensor};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::stage::StageContext;
use orchestrator::inference::GraphRuntime;
use recon_testkit::networks::TestEngine;
use solid_testkit::context::{Memory, finish};

type Failure = Box<dyn std::error::Error>;

fn main() -> Result<(), Failure> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [weight, folder, workers] = arguments.as_slice() else {
        return Err("usage: run_weight WEIGHT FOLDER WORKERS".into());
    };
    let folder = Path::new(folder);
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_none_or(|own| own != "shape") {
            continue;
        }
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let shape = std::fs::read_to_string(&path)?;
        let shape: Result<Vec<u64>, _> = shape.split_whitespace().map(str::parse).collect();
        let bytes = std::fs::read(folder.join(format!("{name}.f32")))?;
        let values = bytes.as_chunks::<4>().0.iter();
        let values = values.map(|word| f32::from_le_bytes(*word)).collect();
        let tensor = Tensor {
            shape: shape?,
            values,
        };
        inputs.push((name.into_owned(), tensor));
    }
    let context = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, 4 << 20);
    context.give_weight("weight", &std::fs::read(weight)?);
    let backend = CpuBackend::new().with_workers(workers.parse()?, StealOrder::Even);
    let engine = TestEngine::new(&[Rc::new(backend)], 16 << 20, None);
    let asked = Rc::clone(&engine.asked);
    let runtime = GraphRuntime::new(engine, Rc::new(StoredModels));
    let given: Vec<(&str, Tensor)> = inputs
        .iter()
        .map(|(name, tensor)| (name.as_str(), tensor.clone()))
        .collect();
    let outputs = finish(async {
        let lease = context.model_slot("weight")?;
        let model = runtime.load(&context, "weight", lease).await?;
        model.run(&context, &given).await
    })??;
    for (name, tensor) in outputs {
        let bytes = tensor.values.iter().flat_map(|own| own.to_le_bytes());
        std::fs::write(
            folder.join(format!("{name}.out.f32")),
            bytes.collect::<Vec<u8>>(),
        )?;
    }
    println!("{:?} {}", asked.ran.borrow(), context.most_held());
    Ok(())
}
