//! The steps by which a network is computed, as a converted weight file holds them. `scripts/convert_weight.py` writes them.
//!
//! Every value is a dense FP32 array whose shape is fixed. A step reads values that stand before it, and gives one new value. The steps up to [`Operation::LookUp`] only move numbers, which the runtime does itself, and every other step is computed by kernels of the compute backends (`A-056`).

use serde::{Deserialize, Serialize};

use crate::neural::{Function, Merge};

/// The name of the tensor that holds the steps, as JSON padded with spaces to whole words. A file whose network takes inputs of several shapes holds the steps for each, and the names of the further ones end in `-1`, `-2`, and so on.
pub const TENSOR: &str = "graph";

/// A value that a network takes or gives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    /// Its name in the published graph.
    pub name: String,
    /// Its shape, outermost axis first.
    pub shape: Vec<u64>,
    /// Its number.
    pub value: usize,
}

/// One step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// The number of the value that it gives, which is one more than that of the step before.
    pub to: usize,
    /// The shape of that value.
    pub shape: Vec<u64>,
    /// What it does.
    #[serde(flatten)]
    pub operation: Operation,
}

/// What a step does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Operation {
    /// The same number everywhere.
    Fill {
        /// The number.
        value: f32,
    },
    /// The numbers of a stored tensor, row by row.
    Constant {
        /// The tensor.
        tensor: String,
    },
    /// Numbers of a value at regular distances.
    View {
        /// The value.
        source: usize,
        /// The place of the first number.
        offset: u64,
        /// The distance between neighbours along each axis of the shape. It is 0 where numbers repeat.
        strides: Vec<i64>,
    },
    /// Values one after another along an axis.
    Join {
        /// The values.
        sources: Vec<usize>,
        /// For each value the numbers that it gives in turn.
        lengths: Vec<u64>,
    },
    /// Places along one axis of a value.
    Pick {
        /// The value.
        source: usize,
        /// The numbers of the axes before.
        before: u64,
        /// The length of the axis.
        side: u64,
        /// The numbers of the axes behind.
        after: u64,
        /// The places.
        indices: Vec<u64>,
    },
    /// Places along one axis of a value that the network computed. A place outside the axis fails the run.
    LookUp {
        /// The value.
        source: usize,
        /// The places, as many for each number of the axes before.
        index: usize,
        /// The numbers of the axes before.
        before: u64,
        /// The length of the axis.
        side: u64,
        /// The numbers of the axes behind.
        after: u64,
    },
    /// A function of each number.
    Map {
        /// The value.
        source: usize,
        /// The function.
        function: Function,
        /// Its first parameter.
        low: f32,
        /// Its second parameter.
        high: f32,
        /// The rows into which the numbers are divided.
        rows: u64,
    },
    /// A function of the numbers at the same place of values with the same shape.
    Combine {
        /// The values.
        sources: Vec<usize>,
        /// The function.
        function: Merge,
        /// The rows into which the numbers are divided.
        rows: u64,
    },
    /// The sum of values with the same shape, each times weights that every row shares.
    Blend {
        /// The values.
        sources: Vec<usize>,
        /// For each value the weights along the last axis.
        weights: Vec<f32>,
    },
    /// The product of a stored matrix and a value of `[channels, positions]`.
    Matmul {
        /// The value.
        source: usize,
        /// The matrix.
        tensor: String,
    },
    /// The products of pairs of computed matrices.
    Product {
        /// The left matrices.
        left: usize,
        /// The right matrices.
        right: usize,
        /// The number of pairs.
        batches: u64,
        /// The columns of the left and the rows of the right matrices.
        common: u64,
    },
    /// A two-dimensional convolution of one image.
    Convolution {
        /// The image, by channel, line, and column.
        source: usize,
        /// The kernels, one row for each output channel.
        tensor: String,
        /// The height and width of the image.
        size: [u32; 2],
        /// The height and width of the kernel.
        kernel: [u32; 2],
        /// The steps between the places of the output.
        strides: [u32; 2],
        /// The steps between the numbers of the kernel.
        dilations: [u32; 2],
        /// The lines above and the columns left of the image that count as 0.
        pads: [u32; 2],
    },
    /// Shares along the last axis.
    Softmax {
        /// The value.
        source: usize,
    },
    /// Runs of numbers with a mean of 0 and a variance of 1.
    Normalise {
        /// The value.
        source: usize,
        /// The numbers of a run.
        length: u64,
        /// What is added to the variance.
        epsilon: f32,
    },
    /// The mean of each run of numbers.
    Mean {
        /// The value.
        source: usize,
        /// The numbers of a run.
        length: u64,
    },
    /// For each row of the shape the least of its numbers and 0, and the largest of them and 0.
    Extent {
        /// The value.
        source: usize,
    },
    /// Each number as one of 256 steps between two ends.
    Quantise {
        /// The value.
        source: usize,
        /// The two ends.
        extent: usize,
        /// The rows into which the numbers are divided.
        rows: u64,
    },
}

