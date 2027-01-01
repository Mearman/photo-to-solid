//! The inference runtime: computes the [`Graph`] of a converted weight file with the kernels of the enabled backends (`A-056`, `A-057`).
//!
//! Every value lies in the stage's own budget and leaves it after its last use. A stored matrix is read tile by tile, and never as a whole.

use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, InferenceRuntime, LoadedModel, Tensor,
    contract_version,
};
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{ComponentKind, MemoryKind};
use core_contracts::stage::{Allocation, StageContext, StageError};

use crate::compute::{Layer, Network, Run, buffer};
use crate::graph::{Graph, Operation, Step, TENSOR, count};
use crate::neural::{
    Merge, SUMMARY_OUTPUTS, Window, blend_layer, combine_layer, map_layer, matrix_layer,
    normalise_layer, product_layer, quantise_layer, softmax_layer, summary_layer,
};

/// A tensor of a weight file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTensor {
    /// The precision by which the names of the kernels that read it end.
    pub precision: String,
    /// The number of rows.
    pub rows: u32,
    /// The numbers of a row.
    pub columns: u32,
    /// The size of a row in bytes.
    pub row_bytes: u64,
}

/// Reads the project's weight files. The backends implement it, whose kernels take the rows as they are stored.
pub trait WeightFormat {
    /// Opens a cached weight, whose version is judged before anything else is read (`A-130`).
    fn open<'a>(
        &'a self,
        context: &'a dyn StageContext,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn OpenWeight>, StageError>>;
}

/// A weight file whose table was read.
pub trait OpenWeight {
    /// What the file says of a tensor.
    fn tensor(&self, name: &str) -> Option<StoredTensor>;

    /// Reads rows of a tensor as they are stored into `target`, which is exactly as large.
    fn read<'a>(
        &'a self,
        context: &'a dyn StageContext,
        name: &'a str,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>>;

    /// Unpacks one stored row into its numbers.
    fn unpack(&self, tensor: &StoredTensor, row: &[u8], target: &mut [f32]);
}

/// Where the runtime gets its backends.
pub trait Engine {
    /// A run on the enabled backends for one stage.
    fn run<'a>(&'a self, context: &'a dyn StageContext) -> Run<'a>;
}

/// The runtime for the graphs of converted weights.
pub struct GraphRuntime {
    engine: Rc<dyn Engine>,
    format: Rc<dyn WeightFormat>,
    /// The backends that are barred from each weight.
    bars: BTreeMap<String, BTreeSet<String>>,
}

impl GraphRuntime {
    /// A runtime on the backends of `engine`, for files that `format` reads.
    #[must_use]
    pub fn new(engine: Rc<dyn Engine>, format: Rc<dyn WeightFormat>) -> Self {
        Self {
            engine,
            format,
            bars: BTreeMap::new(),
        }
    }

    /// The same runtime in a build that bars backends from some weights, as [`SlotTable::bars`](crate::slots::SlotTable::bars) gives them. Such a weight runs on the CPU where one of its barred backends is enabled.
    #[must_use]
    pub fn barring(self, bars: BTreeMap<String, BTreeSet<String>>) -> Self {
        Self { bars, ..self }
    }
}

impl Component for GraphRuntime {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "graph-runtime".to_owned(),
            contract: contract_version(ComponentKind::InferenceRuntime),
        }
    }
}

fn wrong(what: impl Into<String>) -> StageError {
    StageError::Artefact(what.into())
}

fn small(size: u64) -> Result<u32, StageError> {
    u32::try_from(size).map_err(|_| wrong("a value of the graph has too many numbers"))
}

