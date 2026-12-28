//! The synthetic networks of `tests/fixtures/weights/signatures/`, run through the application's own runtime and adapters. `scripts/weight_signatures.py --write` makes them, and gives for each what the published graph's own runtime computes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use core_contracts::component::{
    ComputeBackend, InferenceRuntime, ReconstructionModel as _, Segmenter, SegmenterImage, Tensor,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::ElementType;
use core_contracts::schema::{ArrayRef, Click, ImagePoint};
use core_contracts::stage::{ReconstructedShape, StageContext as _, StageError};
use measured_recon::silhouette::Mask;
use orchestrator::adapters::{ClickModel, MaskingModel, TripoModel, TripoSizes};
use orchestrator::graph::Graph;
use orchestrator::inference::GraphRuntime;
use recon_testkit::compute_backend::model::StoredModels;
use recon_testkit::models::Stored;
use recon_testkit::networks::TestEngine;
use serde_json::Value;
use solid_testkit::context::Memory;

/// The side of the synthetic images, and that of the masks that a click gives.
const SIDE: usize = 64;
const MASKS: usize = 16;
/// The sizes of the synthetic networks of `TripoSR`.
/// The samples of the stored field along each axis.
const STEPS: usize = 6;
const TRIPO: TripoSizes = TripoSizes {
    side: SIDE,
    plane: [4, 8, 8],
    places: 216,
    steps: Some(STEPS),
};
/// The density at the surface that `TripoSR` was trained with.
const DENSITY: f32 = 25.0;

/// One converted form of a weight.
#[derive(Clone, Debug)]
pub struct Form {
    /// The precision as its files name it.
    pub precision: String,
    /// The files in the order in which the component loads them, each by its identifier.
    pub files: Vec<(String, Vec<u8>)>,
}

/// One entry of the component table.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The name of the weight.
    pub name: String,
    /// Its forms, the published precision first.
    pub forms: Vec<Form>,
    /// Why there is no synthetic network.
    pub blocked: Option<String>,
    folder: PathBuf,
}

/// The parts of a weight in the order in which they load.
const PARTS: [&str; 5] = ["model", "encoder", "triplane", "decoder", "flow"];

/// Every entry of the component table.
pub fn table() -> Vec<Entry> {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/weights/signatures");
    let listed = std::fs::read_dir(&root).unwrap();
    let mut names: Vec<String> = listed
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".json").map(str::to_owned)
        })
        .collect();
    names.sort_unstable();
    names.into_iter().map(|name| entry(&root, name)).collect()
}

fn entry(root: &Path, name: String) -> Entry {
    let record = std::fs::read(root.join(format!("{name}.json"))).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    let blocked = record["blocked"].as_str().map(str::to_owned);
    let folder = root.join(&name);
    let mut forms = Vec::new();
    for precision in ["int4", "int8", "fp16"] {
        let files = PARTS.iter().filter_map(|part| {
            let path = folder.join(format!("{name}-{part}-{precision}.p2sw"));
            let content = std::fs::read(path).ok()?;
            Some((format!("{name}/{part}@{precision}"), content))
        });
        let files: Vec<_> = files.collect();
        if !files.is_empty() {
            forms.push(Form {
                precision: precision.to_owned(),
                files,
            });
        }
    }
    assert_eq!(forms.is_empty(), blocked.is_some(), "{name}");
    Entry {
        name,
        forms,
        blocked,
        folder,
    }
}

/// The steps of a converted file for the first size of its inputs.
pub fn steps(file: &[u8]) -> Graph {
    let length = u32::from_le_bytes(*file[8..].first_chunk().unwrap()) as usize;
    let tensors: Value = serde_json::from_slice(&file[12..12 + length]).unwrap();
    let place = |key: &str| tensors[0][key].as_u64().unwrap() as usize;
    assert_eq!(tensors[0]["name"], "graph");
    let start = place("offset");
    Graph::read(&file[start..start + place("columns") * 4]).unwrap()
}

