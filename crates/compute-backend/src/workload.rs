//! The named compute workload: small cases with stored references, networks of several layers, and larger cases for timing.
//!
//! All inputs and weights follow from the seeds, so the file holds only shapes. `scripts/compute_references.py` generates the same numbers for the external reference. The weights of the quantised cases have a zero point of their own in each block, as a published asymmetric tensor has.

use std::ops::Range;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::component::{ComputeBackend, KernelCall};
use core_contracts::stage::{StageContext, StageError};
use core_contracts::version::ContractVersion;
use orchestrator::compute::{Layer, Network};
use orchestrator::neural::{
    Function, Merge, Window, blend_layer, combine_layer, map_layer, normalise_layer, product_layer,
    quantise_layer, softmax_layer, summary_layer,
};
use orchestrator::stereo::{GreyView, PLANE_NUMBERS, Patch, Pixels, ViewPair, nearest_layer};
use serde::Deserialize;

use crate::kernel::{
    BLOCK_HEAD, Kernel, MISSING, NEIGHBOURS, Operator, WeightPrecision, bytes, floats,
};
use crate::weights::{Header, LoadedWeight, Tensor, VERSION, WeightError, WeightFile, write};

/// The content of `tests/fixtures/compute/dispatch_workload.json`, or of a file like it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workload {
    /// One small case for each kernel, with a stored reference.
    pub cases: Vec<Case>,
    /// Networks of several layers, with a stored reference for the last output.
    pub networks: Vec<CaseNetwork>,
    /// One larger case for each kernel, whose duration is measured.
    pub timing: Vec<Case>,
}

/// One dispatch.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// The kernel.
    pub kernel: String,
    /// The seed of the activations, the weights, and the active voxels.
    pub seed: u64,
    /// The output channels.
    pub rows: u32,
    /// The input channels.
    pub columns: u32,
    /// The positions.
    pub positions: u32,
    /// The rows of one attention head, or the depth, height, and width of the grid, or the width and height of both views and the parity of the pixels. For a two-dimensional convolution of a square image the side, the step, and the dilation of the kernel, which has a border of as many zeros as keeps the size at a step of 1. For products the number of pairs. For a function of single numbers its code.
    pub shape: [u32; 3],
}

/// Several cases of which each takes the output of the one before.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseNetwork {
    /// The name of its stored reference.
    pub name: String,
    /// The layers. Only the first one's activations are generated.
    pub layers: Vec<Case>,
}

/// A seeded generator of numbers (SplitMix64).
#[derive(Clone, Debug)]
pub struct Numbers(u64);

impl Numbers {
    /// Starts a stream. Streams of one seed with different purposes are independent.
    #[must_use]
    pub const fn new(seed: u64, purpose: u64) -> Self {
        Self(seed << 32 | purpose << 24)
    }

    /// The next 64 bits.
    pub const fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    /// A multiple of 1/1024 from -1 up to but not including 1, which FP16 holds exactly.
    pub fn unit(&mut self) -> f32 {
        (self.draw() >> 53) as f32 / 1024.0 - 1.0
    }
}

/// The bytes of a stream, at least `count` of them and a whole number of words.
fn random_bytes(seed: u64, purpose: u64, count: u32) -> Vec<u8> {
    let mut numbers = Numbers::new(seed, purpose);
    let drawn = (0..count.div_ceil(8)).flat_map(|_| numbers.draw().to_le_bytes());
    let mut drawn: Vec<u8> = drawn.collect();
    drawn.truncate(count.next_multiple_of(4) as usize);
    drawn
}

const ACTIVATIONS: u64 = 1;
const WEIGHTS: u64 = 2;
const VOXELS: u64 = 3;

impl Case {
    /// The kernel.
    ///
    /// # Errors
    /// Returns the name if no kernel has it.
    pub fn kernel(&self) -> Result<Kernel, String> {
        Kernel::find(&self.kernel).ok_or_else(|| format!("no kernel is called {}", self.kernel))
    }

    /// The generated activations.
    #[must_use]
    pub fn activations(&self) -> Vec<u8> {
        match self.kernel().map(|kernel| kernel.operator) {
            Ok(Operator::Nearest) => {
                return random_bytes(self.seed, ACTIVATIONS, self.columns * self.positions * 4);
            }
            Ok(Operator::PlaneCost) => return self.with_pair(|pair| pair.encode()),
            Ok(
                Operator::Softmax
                | Operator::Normalise
                | Operator::Summary
                | Operator::Map
                | Operator::Combine,
            ) => return Vec::new(),
            // The two ends lie on both sides of 0, and some numbers beyond them.
            Ok(Operator::Quantise) => return bytes(&[-0.75, 0.875]),
            _ => {}
        }
        let mut numbers = Numbers::new(self.seed, ACTIVATIONS);
        let count = self.columns * self.positions;
        bytes(&(0..count).map(|_| numbers.unit()).collect::<Vec<_>>())
    }