impl InferenceRuntime for GraphRuntime {
    fn load<'a>(
        &'a self,
        context: &'a dyn StageContext,
        weight: &'a str,
        lease: ModelLease,
    ) -> ComponentFuture<'a, Box<dyn LoadedModel + 'a>> {
        Box::pin(async move {
            let file = self.format.open(context, weight).await?;
            let mut graphs = Vec::new();
            loop {
                let name = match graphs.len() {
                    0 => TENSOR.to_owned(),
                    further => format!("{TENSOR}-{further}"),
                };
                let Some(stored) = file.tensor(&name) else {
                    break;
                };
                let size = u64::from(stored.rows) * stored.row_bytes;
                let mut held = context.allocate(MemoryKind::Heap, size)?;
                let text = buffer(held.as_mut())?;
                file.read(context, &name, 0..stored.rows, text).await?;
                let graph = Graph::read(text);
                let graph = graph.map_err(|reason| wrong(format!("{weight}: {reason}")))?;
                graphs.push((graph.last_reads(), graph));
            }
            if graphs.is_empty() {
                return Err(wrong(format!("{weight} holds no graph")));
            }
            let model: Box<dyn LoadedModel + 'a> = Box::new(Loaded {
                engine: self.engine.as_ref(),
                file,
                graphs,
                barred: self.bars.get(weight),
                lease,
            });
            Ok(model)
        })
    }
}

struct Loaded<'a> {
    engine: &'a dyn Engine,
    file: Rc<dyn OpenWeight>,
    /// The steps for each set of shapes that the network takes, each after the last read of its values.
    graphs: Vec<(Vec<Option<usize>>, Graph)>,
    /// The backends that may not run it, where there are any.
    barred: Option<&'a BTreeSet<String>>,
    lease: ModelLease,
}

impl LoadedModel for Loaded<'_> {
    fn lease(&self) -> &ModelLease {
        &self.lease
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        inputs: &'a [(&'a str, Tensor)],
    ) -> ComponentFuture<'a, Vec<(String, Tensor)>> {
        Box::pin(async move {
            let run = self.engine.run(context).in_memory();
            let fits = |graph: &Graph| {
                graph.inputs.iter().all(|port| {
                    let mut given = inputs.iter();
                    given.any(|(name, tensor)| *name == port.name && tensor.shape == port.shape)
                })
            };
            let chosen = self.graphs.iter().find(|(_, graph)| fits(graph));
            let (last, graph) = chosen.ok_or_else(|| {
                let given = inputs
                    .iter()
                    .map(|(name, own)| format!("{name} {:?}", own.shape));
                let given = given.collect::<Vec<_>>().join(", ");
                wrong(format!("the network takes no inputs like {given}"))
            })?;
            if let Some(barred) = self.barred {
                run.bar(barred).await?;
            }
            loop {
                let began = run.configuration().backend;
                let pass = Pass {
                    context,
                    run: &run,
                    file: self.file.as_ref(),
                    graph,
                    last,
                    values: RefCell::default(),
                    began,
                };
                if let Some(outputs) = pass.whole(inputs).await? {
                    return Ok(outputs);
                }
                // The run fell to the CPU, and no output mixes the tiles of two backends' tiers (`A-073`).
            }
        })
    }
}

/// The memory of one value.
type Held = RefCell<Box<dyn Allocation>>;

/// One pass over the steps.
struct Pass<'a> {
    context: &'a dyn StageContext,
    run: &'a Run<'a>,
    file: &'a dyn OpenWeight,
    graph: &'a Graph,
    /// For each value the last step that reads it.
    last: &'a [Option<usize>],
    values: RefCell<BTreeMap<usize, Rc<Held>>>,
    /// The backend with which the pass began.
    began: String,
}

/// The place of a number of a value in bytes.
const fn at(number: u64) -> usize {
    number as usize * 4
}

/// What a kernel takes as its weight rows.
enum Rows<'a> {
    /// The rows of a stored tensor.
    Stored(&'a dyn OpenWeight, &'a str),
    /// The rows of several values, side by side, whose rows take this many bytes.
    Beside(Vec<&'a [u8]>, usize),
    /// Rows of matrices, of which each has this many, with the number of the matrix before each row.
    Numbered(&'a [u8], usize, u32),
}

/// A network of one layer.
struct Single<'a> {
    layers: [Layer; 1],
    input: &'a [u8],
    rows: Rows<'a>,
    /// The number of the first row among all rows.
    first: u32,
}

