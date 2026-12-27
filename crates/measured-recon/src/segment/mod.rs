//! The weight-free segmenter: a graph cut with a model of the background that the image border gives, and seeds that clicks give (`A-122`). Its clean-room record is in `PROVENANCE.md`.

mod colours;
mod flow;

use crate::linear::{Vector, dot, subtract};
use crate::silhouette::Mask;
use crate::work::{ReconError, Work, filled, finish_unit};
use colours::Colours;
use flow::{Grid, STEPS};

/// The longest side of the image that is cut. A larger one is averaged down first.
const LONGEST: usize = 512;
/// What parting two pixels of one colour costs beside the colour models.
const SMOOTHNESS: f64 = 25.0;
/// The steps in which one unit of cost is counted.
const UNIT: f64 = 256.0;
/// The most by which one pixel's colour may speak for a side, so that a few odd pixels do not outweigh the outline.
const COLOUR_MAX: f64 = 60.0;
/// The rounds in which the models are learned again from the last cut.
const ROUNDS: usize = 6;
/// The radius of the seed that a click sets, as a share of the longer side.
const SEED: f64 = 0.01;

/// An image with red, green, and blue as one byte each.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    /// The width in pixels.
    pub width: usize,
    /// The height in pixels.
    pub height: usize,
    /// The bytes, row by row.
    pub pixels: &'a [u8],
}

/// A click at a place in pixels, on the object or beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seed {
    /// The place, with the centre of the first pixel at (0.5, 0.5).
    pub place: [f64; 2],
    /// Whether it is on the object.
    pub on_object: bool,
}

/// A side that is certain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    Open,
    Object,
    Background,
}

/// Masks the object. Without a click on it, the object is the largest connected part that does not look like the border of the image. With clicks, it is every connected part that holds one. A round over the image and a run of the cut are work units.
///
/// # Errors
/// Returns that nothing but background was found, a refusal of memory, or that the work was stopped.
pub fn segment(picture: &Picture<'_>, seeds: &[Seed], work: &dyn Work) -> Result<Mask, ReconError> {
    let step = picture.width.max(picture.height).div_ceil(LONGEST);
    let (width, height) = (picture.width.div_ceil(step), picture.height.div_ceil(step));
    let mut colours: Vec<Vector> = filled(width * height, [0.0; 3])?;
    for (at, colour) in colours.iter_mut().enumerate() {
        let (left, top) = (at % width * step, at / width * step);
        let (right, bottom) = (
            (left + step).min(picture.width),
            (top + step).min(picture.height),
        );
        for y in top..bottom {
            for x in left..right {
                let place = (y * picture.width + x) * 3;
                for (sum, byte) in colour.iter_mut().zip(&picture.pixels[place..place + 3]) {
                    *sum += f64::from(*byte);
                }
            }
        }
        *colour = colour.map(|sum| sum / ((right - left) * (bottom - top)) as f64);
    }
    let mut known = filled(width * height, Known::Open)?;
    let radius = (SEED * width.max(height) as f64).max(1.0);
    // A later click corrects an earlier one.
    for seed in seeds {
        let [x, y] = seed.place.map(|part| part / step as f64 - 0.5);
        for (at, known) in known.iter_mut().enumerate() {
            if ((at % width) as f64 - x).hypot((at / width) as f64 - y) <= radius {
                *known = if seed.on_object {
                    Known::Object
                } else {
                    Known::Background
                };
            }
        }
    }
    let border = |at: usize| {
        let (x, y) = (at % width, at / width);
        let depth = (width.min(height) / 50).max(1);
        x < depth || y < depth || x + depth >= width || y + depth >= height
    };
    // The object fills the middle more often than the border, so what differs from the border starts as object.
    let behind = |at: &usize| border(*at) && known[*at] != Known::Object;
    let model = Colours::learn(
        (0..colours.len())
            .filter(behind)
            .map(|at| colours[at])
            .collect(),
    );
    let nothing = || {
        ReconError::Unfit("No object was found that differs from the border of the photo. Click on the object to show it.".to_owned())
    };
    let first = model.ok_or_else(nothing)?;
    let mut own: Vec<f64> = (0..colours.len())
        .filter(|at| border(*at))
        .map(|at| first.distance(&colours[at]))
        .collect();
    own.sort_unstable_by(f64::total_cmp);
    // Nearly all of the border is background, so what is much less like it is not.
    let usual = own.get(own.len() * 9 / 10).copied().unwrap_or_default() + 4.0;
    let mut inside: Vec<bool> = (0..colours.len())
        .map(|at| match known[at] {
            Known::Object => true,
            Known::Background => false,
            Known::Open => !border(at) && first.distance(&colours[at]) > usual,
        })
        .collect();
    finish_unit(work)?;
    let ties = neighbours(&colours, width, height);
    for _ in 0..ROUNDS {
        let side = |wanted: bool| {
            let pixels = colours
                .iter()
                .zip(&inside)
                .filter(|(_, inside)| **inside == wanted);
            Colours::learn(pixels.map(|(colour, _)| *colour).collect())
        };
        let (Some(object), Some(background)) = (side(true), side(false)) else {
            break;
        };
        let mut grid = Grid::new(width, height)?;
        for (at, colour) in colours.iter().enumerate() {
            let (to_source, to_sink) = match known[at] {
                Known::Object => (1 << 40, 0),
                Known::Background => (0, 1 << 40),
                Known::Open => {
                    let speaks = background.distance(colour) - object.distance(colour);
                    let speaks = (speaks.clamp(-COLOUR_MAX, COLOUR_MAX) * UNIT).round() as i64;
                    (speaks.max(0), (-speaks).max(0))
                }
            };
            grid.tie(at, to_source, to_sink);
            for (direction, cost) in ties[at].iter().enumerate() {
                grid.join(at, direction, *cost);
            }
        }
        let cut = grid.cut(work)?;
        finish_unit(work)?;
        let settled = cut == inside;
        inside = cut;
        if settled {
            break;
        }
    }
    let parts = connected(&inside, width, height);
    let clicked: Vec<u32> = (0..inside.len())
        .filter(|at| known[*at] == Known::Object && inside[*at])
        .map(|at| parts[at])
        .collect();
    let mut sizes = vec![0usize; parts.iter().copied().max().unwrap_or_default() as usize + 1];
    for part in parts.iter().filter(|part| **part > 0) {
        sizes[*part as usize] += 1;
    }
    let largest = (1..sizes.len()).max_by_key(|part| (sizes[*part], std::cmp::Reverse(*part)));
    let largest = largest.ok_or_else(nothing)? as u32;
    let kept = |part: u32| {
        part > 0
            && if clicked.is_empty() {
                part == largest
            } else {
                clicked.contains(&part)
            }
    };
    let whole = (0..picture.width * picture.height).map(|at| {
        let (x, y) = (at % picture.width / step, at / picture.width / step);
        kept(parts[y * width + x])
    });
    Ok(Mask {
        width: picture.width,
        height: picture.height,
        inside: whole.collect(),
    })
}