/// The tolerance of a precision, as a share of the reference's root mean square.
pub fn tolerance(precision: &str) -> f64 {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/parity_tolerances.json");
    let all: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let key = precision.to_uppercase();
    all["tensor_outputs"]["values"][key]["value"]
        .as_f64()
        .unwrap()
}

fn mean_square(numbers: impl Iterator<Item = f64>) -> f64 {
    let (sum, count) = numbers.fold((0.0, 0.0), |(sum, count), own| {
        (own.mul_add(own, sum), count + 1.0)
    });
    f64::sqrt(sum / count)
}

/// The root-mean-square difference as a share of the reference's root mean square.
pub fn deviation(own: &[f32], reference: &[f32]) -> f64 {
    assert_eq!(own.len(), reference.len());
    let pairs = own.iter().zip(reference);
    let apart = mean_square(pairs.map(|(one, two)| f64::from(one - two)));
    apart / mean_square(reference.iter().map(|own| f64::from(*own)))
}

/// The runtime of the application on these backends, with tiles of `tile_bytes`.
pub fn runtime(
    backends: &[Rc<dyn ComputeBackend>],
    tile_bytes: u64,
    granted: Option<u64>,
) -> (Rc<TestEngine>, Rc<dyn InferenceRuntime>) {
    let engine = TestEngine::new(backends, tile_bytes, granted);
    let runtime = GraphRuntime::new(Rc::clone(&engine) as Rc<_>, Rc::new(StoredModels));
    (engine, Rc::new(runtime))
}

/// A stage's surroundings on a backend.
pub fn surroundings(backend: &str) -> Memory {
    Memory::new(MemoryTier::Balanced, QualityTier::Balanced, 1 << 20).on(backend)
}

type Named = BTreeMap<String, Vec<f32>>;

/// The names of what a network takes, in order.
fn takes(graph: &Graph) -> Vec<String> {
    let mut names: Vec<String> = graph.inputs.iter().map(|port| port.name.clone()).collect();
    names.sort_unstable();
    names
}

fn computed(
    memory: &Memory,
    weight: &str,
    file: &[u8],
    runtime: &dyn InferenceRuntime,
    inputs: &[(String, Tensor)],
) -> Result<Vec<(String, Tensor)>, StageError> {
    memory.give_weight(weight, file);
    let inputs = inputs
        .iter()
        .map(|(name, own)| (name.as_str(), own.clone()));
    let inputs: Vec<_> = inputs.collect();
    pollster::block_on(async {
        let lease = memory.model_slot(weight)?;
        let model = runtime.load(memory, weight, lease).await?;
        model.run(memory, &inputs).await
    })
}

impl Entry {
    fn numbers(&self, file: &str) -> Vec<f32> {
        let bytes = std::fs::read(self.folder.join(file)).unwrap();
        let words = bytes.as_chunks::<4>().0.iter();
        words.map(|word| f32::from_le_bytes(*word)).collect()
    }

    /// The stored inputs or outputs, under the end of their files' names, of the published graph that takes exactly `inputs`.
    fn stored(&self, inputs: &[String], end: &str) -> Named {
        let listed = std::fs::read_dir(&self.folder).unwrap();
        let names: Vec<String> = listed
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let ports = |graph: &str, end: &str| -> BTreeMap<String, String> {
            let start = format!("{graph}.");
            let own = names.iter().filter_map(|name| {
                let port = name.strip_prefix(&start)?.strip_suffix(end)?;
                Some((port.to_owned(), name.clone()))
            });
            own.collect()
        };
        let mut graphs = names.iter().filter_map(|name| name.strip_suffix(".onnx"));
        let graph = graphs.find(|graph| ports(graph, ".in.f32").keys().eq(inputs));
        let graph = graph.unwrap_or_else(|| panic!("{}: no graph takes {inputs:?}", self.name));
        let files = ports(graph, end).into_iter();
        files
            .map(|(port, file)| (port, self.numbers(&file)))
            .collect()
    }

    /// What a network takes of the stored inputs, by the ports of its converted file.
    fn inputs(&self, graph: &Graph) -> Vec<(String, Tensor)> {
        let given = self.stored(&takes(graph), ".in.f32");
        let ports = graph.inputs.iter().map(|port| {
            let (shape, values) = (port.shape.clone(), given[&port.name].clone());
            (port.name.clone(), Tensor { shape, values })
        });
        ports.collect()
    }