impl Network for Single<'_> {
    fn layers(&self) -> &[Layer] {
        &self.layers
    }

    fn input(&self) -> &[u8] {
        self.input
    }

    fn weights<'a>(
        &'a self,
        context: &'a dyn StageContext,
        _: usize,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let rows = rows.start + self.first..rows.end + self.first;
        match &self.rows {
            Rows::Stored(file, name) => return file.read(context, name, rows, target),
            Rows::Beside(values, bytes) => {
                let mut parts = target.chunks_exact_mut(*bytes);
                for row in rows {
                    let start = row as usize * bytes;
                    for (value, part) in values.iter().zip(&mut parts) {
                        part.copy_from_slice(&value[start..start + bytes]);
                    }
                }
            }
            Rows::Numbered(value, bytes, each) => {
                for (row, target) in rows.zip(target.chunks_exact_mut(bytes + 4)) {
                    let start = row as usize * bytes;
                    let (number, numbers) = target.split_at_mut(4);
                    number.copy_from_slice(&(row / each).to_le_bytes());
                    numbers.copy_from_slice(&value[start..start + bytes]);
                }
            }
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Copies numbers at regular distances along each axis, the innermost first.
fn copy_view(source: &[u8], start: i64, shape: &[u64], strides: &[i64], target: &mut [u8]) {
    let ([side, inner @ ..], [stride, below @ ..]) = (shape, strides) else {
        let start = at(start as u64);
        target.copy_from_slice(&source[start..start + 4]);
        return;
    };
    if inner.is_empty() {
        if *stride == 1 {
            let start = at(start as u64);
            target.copy_from_slice(&source[start..start + target.len()]);
            return;
        }
        let mut place = start;
        for target in target.as_chunks_mut::<4>().0 {
            let from = at(place as u64);
            if let Some(number) = source[from..].first_chunk() {
                *target = *number;
            }
            place += stride;
        }
        return;
    }
    let size = target.len() / *side as usize;
    for (place, target) in target.chunks_exact_mut(size).enumerate() {
        let start = start + place as i64 * stride;
        copy_view(source, start, inner, below, target);
    }
}

/// Whether every number that a view reads lies in a value of `size` numbers.
fn lies_inside(size: u64, offset: u64, shape: &[u64], strides: &[i64]) -> bool {
    let mut ends = [i128::from(offset); 2];
    for (side, stride) in shape.iter().zip(strides) {
        let far = i128::from(*side - 1) * i128::from(*stride);
        ends[usize::from(far > 0)] += far;
    }
    shape.len() == strides.len() && ends[0] >= 0 && ends[1] < i128::from(size)
}

/// The ranges of a count that are at most `most` long.
fn ranges(count: u32, most: u64) -> impl Iterator<Item = Range<u32>> {
    let most = most.clamp(1, u64::from(count.max(1))) as u32;
    let starts = (0..count).step_by(most as usize);
    starts.map(move |start| start..count.min(start.saturating_add(most)))
}

impl Pass<'_> {
    /// Computes every step, or gives `None` once the run has gone on with another backend than it began with.
    async fn whole(
        &self,
        inputs: &[(&str, Tensor)],
    ) -> Result<Option<Vec<(String, Tensor)>>, StageError> {
        let graph = self.graph;
        for port in &graph.inputs {
            let mut given = inputs.iter();
            let given = given.find(|(name, _)| *name == port.name);
            let (_, tensor) =
                given.ok_or_else(|| wrong(format!("the input {} is missing", port.name)))?;
            if Some(tensor.values.len() as u64) != count(&port.shape) {
                return Err(wrong(format!(
                    "the input {} has other numbers than its shape",
                    port.name
                )));
            }
            let mut held = self.fresh(tensor.values.len() as u64)?;
            let places = buffer(held.as_mut())?.as_chunks_mut::<4>().0;
            for (place, number) in places.iter_mut().zip(&tensor.values) {
                *place = number.to_le_bytes();
            }
            let held = Rc::new(RefCell::new(held));
            self.values.borrow_mut().insert(port.value, held);
        }
        for (index, step) in graph.steps.iter().enumerate() {
            if self.context.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            let size = count(&step.shape).ok_or_else(|| wrong("a value has no size"))?;
            let mut held = self.fresh(size)?;
            self.step(step, buffer(held.as_mut())?).await?;
            if self.run.configuration().backend != self.began {
                return Ok(None);
            }
            let mut values = self.values.borrow_mut();
            values.insert(step.to, Rc::new(RefCell::new(held)));
            for value in step.operation.reads() {
                if self.last[value] == Some(index) {
                    values.remove(&value);
                }
            }
        }
        let outputs = graph.outputs.iter().map(|port| {
            let value = self.value(port.value)?;
            let mut held = value.borrow_mut();
            let bytes = buffer(held.as_mut())?.as_chunks::<4>().0;
            let values = bytes.iter().map(|word| f32::from_le_bytes(*word)).collect();
            let shape = port.shape.clone();
            Ok((port.name.clone(), Tensor { shape, values }))
        });
        outputs.collect::<Result<_, StageError>>().map(Some)
    }

    fn fresh(&self, numbers: u64) -> Result<Box<dyn Allocation>, StageError> {
        self.context.allocate(MemoryKind::Heap, numbers * 4)
    }

    fn value(&self, number: usize) -> Result<Rc<Held>, StageError> {
        let values = self.values.borrow();
        let value = values.get(&number).cloned();
        value.ok_or_else(|| wrong(format!("value {number} is gone")))
    }

    async fn step(&self, step: &Step, target: &mut [u8]) -> Result<(), StageError> {
        let mut read = step.operation.reads();
        read.sort_unstable();
        read.dedup();
        let held = read
            .iter()
            .map(|number| self.value(*number))
            .collect::<Result<Vec<_>, _>>()?;
        let mut memory: Vec<RefMut<'_, Box<dyn Allocation>>> =
            held.iter().map(|held| held.borrow_mut()).collect();
        let mut known: BTreeMap<usize, &[u8]> = BTreeMap::new();
        for (number, memory) in read.iter().zip(&mut memory) {
            known.insert(*number, &*buffer(memory.as_mut())?);
        }
        if step.operation.is_computed() {
            self.compute(step, &known, target).await
        } else {
            self.shift(step, &known, target).await
        }
    }

    /// The steps that move numbers.
    async fn shift(
        &self,
        step: &Step,
        known: &BTreeMap<usize, &[u8]>,
        target: &mut [u8],
    ) -> Result<(), StageError> {
        let outside = || wrong(format!("step {} reads beyond a value", step.to));
        match &step.operation {
            Operation::Fill { value } => {
                for place in target.as_chunks_mut::<4>().0 {
                    *place = value.to_le_bytes();
                }
            }
            Operation::Constant { tensor } => self.constant(tensor, target).await?,
            Operation::View {
                source,
                offset,
                strides,
            } => {
                let source = known[source];
                if !lies_inside(source.len() as u64 / 4, *offset, &step.shape, strides) {
                    return Err(outside());
                }
                copy_view(source, *offset as i64, &step.shape, strides, target);
            }
            Operation::Join { sources, lengths } => {
                let turn = at(lengths.iter().sum());
                if turn == 0 || sources.len() != lengths.len() {
                    return Err(outside());
                }
                for (number, target) in target.chunks_exact_mut(turn).enumerate() {
                    let mut rest = target;
                    for (source, length) in sources.iter().zip(lengths) {
                        let (part, behind) = rest.split_at_mut(at(*length));
                        let start = number * part.len();
                        let given = known[source].get(start..start + part.len());
                        part.copy_from_slice(given.ok_or_else(outside)?);
                        rest = behind;
                    }
                }
            }
            Operation::Pick {
                source,
                before,
                side,
                after,
                indices,
            } => {
                let places = indices.iter().map(|index| Some(*index));
                let places = (0..*before).flat_map(|_| places.clone());
                let each = indices.len() as u64;
                pick(known[source], [*side, *after, each], places, target).ok_or_else(outside)?;
            }
            Operation::LookUp {
                source,
                index,
                before,
                side,
                after,
            } => {
                let places = known[index].as_chunks::<4>().0;
                let each = places.len() as u64 / before.max(&1);
                let places = places.iter().map(|word| {
                    let place = f32::from_le_bytes(*word);
                    // A place from behind counts from the end, as in the published graphs.
                    let place = if place < 0.0 {
                        place + *side as f32
                    } else {
                        place
                    };
                    (place >= 0.0 && place < *side as f32).then_some(place as u64)
                });
                pick(known[source], [*side, *after, each], places, target).ok_or_else(outside)?;
            }
            _ => return Err(wrong("a step has no move")),
        }
        Ok(())
    }

    async fn constant(&self, name: &str, target: &mut [u8]) -> Result<(), StageError> {
        let file = self.file;
        let tensor = self.tensor(name)?;
        let row = tensor.columns as usize * 4;
        if target.len() != tensor.rows as usize * row {
            return Err(wrong(format!("the tensor {name} has another size")));
        }
        let mut stored = self
            .context
            .allocate(MemoryKind::Heap, tensor.row_bytes + row as u64)?;
        let stored = buffer(stored.as_mut())?;
        let (stored, _) = stored.split_at_mut(tensor.row_bytes as usize);
        let mut numbers = vec![0.0; tensor.columns as usize];
        for (index, target) in target.chunks_exact_mut(row).enumerate() {
            let index = index as u32;
            file.read(self.context, name, index..index + 1, stored)
                .await?;
            file.unpack(&tensor, stored, &mut numbers);
            for (place, number) in target.as_chunks_mut::<4>().0.iter_mut().zip(&numbers) {
                *place = number.to_le_bytes();
            }
        }
        Ok(())
    }

    fn tensor(&self, name: &str) -> Result<StoredTensor, StageError> {
        let tensor = self.file.tensor(name);
        tensor.ok_or_else(|| wrong(format!("the weight has no tensor {name}")))
    }

    /// Computes one layer, whose rows begin at `first` among those that `rows` has.
    async fn layer(
        &self,
        layer: Layer,
        input: &[u8],
        rows: Rows<'_>,
        first: u32,
    ) -> Result<Vec<u8>, StageError> {
        let network = Single {
            layers: [layer],
            input,
            rows,
            first,
        };
        self.run.compute(&network).await
    }

    /// The steps that kernels compute.
    async fn compute(
        &self,
        step: &Step,
        known: &BTreeMap<usize, &[u8]>,
        target: &mut [u8],
    ) -> Result<(), StageError> {
        let numbers = |value: &[u8]| value.len() as u64 / 4;
        let misfit = || wrong(format!("step {} does not fit what it reads", step.to));
        // The rows of a value that is divided into rows of `length` numbers.
        let divided = |value: &[u8], length: u64| {
            let all = numbers(value);
            if length == 0 || !all.is_multiple_of(length) {
                return Err(misfit());
            }
            Ok((small(all / length)?, small(length)?))
        };
        let last = step.shape.last().copied().unwrap_or(1);
        let (layer, input, sources): (Layer, &[u8], Vec<usize>) = match &step.operation {
            Operation::Map {
                source,
                function,
                low,
                high,
                rows,
            } => {
                let (rows, length) = divided(known[source], numbers(target) / rows.max(&1))?;
                let layer = map_layer(*function, *low, *high, rows, length);
                (layer, &[], vec![*source])
            }
            Operation::Combine {
                sources,
                function,
                rows,
            } => {
                let (rows, length) = divided(target, numbers(target) / rows.max(&1))?;
                let layer = combine_layer(*function, sources.len() as u32, rows, length);
                (layer, &[], sources.clone())
            }
            Operation::Softmax { source } => {
                let (rows, length) = divided(known[source], last)?;
                (softmax_layer(rows, length), &[], vec![*source])
            }
            Operation::Normalise {
                source,
                length,
                epsilon,
            } => {
                let (rows, length) = divided(known[source], *length)?;
                (normalise_layer(*epsilon, rows, length), &[], vec![*source])
            }
            Operation::Quantise {
                source,
                extent,
                rows,
            } => {
                let (rows, length) = divided(known[source], numbers(target) / rows.max(&1))?;
                (quantise_layer(rows, length), known[extent], vec![*source])
            }
            Operation::Mean { source, length } => {
                let found = self.summary(known[source], divided(known[source], *length)?);
                return keep(&found.await?, &[2], target).ok_or_else(misfit);
            }
            Operation::Extent { source } => {
                let rows = numbers(target) / 2;
                let length = numbers(known[source]) / rows.max(1);
                let found = self.summary(known[source], divided(known[source], length)?);
                return keep(&found.await?, &[0, 1], target).ok_or_else(misfit);
            }
            Operation::Blend { sources, weights } => {
                return self.blend(sources, weights, known, last, target).await;
            }
            Operation::Matmul { source, tensor } => {
                return self.matmul(known[source], tensor, target).await;
            }
            Operation::Product {
                left,
                right,
                batches,
                common,
            } => {
                let sides = [known[left], known[right]];
                return self.product(sides, [*batches, *common], target).await;
            }
            Operation::Convolution { .. } => return self.convolve(step, known, target).await,
            _ => return Err(misfit()),
        };
        let parts: Vec<&[u8]> = sources.iter().map(|source| known[source]).collect();
        let fits = parts.iter().all(|part| part.len() == target.len());
        let merges = match &step.operation {
            Operation::Combine { function, .. } => Merge::takes(*function, parts.len() as u32),
            _ => true,
        };
        if !fits || !merges || layer.output_bytes(layer.rows) != target.len() as u64 {
            return Err(misfit());
        }
        let length = layer.outputs as usize * 4;
        let output = self.layer(layer, input, Rows::Beside(parts, length), 0);
        target.copy_from_slice(&output.await?);
        Ok(())
    }

    /// The summary of each row of a value.
    async fn summary(
        &self,
        value: &[u8],
        (rows, length): (u32, u32),
    ) -> Result<Vec<u8>, StageError> {
        let bytes = length as usize * 4;
        let layer = summary_layer(rows, length);
        self.layer(layer, &[], Rows::Beside(vec![value], bytes), 0)
            .await
    }

    /// Sums of values times weights along the last axis, a stretch of that axis at a time where a row would be larger than a tile.
    async fn blend(
        &self,
        sources: &[usize],
        weights: &[f32],
        known: &BTreeMap<usize, &[u8]>,
        last: u64,
        target: &mut [u8],
    ) -> Result<(), StageError> {
        let parts: Vec<&[u8]> = sources.iter().map(|source| known[source]).collect();
        let fits = parts.iter().all(|part| part.len() == target.len());
        let length = at(last);
        if !fits || weights.len() as u64 != last * sources.len() as u64 {
            return Err(wrong("a blend does not fit what it reads"));
        }
        let weights: Vec<u8> = weights.iter().flat_map(|own| own.to_le_bytes()).collect();
        let rows = small((target.len() / length) as u64)?;
        let layer = blend_layer(sources.len() as u32, rows, small(last)?);
        let output = self.layer(layer, &weights, Rows::Beside(parts, length), 0);
        target.copy_from_slice(&output.await?);
        Ok(())
    }

    /// The product with a stored matrix, for as many positions at a time as a tile holds.
    async fn matmul(&self, value: &[u8], name: &str, target: &mut [u8]) -> Result<(), StageError> {
        let tensor = self.tensor(name)?;
        let (rows, columns) = (tensor.rows, u64::from(tensor.columns));
        let positions = value.len() as u64 / 4 / columns.max(1);
        let sizes = [columns * positions, u64::from(rows) * positions];
        if sizes.map(at) != [value.len(), target.len()] {
            return Err(wrong(format!("the matrix {name} does not fit its input")));
        }
        let positions = small(positions)?;
        let sample = matrix_layer(&tensor.precision, rows, tensor.columns, tensor.row_bytes, 1);
        let most = self.run.buffer_bytes(&sample.kernel) / (columns * 4);
        for range in ranges(positions, most) {
            let count = range.end - range.start;
            let part = columns_of(value, positions, &range);
            let layer = matrix_layer(
                &tensor.precision,
                rows,
                tensor.columns,
                tensor.row_bytes,
                count,
            );
            let stored = Rows::Stored(self.file, name);
            let output = self.layer(layer, &part, stored, 0).await?;
            put_columns(&output, positions, &range, target);
        }
        Ok(())
    }

    /// The products of pairs of matrices, as many pairs at a time as a tile holds.
    async fn product(
        &self,
        [left, right]: [&[u8]; 2],
        [pairs, common]: [u64; 2],
        target: &mut [u8],
    ) -> Result<(), StageError> {
        let whole = (pairs * common).max(1);
        let numbers = |value: &[u8]| value.len() as u64 / 4;
        let (rows, length) = (numbers(left) / whole, numbers(right) / whole);
        let sizes = [whole * rows, whole * length, pairs * rows * length];
        if sizes.map(at) != [left.len(), right.len(), target.len()] || rows * length == 0 {
            return Err(wrong("two matrices do not fit each other"));
        }
        let (pairs, common) = (small(pairs)?, small(common)?);
        let (rows, length) = (small(rows)?, small(length)?);
        let most = self.run.buffer_bytes(crate::neural::PRODUCT);
        let matrix = u64::from(common) * u64::from(length) * 4;
        for range in ranges(pairs, most / matrix) {
            let count = range.end - range.start;
            let first = range.start as usize;
            let right = &right[first * matrix as usize..][..count as usize * matrix as usize];
            let bytes = common as usize * 4;
            let left = &left[first * rows as usize * bytes..];
            let turned = &mut target[at(u64::from(range.start * rows) * u64::from(length))..];
            // Where one right matrix is larger than a tile, some of its columns are taken at a time.
            for columns in ranges(length, most / (u64::from(count) * u64::from(common) * 4)) {
                let width = columns.end - columns.start;
                let part = columns_of(right, length, &columns);
                let layer = product_layer(count, common, count * rows, width);
                let numbered = Rows::Numbered(left, bytes, rows);
                let output = self.layer(layer, &part, numbered, 0).await?;
                put_columns(&output, length, &columns, turned);
            }
        }
        Ok(())
    }

    /// A convolution, for as many lines of the output at a time as leave the lines of the input that they read within a tile.
    async fn convolve(
        &self,
        step: &Step,
        known: &BTreeMap<usize, &[u8]>,
        target: &mut [u8],
    ) -> Result<(), StageError> {
        let Operation::Convolution {
            source,
            tensor: name,
            size: [height, width],
            kernel,
            strides,
            dilations,
            pads,
        } = &step.operation
        else {
            return Err(wrong("a step is no convolution"));
        };
        let misfit = || wrong(format!("the kernel {name} does not fit its image"));
        let value = known[source];
        let tensor = self.tensor(name)?;
        let ([.., lines, columns], area) = (&step.shape[..], kernel[0] * kernel[1]) else {
            return Err(misfit());
        };
        let (lines, columns) = (small(*lines)?, small(*columns)?);
        let channels = tensor.columns / area.max(1);
        let input = u64::from(channels) * u64::from(*height) * u64::from(*width);
        let output = u64::from(tensor.rows) * u64::from(lines) * u64::from(columns);
        let apart = strides.iter().chain(dilations).all(|step| *step > 0);
        if [input, output].map(at) != [value.len(), target.len()]
            || channels * area != tensor.columns
            || output == 0
            || !apart
        {
            return Err(misfit());
        }
        let kernel_name = format!("{}-{}", crate::neural::CONVOLUTION, tensor.precision);
        let line = u64::from(channels) * u64::from(*width) * 4;
        let held = (self.run.buffer_bytes(&kernel_name) / line).min(u64::from(u32::MAX)) as u32;
        let reach = dilations[0] * (kernel[0] - 1) + 1;
        let most = u64::from(held.saturating_sub(reach) / strides[0] + 1);
        for range in ranges(lines, most) {
            let begin = i64::from(range.start * strides[0]) - i64::from(pads[0]);
            let end = i64::from((range.end - 1) * strides[0]) - i64::from(pads[0]);
            let top = begin.clamp(0, i64::from(*height) - 1) as u32;
            let bottom = (end + i64::from(reach)).clamp(i64::from(top) + 1, i64::from(*height));
            let taken = top * width..bottom as u32 * width;
            let part = columns_of(value, height * width, &taken);
            let window = Window {
                input: [bottom as u32 - top, *width],
                output: [range.end - range.start, columns],
                kernel: *kernel,
                strides: *strides,
                dilations: *dilations,
                start: [(begin - i64::from(top)) as i32, -(pads[1].cast_signed())],
            };
            let layer = window.layer(&tensor.precision, channels, tensor.rows, tensor.row_bytes);
            let stored = Rows::Stored(self.file, name);
            let output = self.layer(layer, &part, stored, 0).await?;
            let given = range.start * columns..range.end * columns;
            put_columns(&output, lines * columns, &given, target);
        }
        Ok(())
    }
}

