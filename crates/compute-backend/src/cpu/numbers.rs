//! The kernels on single numbers and the two-dimensional convolution, whose layouts are in `orchestrator::neural`.

use orchestrator::neural::{Function, Merge, WINDOW_WORDS};

use super::vector::{add, lanes};
use crate::kernel::{Checked, Operator, words};

/// The window of a two-dimensional convolution.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    input: [usize; 2],
    across: usize,
    kernel: [usize; 2],
    strides: [usize; 2],
    dilations: [usize; 2],
    start: [i64; 2],
}

impl Place {
    /// Reads the window of a checked call, or gives `None` for another operator.
    #[must_use]
    pub fn new(call: &Checked<'_>) -> Option<Self> {
        if call.kernel.operator != Operator::Convolution {
            return None;
        }
        let window: [u32; WINDOW_WORDS] = words(call.neighbours).try_into().ok()?;
        let [height, width, across, down, right, apart, aside, top, left] = window;
        Some(Self {
            input: [height, width].map(|side| side as usize),
            across: across as usize,
            kernel: [call.shape[0], call.shape[1]].map(|side| side as usize),
            strides: [down, right].map(|step| step as usize),
            dilations: [apart, aside].map(|step| step as usize),
            start: [top, left].map(|place| i64::from(place.cast_signed())),
        })
    }
}

/// One output channel of a two-dimensional convolution.
#[inline(always)]
pub fn convolve<const FUSED: bool>(
    weights: &[f32],
    place: &Place,
    activations: &[f32],
    output: &mut [f32],
) {
    let [height, width] = place.input;
    let [high, wide] = place.kernel;
    output.fill(0.0);
    let channels = activations.chunks_exact(height * width);
    for (weights, channel) in weights.chunks_exact(high * wide).zip(channels) {
        for (index, weight) in weights.iter().enumerate() {
            let (down, right) = (index / wide, index % wide);
            let left = place.start[1] + (right * place.dilations[1]) as i64;
            let step = place.strides[1];
            // The places of a line whose number lies inside the image.
            let first = (-left).max(0).cast_unsigned().div_ceil(step as u64) as usize;
            let room = width as i64 - left;
            let end = room.max(0).cast_unsigned().div_ceil(step as u64) as usize;
            let end = end.min(place.across);
            if first >= end {
                continue;
            }
            let from = (left + (first * step) as i64) as usize;
            for (line, target) in output.chunks_exact_mut(place.across).enumerate() {
                let line =
                    place.start[0] + (line * place.strides[0] + down * place.dilations[0]) as i64;
                if line < 0 || line >= height as i64 {
                    continue;
                }
                let source = &channel[line as usize * width + from..][..width - from];
                let target = &mut target[first..end];
                if step == 1 {
                    add::<FUSED>(target, *weight, source);
                    continue;
                }
                for (target, source) in target.iter_mut().zip(source.iter().step_by(step)) {
                    *target = if FUSED {
                        source.mul_add(*weight, *target)
                    } else {
                        *target + *weight * *source
                    };
                }
            }
        }
    }
}

/// One output row of an operator on single numbers. `row` is its weight row, and `shared` the activations.
#[inline(always)]
pub fn compute<const FUSED: bool>(
    call: &Checked<'_>,
    row: &[f32],
    shared: &[f32],
    output: &mut [f32],
) {
    let [first, low, high] = call.shape;
    match call.kernel.operator {
        Operator::Map => {
            let (low, high) = (f32::from_bits(low), f32::from_bits(high));
            if let Some(function) = Function::of(first) {
                map(function, low, high, row, output);
            }
        }
        Operator::Combine => {
            if let Some(merge) = Merge::of(first) {
                combine(merge, row, output);
            }
        }
        Operator::Blend => {
            output.fill(0.0);
            let parts = row.chunks_exact(output.len());
            for (part, weights) in parts.zip(shared.chunks_exact(output.len())) {
                for ((target, number), weight) in output.iter_mut().zip(part).zip(weights) {
                    *target = if FUSED {
                        number.mul_add(*weight, *target)
                    } else {
                        *target + number * weight
                    };
                }
            }
        }
        Operator::Softmax => {
            let largest = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            for (target, number) in output.iter_mut().zip(row) {
                *target = (number - largest).exp();
            }
            let total = lanes::<FUSED>(output, |_| 1.0);
            for target in output {
                *target /= total;
            }
        }
        Operator::Normalise => {
            let count = row.len() as f32;
            let mean = lanes::<FUSED>(row, |_| 1.0) / count;
            for (target, number) in output.iter_mut().zip(row) {
                *target = number - mean;
            }
            let squares = lanes::<FUSED>(output, |index| output[index]);
            let size = (squares / count + f32::from_bits(first)).sqrt();
            for target in output {
                *target /= size;
            }
        }
        Operator::Summary => {
            let ends = row.iter().fold([0.0_f32; 2], |[least, largest], number| {
                [least.min(*number), largest.max(*number)]
            });
            let mean = lanes::<FUSED>(row, |_| 1.0) / row.len() as f32;
            for (target, number) in output.iter_mut().zip([ends[0], ends[1], mean]) {
                *target = number;
            }
        }
        Operator::Quantise => {
            let [least, largest] = shared else { return };
            let step = (largest - least) / 255.0;
            let step = if step == 0.0 { 1.0 } else { step };
            let zero = (-least / step).clamp(0.0, 255.0).round_ties_even();
            for (target, number) in output.iter_mut().zip(row) {
                let place = (number / step).round_ties_even() + zero;
                *target = place.clamp(0.0, 255.0) - zero;
            }
        }
        // The others have rows of stored weights, or more than one row in what they read.
        _ => {}
    }
}

