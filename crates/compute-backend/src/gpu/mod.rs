//! The kernels as steps that every GPU backend runs: unpack a weight tile, gather the inputs of a range of positions, multiply, and for attention the scores.
//!
//! A backend only has to allocate buffers, run steps in order, and read the output. Those with matrix units replace the step [`Step::Multiply`].

#[cfg(any(target_os = "linux", windows))]
pub mod cuda;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod metal;
#[cfg(not(target_family = "wasm"))]
pub mod native;
pub mod portable;
#[cfg(not(target_family = "wasm"))]
mod translate;
#[cfg(any(target_os = "linux", target_os = "android", windows))]
pub mod vulkan;

use core_contracts::component::{BackendError, KernelCall};
use orchestrator::compute::OUTPUT_TAIL;

use crate::kernel::{Checked, Operator, WeightPrecision};

/// The text of every step.
const SOURCE: &str = include_str!("steps.wgsl");

/// One kind of step, and the name of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    /// Unpacks a weight tile of this precision.
    Unpack(WeightPrecision),
    /// Gathers the inputs of this operator.
    Gather(Operator),
    /// Multiplies two matrices.
    Multiply,
    /// Copies, scales, and turns a matrix.
    Halve,
    /// Turns scores into weights.
    Softmax,
    /// Finds the two nearest descriptors.
    Nearest,
    /// Scores planes.
    PlaneCost,
    /// Computes this operator on single numbers.
    Numbers(Operator),
    /// Writes the number of the submission.
    Number,
}

impl Step {
    /// Every step.
    pub const ALL: &'static [Self] = &[
        Self::Unpack(WeightPrecision::Fp16),
        Self::Unpack(WeightPrecision::Int8),
        Self::Unpack(WeightPrecision::Int4),
        Self::Unpack(WeightPrecision::Int8Fine),
        Self::Unpack(WeightPrecision::Int4Fine),
        Self::Gather(Operator::MatrixProduct),
        Self::Gather(Operator::DenseConvolution),
        Self::Gather(Operator::SparseConvolution),
        Self::Gather(Operator::Convolution),
        Self::Multiply,
        Self::Halve,
        Self::Softmax,
        Self::Nearest,
        Self::PlaneCost,
        Self::Numbers(Operator::Product),
        Self::Numbers(Operator::Softmax),
        Self::Numbers(Operator::Normalise),
        Self::Numbers(Operator::Summary),
        Self::Numbers(Operator::Map),
        Self::Numbers(Operator::Combine),
        Self::Numbers(Operator::Blend),
        Self::Numbers(Operator::Quantise),
        Self::Number,
    ];

    /// The parts of the text that make up the step.
    const fn parts(self) -> &'static [&'static str] {
        match self {
            // Words that are read as they are need no such step.
            Self::Unpack(WeightPrecision::Fp32) => &[],
            Self::Unpack(WeightPrecision::Int8Fine) => &["unpack", "unpack-int8-32"],
            Self::Unpack(WeightPrecision::Int4Fine) => &["unpack", "unpack-int4-32"],
            Self::Unpack(WeightPrecision::Fp16) => &["unpack", "unpack-fp16"],
            Self::Unpack(WeightPrecision::Int8) => &["unpack", "unpack-int8"],
            Self::Unpack(WeightPrecision::Int4) => &["unpack", "unpack-int4"],
            Self::Gather(Operator::DenseConvolution) => &["gather", "gather-dense"],
            Self::Gather(Operator::SparseConvolution) => &["gather", "gather-sparse"],
            Self::Gather(Operator::Convolution) => &["gather", "gather-image"],
            Self::Gather(_) => &["gather", "gather-plain"],
            Self::Numbers(Operator::Product) => &["product"],
            Self::Numbers(Operator::Softmax) => &["numbers", "rows", "shares"],
            Self::Numbers(Operator::Normalise) => &["numbers", "rows", "normalise"],
            Self::Numbers(Operator::Summary) => &["numbers", "rows", "summary"],
            Self::Numbers(Operator::Map) => &["numbers", "places", "map"],
            Self::Numbers(Operator::Combine) => &["numbers", "places", "combine"],
            Self::Numbers(Operator::Blend) => &["numbers", "places", "blend"],
            Self::Numbers(Operator::Quantise) => &["numbers", "places", "quantise"],
            // The others have stored weights or belong to measured reconstruction.
            Self::Numbers(_) => &[],
            Self::Multiply => &["multiply"],
            Self::Halve => &["halve"],
            Self::Softmax => &["softmax"],
            Self::Nearest => &["nearest"],
            Self::PlaneCost => &["plane-cost"],
            Self::Number => &["number"],
        }
    }

    /// The name of the step.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.parts().last().copied().unwrap_or_default()
    }

    /// The step's text in WGSL, with matrices in FP16 or FP32.
    #[must_use]
    pub fn wgsl(self, real: Real) -> String {
        text(real, self.parts())
    }
}