/// Copies the places of an axis with `side` places, of which `each` are given for every number of the axes before. `None` where a place lies outside the axis or the sizes do not agree.
fn pick(
    source: &[u8],
    [side, after, each]: [u64; 3],
    places: impl Iterator<Item = Option<u64>>,
    target: &mut [u8],
) -> Option<()> {
    let length = at(after);
    if length == 0 || each == 0 || !target.len().is_multiple_of(length) {
        return None;
    }
    let mut targets = target.chunks_exact_mut(length);
    for (number, place) in places.enumerate() {
        let place = place.filter(|place| *place < side)?;
        let start = at((number as u64 / each * side + place) * after);
        let target = targets.next()?;
        target.copy_from_slice(source.get(start..start + length)?);
    }
    targets.next().is_none().then_some(())
}

/// Keeps some numbers of each row of a summary. `None` where the target has another size.
fn keep(summary: &[u8], kept: &[usize], target: &mut [u8]) -> Option<()> {
    let numbers = summary.as_chunks::<4>().0;
    let rows = numbers.as_chunks::<{ SUMMARY_OUTPUTS as usize }>().0.iter();
    let places = target.as_chunks_mut::<4>().0;
    if places.len() != rows.len() * kept.len() {
        return None;
    }
    let chosen = rows.flat_map(|row| kept.iter().map(|number| row[*number]));
    for (place, number) in places.iter_mut().zip(chosen) {
        *place = number;
    }
    Some(())
}

/// Some columns of a matrix with `columns` columns.
fn columns_of<'a>(value: &'a [u8], columns: u32, range: &Range<u32>) -> std::borrow::Cow<'a, [u8]> {
    if *range == (0..columns) {
        return value.into();
    }
    let rows = value.chunks_exact(columns as usize * 4);
    let part = range.start as usize * 4..range.end as usize * 4;
    let parts = rows.flat_map(|row| row[part.clone()].iter().copied());
    parts.collect::<Vec<u8>>().into()
}

/// Writes a matrix into some columns of another one.
fn put_columns(part: &[u8], columns: u32, range: &Range<u32>, target: &mut [u8]) {
    let length = (range.end - range.start) as usize * 4;
    let start = range.start as usize * 4;
    let rows = target.chunks_exact_mut(columns as usize * 4);
    for (row, part) in rows.zip(part.chunks_exact(length)) {
        row[start..start + length].copy_from_slice(part);
    }
}
