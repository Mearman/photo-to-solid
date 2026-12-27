//! The kernels of measured reconstruction on the processor. `plane_cost` computes what `window_cost` does in `crates/reconstruction/src/mvs.rs` of WebSfM 1.2.0.
//!
//! Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `crates/measured-recon/LICENSE-WEBSFM`.

use orchestrator::stereo::{
    DESCRIPTOR_BYTES, NEAREST_OUTPUTS, NO_DISTANCE, PAIR_HEAD, PLANE_NUMBERS, Pixels, RADIUS_MAX,
    UNSEEN, pixel_words,
};

use crate::kernel::{Checked, words};

/// The samples of the largest patch.
const SAMPLES: usize = ((2 * RADIUS_MAX + 1) * (2 * RADIUS_MAX + 1)) as usize;
/// The sums that are kept beside each other, so that one vector instruction adds to all of them on every path.
const LANES: usize = 16;
/// Numbers of samples in whole groups of lanes, of which the last one is filled up with zeros.
type Groups = [[f32; LANES]; SAMPLES.div_ceil(LANES)];
const ZEROS: Groups = [[0.0; LANES]; SAMPLES.div_ceil(LANES)];
/// The variance in grey below which a patch counts as flat.
const FLAT: f32 = 1e-6;

/// The squared distance of two descriptors. The loop is over whole numbers, so it gives the same on every path. The sum of 128 squares of a byte fits, and a check for overflow in a debug build would keep the loop from being turned into vector instructions.
#[inline(always)]
fn distance(one: &[u8; DESCRIPTOR_BYTES], two: &[u8; DESCRIPTOR_BYTES]) -> u32 {
    let mut sum = 0i32;
    for (one, two) in one.iter().zip(two) {
        let step = i32::from(*one).wrapping_sub(i32::from(*two));
        sum = sum.wrapping_add(step.wrapping_mul(step));
    }
    sum as u32
}

/// One row of [`orchestrator::stereo::NEAREST`].
#[inline(always)]
pub(super) fn nearest(call: &Checked<'_>, row: usize, output: &mut [f32]) {
    let rows = call.weights.as_chunks::<DESCRIPTOR_BYTES>().0;
    let own = &rows[row];
    let (mut best, mut first, mut second) = (0, u32::MAX, u32::MAX);
    for (index, other) in (0u32..).zip(call.activations.as_chunks::<DESCRIPTOR_BYTES>().0) {
        let far = distance(own, other);
        if far < first {
            (best, second, first) = (index, first, far);
        } else {
            second = second.min(far);
        }
    }
    let second = if second == u32::MAX {
        NO_DISTANCE
    } else {
        second as f32
    };
    output[..NEAREST_OUTPUTS as usize].copy_from_slice(&[best as f32, first as f32, second]);
}

/// A pair of views read once for a whole dispatch.
pub struct Pair<'a> {
    width: usize,
    height: usize,
    other: [usize; 2],
    radius: i32,
    step: usize,
    falloff: [f32; 2],
    intrinsics: [f32; 4],
    others: [f32; 4],
    rotation: [f32; 9],
    translation: [f32; 3],
    first: &'a [u8],
    second: &'a [u8],
    pixels: Pixels,
    whole: Patch,
}

/// The samples of a patch: their steps from its middle in the ray's units, the logarithm of their weight by distance, and where their pixels are.
struct Patch {
    count: usize,
    across: Groups,
    down: Groups,
    distance: Groups,
    /// The number of the pixel, counted from the middle in a whole patch and from the first one of the image in a part of one.
    pixels: [isize; SAMPLES],
}

impl Patch {
    const EMPTY: Self = Self {
        count: 0,
        across: ZEROS,
        down: ZEROS,
        distance: ZEROS,
        pixels: [0; SAMPLES],
    };
}

impl<'a> Pair<'a> {
    /// Reads the pair of a checked call.
    #[must_use]
    pub fn new(call: &Checked<'a>) -> Self {
        let (head, pixels) = call.activations.split_at(PAIR_HEAD as usize * 4);
        let head = words(head);
        let number = |index: usize| f32::from_bits(head[index]);
        let (first, second) = pixels.split_at(pixel_words(head[0], head[1]) as usize * 4);
        let mut pair = Self {
            width: head[0] as usize,
            height: head[1] as usize,
            other: [head[2] as usize, head[3] as usize],
            radius: head[4] as i32,
            step: head[5] as usize,
            falloff: [6, 7].map(number),
            intrinsics: [8, 9, 10, 11].map(number),
            others: [12, 13, 14, 15].map(number),
            rotation: std::array::from_fn(|index| number(16 + index)),
            translation: [25, 26, 27].map(number),
            first,
            second,
            pixels: if call.shape[2] == 0 {
                Pixels::Even
            } else {
                Pixels::Odd
            },
            whole: Patch::EMPTY,
        };
        let mut whole = Patch::EMPTY;
        let row = pair.width as isize;
        pair.steps(|x, y| pair.sample(&mut whole, x, y, y as isize * row + x as isize));
        pair.whole = whole;
        pair
    }

