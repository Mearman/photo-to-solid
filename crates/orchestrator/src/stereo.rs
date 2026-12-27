//! The two kernels of measured reconstruction as layers: their names, and the layout of what they take and give.
//!
//! The backends that compute them and the reconstruction that asks for them share only this module.

use crate::compute::Layer;

/// The kernel that finds for each descriptor its two nearest among others.
///
/// A weight row is one descriptor of [`DESCRIPTOR_WORDS`] words, and the activations are the descriptors to choose from, one after another. An output row is the index of the nearest, the lowest of equally near ones, and the squared distances to the nearest and to the second nearest, all as FP32, which holds them exactly. Where there is no second one its distance is [`NO_DISTANCE`].
pub const NEAREST: &str = "nearest-fp32";
/// The kernel that scores planes at the pixels of one view by how well another view agrees with them.
///
/// The activations are a [`ViewPair`], and a weight row holds a plane for each pixel of a [`Pixels`] as its depth there and its normal, which may have any length. An output row holds the cost of each plane, from 0 for equal patches to 2, or [`UNSEEN`] where the other view does not see the patch or the patch has no texture.
pub const PLANE_COST: &str = "plane-cost-fp32";

/// The bytes of a descriptor.
pub const DESCRIPTOR_BYTES: usize = 128;
/// The words of a descriptor.
pub const DESCRIPTOR_WORDS: u32 = 32;
/// The most descriptors that a call may choose from: FP32 holds every lower index exactly.
pub const DESCRIPTORS_MAX: usize = 1 << 24;
/// The numbers of an output row of [`NEAREST`].
pub const NEAREST_OUTPUTS: u32 = 3;
/// A distance larger than any between two descriptors.
pub const NO_DISTANCE: f32 = 16_777_216.0;
/// The numbers of one plane.
pub const PLANE_NUMBERS: u32 = 4;
/// The cost of a plane whose patch the other view cannot judge.
pub const UNSEEN: f32 = 3.0;
/// The words before the pixels of a [`ViewPair`].
pub const PAIR_HEAD: u32 = 32;
/// The largest half-width of a patch.
pub const RADIUS_MAX: u32 = 5;

/// The pixels for which a row holds planes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// Those whose column and row add up to an even number.
    Even,
    /// The others.
    Odd,
}

impl Pixels {
    /// The number by which the kernel knows them.
    #[must_use]
    pub const fn parity(self) -> u32 {
        match self {
            Self::Even => 0,
            Self::Odd => 1,
        }
    }

    /// The places in a row for an image of this size. Each image row has the same number, so the last one of a row can lie outside the image.
    #[must_use]
    pub const fn places(width: u32, height: u32) -> u32 {
        width.div_ceil(2) * height
    }

    /// The column and row of the pixel at `place`, or `None` where it lies outside the image.
    #[must_use]
    pub const fn at(self, width: u32, place: u32) -> Option<[u32; 2]> {
        let across = width.div_ceil(2);
        let row = place / across;
        let column = 2 * (place % across) + ((row + self.parity()) & 1);
        if column < width {
            Some([column, row])
        } else {
            None
        }
    }
}

/// A view as the kernel sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GreyView<'a> {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The focal lengths and the principal point, with the centre of the first pixel at zero.
    pub intrinsics: [f32; 4],
    /// One byte for each pixel, row by row.
    pub grey: &'a [u8],
}

/// How a patch is compared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    /// Its half-width, up to [`RADIUS_MAX`].
    pub radius: u32,
    /// The distance between its samples.
    pub step: u32,
    /// How fast a sample's weight falls with its squared distance from the middle.
    pub by_distance: f32,
    /// How fast it falls with its squared difference in grey from the middle.
    pub by_grey: f32,
}

/// Two views, the pose of the second as seen from the first, and how patches are compared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewPair<'a> {
    /// The view whose pixels the planes belong to.
    pub first: GreyView<'a>,
    /// The view that judges them.
    pub second: GreyView<'a>,
    /// The rotation from the first camera to the second, row by row.
    pub rotation: [f32; 9],
    /// The translation from the first camera to the second.
    pub translation: [f32; 3],
    /// How patches are compared.
    pub patch: Patch,
}

/// The words that hold the pixels of an image.
#[must_use]
pub const fn pixel_words(width: u32, height: u32) -> u32 {
    (width * height).div_ceil(4)
}

impl ViewPair<'_> {
    /// The pair as the kernel takes it.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let (first, second) = (&self.first, &self.second);
        let sizes = [first.width, first.height, second.width, second.height];
        let mut head: Vec<u32> = sizes.to_vec();
        head.extend([self.patch.radius, self.patch.step]);
        let numbers = [self.patch.by_distance, self.patch.by_grey]
            .into_iter()
            .chain(first.intrinsics)
            .chain(second.intrinsics)
            .chain(self.rotation)
            .chain(self.translation);
        head.extend(numbers.map(f32::to_bits));
        head.resize(PAIR_HEAD as usize, 0);
        let mut bytes: Vec<u8> = head.into_iter().flat_map(u32::to_le_bytes).collect();
        for view in [first, second] {
            bytes.extend_from_slice(view.grey);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        bytes
    }

    /// The layer that scores `rows` planes at each of `pixels`.
    #[must_use]
    pub fn layer(&self, rows: u32, pixels: Pixels) -> Layer {
        let (first, second) = (&self.first, &self.second);
        let places = Pixels::places(first.width, first.height);
        let across = 2 * u64::from(self.patch.radius / self.patch.step) + 1;
        Layer {
            kernel: PLANE_COST.to_owned(),
            rows,
            rows_together: 1,
            weight_rows: 1,
            weight_columns: PLANE_NUMBERS * places,
            row_bytes: u64::from(PLANE_NUMBERS * places) * 4,
            columns: PAIR_HEAD
                + pixel_words(first.width, first.height)
                + pixel_words(second.width, second.height),
            positions: 1,
            outputs: places,
            shape: [first.width, first.height, pixels.parity()],
            row_work: u64::from(places) * across * across * SAMPLE_WORK,
            extra: Vec::new(),
        }
    }
}

/// The multiply-accumulate operations for one sample of a patch: nine for its place, two for the projection, three to interpolate, and seven for the sums and the weight.
pub const SAMPLE_WORK: u64 = 21;

/// The layer that finds the nearest of `candidates` descriptors for each of `rows` others.
#[must_use]
pub fn nearest_layer(rows: u32, candidates: u32) -> Layer {
    Layer {
        kernel: NEAREST.to_owned(),
        rows,
        rows_together: 1,
        weight_rows: 1,
        weight_columns: DESCRIPTOR_WORDS,
        row_bytes: DESCRIPTOR_BYTES as u64,
        columns: DESCRIPTOR_WORDS,
        positions: candidates,
        outputs: NEAREST_OUTPUTS,
        shape: [0; 3],
        row_work: u64::from(candidates) * DESCRIPTOR_BYTES as u64,
        extra: Vec::new(),
    }
}
