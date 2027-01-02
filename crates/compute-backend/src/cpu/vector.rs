//! The kernels' inner loops, compiled once for each vector path of the processor (`A-072`).
//!
//! The loops are plain Rust that the compiler vectorises. A sum over several numbers is split into a fixed number of lanes, so the order of additions is the same on every path, and only fused operations and `exp` make the results differ.

use super::numbers::{Place, compute, convolve, product as product_of_pair};
use super::stereo::{Pair, nearest, plane_costs};
use crate::kernel::{Checked, MISSING, NEIGHBOURS, Operator};
use crate::weights::unpack_row;

/// The instructions that the inner loops may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VectorPath {
    /// What every processor of the architecture has, without fused operations.
    Scalar,
    /// 128-bit vectors with fused operations on aarch64.
    Neon,
    /// 256-bit vectors with fused operations on x86-64.
    Avx2,
    /// 512-bit vectors on x86-64.
    Avx512,
    /// 128-bit vectors in WebAssembly, where the module was compiled for them.
    Simd128,
}

impl VectorPath {
    /// Every path.
    pub const ALL: &'static [Self] = &[
        Self::Scalar,
        Self::Neon,
        Self::Avx2,
        Self::Avx512,
        Self::Simd128,
    ];

    /// Whether this processor and this build have the path.
    #[must_use]
    pub fn is_available(self) -> bool {
        match self {
            // A module that was compiled for vectors has them in every loop.
            Self::Scalar => !cfg!(all(target_family = "wasm", target_feature = "simd128")),
            Self::Neon => cfg!(target_arch = "aarch64"),
            #[cfg(target_arch = "x86_64")]
            Self::Avx2 => is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"),
            #[cfg(target_arch = "x86_64")]
            Self::Avx512 => {
                is_x86_feature_detected!("avx512f")
                    && is_x86_feature_detected!("avx512vl")
                    && is_x86_feature_detected!("fma")
            }
            #[cfg(not(target_arch = "x86_64"))]
            Self::Avx2 | Self::Avx512 => false,
            Self::Simd128 => cfg!(all(target_family = "wasm", target_feature = "simd128")),
        }
    }

    /// The widest available path.
    #[must_use]
    pub fn best() -> Self {
        let mut paths = Self::ALL.iter().rev();
        let best = paths.find(|path| path.is_available());
        best.copied().unwrap_or(Self::Scalar)
    }
}

/// The inputs of a dispatch as numbers.
pub struct Inputs<'a> {
    /// The checked call.
    pub call: Checked<'a>,
    /// The activations. For a sparse convolution each channel has one more position, which is 0.
    pub activations: Vec<f32>,
    /// The neighbour table, in which a missing neighbour is that further position.
    pub neighbours: Vec<u32>,
    /// The two views of a plane cost.
    pub pair: Option<Pair<'a>>,
    /// The window of a two-dimensional convolution.
    pub window: Option<Place>,
}

impl<'a> Inputs<'a> {
    /// Reads the inputs of `call`.
    #[must_use]
    pub fn new(call: Checked<'a>) -> Self {
        if call.kernel.operator.is_stereo() {
            let pair = call.kernel.operator == Operator::PlaneCost;
            return Self {
                activations: Vec::new(),
                neighbours: Vec::new(),
                pair: pair.then(|| Pair::new(&call)),
                window: None,
                call,
            };
        }
        let mut activations = crate::kernel::floats(call.activations);
        let mut neighbours = Vec::new();
        if call.kernel.operator == Operator::SparseConvolution {
            let channels = activations.chunks_exact(call.positions as usize);
            let padded = channels.flat_map(|channel| channel.iter().copied().chain([0.0]));
            activations = padded.collect();
            let words = call.neighbours.as_chunks::<4>().0.iter();
            let indices = words.map(|word| match u32::from_le_bytes(*word) {
                MISSING => call.positions,
                index => index.min(call.positions),
            });
            neighbours = indices.collect();
        }
        Self {
            window: Place::new(&call),
            call,
            activations,
            neighbours,
            pair: None,
        }
    }