/// One row of the product of two computed matrices. The first word of `row` is the number of the right one.
#[inline(always)]
pub fn product<const FUSED: bool>(
    call: &Checked<'_>,
    row: &[f32],
    right: &[f32],
    output: &mut [f32],
) {
    let Some((number, row)) = row.split_first() else {
        return;
    };
    let size = row.len() * call.positions as usize;
    let start = number.to_bits() as usize * size;
    output.fill(0.0);
    let lines = right[start..start + size].chunks_exact(output.len());
    for (factor, line) in row.iter().zip(lines) {
        add::<FUSED>(output, *factor, line);
    }
}

/// The error function by formula 7.1.26 of Abramowitz and Stegun, whose error is below 1.5e-7.
#[inline(always)]
fn error_function(number: f32) -> f32 {
    let size = number.abs();
    let part = 1.0 / (1.0 + 0.327_591_1 * size);
    let sum = ((((1.061_405_4 * part - 1.453_152) * part + 1.421_413_7) * part - 0.284_496_74)
        * part
        + 0.254_829_6)
        * part;
    (1.0 - sum * (-size * size).exp()).copysign(number)
}

#[inline(always)]
fn each(row: &[f32], output: &mut [f32], function: impl Fn(f32) -> f32) {
    for (target, number) in output.iter_mut().zip(row) {
        *target = function(*number);
    }
}

#[inline(always)]
fn map(function: Function, low: f32, high: f32, row: &[f32], output: &mut [f32]) {
    match function {
        Function::Relu => each(row, output, |number| number.max(0.0)),
        Function::Sigmoid => each(row, output, |number| 1.0 / (1.0 + (-number).exp())),
        Function::Erf => each(row, output, error_function),
        Function::Exp => each(row, output, f32::exp),
        Function::Sqrt => each(row, output, f32::sqrt),
        Function::Sin => each(row, output, f32::sin),
        Function::Cos => each(row, output, f32::cos),
        Function::Floor => each(row, output, f32::floor),
        Function::Negate => each(row, output, |number| -number),
        Function::Not => each(row, output, |number| f32::from(number == 0.0)),
        Function::Line => each(row, output, |number| number * low + high),
        Function::Clip => each(row, output, |number| number.max(low).min(high)),
    }
}

/// The first number to the power of the second. A square is exact for a negative number too, of which a GPU has no other power.
#[inline(always)]
fn power(one: f32, two: f32) -> f32 {
    if two == 2.0 { one * one } else { one.powf(two) }
}

#[inline(always)]
fn combine(merge: Merge, row: &[f32], output: &mut [f32]) {
    let length = output.len();
    let mut parts = row.chunks_exact(length);
    let two = |output: &mut [f32], function: fn(f32, f32) -> f32| {
        let (one, other) = row.split_at(length);
        for ((target, one), other) in output.iter_mut().zip(one).zip(other) {
            *target = function(*one, *other);
        }
    };
    match merge {
        Merge::Add => two(output, |one, other| one + other),
        Merge::Subtract => two(output, |one, other| one - other),
        Merge::Multiply => two(output, |one, other| one * other),
        Merge::Divide => two(output, |one, other| one / other),
        Merge::Power => two(output, power),
        Merge::Equal => two(output, |one, other| f32::from(one == other)),
        Merge::AtLeast => two(output, |one, other| f32::from(one >= other)),
        Merge::Above => two(output, |one, other| f32::from(one > other)),
        Merge::Below => two(output, |one, other| f32::from(one < other)),
        Merge::Modulo => two(output, |one, other| one - other * (one / other).floor()),
        Merge::Choose => {
            let (chosen, rest) = row.split_at(length);
            let (one, other) = rest.split_at(length);
            for (index, target) in output.iter_mut().enumerate() {
                let taken = if chosen[index] == 0.0 { other } else { one };
                *target = taken[index];
            }
        }
        Merge::Largest | Merge::Smallest => {
            if let Some(first) = parts.next() {
                output.copy_from_slice(first);
            }
            for part in parts {
                for (target, number) in output.iter_mut().zip(part) {
                    *target = if merge == Merge::Largest {
                        target.max(*number)
                    } else {
                        target.min(*number)
                    };
                }
            }
        }
    }
}