/// What parting each pixel from each neighbour costs: less where the colour changes more than it does on average.
fn neighbours(colours: &[Vector], width: usize, height: usize) -> Vec<[i64; 8]> {
    let other = |at: usize, [dx, dy]: [i32; 2]| {
        let (x, y) = ((at % width) as i32 + dx, (at / width) as i32 + dy);
        let inside = x >= 0 && y >= 0 && x < width as i32 && y < height as i32;
        inside.then(|| y as usize * width + x as usize)
    };
    let change = |one: usize, two: usize| {
        let off = subtract(&colours[one], &colours[two]);
        dot(&off, &off)
    };
    let (mut sum, mut count) = (0.0, 0.0);
    for at in 0..colours.len() {
        for step in &STEPS[4..] {
            if let Some(other) = other(at, *step) {
                sum += change(at, other);
                count += 1.0;
            }
        }
    }
    let falloff = if sum > 0.0 { count / (2.0 * sum) } else { 0.0 };
    let cost = |at: usize| {
        STEPS.map(|step| {
            let length = f64::from(step[0] * step[0] + step[1] * step[1]).sqrt();
            other(at, step).map_or(0, |other| {
                (SMOOTHNESS * UNIT * (-falloff * change(at, other)).exp() / length).round() as i64
            })
        })
    };
    (0..colours.len()).map(cost).collect()
}

/// Numbers the connected parts of a mask from one. Pixels outside it have zero.
fn connected(inside: &[bool], width: usize, height: usize) -> Vec<u32> {
    let mut parts = vec![0; inside.len()];
    let mut last = 0;
    let mut open = Vec::new();
    for start in 0..inside.len() {
        if !inside[start] || parts[start] > 0 {
            continue;
        }
        last += 1;
        parts[start] = last;
        open.push(start);
        while let Some(at) = open.pop() {
            let (x, y) = (at % width, at / width);
            let around = [
                (x > 0).then(|| at - 1),
                (x + 1 < width).then_some(at + 1),
                (y > 0).then(|| at - width),
                (y + 1 < height).then_some(at + width),
            ];
            for other in around.into_iter().flatten() {
                if inside[other] && parts[other] == 0 {
                    parts[other] = last;
                    open.push(other);
                }
            }
        }
    }
    parts
}