/// The WGSL text of the named parts, with what every step shares.
fn text(real: Real, parts: &[&str]) -> String {
    let mut text = match real {
        Real::Half => "enable f16;\nalias real = f16;\n",
        Real::Single => "alias real = f32;\n",
    }
    .to_owned();
    for (index, part) in SOURCE.split("//:").enumerate() {
        let (name, body) = part.split_once('\n').unwrap_or((part, ""));
        if index == 0 {
            text.push_str(part);
        } else if parts.contains(&name) {
            text.push_str(body);
        }
    }
    text
}

/// The type of the matrices between the steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Real {
    /// FP16, where the device computes with it.
    Half,
    /// FP32, to which FP16 weights are widened tile by tile (`A-125`).
    Single,
}

impl Real {
    /// The size of one number in bytes.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Half => 2,
            Self::Single => 4,
        }
    }
}

/// What a buffer holds before the first step.
#[derive(Clone, Copy, Debug)]
pub enum Content<'a> {
    /// These bytes. No step writes to it.
    Given(&'a [u8]),
    /// Nothing. Steps write to it.
    Written(u64),
}

impl Content<'_> {
    /// The size of the buffer in bytes. No buffer is empty, because no interface allows one.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        let bytes = match self {
            Self::Given(bytes) => bytes.len() as u64,
            Self::Written(bytes) => *bytes,
        };
        if bytes < 4 {
            4
        } else {
            bytes.next_multiple_of(4)
        }
    }
}

/// One run of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pass {
    /// The step.
    pub step: Step,
    /// Its parameters.
    pub parameters: [u32; 8],
    /// The numbers of its two source buffers. A step with one source names it twice.
    pub sources: [usize; 2],
    /// The number of its target buffer.
    pub target: usize,
    /// The workgroups of the WGSL text along two axes.
    pub groups: [u32; 2],
}

/// The buffers and passes of one dispatch.
#[derive(Clone, Debug)]
pub struct Program<'a> {
    /// The type of the matrices between the steps.
    pub real: Real,
    /// The buffers.
    pub buffers: Vec<Content<'a>>,
    /// The passes in order. Each one sees all that those before it wrote.
    pub passes: Vec<Pass>,
    /// The number of the buffer that holds the output, followed by the number of the submission.
    pub output: usize,
    /// The size of the output without what follows it, in bytes.
    pub output_bytes: u64,
}

/// What a device allows a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    /// The type of the matrices between the steps.
    pub real: Real,
    /// The largest buffer in bytes.
    pub buffer: u64,
    /// The largest buffer in bytes that holds inputs or scores between two steps.
    pub scratch: u64,
}

/// The numbers of one row that a workgroup writes.
const ROWS: u32 = 64;
/// The groups along the first axis of a step that has one group for each row.
const GROUPS_ACROSS: u32 = 1024;

struct Builder<'a> {
    program: Program<'a>,
}

impl<'a> Builder<'a> {
    fn buffer(&mut self, content: Content<'a>) -> usize {
        self.program.buffers.push(content);
        self.program.buffers.len() - 1
    }

    fn matrix(&mut self, rows: u32, columns: u32, bytes: u64) -> usize {
        self.buffer(Content::Written(
            u64::from(rows) * u64::from(columns) * bytes,
        ))
    }

    fn pass(
        &mut self,
        step: Step,
        parameters: &[u32],
        sources: [usize; 2],
        target: usize,
        groups: [u32; 2],
    ) {
        let mut all = [0; 8];
        all[..parameters.len()].copy_from_slice(parameters);
        self.program.passes.push(Pass {
            step,
            parameters: all,
            sources,
            target,
            groups,
        });
    }
}