    /// Runs one network on its stored inputs, within a budget of working memory where one is given.
    ///
    /// # Errors
    /// Returns what ended the run.
    pub fn within(
        &self,
        weight: &str,
        file: &[u8],
        runtime: &dyn InferenceRuntime,
        budget: Option<u64>,
    ) -> Result<Vec<(String, Tensor)>, StageError> {
        let memory = surroundings("cpu");
        memory.budget.set(budget);
        computed(&memory, weight, file, runtime, &self.inputs(&steps(file)))
    }

    /// Runs one network on its stored inputs on a backend.
    pub fn alone(&self, weight: &str, file: &[u8], runtime: &dyn InferenceRuntime, backend: &str) {
        let inputs = self.inputs(&steps(file));
        let ended = computed(&surroundings(backend), weight, file, runtime, &inputs);
        ended.unwrap_or_else(|error| panic!("{weight}: {error}"));
    }

    /// Loads one network and runs it on nothing.
    pub fn loaded(&self, weight: &str, file: &[u8], runtime: &dyn InferenceRuntime) {
        let _inputs = self.inputs(&steps(file));
        let memory = surroundings("cpu");
        memory.give_weight(weight, file);
        let lease = memory.model_slot(weight).unwrap();
        let loaded = pollster::block_on(runtime.load(&memory, weight, lease));
        assert!(loaded.is_ok(), "{weight}");
    }

    /// What the first network of a form gives for the stored image, or for one that is turned over.
    pub fn seen(&self, form: &Form, runtime: &dyn InferenceRuntime, over: bool) -> Vec<f32> {
        let (weight, file) = &form.files[0];
        let mut inputs = self.inputs(&steps(file));
        if over {
            inputs[0].1.values.reverse();
        }
        let ended = computed(&surroundings("cpu"), weight, file, runtime, &inputs);
        ended.unwrap().remove(0).1.values
    }

    /// The shape of the field that the adapter samples at a quality tier.
    pub fn grid(
        &self,
        form: &Form,
        runtime: &Rc<dyn InferenceRuntime>,
        quality: QualityTier,
    ) -> Vec<u64> {
        let mut stored = self.shown();
        stored.memory = Memory::new(MemoryTier::Balanced, quality, 1 << 20);
        let own = self.shown();
        // The same photograph, in surroundings with another tier.
        for (image, pixels) in own.memory.pixels.borrow().iter() {
            let pixels = own.memory.bytes(*pixels).unwrap();
            let pixels = stored.memory.put(&pixels).unwrap();
            stored.memory.pixels.borrow_mut().insert(*image, pixels);
        }
        let raw = own.memory.load(own.views.images[0]).unwrap();
        stored.views.images = vec![stored.memory.store(&raw).unwrap()];
        let mask = own.memory.load(own.views.masks[0]).unwrap();
        stored
            .memory
            .put(&own.memory.bytes(mask.coverage.address).unwrap())
            .unwrap();
        stored.views.masks = vec![stored.memory.store(&mask).unwrap()];
        for (weight, file) in &form.files {
            stored.memory.give_weight(weight, file);
        }
        let sizes = TripoSizes {
            steps: None,
            ..TRIPO
        };
        let model = TripoModel::new(Rc::clone(runtime)).at(sizes);
        let output = pollster::block_on(model.reconstruct(&stored.memory, &stored.views, 7));
        let ReconstructedShape::Occupancy(field) = output.unwrap().shape else {
            panic!("{} gave no field", self.name);
        };
        stored.memory.load(field).unwrap().occupancies.shape
    }

    /// The stored image with its mask, as a stage gets them.
    fn shown(&self) -> Stored {
        let pixels = std::fs::read(self.folder.join("image.u8")).unwrap();
        let inside = std::fs::read(self.folder.join("mask.u8")).unwrap();
        let shown = Mask {
            width: SIDE,
            height: SIDE,
            inside: inside.iter().map(|own| *own > 0).collect(),
        };
        Stored::new([SIDE; 2], &[pixels], &[shown], None).unwrap()
    }