impl Operation {
    /// The values that it reads.
    #[must_use]
    pub fn reads(&self) -> Vec<usize> {
        match self {
            Self::Fill { .. } | Self::Constant { .. } => Vec::new(),
            Self::Join { sources, .. }
            | Self::Combine { sources, .. }
            | Self::Blend { sources, .. } => sources.clone(),
            Self::LookUp { source, index, .. } => vec![*source, *index],
            Self::Product { left, right, .. } => vec![*left, *right],
            Self::Quantise { source, extent, .. } => vec![*source, *extent],
            Self::View { source, .. }
            | Self::Pick { source, .. }
            | Self::Map { source, .. }
            | Self::Matmul { source, .. }
            | Self::Convolution { source, .. }
            | Self::Softmax { source }
            | Self::Normalise { source, .. }
            | Self::Mean { source, .. }
            | Self::Extent { source } => vec![*source],
        }
    }

    /// Whether kernels compute it.
    #[must_use]
    pub const fn is_computed(&self) -> bool {
        !matches!(
            self,
            Self::Fill { .. }
                | Self::Constant { .. }
                | Self::View { .. }
                | Self::Join { .. }
                | Self::Pick { .. }
                | Self::LookUp { .. }
        )
    }
}

/// A whole network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    /// What it takes, with the first numbers.
    pub inputs: Vec<Port>,
    /// What it gives.
    pub outputs: Vec<Port>,
    /// The steps in order.
    pub steps: Vec<Step>,
}

/// The numbers of an array of this shape, or `None` where there are too many to count.
#[must_use]
pub fn count(shape: &[u64]) -> Option<u64> {
    let numbers = shape
        .iter()
        .try_fold(1_u64, |all, side| all.checked_mul(*side));
    numbers.filter(|numbers| *numbers <= u64::from(u32::MAX))
}

/// By how many bytes [`Graph::peak`] grows at most with each byte of a tile: the eight tiles that it counts, and the two up to which it counts the copy of an input.
pub const TILES_IN_PEAK: u64 = 10;

impl Graph {
    /// Reads the steps and checks that every value is given before it is read.
    ///
    /// # Errors
    /// Returns why the text is no graph.
    pub fn read(text: &[u8]) -> Result<Self, String> {
        let graph: Self = serde_json::from_slice(text).map_err(|error| error.to_string())?;
        let mut sizes = Vec::new();
        let given = graph.inputs.iter().map(|port| (port.value, &port.shape));
        let steps = graph.steps.iter().map(|step| (step.to, &step.shape));
        for (at, (number, shape)) in given.chain(steps).enumerate() {
            let size = count(shape).filter(|size| *size > 0);
            let size = size.ok_or_else(|| format!("value {number} has no size"))?;
            if number != at {
                return Err(format!("value {at} is called {number}"));
            }
            if let Some(step) = at.checked_sub(graph.inputs.len()) {
                let read = graph.steps[step].operation.reads();
                if read.iter().any(|value| *value >= at) {
                    return Err(format!("step {step} reads a value that is given later"));
                }
            }
            sizes.push(size);
        }
        for port in &graph.outputs {
            if sizes.get(port.value).copied() != count(&port.shape) {
                return Err(format!("the output {} has another size", port.name));
            }
        }
        Ok(graph)
    }

    /// For each value the last step that reads it, or `None` for one that is an output or that nothing reads.
    #[must_use]
    pub fn last_reads(&self) -> Vec<Option<usize>> {
        let mut last = vec![None; self.inputs.len() + self.steps.len()];
        for (at, step) in self.steps.iter().enumerate() {
            for value in step.operation.reads() {
                last[value] = Some(at);
            }
        }
        for port in &self.outputs {
            last[port.value] = None;
        }
        last
    }

    /// The bytes that a run holds at most: the values that are still needed, and beside them the copies that the largest step makes of what it reads and gives, and `tile` bytes eight times: for the weights as they are stored and unpacked, the scratch, and what a device holds of the inputs and the output beside the host.
    #[must_use]
    pub fn peak(&self, tile: u64) -> u64 {
        let size = |shape: &[u64]| count(shape).unwrap_or(u64::MAX / 8) * 4;
        let inputs = self.inputs.iter().map(|port| size(&port.shape));
        let sizes: Vec<u64> = inputs
            .chain(self.steps.iter().map(|step| size(&step.shape)))
            .collect();
        let last = self.last_reads();
        let mut held: u64 = sizes[..self.inputs.len()].iter().sum();
        let mut peak = held;
        for (at, step) in self.steps.iter().enumerate() {
            held += sizes[step.to];
            let copies = if step.operation.is_computed() {
                let read = step.operation.reads();
                let largest = read.iter().map(|value| sizes[*value]).max();
                largest.unwrap_or_default().min(2 * tile) + sizes[step.to] + 8 * tile
            } else {
                0
            };
            peak = peak.max(held + copies);
            let mut read = step.operation.reads();
            read.sort_unstable();
            read.dedup();
            for value in read {
                if last[value] == Some(at) {
                    held -= sizes[value];
                }
            }
        }
        peak
    }
}