    /// Calls `read` with the views of a plane cost. Both have random pixels, and the second camera is turned about its axis and moved.
    fn with_pair<T>(&self, read: impl FnOnce(&ViewPair<'_>) -> T) -> T {
        let [width, height, _] = self.shape;
        let (one, two) = (width * height, height * width * 2);
        let pixels = random_bytes(self.seed, ACTIVATIONS, two);
        let middle = |side: u32| (side - 1) as f32 / 2.0;
        let focal = width as f32;
        let view = |grey| GreyView {
            width,
            height,
            intrinsics: [focal, focal, middle(width), middle(height)],
            grey,
        };
        let (first, second) = pixels[..two as usize].split_at(one as usize);
        read(&ViewPair {
            first: view(first),
            second: view(second),
            rotation: [0.96, -0.28, 0.0, 0.28, 0.96, 0.0, 0.0, 0.0, 1.0],
            translation: [0.25, 0.125, 0.0625],
            patch: Patch {
                radius: 3,
                step: 1,
                by_distance: 0.0625,
                by_grey: 1.0 / 16384.0,
            },
        })
    }

    fn weight_shape(&self, operator: Operator) -> (u32, u32) {
        match operator {
            Operator::Attention => (3 * self.rows, self.columns),
            Operator::MatrixProduct | Operator::Nearest => (self.rows, self.columns),
            Operator::PlaneCost => {
                let places = Pixels::places(self.shape[0], self.shape[1]);
                (self.rows, places * PLANE_NUMBERS)
            }
            Operator::DenseConvolution | Operator::SparseConvolution => {
                (self.rows, self.columns * NEIGHBOURS)
            }
            Operator::Convolution => (self.rows, self.columns * self.shape[0] * self.shape[0]),
            Operator::Product => (self.rows, self.columns / self.shape[0] + 1),
            Operator::Softmax
            | Operator::Normalise
            | Operator::Summary
            | Operator::Map
            | Operator::Combine
            | Operator::Blend
            | Operator::Quantise => (self.rows, self.columns * self.positions),
        }
    }

    /// The window of a case with a two-dimensional convolution.
    fn window(&self) -> Window {
        let side = self.positions.isqrt();
        let [kernel, step, dilation] = self.shape;
        let border = dilation * (kernel - 1) / 2;
        let output = (side + 2 * border - dilation * (kernel - 1) - 1) / step + 1;
        Window {
            input: [side; 2],
            output: [output; 2],
            kernel: [kernel; 2],
            strides: [step; 2],
            dilations: [dilation; 2],
            start: [-border.cast_signed(); 2],
        }
    }

    /// The numbers that a kernel on single numbers takes as its rows. A function that a negative number or 0 has no value of gets none.
    fn numbers(&self, operator: Operator, rows: u32, columns: u32) -> Vec<u8> {
        let mut numbers = Numbers::new(self.seed, WEIGHTS);
        let positive = match operator {
            Operator::Map => Function::of(self.shape[0]) == Some(Function::Sqrt),
            Operator::Combine => matches!(
                Merge::of(self.shape[0]),
                Some(Merge::Divide | Merge::Power | Merge::Modulo)
            ),
            _ => false,
        };
        // Few different numbers, so that some are equal and some are 0.
        let whole = match operator {
            Operator::Map => Function::of(self.shape[0]) == Some(Function::Not),
            Operator::Combine => matches!(
                Merge::of(self.shape[0]),
                Some(Merge::Equal | Merge::AtLeast | Merge::Above | Merge::Below | Merge::Choose)
            ),
            _ => false,
        };
        let mut drawn: Vec<f32> = (0..rows * columns)
            .map(|_| match numbers.unit() {
                number if positive => number.abs() + 0.25,
                number if whole => (number * 2.0).round(),
                number => number * 4.0,
            })
            .collect();
        if operator == Operator::Product {
            for (row, numbers) in (0..rows).zip(drawn.chunks_exact_mut(columns as usize)) {
                numbers[0] = f32::from_bits(row * self.shape[0] / rows);
            }
        }
        bytes(&drawn)
    }

    /// The generated weight rows. Their size falls with the number of columns, so that no output is large.
    ///
    /// # Errors
    /// Returns the kernel's name if there is none like it.
    pub fn weights(&self) -> Result<Vec<u8>, String> {
        let kernel = self.kernel()?;
        let (rows, columns) = self.weight_shape(kernel.operator);
        if kernel.operator == Operator::Nearest {
            return Ok(random_bytes(self.seed, WEIGHTS, rows * columns * 4));
        }
        if kernel.operator.is_on_numbers() {
            return Ok(self.numbers(kernel.operator, rows, columns));
        }
        let mut numbers = Numbers::new(self.seed, WEIGHTS);
        if kernel.operator == Operator::PlaneCost {
            // Depths near 2 and normals that face the camera.
            let planes = (0..rows * columns / PLANE_NUMBERS).flat_map(|_| {
                let [depth, x, y] = [0; 3].map(|_| numbers.unit() * 0.25);
                [2.0 + depth, x, y, -1.0]
            });
            return Ok(bytes(&planes.collect::<Vec<_>>()));
        }
        // A power of two, so that every product with it is exact.
        let size = 0.5f32.powi((u32::BITS - columns.leading_zeros()) as i32 / 2);
        let mut file = Vec::new();
        for _ in 0..rows {
            if kernel.precision == WeightPrecision::Fp16 {
                let start = file.len();
                for _ in 0..columns {
                    file.extend(crate::half::narrow(numbers.unit() * size).to_le_bytes());
                }
                file.resize(start + kernel.precision.row_bytes(columns) as usize, 0);
                continue;
            }
            for _ in 0..columns.div_ceil(kernel.precision.block()) {
                let head = numbers.draw();
                let (middle, spread) = match kernel.precision {
                    WeightPrecision::Int4 | WeightPrecision::Int4Fine => (8, 4),
                    _ => (128, 64),
                };
                let scale = size / middle as f32 * (1.0 + (head & 255) as f32 / 256.0);
                let zero = middle - spread / 2 + (head >> 8) as u32 % spread;
                file.extend(scale.to_le_bytes());
                file.extend(zero.to_le_bytes());
                for _ in 0..(kernel.precision.block_bytes() - BLOCK_HEAD) / 8 {
                    file.extend(numbers.draw().to_le_bytes());
                }
            }
        }
        Ok(file)
    }

    /// The neighbour table of a sparse case, and nothing for any other.
    ///
    /// # Errors
    /// Returns the kernel's name if there is none like it.
    pub fn neighbours(&self) -> Result<Vec<u8>, String> {
        if self.kernel()?.operator != Operator::SparseConvolution {
            return Ok(Vec::new());
        }
        let cells: u32 = self.shape.iter().product();
        let mut numbers = Numbers::new(self.seed, VOXELS);
        let mut order: Vec<u32> = (0..cells).collect();
        for index in 0..self.positions {
            let other = index + (numbers.draw() % u64::from(cells - index)) as u32;
            order.swap(index as usize, other as usize);
        }
        let mut active = order[..self.positions as usize].to_vec();
        active.sort_unstable();
        Ok(neighbours(self.shape, &active))
    }

    /// The case as a layer.
    ///
    /// # Errors
    /// Returns the kernel's name if there is none like it.
    pub fn layer(&self) -> Result<Layer, String> {
        let kernel = self.kernel()?;
        match kernel.operator {
            Operator::Nearest => return Ok(nearest_layer(self.rows, self.positions)),
            Operator::PlaneCost => {
                let pixels = if self.shape[2] == 0 {
                    Pixels::Even
                } else {
                    Pixels::Odd
                };
                return Ok(self.with_pair(|pair| pair.layer(self.rows, pixels)));
            }
            Operator::Convolution => {
                let (_, weights) = self.weight_shape(kernel.operator);
                let bytes = kernel.precision.row_bytes(weights);
                let name = kernel.precision.name();
                return Ok(self.window().layer(name, self.columns, self.rows, bytes));
            }
            operator if operator.is_on_numbers() => return self.on_numbers(operator),
            _ => {}
        }
        let (rows, columns) = self.weight_shape(kernel.operator);
        let weight_rows = rows / self.rows;
        let positions = u64::from(self.positions);
        let products = u64::from(weight_rows) * u64::from(columns) * positions;
        let attended = match kernel.operator {
            Operator::Attention => 2 * positions * positions,
            _ => 0,
        };
        let sparse = kernel.operator == Operator::SparseConvolution;
        Ok(Layer {
            kernel: self.kernel.clone(),
            rows: self.rows,
            rows_together: match kernel.operator {
                Operator::Attention => self.shape[0],
                _ => 1,
            },
            weight_rows,
            weight_columns: columns,
            row_bytes: kernel.precision.row_bytes(columns),
            columns: self.columns,
            positions: self.positions,
            outputs: self.positions,
            shape: if sparse { [0; 3] } else { self.shape },
            row_work: products + attended,
            extra: self.neighbours()?,
        })
    }

    /// The case of a kernel on single numbers as a layer.
    fn on_numbers(&self, operator: Operator) -> Result<Layer, String> {
        let (rows, length) = (self.rows, self.positions);
        let code = self.shape[0];
        let unknown = || format!("{} has no function {code}", self.kernel);
        Ok(match operator {
            Operator::Product => product_layer(code, self.columns / code, rows, length),
            Operator::Softmax => softmax_layer(rows, length),
            Operator::Normalise => normalise_layer(1e-5, rows, length),
            Operator::Summary => summary_layer(rows, length),
            Operator::Quantise => quantise_layer(rows, length),
            Operator::Blend => blend_layer(self.columns, rows, length),
            Operator::Combine => {
                let merge = Merge::of(code).ok_or_else(unknown)?;
                combine_layer(merge, self.columns, rows, length)
            }
            _ => {
                let function = Function::of(code).ok_or_else(unknown)?;
                map_layer(function, 0.75, 1.5, rows, length)
            }
        })
    }

    /// Runs the whole case, given as `layer`, on other activations and weights than its own if the caller wants.
    ///
    /// # Errors
    /// Returns the backend's error with the kernel's name.
    pub async fn dispatch(
        &self,
        backend: &dyn ComputeBackend,
        layer: &Layer,
        activations: &[u8],
        weights: &[u8],
    ) -> Result<Vec<u8>, String> {
        let [a, b, c] = layer.shape;
        let call = KernelCall {
            kernel: &layer.kernel,
            inputs: &[activations, weights, &layer.extra],
            parameters: &[self.rows, layer.columns, layer.positions, a, b, c],
            output_bytes: layer.output_bytes(self.rows),
            submission: 1,
        };
        let output = backend.dispatch(call).await;
        let output = output.map_err(|error| format!("{}: {error}", layer.kernel))?;
        Ok(output.bytes)
    }

    /// The case with the FP16 form of its weights (`A-057`): its layer and the weights.
    ///
    /// # Errors
    /// Returns the kernel's name if there is none like it.
    pub fn fp16_form(&self) -> Result<(Layer, Vec<u8>), String> {
        let kernel = self.kernel()?;
        let mut layer = self.layer()?;
        let columns = layer.weight_columns;
        let weights = crate::weights::dequantised(kernel.precision, columns, &self.weights()?);
        let precision = WeightPrecision::Fp16;
        layer.kernel = Kernel {
            precision,
            ..kernel
        }
        .name();
        layer.row_bytes = precision.row_bytes(columns);
        Ok((layer, weights))
    }

    /// Calls `run` with the whole case as one dispatch.
    ///
    /// # Errors
    /// Returns the kernel's name if there is none like it.
    pub fn with_call<T>(
        &self,
        submission: u32,
        run: impl FnOnce(KernelCall<'_>) -> T,
    ) -> Result<T, String> {
        let layer = self.layer()?;
        let (activations, weights) = (self.activations(), self.weights()?);
        let [a, b, c] = layer.shape;
        Ok(run(KernelCall {
            kernel: &self.kernel,
            inputs: &[&activations, &weights, &layer.extra],
            parameters: &[self.rows, layer.columns, layer.positions, a, b, c],
            output_bytes: layer.output_bytes(self.rows),
            submission,
        }))
    }
}

/// The table that gives each active voxel its 27 neighbours, in `[neighbour, position]` order. `active` holds the numbers of the active cells in `z`, `y`, `x` order, ascending.
#[must_use]
pub fn neighbours(grid: [u32; 3], active: &[u32]) -> Vec<u8> {
    let [depth, height, width] = grid;
    let mut table = Vec::with_capacity(active.len() * 4 * NEIGHBOURS as usize);
    for neighbour in 0..NEIGHBOURS {
        let steps = [neighbour / 9, neighbour / 3 % 3, neighbour % 3];
        for cell in active {
            let place = [cell / (height * width), cell / width % height, cell % width];
            // Every coordinate is one higher than the neighbour's, so that none is negative.
            let [z, y, x] = [0, 1, 2].map(|axis| place[axis] + steps[axis]);
            let inside = z > 0 && y > 0 && x > 0 && z <= depth && y <= height && x <= width;
            let found = inside
                .then(|| ((z - 1) * height + (y - 1)) * width + (x - 1))
                .and_then(|cell| active.binary_search(&cell).ok());
            table.extend(found.map_or(MISSING, |index| index as u32).to_le_bytes());
        }
    }
    table
}

/// A network whose weights lie in a file of the project's format.
#[derive(Clone)]
pub struct FileNetwork {
    layers: Vec<Layer>,
    input: Vec<u8>,
    tensors: Vec<Tensor>,
    file: Rc<dyn WeightFile>,
}

impl FileNetwork {
    /// Joins layers with the tensors that hold their weights, one for each layer in order.
    #[must_use]
    pub fn new(
        layers: Vec<Layer>,
        input: Vec<u8>,
        header: &Header,
        file: Rc<dyn WeightFile>,
    ) -> Self {
        Self {
            layers,
            input,
            tensors: header.tensors.clone(),
            file,
        }
    }

    /// Generates the network of `cases` with its weight file.
    ///
    /// # Errors
    /// Returns why a case is no layer.
    pub fn generate(cases: &[Case]) -> Result<Self, String> {
        Self::load(cases, weight_file(cases, VERSION)?)
    }

    /// Joins the layers of `cases` with a weight file, whose version is judged before anything else is read.
    ///
    /// # Errors
    /// Returns why the file is refused or a case is no layer.
    pub fn load(cases: &[Case], file: Vec<u8>) -> Result<Self, String> {
        let header = Header::read(&file, file.len() as u64).map_err(|error| error.to_string())?;
        let layers = cases.iter().map(Case::layer).collect::<Result<_, _>>()?;
        let input = cases.first().map(Case::activations).unwrap_or_default();
        Ok(Self::new(
            layers,
            input,
            &header,
            Rc::new(LoadedWeight(file.into())),
        ))
    }
}

/// Writes the generated weights of `cases` as a file of the project's format.
///
/// # Errors
/// Returns why a case has no weights.
pub fn weight_file(cases: &[Case], version: ContractVersion) -> Result<Vec<u8>, String> {
    let mut tensors = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let kernel = case.kernel()?;
        let (rows, columns) = case.weight_shape(kernel.operator);
        let tensor = Tensor {
            name: format!("{index}"),
            precision: kernel.precision,
            rows,
            columns,
            offset: 0,
        };
        tensors.push((tensor, case.weights()?));
    }
    let tensors: Vec<_> = tensors
        .iter()
        .map(|(tensor, bytes)| (tensor.clone(), bytes.as_slice()))
        .collect();
    write(&tensors, version).map_err(|error: WeightError| error.to_string())
}

impl Network for FileNetwork {
    fn layers(&self) -> &[Layer] {
        &self.layers
    }