    /// Calls `visit` with the steps from the middle to each sample of a whole patch. The middle is one of them.
    #[inline(always)]
    fn steps(&self, mut visit: impl FnMut(i32, i32)) {
        let half = self.radius / self.step as i32 * self.step as i32;
        let side = || (-half..=half).step_by(self.step);
        side()
            .flat_map(|y| side().map(move |x| [x, y]))
            .for_each(|[x, y]| visit(x, y));
    }

    /// Adds the sample at a step from the middle.
    #[inline(always)]
    fn sample(&self, patch: &mut Patch, x: i32, y: i32, pixel: isize) {
        let at = patch.count;
        patch.across.as_flattened_mut()[at] = x as f32 / self.intrinsics[0];
        patch.down.as_flattened_mut()[at] = y as f32 / self.intrinsics[1];
        patch.distance.as_flattened_mut()[at] = -((x * x + y * y) as f32) * self.falloff[0];
        patch.pixels[at] = pixel;
        patch.count += 1;
    }

    /// Whether the image holds the whole patch around a pixel.
    #[inline(always)]
    fn holds(&self, column: usize, line: usize) -> bool {
        let reach = self.radius as usize;
        let within = |at: usize, side: usize| at >= reach && at + reach < side;
        within(column, self.width) && within(line, self.height)
    }

    /// The samples of the patch around a pixel that lie in the image.
    #[inline(always)]
    fn part(&self, column: usize, line: usize) -> Patch {
        let mut patch = Patch::EMPTY;
        self.steps(|x, y| {
            let (u, v) = (column as i32 + x, line as i32 + y);
            if u >= 0 && v >= 0 && u < self.width as i32 && v < self.height as i32 {
                let at = v as usize * self.width + u as usize;
                self.sample(&mut patch, x, y, at as isize);
            }
        });
        patch
    }
}

/// The exponential of a number that is not positive, right to about seven digits. It has no branch and calls nothing, so that a loop of it becomes vector instructions.
#[inline(always)]
fn exponential<const FUSED: bool>(power: f32) -> f32 {
    /// Adding this to a small number leaves its nearest whole number in the lowest bits.
    const WHOLE: f32 = 12_582_912.0;
    // Below this a weight is nothing beside that of the middle, which is one.
    let power = power.max(-87.0);
    let shifted = add::<FUSED>(WHOLE, power, std::f32::consts::LOG2_E);
    let twos = shifted - WHOLE;
    // The logarithm of two in two parts, of which the first has zeros in its last bits.
    let rest = add::<FUSED>(power, twos, -0.693_359_4);
    let rest = add::<FUSED>(rest, twos, 2.121_944_4e-4);
    let mut series = 1.0 / 720.0;
    for part in [1.0 / 120.0, 1.0 / 24.0, 1.0 / 6.0, 0.5, 1.0, 1.0] {
        series = add::<FUSED>(part, series, rest);
    }
    let exponent = shifted.to_bits().wrapping_sub(WHOLE.to_bits());
    series * f32::from_bits(exponent.wrapping_add(127) << 23)
}

/// One row of [`orchestrator::stereo::PLANE_COST`].
#[inline(always)]
pub(super) fn plane_costs<const FUSED: bool>(
    call: &Checked<'_>,
    pair: &Pair<'_>,
    row: usize,
    output: &mut [f32],
) {
    let length = output.len() * PLANE_NUMBERS as usize * 4;
    let planes = &call.weights[row * length..(row + 1) * length];
    let planes = planes.as_chunks::<16>().0;
    for (place, (cost, plane)) in (0u32..).zip(output.iter_mut().zip(planes)) {
        let plane = words(plane).into_iter().map(f32::from_bits);
        let mut numbers = [0.0; 4];
        numbers
            .iter_mut()
            .zip(plane)
            .for_each(|(to, from)| *to = from);
        *cost = match pair.pixels.at(pair.width as u32, place) {
            Some([column, line]) => {
                plane_cost::<FUSED>(pair, column as usize, line as usize, numbers)
            }
            None => UNSEEN,
        };
    }
}

#[inline(always)]
fn add<const FUSED: bool>(sum: f32, one: f32, two: f32) -> f32 {
    if FUSED {
        one.mul_add(two, sum)
    } else {
        sum + one * two
    }
}