impl<'a> Program<'a> {
    /// Plans the dispatch of `call` within what the device allows.
    ///
    /// # Errors
    /// Returns [`BackendError::LimitTooLow`] if a buffer cannot be made small enough, and what [`Checked::new`] refuses.
    pub fn new(call: &KernelCall<'a>, allowance: Allowance) -> Result<Self, BackendError> {
        let checked = Checked::new(call)?;
        let real = allowance.real;
        let mut builder = Builder {
            program: Self {
                real,
                buffers: Vec::new(),
                passes: Vec::new(),
                output: 0,
                output_bytes: call.output_bytes,
            },
        };
        let output = builder.buffer(Content::Written(call.output_bytes + OUTPUT_TAIL));
        let stored = builder.buffer(Content::Given(checked.weights));
        let activations = builder.buffer(Content::Given(checked.activations));
        if checked.kernel.operator.is_stereo() {
            builder.stereo(&checked, [stored, activations], output);
            return builder.finish(call, stored, allowance);
        }
        if checked.kernel.operator.is_on_numbers() {
            builder.numbers(&checked, [stored, activations], output);
            return builder.finish(call, stored, allowance);
        }
        let neighbours = match checked.neighbours {
            [] => activations,
            table => builder.buffer(Content::Given(table)),
        };
        let (rows, columns) = (checked.weight_rows(), checked.weight_columns());
        let precision = checked.kernel.precision;
        let plain = precision == WeightPrecision::Fp16 && columns.is_multiple_of(2);
        let weights = if plain && real == Real::Half {
            // The stored rows are the matrix already.
            stored
        } else {
            let unpacked = builder.matrix(rows, columns, real.bytes());
            let words = precision.row_bytes(columns) / 4;
            builder.pass(
                Step::Unpack(precision),
                &[rows, columns, words as u32],
                [stored, stored],
                unpacked,
                [columns.div_ceil(ROWS), rows],
            );
            unpacked
        };
        let scratch = allowance.scratch.min(allowance.buffer);
        let sources = [activations, neighbours];
        if checked.kernel.operator == Operator::Attention {
            builder.attention(&checked, weights, sources, scratch)?;
        } else {
            builder.product(&checked, weights, sources, output, scratch)?;
        }
        builder.finish(call, stored, allowance)
    }

    /// The bytes of every buffer, and of the copy through which the processor reads the output.
    #[must_use]
    pub fn footprint(&self) -> u64 {
        let buffers: u64 = self.buffers.iter().map(Content::bytes).sum();
        buffers + self.buffers[self.output].bytes()
    }

    /// Divides the bytes read back into the output and the number behind it.
    #[must_use]
    pub fn split(&self, read: &[u8]) -> (Vec<u8>, u32) {
        let (output, rest) = read.split_at(read.len().min(self.output_bytes as usize));
        let number = rest.first_chunk().copied().map_or(0, u32::from_le_bytes);
        (output.to_vec(), number)
    }
}

impl<'a> Builder<'a> {
    /// Ends a program with the number of its submission, and checks that its buffers fit.
    fn finish(
        mut self,
        call: &KernelCall<'_>,
        source: usize,
        allowance: Allowance,
    ) -> Result<Program<'a>, BackendError> {
        let place = (call.output_bytes / 4) as u32;
        let output = self.program.output;
        self.pass(
            Step::Number,
            &[call.submission, place],
            [source; 2],
            output,
            [1, 1],
        );
        let program = self.program;
        let largest = program.buffers.iter().map(Content::bytes).max();
        let largest = largest.unwrap_or_default();
        if largest > allowance.buffer {
            return Err(BackendError::LimitTooLow {
                needed: largest,
                granted: allowance.buffer,
            });
        }
        Ok(program)
    }

    /// The one pass of a kernel of measured reconstruction.
    fn stereo(&mut self, call: &Checked<'_>, sources: [usize; 2], output: usize) {
        let (rows, outputs) = (call.rows, call.outputs());
        if call.kernel.operator == Operator::Nearest {
            // One group finds the neighbours of one descriptor.
            let parameters = [rows, call.positions, GROUPS_ACROSS];
            self.pass(Step::Nearest, &parameters, sources, output, spread(rows));
        } else {
            let [width, height, parity] = call.shape;
            let parameters = [rows, outputs, width, height, parity];
            let groups = [outputs.div_ceil(ROWS), rows];
            self.pass(Step::PlaneCost, &parameters, sources, output, groups);
        }
    }
}

/// Lays groups out along two axes, of which none may have more than 65,535.
fn spread(groups: u32) -> [u32; 2] {
    [groups.min(GROUPS_ACROSS), groups.div_ceil(GROUPS_ACROSS)]
}

/// Divides `count` columns into ranges whose matrix with `rows` rows stays within `bytes`.
fn ranges(
    rows: u32,
    count: u32,
    number: u64,
    bytes: u64,
) -> Result<impl Iterator<Item = (u32, u32)>, BackendError> {
    let column = u64::from(rows) * number;
    let width = (bytes / column).min(u64::from(count)) as u32;
    if width == 0 {
        return Err(BackendError::LimitTooLow {
            needed: column,
            granted: bytes,
        });
    }
    let starts = (0..count).step_by(width as usize);
    Ok(starts.map(move |start| (start, width.min(count - start))))
}

