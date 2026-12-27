//! The kernels by name, and the layout of their weights.

use core_contracts::component::{BackendError, KernelCall};
use orchestrator::stereo::{
    DESCRIPTOR_WORDS, DESCRIPTORS_MAX, NEAREST_OUTPUTS, PAIR_HEAD, PLANE_NUMBERS, Pixels,
    RADIUS_MAX, pixel_words,
};

/// The number of weights that share a scale and a zero point.
pub const BLOCK: u32 = 64;
/// The bytes of a block's scale (FP32) and zero point (an unsigned 32-bit number), which stand before its codes.
pub const BLOCK_HEAD: u32 = 8;
/// The entry of a neighbour table for a voxel that is not active.
pub const MISSING: u32 = u32::MAX;
/// The voxels of a 3x3x3 neighbourhood.
pub const NEIGHBOURS: u32 = 27;

macro_rules! named {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident = $text:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $($(#[$doc])* #[serde(rename = $text)] $variant,)+
        }

        impl $name {
            /// Every value.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The stable spelling.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $text,)+ }
            }
        }
    };
}

named! {
    /// What a kernel computes. The neural operators take FP32 activations in `[channels, positions]` order and give the same, and `orchestrator::stereo` gives the layout of the other two.
    Operator {
        /// Self-attention with several heads. Each output row belongs to one head, whose weight rows are those of its queries, keys, and values, in this order.
        Attention = "attention",
        /// A 3x3x3 convolution of a dense grid with zeros around it. The weight columns are the input channels, and within each the neighbours in `z`, `y`, `x` order.
        DenseConvolution = "conv3d",
        /// The same convolution over the active voxels of a grid, whose neighbours a table gives in `[neighbour, position]` order.
        SparseConvolution = "sparse-conv3d",
        /// The product of a weight matrix and the activations.
        MatrixProduct = "matmul",
        /// The two nearest of many descriptors, for each of several others.
        Nearest = "nearest",
        /// How well a second view agrees with planes at the pixels of a first one.
        PlaneCost = "plane-cost",
    }
}

named! {
    /// How weights are stored.
    WeightPrecision {
        /// FP16.
        Fp16 = "fp16",
        /// Unsigned 8-bit codes in blocks.
        Int8 = "int8",
        /// Unsigned 4-bit codes in blocks, the lower half of a byte first.
        Int4 = "int4",
        /// Words that are read as they are: FP32 numbers, or four bytes of a descriptor.
        Fp32 = "fp32",
    }
}

impl Operator {
    /// Whether it belongs to measured reconstruction and not to a neural network.
    #[must_use]
    pub const fn is_stereo(self) -> bool {
        matches!(self, Self::Nearest | Self::PlaneCost)
    }
}

impl WeightPrecision {
    /// The size of a weight row of `columns` weights in bytes. It is a multiple of 4.
    #[must_use]
    pub const fn row_bytes(self, columns: u32) -> u64 {
        let blocks = columns.div_ceil(BLOCK) as u64;
        match self {
            Self::Fp16 => columns.div_ceil(2) as u64 * 4,
            Self::Int8 => blocks * (BLOCK_HEAD + BLOCK) as u64,
            Self::Int4 => blocks * (BLOCK_HEAD + BLOCK / 2) as u64,
            Self::Fp32 => columns as u64 * 4,
        }
    }
}

/// One kernel: an operator with the precision of its weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kernel {
    /// The operator.
    pub operator: Operator,
    /// The precision of the weights.
    pub precision: WeightPrecision,
}

impl Kernel {
    /// Every kernel of the named workload.
    pub fn all() -> impl Iterator<Item = Self> {
        Operator::ALL.iter().flat_map(|operator| {
            let taken = WeightPrecision::ALL
                .iter()
                .filter(|precision| (**precision == WeightPrecision::Fp32) == operator.is_stereo());
            taken.map(|precision| Self {
                operator: *operator,
                precision: *precision,
            })
        })
    }

    /// The name under which every backend registers it.
    #[must_use]
    pub fn name(self) -> String {
        format!("{}-{}", self.operator.name(), self.precision.name())
    }

    /// The kernel with this name.
    #[must_use]
    pub fn find(name: &str) -> Option<Self> {
        Self::all().find(|kernel| kernel.name() == name)
    }
}

/// A call whose sizes are known to agree.
#[derive(Clone, Copy, Debug)]
pub struct Checked<'a> {
    /// The kernel.
    pub kernel: Kernel,
    /// The output rows of the tile.
    pub rows: u32,
    /// The input channels.
    pub columns: u32,
    /// The positions.
    pub positions: u32,
    /// The rows of one attention head, or the depth, height, and width of a dense grid, or the width and height of the first view and the parity of its pixels.
    pub shape: [u32; 3],
    /// The activations.
    pub activations: &'a [u8],
    /// The weight rows.
    pub weights: &'a [u8],
    /// The neighbour table of a sparse convolution, or nothing.
    pub neighbours: &'a [u8],
}