    /// Runs every network of a form on its stored inputs, and returns the bytes of all outputs with how far the farthest one is from the stored one.
    pub fn run(
        &self,
        form: &Form,
        runtime: &dyn InferenceRuntime,
        backend: &str,
    ) -> (Vec<u8>, f64) {
        let mut bytes = Vec::new();
        let mut farthest = 0.0_f64;
        for (weight, file) in &form.files {
            let graph = steps(file);
            let outputs = computed(
                &surroundings(backend),
                weight,
                file,
                runtime,
                &self.inputs(&graph),
            );
            let outputs = outputs.unwrap_or_else(|error| panic!("{weight}: {error}"));
            let expected = self.stored(&takes(&graph), ".out.f32");
            assert_eq!(outputs.len(), expected.len(), "{weight}");
            for (name, tensor) in outputs {
                let far = deviation(&tensor.values, &expected[&name]);
                farthest = if far.is_nan() {
                    f64::INFINITY
                } else {
                    farthest.max(far)
                };
                bytes.extend(tensor.values.iter().flat_map(|own| own.to_le_bytes()));
            }
        }
        (bytes, farthest)
    }

    /// Runs a form through the adapter of its component on the entry's image, and fails where the artefact is not what the stored outputs give.
    pub fn adapted(
        &self,
        form: &Form,
        runtime: &Rc<dyn InferenceRuntime>,
        backend: &str,
    ) -> Memory {
        let pixels = std::fs::read(self.folder.join("image.u8")).unwrap();
        let mut stored = self.shown();
        stored.memory = stored.memory.on(backend);
        for (weight, file) in &form.files {
            stored.memory.give_weight(weight, file);
        }
        let bound = tolerance(&form.precision);
        if self.name == "triposr" {
            self.field(&stored, runtime, bound);
        } else {
            self.mask(&stored, &pixels, runtime, bound);
        }
        stored.memory
    }

    fn field(&self, stored: &Stored, runtime: &Rc<dyn InferenceRuntime>, bound: f64) {
        let model = TripoModel::new(Rc::clone(runtime)).at(TRIPO);
        let output = pollster::block_on(model.reconstruct(&stored.memory, &stored.views, 7));
        let output = output.unwrap_or_else(|error| panic!("{}: {error}", self.name));
        let ReconstructedShape::Occupancy(field) = output.shape else {
            panic!("{} gave no field", self.name);
        };
        let field = stored.memory.load(field).unwrap();
        assert_eq!(field.occupancies.shape, [STEPS as u64; 3]);
        assert_eq!(field.occupancies.element, ElementType::F32);
        let bytes = stored.memory.bytes(field.occupancies.address).unwrap();
        let words = bytes.as_chunks::<4>().0.iter();
        let own: Vec<f32> = words.map(|word| f32::from_le_bytes(*word)).collect();
        let density = self.numbers("decoder.density.out.f32");
        let expected: Vec<f32> = density.iter().map(|own| own / (own + DENSITY)).collect();
        let far = deviation(&own, &expected);
        assert!(far <= bound, "{}: the field is {far:.1e} away", self.name);
    }

