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
/// The variance in grey below which a patch counts as flat.
const FLAT: f32 = 1e-6;

/// The squared distance of two descriptors. The loop is over whole numbers, so it gives the same on every path.
#[inline(always)]
fn distance(one: &[u8; DESCRIPTOR_BYTES], two: &[u8; DESCRIPTOR_BYTES]) -> u32 {
    let mut sum = 0;
    for (one, two) in one.iter().zip(two) {
        let step = i32::from(*one) - i32::from(*two);
        sum += (step * step) as u32;
    }
    sum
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
}

impl<'a> Pair<'a> {
    /// Reads the pair of a checked call.
    #[must_use]
    pub fn new(call: &Checked<'a>) -> Self {
        let (head, pixels) = call.activations.split_at(PAIR_HEAD as usize * 4);
        let head = words(head);
        let number = |index: usize| f32::from_bits(head[index]);
        let (first, second) = pixels.split_at(pixel_words(head[0], head[1]) as usize * 4);
        Self {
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
        }
    }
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
    let ray = |x: f32, y: f32| ((x - cx) / fx, (y - cy) / fy);
    let (rx, ry) = ray(column as f32, line as f32);
    // The plane is all points whose product with the normal is `offset`.
    let offset = depth * (nx * rx + ny * ry + nz);
    if depth <= 0.0 || offset.abs() < 1e-9 {
        return 2.0;
    }
    let middle = f32::from(pair.first[line * pair.width + column]);
    let mut count = 0;
    let (mut across, mut down, mut away) =
        ([0.0f32; SAMPLES], [0.0f32; SAMPLES], [0.0f32; SAMPLES]);
    let (mut own, mut weight) = ([0.0f32; SAMPLES], [0.0f32; SAMPLES]);
    // The steps on either side are the same, so that the middle is a sample.
    let half = pair.radius / pair.step as i32 * pair.step as i32;
    for y in (-half..=half).step_by(pair.step) {
        for x in (-half..=half).step_by(pair.step) {
            let (u, v) = (column as i32 + x, line as i32 + y);
            if u < 0 || v < 0 || u >= pair.width as i32 || v >= pair.height as i32 {
                continue;
            }
            let (ru, rv) = ray(u as f32, v as f32);
            let towards = (nx * ru + ny * rv + nz) / offset;
            let [a, b, c, d, e, f, g, h, i] = pair.rotation;
            let [tx, ty, tz] = pair.translation;
            across[count] = a * ru + b * rv + c + tx * towards;
            down[count] = d * ru + e * rv + f + ty * towards;
            let z = g * ru + h * rv + i + tz * towards;
            // The point lies behind the other camera, which cannot see it.
            if z * towards <= 0.0 {
                return UNSEEN;
            }
            away[count] = z;
            let grey = f32::from(pair.first[v as usize * pair.width + u as usize]);
            let step = grey - middle;
            own[count] = step;
            let far = (x * x + y * y) as f32;
            weight[count] = (-far * pair.falloff[0] - step * step * pair.falloff[1]).exp();
            count += 1;
        }
    }
    if count < 4 {
        return UNSEEN;
    }
    let [fx, fy, cx, cy] = pair.others;
    let [width, height] = pair.other;
    let mut start = 0.0;
    let (mut total, mut ones, mut twos) = (0.0f32, 0.0f32, 0.0f32);
    let (mut squares, mut others, mut products) = (0.0f32, 0.0f32, 0.0f32);
    for index in 0..count {
        let u = fx * (across[index] / away[index]) + cx;
        let v = fy * (down[index] / away[index]) + cy;
        if !(u >= 0.0 && v >= 0.0 && u < width as f32 && v < height as f32) {
            return UNSEEN;
        }
        let grey = interpolate(pair.second, width, height, u, v);
        if index == 0 {
            start = grey;
        }
        // Both are taken as differences, so that the sums stay small and lose no digits.
        let (one, two, weight) = (own[index], grey - start, weight[index]);
        total += weight;
        ones = add::<FUSED>(ones, weight, one);
        twos = add::<FUSED>(twos, weight, two);
        squares = add::<FUSED>(squares, weight * one, one);
        others = add::<FUSED>(others, weight * two, two);
        products = add::<FUSED>(products, weight * one, two);
    }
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
