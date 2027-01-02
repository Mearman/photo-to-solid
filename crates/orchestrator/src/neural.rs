//! The kernels that neural networks need beside the four of `A-057`, as layers: their names, and the layout of what they take and give.
//!
//! The backends that compute them and the runtime that asks for them share only this module. A kernel on single numbers takes them as its weight rows, in FP32, so that a tile of rows can be computed alone, as a tile of weights can.

use serde::{Deserialize, Serialize};

use crate::compute::Layer;

/// The operator of a two-dimensional convolution, whose name ends in the precision of its weights.
///
/// The activations are `[channels, height * width]`, and a weight row holds for one output channel the kernel of each input channel, line by line. The further input is a [`Window`]. An output row holds one number for each place of the output, line by line.
pub const CONVOLUTION: &str = "conv2d";
/// The operator that multiplies a stored matrix with activations.
pub const MATRIX_PRODUCT: &str = "matmul";
/// The kernel that multiplies two computed matrices, or several pairs of them.
///
/// The activations are the right matrices, one after another. A row of a left one starts with the number of its pair (an unsigned integer).
pub const PRODUCT: &str = "product-fp32";
/// The kernel that turns each row of scores into shares that add up to 1.
pub const SOFTMAX: &str = "softmax-fp32";
/// The kernel that gives each row a mean of 0 and a variance of 1. Its parameter is added to the variance.
pub const NORMALISE: &str = "normalise-fp32";
/// The kernel that gives for each row the least of its numbers and 0, the largest of them and 0, and their mean.
pub const SUMMARY: &str = "summary-fp32";
/// The kernel that applies a [`Function`] to each number.
pub const MAP: &str = "map-fp32";
/// The kernel that applies a [`Merge`] to the numbers at the same place of several parts, which stand one after another in a row.
pub const COMBINE: &str = "combine-fp32";
/// The kernel that adds up the parts of a row, each number times the weight at its place. The activations are the weights, part by part.
pub const BLEND: &str = "blend-fp32";
/// The kernel that rounds each number to one of 256 steps between two ends, which are the activations, and gives the number of the step from that of 0.
pub const QUANTISE: &str = "quantise-fp32";

/// The numbers of an output row of [`SUMMARY`].
pub const SUMMARY_OUTPUTS: u32 = 3;
/// The words of a [`Window`].
pub const WINDOW_WORDS: usize = 9;

macro_rules! coded {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name {
            $($(#[$doc])* $variant,)+
        }

        impl $name {
            /// Every value. The place of one is the number by which the kernels know it.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The number by which the kernels know it.
            #[must_use]
            pub const fn code(self) -> u32 {
                self as u32
            }

            /// The value with this number.
            #[must_use]
            pub fn of(code: u32) -> Option<Self> {
                Self::ALL.get(code as usize).copied()
            }
        }
    };
}

coded! {
    /// A function of one number. `low` and `high` are its parameters.
    Function {
        /// The number or 0, whichever is larger.
        Relu,
        /// The logistic function.
        Sigmoid,
        /// The error function.
        Erf,
        /// The exponential.
        Exp,
        /// The square root.
        Sqrt,
        /// The sine.
        Sin,
        /// The cosine.
        Cos,
        /// The next whole number below.
        Floor,
        /// The number with the other sign.
        Negate,
        /// 1 for 0, and 0 for any other number.
        Not,
        /// The number times `low` plus `high`.
        Line,
        /// The number, but no less than `low` and no more than `high`.
        Clip,
    }
}

coded! {
    /// A function of several numbers.
    Merge {
        /// The sum of two.
        Add,
        /// The first less the second.
        Subtract,
        /// The product of two.
        Multiply,
        /// The first by the second.
        Divide,
        /// The first to the power of the second.
        Power,
        /// 1 where two are equal, and otherwise 0.
        Equal,
        /// 1 where the first is no less than the second, and otherwise 0.
        AtLeast,
        /// 1 where the first is larger than the second, and otherwise 0.
        Above,
        /// 1 where the first is less than the second, and otherwise 0.
        Below,
        /// The remainder of the first by the second, with the sign of the second.
        Modulo,
        /// The second where the first is not 0, and otherwise the third.
        Choose,
        /// The largest of any count.
        Largest,
        /// The least of any count.
        Smallest,
    }
}

impl Merge {
    /// Whether it takes this many parts.
    #[must_use]
    pub const fn takes(self, parts: u32) -> bool {
        match self {
            Self::Largest | Self::Smallest => parts > 0,
            Self::Choose => parts == 3,
            _ => parts == 2,
        }
    }
}

/// Where a convolution reads its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    /// The height and width of the input.
    pub input: [u32; 2],
    /// The height and width of the output.
    pub output: [u32; 2],
    /// The height and width of the kernel.
    pub kernel: [u32; 2],
    /// The steps between the places of the output, down and across.
    pub strides: [u32; 2],
    /// The steps between the numbers of the kernel, down and across.
    pub dilations: [u32; 2],
    /// The line and column of the input at which the kernel of the first place starts. What lies outside the input is 0.
    pub start: [i32; 2],
}