    fn input(&self) -> &[u8] {
        &self.input
    }

    fn weights<'a>(
        &'a self,
        context: &'a dyn StageContext,
        layer: usize,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let times = self.layers[layer].weight_rows;
        let rows = rows.start * times..rows.end * times;
        let offset = self.tensors[layer].range(&rows).start;
        self.file.read(context, offset, target)
    }
}

impl Case {
    /// How far an output of this case is from a reference: nothing or infinitely far for a kernel that computes with whole numbers, whose small indices would vanish beside its large distances, and [`deviation`] for any other.
    #[must_use]
    pub fn deviation(&self, output: &[u8], reference: &[u8]) -> f64 {
        let whole = self
            .kernel()
            .is_ok_and(|kernel| kernel.operator == Operator::Nearest);
        match (whole, output == reference && !reference.is_empty()) {
            (true, true) => 0.0,
            (true, false) => f64::INFINITY,
            (false, _) => deviation(output, reference),
        }
    }
}

/// The root-mean-square difference of two outputs as a share of the reference's own root mean square. Outputs of different length, or with a number that is not finite, are infinitely far apart.
#[must_use]
pub fn deviation(output: &[u8], reference: &[u8]) -> f64 {
    if output.len() != reference.len() || reference.is_empty() {
        return f64::INFINITY;
    }
    let (mut error, mut size) = (0.0, 0.0);
    for (own, other) in floats(output).into_iter().zip(floats(reference)) {
        if !own.is_finite() || !other.is_finite() {
            return f64::INFINITY;
        }
        error += (f64::from(own) - f64::from(other)).powi(2);
        size += f64::from(other).powi(2);
    }
    if size == 0.0 {
        return if error == 0.0 { 0.0 } else { f64::INFINITY };
    }
    (error / size).sqrt()
}
