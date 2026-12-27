//! Silhouette inflation: a rounded solid from one mask, the weight-free component for single photos (`A-122`).
//!
//! The solid is the union of the balls whose great circles are the largest discs inside the silhouette. Its outline is therefore the silhouette's own, and it is thickest where the silhouette is widest.

use crate::hull::Field;
use crate::silhouette::{Mask, distances};
use crate::work::{ReconError, Work, filled, finish_unit};

/// Half the thickness at each pixel of a mask.
fn heights(mask: &Mask, to_outside: &[f64], work: &dyn Work) -> Result<Vec<f64>, ReconError> {
    let (width, height) = (mask.width, mask.height);
    let mut squares = filled(width * height, 0.0f64)?;
    let radius = |x: usize, y: usize| to_outside[y * width + x] - 0.5;
    for y in 0..height {
        for x in 0..width {
            if !mask.inside[y * width + x] {
                continue;
            }
            let own = radius(x, y);
            // A disc that lies within a neighbour's adds nothing. The slack keeps rounding from dropping both.
            let covered = (y.max(1) - 1..=(y + 1).min(height - 1)).any(|v| {
                (x.max(1) - 1..=(x + 1).min(width - 1)).any(|u| {
                    let apart = (u as f64 - x as f64).hypot(v as f64 - y as f64);
                    apart > 0.0 && radius(u, v) >= own + apart - 1e-9
                })
            });
            if covered {
                continue;
            }
            let reach = own.floor() as usize;
            for v in y.saturating_sub(reach)..=(y + reach).min(height - 1) {
                for u in x.saturating_sub(reach)..=(x + reach).min(width - 1) {
                    let apart = (u as f64 - x as f64).powi(2) + (v as f64 - y as f64).powi(2);
                    let cell = &mut squares[v * width + u];
                    *cell = cell.max(own * own - apart);
                }
            }
        }
        finish_unit(work)?;
    }
    Ok(squares.into_iter().map(f64::sqrt).collect())
}

/// Inflates a mask to a closed field, negative inside, whose frame is the image's: to the right, down, and into the scene, with one unit for each pixel and the middle of the thickness at zero. `steps` divides the longer side of the silhouette. Each row of the mask and each layer of the field is one work unit.
///
/// # Errors
/// Returns that the mask is empty, a refusal of memory, or that the work was stopped.
pub fn inflate(mask: &Mask, steps: usize, work: &dyn Work) -> Result<Field, ReconError> {
    let (width, height) = (mask.width, mask.height);
    if mask.count() == 0 {
        return Err(ReconError::Unfit("The photo's mask is empty.".to_owned()));
    }
    // What lies beyond the border counts as outside, so that a silhouette that touches it is closed there too.
    let (wide, high) = (width + 2, height + 2);
    let inside = |index: usize| {
        let (x, y) = (index % wide, index / wide);
        x > 0 && y > 0 && x <= width && y <= height && mask.inside[(y - 1) * width + x - 1]
    };
    let framed = Mask {
        width: wide,
        height: high,
        inside: (0..wide * high).map(inside).collect(),
    };
    let to_outside = distances(wide, high, |index| !framed.inside[index])?;
    let to_inside = distances(wide, high, |index| framed.inside[index])?;
    let thickness = heights(&framed, &to_outside, work)?;
    let own = || {
        framed
            .inside
            .iter()
            .enumerate()
            .filter(|(_, inside)| **inside)
            .map(|(at, _)| [at % wide, at / wide])
    };
    let (mut low, mut top) = ([usize::MAX; 2], [0; 2]);
    for place in own() {
        for axis in 0..2 {
            low[axis] = low[axis].min(place[axis]);
            top[axis] = top[axis].max(place[axis]);
        }
    }
    let half = thickness.iter().copied().fold(0.0, f64::max);
    let longest = (top[0] - low[0]).max(top[1] - low[1]) + 1;
    let spacing = (longest as f64 / steps as f64).max(2.0 * half / steps as f64);
    let from = [
        low[0] as f64 - 0.5 - 2.0 * spacing,
        low[1] as f64 - 0.5 - 2.0 * spacing,
        -half - 2.0 * spacing,
    ];
    let to = [
        top[0] as f64 + 0.5 + 2.0 * spacing,
        top[1] as f64 + 0.5 + 2.0 * spacing,
        half + 2.0 * spacing,
    ];
    let size: [usize; 3] =
        std::array::from_fn(|axis| ((to[axis] - from[axis]) / spacing).ceil() as usize + 1);
    // The frame around the mask is one pixel wide, and the centre of the first pixel is at one half.
    let origin = [from[0] - 0.5, from[1] - 0.5, from[2]];
    let mut values = filled(size.iter().product(), 0.0f32)?;
    let between = |numbers: &dyn Fn(usize) -> f64, x: f64, y: f64| {
        let (u, v) = (
            x.clamp(0.0, (wide - 1) as f64),
            y.clamp(0.0, (high - 1) as f64),
        );
        let (column, row) = (u as usize, v as usize);
        let (next, below) = ((column + 1).min(wide - 1), (row + 1).min(high - 1));
        let (fx, fy) = (u - column as f64, v - row as f64);
        let at = |x: usize, y: usize| numbers(y * wide + x);
        let line = |y: usize| at(column, y) * (1.0 - fx) + at(next, y) * fx;
        line(row) * (1.0 - fy) + line(below) * fy + (x - u).hypot(y - v)
    };
    let edge = |index: usize| {
        if framed.inside[index] {
            0.5 - to_outside[index]
        } else {
            to_inside[index] - 0.5
        }
    };
    for (k, layer) in values.chunks_exact_mut(size[0] * size[1]).enumerate() {
        let z = (from[2] + k as f64 * spacing).abs();
        for (index, value) in layer.iter_mut().enumerate() {
            let (x, y) = (
                from[0] + (index % size[0]) as f64 * spacing,
                from[1] + (index / size[0]) as f64 * spacing,
            );
            let off = between(&edge, x, y);
            let distance = if off >= 0.0 {
                off.hypot(z)
            } else {
                // Close to the surface this is the way along the third axis, and it falls to that along the image at the rim.
                let height = between(&|index| thickness[index], x, y).max(1e-3);
                ((z * z - height * height) / (2.0 * height.max(1.0))).max(off)
            };
            *value = distance as f32;
        }
        finish_unit(work)?;
    }
    Ok(Field {
        origin,
        spacing,
        size,
        values,
    })
}