impl Builder<'_> {
    /// The one pass of a kernel on single numbers.
    fn numbers(&mut self, call: &Checked<'_>, sources: [usize; 2], output: usize) {
        let operator = call.kernel.operator;
        let (rows, length) = (call.rows, call.outputs());
        let [first, second, third] = call.shape;
        let all = rows * length;
        let (parameters, groups) = match operator {
            Operator::Product => (
                [rows, second, length, 0, 0, 0],
                [length.div_ceil(8), rows.div_ceil(8)],
            ),
            Operator::Softmax | Operator::Normalise | Operator::Summary => (
                [rows, call.positions, GROUPS_ACROSS, first, 0, 0],
                spread(rows),
            ),
            Operator::Combine | Operator::Blend => (
                [all, length, GROUPS_ACROSS, call.columns, first, 0],
                spread(all.div_ceil(ROWS)),
            ),
            _ => (
                [all, length, GROUPS_ACROSS, first, second, third],
                spread(all.div_ceil(ROWS)),
            ),
        };
        let step = Step::Numbers(operator);
        self.pass(step, &parameters, sources, output, groups);
    }

    /// The sum over the gathered inputs, range by range of the positions.
    fn product(
        &mut self,
        call: &Checked<'_>,
        weights: usize,
        sources: [usize; 2],
        target: usize,
        scratch: u64,
    ) -> Result<(), BackendError> {
        let (rows, common) = (call.weight_rows(), call.weight_columns());
        // A two-dimensional convolution reads as many pixels as it has positions, and its product has a column for each place of the output.
        let (positions, columns) = match call.kernel.operator {
            Operator::Convolution => (call.positions, call.outputs()),
            _ => (call.positions, call.positions),
        };
        let real = self.program.real.bytes();
        let operator = match call.kernel.operator {
            Operator::Attention => Operator::MatrixProduct,
            operator => operator,
        };
        let [depth, height, width] = call.shape;
        let mut gathered = None;
        for (start, count) in ranges(common, columns, real, scratch)? {
            // Every range but the last is as wide as the first, so one buffer serves them all.
            let gathered = *gathered.get_or_insert_with(|| self.matrix(common, count, real));
            self.pass(
                Step::Gather(operator),
                &[common, count, start, positions, depth, height, width],
                sources,
                gathered,
                [count.div_ceil(ROWS), common],
            );
            self.pass(
                Step::Multiply,
                &[rows, common, count, columns, start, 0, 0],
                [weights, gathered],
                target,
                [count.div_ceil(8), rows.div_ceil(8)],
            );
        }
        Ok(())
    }

    /// Projects the inputs, and computes each head for ranges of the positions that ask.
    fn attention(
        &mut self,
        call: &Checked<'_>,
        weights: usize,
        sources: [usize; 2],
        scratch: u64,
    ) -> Result<(), BackendError> {
        let (size, positions) = (call.shape[0], call.positions);
        let real = self.program.real.bytes();
        let projected = self.matrix(call.weight_rows(), positions, 4);
        self.product(call, weights, sources, projected, scratch)?;
        let keys = self.matrix(size, positions, real);
        let values = self.matrix(size, positions, real);
        let asked: Vec<_> = ranges(positions, positions, 4, scratch)?.collect();
        let widest = asked.first().map_or(0, |(_, count)| *count);
        let queries = self.matrix(widest, size, real);
        let scores = self.matrix(widest, positions, 4);
        let shares = self.matrix(positions, widest, real);
        let one = 1.0f32.to_bits();
        let scale = (1.0 / (size as f32).sqrt()).to_bits();
        let across = positions.div_ceil(ROWS);
        for head in 0..call.rows / size {
            let first = |part: u32| (head * 3 + part) * size * positions;
            for (target, part) in [(keys, 1), (values, 2)] {
                let parameters = [size, positions, first(part), positions, one, 0];
                self.pass(
                    Step::Halve,
                    &parameters,
                    [projected; 2],
                    target,
                    [across, size],
                );
            }
            for (start, count) in &asked {
                let parameters = [size, *count, first(0) + start, positions, scale, 1];
                let groups = [count.div_ceil(ROWS), size];
                self.pass(Step::Halve, &parameters, [projected; 2], queries, groups);
                self.pass(
                    Step::Multiply,
                    &[*count, size, positions, positions, 0, 0, 0],
                    [queries, keys],
                    scores,
                    [positions.div_ceil(8), count.div_ceil(8)],
                );
                self.pass(
                    Step::Softmax,
                    &[*count, positions],
                    [scores; 2],
                    shares,
                    [*count, 1],
                );
                let place = head * size * positions + start;
                self.pass(
                    Step::Multiply,
                    &[size, positions, *count, positions, place, 0, 0],
                    [values, shares],
                    self.program.output,
                    [count.div_ceil(8), size.div_ceil(8)],
                );
            }
        }
        Ok(())
    }
}