#[inline(always)]
fn plane_cost<const FUSED: bool>(
    pair: &Pair<'_>,
    column: usize,
    line: usize,
    [depth, nx, ny, nz]: [f32; 4],
) -> f32 {
    let [fx, fy, cx, cy] = pair.intrinsics;
    let (rx, ry) = ((column as f32 - cx) / fx, (line as f32 - cy) / fy);
    // The plane is all points whose product with the normal is `offset`.
    let offset = depth * (nx * rx + ny * ry + nz);
    if depth <= 0.0 || offset.abs() < 1e-9 {
        return 2.0;
    }
    let place = line * pair.width + column;
    let part;
    let (patch, from) = if pair.holds(column, line) {
        (&pair.whole, place as isize)
    } else {
        part = pair.part(column, line);
        (&part, 0)
    };
    if patch.count < 4 {
        return UNSEEN;
    }
    let [a, b, c, d, e, f, g, h, i] = pair.rotation;
    let [tx, ty, tz] = pair.translation;
    let [fx, fy, cx, cy] = pair.others;
    let [width, height] = pair.other;
    let (wide, high) = (width as f32, height as f32);
    let middle = f32::from(pair.first[place]);
    let mut own = ZEROS;
    for (to, pixel) in own
        .as_flattened_mut()
        .iter_mut()
        .zip(&patch.pixels[..patch.count])
    {
        *to = f32::from(pair.first[(from + pixel) as usize]) - middle;
    }
    let groups = patch.count.div_ceil(LANES);
    let (mut across, mut down, mut weights) = (ZEROS, ZEROS, ZEROS);
    let mut hidden = [[0u8; LANES]; SAMPLES.div_ceil(LANES)];
    for group in 0..groups {
        let (steps, rows) = (&patch.across[group], &patch.down[group]);
        let (greys, distances) = (&own[group], &patch.distance[group]);
        for lane in 0..LANES {
            let (ru, rv) = (rx + steps[lane], ry + rows[lane]);
            let towards = (nx * ru + ny * rv + nz) / offset;
            let z = g * ru + h * rv + i + tz * towards;
            let u = fx * ((a * ru + b * rv + c + tx * towards) / z) + cx;
            let v = fy * ((d * ru + e * rv + f + ty * towards) / z) + cy;
            // Otherwise the point lies behind the other camera or beside its photo.
            let seen = (z * towards > 0.0) & (u >= 0.0) & (v >= 0.0) & (u < wide) & (v < high);
            hidden[group][lane] = u8::from(!seen);
            across[group][lane] = u;
            down[group][lane] = v;
            let step = greys[lane];
            let power = distances[lane] - step * step * pair.falloff[1];
            weights[group][lane] = exponential::<FUSED>(power);
        }
    }
    if hidden.as_flattened()[..patch.count].contains(&1) {
        return UNSEEN;
    }
    // What fills up the last group counts nothing.
    weights.as_flattened_mut()[patch.count..].fill(0.0);
    let mut others = ZEROS;
    let places = across.as_flattened().iter().zip(down.as_flattened());
    for (to, (u, v)) in others.as_flattened_mut()[..patch.count]
        .iter_mut()
        .zip(places)
    {
        *to = interpolate(pair.second, width, height, *u, *v);
    }
    let start = others[0][0];
    // The weights, both greys, their squares, and their products.
    let mut sums = [[0.0f32; LANES]; 6];
    for group in 0..groups {
        for lane in 0..LANES {
            // Both are taken as differences, so that the sums stay small and lose no digits.
            let (one, two) = (own[group][lane], others[group][lane] - start);
            let weight = weights[group][lane];
            sums[0][lane] += weight;
            sums[1][lane] = add::<FUSED>(sums[1][lane], weight, one);
            sums[2][lane] = add::<FUSED>(sums[2][lane], weight, two);
            sums[3][lane] = add::<FUSED>(sums[3][lane], weight * one, one);
            sums[4][lane] = add::<FUSED>(sums[4][lane], weight * two, two);
            sums[5][lane] = add::<FUSED>(sums[5][lane], weight * one, two);
        }
    }
    let [total, ones, twos, squares, others, products] =
        sums.map(|lanes| lanes.iter().sum::<f32>());
    let (one, two) = (ones / total, twos / total);
    let spread = squares / total - one * one;
    let other = others / total - two * two;
    if spread < FLAT {
        return UNSEEN;
    }
    if other < FLAT {
        return 2.0;
    }
    let shared = products / total - one * two;
    1.0 - (shared / (spread * other).sqrt()).clamp(-1.0, 1.0)
}

/// The grey between four pixels, of which those beyond the border repeat the last one.
#[inline(always)]
fn interpolate(grey: &[u8], width: usize, height: usize, u: f32, v: f32) -> f32 {
    let (u, v) = (u.min((width - 1) as f32), v.min((height - 1) as f32));
    let (x, y) = (u as usize, v as usize);
    let (right, below) = ((x + 1).min(width - 1), (y + 1).min(height - 1));
    let (fx, fy) = (u - x as f32, v - y as f32);
    let at = |x: usize, y: usize| f32::from(grey[y * width + x]);
    let upper = at(x, y) + (at(right, y) - at(x, y)) * fx;
    let lower = at(x, below) + (at(right, below) - at(x, below)) * fx;
    upper + (lower - upper) * fy
}