impl Window {
    /// The window as the kernel takes it. The kernel's size is among its parameters, and the height of the output follows from the size of a row.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let [height, width] = self.input;
        let ([down, across], [apart, aside]) = (self.strides, self.dilations);
        let start = self.start.map(i32::cast_unsigned);
        let words: [u32; WINDOW_WORDS] = [
            height,
            width,
            self.output[1],
            down,
            across,
            apart,
            aside,
            start[0],
            start[1],
        ];
        words.into_iter().flat_map(u32::to_le_bytes).collect()
    }

    /// The layer of a convolution from `channels` to `rows` channels, whose weight rows take `row_bytes` in `precision`.
    #[must_use]
    pub fn layer(&self, precision: &str, channels: u32, rows: u32, row_bytes: u64) -> Layer {
        let outputs = self.output[0] * self.output[1];
        let weights = channels * self.kernel[0] * self.kernel[1];
        Layer {
            kernel: format!("{CONVOLUTION}-{precision}"),
            rows,
            rows_together: 1,
            weight_rows: 1,
            weight_columns: weights,
            row_bytes,
            columns: channels,
            positions: self.input[0] * self.input[1],
            outputs,
            shape: [self.kernel[0], self.kernel[1], outputs],
            row_work: u64::from(weights) * u64::from(outputs),
            extra: self.encode(),
        }
    }
}

/// A layer whose rows of `length` numbers are taken as `parts` parts each.
fn on_numbers(kernel: &str, rows: u32, parts: u32, length: u32, shape: [u32; 3]) -> Layer {
    Layer {
        kernel: kernel.to_owned(),
        rows,
        rows_together: 1,
        weight_rows: 1,
        weight_columns: parts * length,
        row_bytes: u64::from(parts) * u64::from(length) * 4,
        columns: parts,
        positions: length,
        outputs: length,
        shape,
        row_work: u64::from(parts) * u64::from(length),
        extra: Vec::new(),
    }
}

/// The layer of [`MAP`] on `rows` rows of `length` numbers.
#[must_use]
pub fn map_layer(function: Function, low: f32, high: f32, rows: u32, length: u32) -> Layer {
    let shape = [function.code(), low.to_bits(), high.to_bits()];
    on_numbers(MAP, rows, 1, length, shape)
}

/// The layer of [`COMBINE`] on `parts` parts of `rows` rows of `length` numbers.
#[must_use]
pub fn combine_layer(merge: Merge, parts: u32, rows: u32, length: u32) -> Layer {
    on_numbers(COMBINE, rows, parts, length, [merge.code(), 0, 0])
}

/// The layer of [`BLEND`] on `parts` parts of `rows` rows of `length` numbers.
#[must_use]
pub fn blend_layer(parts: u32, rows: u32, length: u32) -> Layer {
    on_numbers(BLEND, rows, parts, length, [0; 3])
}

/// The layer of [`SOFTMAX`] on `rows` rows of `length` numbers.
#[must_use]
pub fn softmax_layer(rows: u32, length: u32) -> Layer {
    on_numbers(SOFTMAX, rows, 1, length, [0; 3])
}

/// The layer of [`NORMALISE`] on `rows` rows of `length` numbers.
#[must_use]
pub fn normalise_layer(epsilon: f32, rows: u32, length: u32) -> Layer {
    on_numbers(NORMALISE, rows, 1, length, [epsilon.to_bits(), 0, 0])
}

/// The layer of [`SUMMARY`] on `rows` rows of `length` numbers.
#[must_use]
pub fn summary_layer(rows: u32, length: u32) -> Layer {
    Layer {
        outputs: SUMMARY_OUTPUTS,
        ..on_numbers(SUMMARY, rows, 1, length, [0; 3])
    }
}

/// The layer of [`QUANTISE`] on `rows` rows of `length` numbers.
#[must_use]
pub fn quantise_layer(rows: u32, length: u32) -> Layer {
    Layer {
        columns: 2,
        positions: 1,
        ..on_numbers(QUANTISE, rows, 1, length, [length, 0, 0])
    }
}

/// The layer of [`PRODUCT`] on `rows` rows that belong to `pairs` pairs of matrices with a `common` side, of which the right ones have `length` columns.
#[must_use]
pub fn product_layer(pairs: u32, common: u32, rows: u32, length: u32) -> Layer {
    Layer {
        columns: pairs * common,
        positions: length,
        outputs: length,
        row_work: u64::from(common) * u64::from(length),
        ..on_numbers(PRODUCT, rows, 1, common + 1, [pairs, common, 0])
    }
}

/// The layer of a stored matrix of `rows` rows, which take `row_bytes` each in `precision`, on activations of `columns` channels.
#[must_use]
pub fn matrix_layer(
    precision: &str,
    rows: u32,
    columns: u32,
    row_bytes: u64,
    positions: u32,
) -> Layer {
    Layer {
        kernel: format!("{MATRIX_PRODUCT}-{precision}"),
        rows,
        rows_together: 1,
        weight_rows: 1,
        weight_columns: columns,
        row_bytes,
        columns,
        positions,
        outputs: positions,
        shape: [0; 3],
        row_work: u64::from(columns) * u64::from(positions),
        extra: Vec::new(),
    }
}