impl<'a> Checked<'a> {
    /// Checks a call against the sizes that its parameters give.
    ///
    /// # Errors
    /// Returns [`BackendError::UnknownKernel`] or [`BackendError::Validation`].
    pub fn new(call: &KernelCall<'a>) -> Result<Self, BackendError> {
        let kernel = Kernel::find(call.kernel)
            .ok_or_else(|| BackendError::UnknownKernel(call.kernel.to_owned()))?;
        let wrong = |what: &str| BackendError::Validation(format!("{}: {what}", call.kernel));
        let ([rows, columns, positions, a, b, c], [activations, weights, neighbours]) =
            (call.parameters, call.inputs)
        else {
            return Err(wrong("it takes six parameters and three inputs"));
        };
        let checked = Self {
            kernel,
            rows: *rows,
            columns: *columns,
            positions: *positions,
            shape: [*a, *b, *c],
            activations,
            weights,
            neighbours,
        };
        let shape = match kernel.operator {
            Operator::Attention => *a > 0 && rows.is_multiple_of(*a),
            Operator::DenseConvolution => {
                u64::from(*a) * u64::from(*b) * u64::from(*c) == u64::from(*positions)
            }
            Operator::SparseConvolution | Operator::MatrixProduct => true,
            Operator::Nearest => {
                *columns == DESCRIPTOR_WORDS && *positions as usize <= DESCRIPTORS_MAX
            }
            Operator::PlaneCost => *positions == 1 && *c < 2 && fits_pair(activations, [*a, *b]),
        };
        if !shape || *rows == 0 || *columns == 0 || *positions == 0 {
            return Err(wrong("the parameters give no shape"));
        }
        let row = kernel.precision.row_bytes(checked.weight_columns());
        let table = match kernel.operator {
            Operator::SparseConvolution => u64::from(NEIGHBOURS) * u64::from(*positions) * 4,
            _ => 0,
        };
        let sizes = [
            (
                activations.len(),
                u64::from(*columns) * u64::from(*positions) * 4,
            ),
            (weights.len(), u64::from(checked.weight_rows()) * row),
            (neighbours.len(), table),
        ];
        if sizes.iter().any(|(has, needs)| *has as u64 != *needs) {
            return Err(wrong(
                "an input does not have the size that the parameters give",
            ));
        }
        if call.output_bytes != u64::from(*rows) * u64::from(checked.outputs()) * 4 {
            return Err(wrong(
                "the output does not have the size that the parameters give",
            ));
        }
        Ok(checked)
    }

    /// The weights in one weight row.
    #[must_use]
    pub const fn weight_columns(&self) -> u32 {
        match self.kernel.operator {
            Operator::Attention | Operator::MatrixProduct => self.columns,
            Operator::DenseConvolution | Operator::SparseConvolution => self.columns * NEIGHBOURS,
            Operator::Nearest => DESCRIPTOR_WORDS,
            Operator::PlaneCost => self.outputs() * PLANE_NUMBERS,
        }
    }

    /// The numbers of one output row.
    #[must_use]
    pub const fn outputs(&self) -> u32 {
        match self.kernel.operator {
            Operator::Nearest => NEAREST_OUTPUTS,
            Operator::PlaneCost => Pixels::places(self.shape[0], self.shape[1]),
            _ => self.positions,
        }
    }

    /// The weight rows of the tile.
    #[must_use]
    pub const fn weight_rows(&self) -> u32 {
        match self.kernel.operator {
            Operator::Attention => self.rows * 3,
            _ => self.rows,
        }
    }
}

/// The words of a buffer.
#[must_use]
pub fn words(bytes: &[u8]) -> Vec<u32> {
    let words = bytes.as_chunks::<4>().0.iter();
    words.map(|word| u32::from_le_bytes(*word)).collect()
}

/// Whether a buffer holds a pair of views whose first one has this size, so that no pixel that a kernel reads lies outside it.
fn fits_pair(pair: &[u8], first: [u32; 2]) -> bool {
    let Some(head) = pair.get(..PAIR_HEAD as usize * 4) else {
        return false;
    };
    let head = words(head);
    let sides = &head[..4];
    let (radius, step) = (head[4], head[5]);
    if sides[..2] != first || sides.iter().any(|side| *side == 0 || *side > 1 << 14) {
        return false;
    }
    let pixels = pixel_words(head[0], head[1]) + pixel_words(head[2], head[3]);
    let whole = pair.len() as u64 == u64::from(PAIR_HEAD + pixels) * 4;
    whole && radius <= RADIUS_MAX && step > 0
}

/// Reads little-endian FP32 numbers.
#[must_use]
pub fn floats(bytes: &[u8]) -> Vec<f32> {
    let words = bytes.as_chunks::<4>().0.iter();
    words.map(|word| f32::from_le_bytes(*word)).collect()
}

/// Writes FP32 numbers as little-endian bytes.
#[must_use]
pub fn bytes(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}