    /// The output rows that one task computes.
    #[must_use]
    pub const fn rows_together(&self) -> u32 {
        match self.call.kernel.operator {
            Operator::Attention => self.call.shape[0],
            _ => 1,
        }
    }

    /// The numbers that one task needs beside its output.
    #[must_use]
    pub const fn scratch(call: &Checked<'_>) -> u64 {
        let weights = call.weight_columns() as u64;
        match call.kernel.operator {
            Operator::Attention => weights + (3 * call.shape[0] as u64 + 1) * call.positions as u64,
            Operator::Nearest | Operator::PlaneCost => 0,
            _ => weights,
        }
    }
}

/// Computes the output rows of one task on `path`, which must be available.
#[allow(unsafe_code)]
pub fn task(path: VectorPath, inputs: &Inputs<'_>, task: u32, output: &mut [f32]) {
    match path {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: the caller gives only paths for which `is_available` has found these features.
        VectorPath::Avx2 => unsafe { avx2(inputs, task, output) },
        #[cfg(target_arch = "x86_64")]
        // SAFETY: as above.
        VectorPath::Avx512 => unsafe { avx512(inputs, task, output) },
        VectorPath::Neon => rows::<true>(inputs, task, output),
        _ => rows::<false>(inputs, task, output),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn avx2(inputs: &Inputs<'_>, task: u32, output: &mut [f32]) {
    rows::<true>(inputs, task, output);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512vl,avx2,fma")]
fn avx512(inputs: &Inputs<'_>, task: u32, output: &mut [f32]) {
    rows::<true>(inputs, task, output);
}

#[inline(always)]
fn rows<const FUSED: bool>(inputs: &Inputs<'_>, task: u32, output: &mut [f32]) {
    let call = &inputs.call;
    match (call.kernel.operator, &inputs.pair) {
        (Operator::Nearest, _) => return nearest(call, task as usize, output),
        (_, Some(pair)) => return plane_costs::<FUSED>(call, pair, task as usize, output),
        _ => {}
    }
    let stride = call.kernel.precision.row_bytes(call.weight_columns()) as usize;
    let mut weights = vec![0.0; call.weight_columns() as usize];
    let mut unpack = |row: usize| {
        let row = &call.weights[row * stride..(row + 1) * stride];
        unpack_row(call.kernel.precision, row, &mut weights);
        std::mem::take(&mut weights)
    };
    let task = task as usize;
    match call.kernel.operator {
        Operator::MatrixProduct => product::<FUSED>(&unpack(task), &inputs.activations, output),
        Operator::DenseConvolution => dense::<FUSED>(&unpack(task), inputs, output),
        Operator::SparseConvolution => sparse::<FUSED>(&unpack(task), inputs, output),
        Operator::Attention => attention::<FUSED>(inputs, task, stride, output),
        Operator::Convolution => {
            if let Some(window) = &inputs.window {
                convolve::<FUSED>(&unpack(task), window, &inputs.activations, output);
            }
        }
        Operator::Product => {
            product_of_pair::<FUSED>(call, &unpack(task), &inputs.activations, output);
        }
        // Two are done above, and the others work on single numbers.
        _ => compute::<FUSED>(call, &unpack(task), &inputs.activations, output),
    }
}

/// Adds `factor` times `source` to `target`.
#[inline(always)]
pub(super) fn add<const FUSED: bool>(target: &mut [f32], factor: f32, source: &[f32]) {
    for (target, source) in target.iter_mut().zip(source) {
        *target = if FUSED {
            source.mul_add(factor, *target)
        } else {
            *target + factor * *source
        };
    }
}

/// One row of a product: the sum of each channel of `activations` times its weight.
#[inline(always)]
fn product<const FUSED: bool>(weights: &[f32], activations: &[f32], output: &mut [f32]) {
    output.fill(0.0);
    for (weight, channel) in weights.iter().zip(activations.chunks_exact(output.len())) {
        add::<FUSED>(output, *weight, channel);
    }
}

#[inline(always)]
fn dense<const FUSED: bool>(weights: &[f32], inputs: &Inputs<'_>, output: &mut [f32]) {
    let [_, height, width] = inputs.call.shape.map(|side| side as usize);
    let line = |z: usize, y: usize| (z * height + y) * width;
    output.fill(0.0);
    let channels = inputs.activations.chunks_exact(output.len());
    for (weights, channel) in weights
        .as_chunks::<{ NEIGHBOURS as usize }>()
        .0
        .iter()
        .zip(channels)
    {
        for (neighbour, weight) in weights.iter().enumerate() {
            let (dz, dy, dx) = (neighbour / 9, neighbour / 3 % 3, neighbour % 3);
            // A neighbour before or behind the grid is 0 and adds nothing.
            let from = [1 - dx.min(1), dx.max(1) - 1];
            let length = width - usize::from(dx != 1);
            for (index, target) in output.chunks_exact_mut(width).enumerate() {
                let (z, y) = (index / height + dz, index % height + dy);
                if z == 0 || y == 0 || y > height {
                    continue;
                }
                let start = line(z - 1, y - 1) + from[1];
                let Some(source) = channel.get(start..start + length) else {
                    continue;
                };
                add::<FUSED>(&mut target[from[0]..from[0] + length], *weight, source);
            }
        }
    }
}

#[inline(always)]
fn sparse<const FUSED: bool>(weights: &[f32], inputs: &Inputs<'_>, output: &mut [f32]) {
    output.fill(0.0);
    let channels = inputs.activations.chunks_exact(output.len() + 1);
    for (weights, channel) in weights
        .as_chunks::<{ NEIGHBOURS as usize }>()
        .0
        .iter()
        .zip(channels)
    {
        let tables = inputs.neighbours.chunks_exact(output.len());
        for (weight, table) in weights.iter().zip(tables) {
            for (target, index) in output.iter_mut().zip(table) {
                let source = channel[*index as usize];
                *target = if FUSED {
                    source.mul_add(*weight, *target)
                } else {
                    *target + *weight * source
                };
            }
        }
    }
}

#[inline(always)]
fn attention<const FUSED: bool>(
    inputs: &Inputs<'_>,
    head: usize,
    stride: usize,
    output: &mut [f32],
) {
    let call = &inputs.call;
    let (positions, size) = (call.positions as usize, call.shape[0] as usize);
    let mut projected = vec![0.0; 3 * size * positions];
    let mut weights = vec![0.0; call.columns as usize];
    for (row, target) in projected.chunks_exact_mut(positions).enumerate() {
        let start = (head * 3 * size + row) * stride;
        let row = &call.weights[start..start + stride];
        unpack_row(call.kernel.precision, row, &mut weights);
        product::<FUSED>(&weights, &inputs.activations, target);
    }
    let (queries, rest) = projected.split_at(size * positions);
    let (keys, values) = rest.split_at(size * positions);
    let scale = 1.0 / (size as f32).sqrt();
    let mut scores = vec![0.0; positions];
    for position in 0..positions {
        scores.fill(0.0);
        for (query, key) in queries
            .chunks_exact(positions)
            .zip(keys.chunks_exact(positions))
        {
            add::<FUSED>(&mut scores, query[position] * scale, key);
        }
        let largest = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for score in &mut scores {
            *score = (*score - largest).exp();
        }
        let total = lanes::<FUSED>(&scores, |_| 1.0);
        for (row, value) in values.chunks_exact(positions).enumerate() {
            let sum = lanes::<FUSED>(&scores, |index| value[index]);
            output[row * positions + position] = sum / total;
        }
    }
}

/// The sum of each number times its factor, in 16 lanes that are added up in order.
#[inline(always)]
pub(super) fn lanes<const FUSED: bool>(numbers: &[f32], factor: impl Fn(usize) -> f32) -> f32 {
    const LANES: usize = 16;
    let mut sums = [0.0f32; LANES];
    let (whole, rest) = numbers.as_chunks::<LANES>();
    for (block, numbers) in whole.iter().enumerate() {
        for lane in 0..LANES {
            let factor = factor(block * LANES + lane);
            sums[lane] = if FUSED {
                numbers[lane].mul_add(factor, sums[lane])
            } else {
                sums[lane] + numbers[lane] * factor
            };
        }
    }
    for (lane, number) in rest.iter().enumerate() {
        sums[lane] += number * factor(whole.len() * LANES + lane);
    }
    sums.iter().sum()
}