    fn mask(&self, stored: &Stored, pixels: &[u8], runtime: &Rc<dyn InferenceRuntime>, bound: f64) {
        let runtime = Rc::clone(runtime);
        let raw = stored.memory.load(stored.views.images[0]).unwrap();
        // What the map of the published network is worth in the pixels of the image, and the number above which a pixel is inside.
        let (segmenter, map, middle): (Box<dyn Segmenter>, Vec<f32>, f32) = match &*self.name {
            "ormbg" => (
                Box::new(MaskingModel::ormbg(runtime).at(SIDE)),
                self.numbers("model_int8.alphas.out.f32"),
                0.5,
            ),
            "birefnet-lite" => (
                Box::new(MaskingModel::birefnet_lite(runtime).at(SIDE)),
                self.numbers("model_fp16.output_image.out.f32"),
                0.5,
            ),
            name => {
                let form = name.strip_prefix("sam2.1-tiny-").unwrap();
                let graph = format!("prompt_encoder_mask_decoder_{form}");
                let scores = self.numbers(&format!("{graph}.iou_scores.out.f32"));
                let best =
                    (0..scores.len()).max_by(|one, two| scores[*one].total_cmp(&scores[*two]));
                let masks = self.numbers(&format!("{graph}.pred_masks.out.f32"));
                let (masks, _) = masks.as_chunks::<{ MASKS * MASKS }>();
                let mask = masks.get(best.unwrap());
                let model = ClickModel::new(runtime).at(SIDE, MASKS);
                (Box::new(model), enlarged(mask.unwrap()), 0.0)
            }
        };
        // The clicks of the stored inputs, which the network counts from the middle of the first pixel.
        let clicks =
            [([20.0, 30.0], true), ([50.0, 9.0], false)].map(|(place, foreground)| Click {
                point: ImagePoint {
                    image: raw.image,
                    position: place.map(|part: f64| part + 0.5),
                },
                foreground,
            });
        let image = SegmenterImage {
            image: stored.views.images[0],
            pixels: ArrayRef {
                address: stored.memory.put(pixels).unwrap(),
                element: ElementType::U8,
                shape: vec![SIDE as u64, SIDE as u64, 3],
            },
        };
        let found = pollster::block_on(segmenter.segment(&stored.memory, &image, &clicks));
        let found = found.unwrap_or_else(|error| panic!("{}: {error}", self.name));
        let found = stored.memory.load(found).unwrap();
        assert_eq!(found.image, raw.image);
        assert_eq!(found.coverage.shape, [SIDE as u64; 2]);
        let coverage = stored.memory.bytes(found.coverage.address).unwrap();
        assert_eq!(coverage.len(), map.len());
        // A number as close to the middle as the tolerance allows may fall on either side of it.
        let near = 4.0 * bound * mean_square(map.iter().map(|own| f64::from(*own)));
        let judged = map.iter().zip(&coverage);
        let clear = judged.filter(|(own, _)| f64::from((**own - middle).abs()) > near);
        let clear: Vec<_> = clear.collect();
        assert!(
            clear.len() * 2 > map.len(),
            "{}: few places are clear",
            self.name
        );
        let sides = [true, false].map(|side| clear.iter().any(|(own, _)| (**own > middle) == side));
        assert_eq!(sides, [true; 2], "{}: the mask is trivial", self.name);
        let wrong = clear
            .iter()
            .filter(|(own, inside)| (**own > middle) != (**inside > 0));
        assert_eq!(
            wrong.count(),
            0,
            "{}: pixels of the mask are wrong",
            self.name
        );
    }
}

/// A mask of the network in the pixels of the image, between neighbours from the middles of its places.
fn enlarged(mask: &[f32]) -> Vec<f32> {
    let share = MASKS as f32 / SIDE as f32;
    let place = |at: usize| {
        let at = ((at as f32 + 0.5) * share - 0.5).clamp(0.0, MASKS as f32 - 1.0);
        let low = at as usize;
        (low, (low + 1).min(MASKS - 1), at - low as f32)
    };
    let pixel = |at: usize| {
        let ((left, right, across), (top, bottom, down)) = (place(at % SIDE), place(at / SIDE));
        let line = |line: usize| {
            mask[line * MASKS + left] * (1.0 - across) + mask[line * MASKS + right] * across
        };
        line(top) * (1.0 - down) + line(bottom) * down
    };
    (0..SIDE * SIDE).map(pixel).collect()
}

/// Fails with every entry that has no synthetic network, so that a test of the whole table never passes without them.
pub fn complete(table: &[Entry]) {
    let blocked = table
        .iter()
        .filter_map(|entry| Some(format!("{}: {}", entry.name, entry.blocked.as_ref()?)));
    let blocked: Vec<_> = blocked.collect();
    assert!(
        blocked.is_empty(),
        "every other entry passes, and these have nothing to run until an operator graph of them is published or exported and pinned: {blocked:#?}"
    );
}
