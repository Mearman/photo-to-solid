//! Which depths several views agree on, and the one cloud of points that they make.
//!
//! Ported from `src/core/dense/geomFilter.js`, `fusion.js`, `fusionPlan.js`, and `voxelAccumulator.js` of WebSfM 1.2.0, without the slabs and bands by which upstream divides scenes that do not fit a browser's memory. Copyright (c) 2026 Felix Dahle. MIT licence, whose text is in `LICENSE-WEBSFM`.

use std::collections::BTreeMap;

use crate::camera::parallax;
use crate::depth_maps::Depths;
use crate::linear::{Vector, add, apply, dot, norm, scale, subtract, transpose, unit};
use crate::work::{ReconError, Work, finish_unit};

/// What the views have to agree on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Agreement {
    /// The other views that have to confirm a depth before fusion.
    pub confirming: usize,
    /// The other views that have to agree with a fused point.
    pub agreeing: usize,
    /// The largest cost of a fused depth.
    pub cost_max: f32,
}

impl Agreement {
    /// What the measured route uses: with three views that confirm and four that agree, a point rests on more than `support_views_min` photos.
    pub const MEASURED: Self = Self {
        confirming: 3,
        agreeing: 4,
        cost_max: 0.4,
    };
}

/// The largest cost before the views are asked.
const COST_MAX: f32 = 0.9;
/// The largest way in pixels from a pixel to another view's surface and back.
const RETURN_MAX: f64 = 1.0;
/// The smallest angles in degrees between two views that confirm each other, before and in fusion.
const ANGLES_MIN: [f64; 2] = [3.0, 2.0];
/// By which share another view has to see farther to see through a point.
const THROUGH: f64 = 1.02;
/// The share of its depth by which a point may be off in another view.
const DEPTH_OFF: f64 = 0.01;
/// The pixels around a point's place in another view that are searched for its depth.
const AROUND: i32 = 2;
/// The largest angle in degrees between a surface and the way to the camera.
const SLANT_MAX: f64 = 80.0;

/// A point of the fused cloud.
#[derive(Clone, Debug, PartialEq)]
pub struct Fused {
    /// The point.
    pub point: Vector,
    /// The outward normal.
    pub normal: Vector,
    /// The brightness of the photos there.
    pub grey: u8,
    /// The views that agree on it.
    pub views: Vec<usize>,
}

fn pixel(maps: &Depths, at: usize) -> [f64; 2] {
    [
        (at % maps.map.width) as f64 + 0.5,
        (at / maps.map.width) as f64 + 0.5,
    ]
}

/// Drops the depths that too few other views confirm: the way from a pixel to the other view's surface and back ends within a pixel. One that more views see through than confirm goes too. Each view is one work unit.
///
/// # Errors
/// Returns that the work was stopped.
pub fn filter(
    views: &mut [Option<Depths>],
    agreement: &Agreement,
    work: &dyn Work,
) -> Result<(), ReconError> {
    let mut kept: Vec<Option<Vec<f32>>> = Vec::new();
    for (own, maps) in views.iter().enumerate() {
        let Some(maps) = maps else {
            kept.push(None);
            continue;
        };
        let place = maps.map.camera.position();
        let judge = |at: usize| {
            let depth = f64::from(maps.map.depths[at]);
            if depth <= 0.0 || maps.costs[at] > COST_MAX {
                return 0.0;
            }
            let from = pixel(maps, at);
            let point = maps.map.camera.unproject(&from, depth);
            let (mut agree, mut seen, mut through) = (0, 0, 0);
            for (other, theirs) in views.iter().enumerate() {
                let Some(theirs) = theirs.as_ref().filter(|_| other != own) else {
                    continue;
                };
                let camera = &theirs.map.camera;
                let Some(shown) = camera.project(&point) else {
                    continue;
                };
                let inside = shown[0] >= 0.0
                    && shown[1] >= 0.0
                    && shown[0] < theirs.map.width as f64
                    && shown[1] < theirs.map.height as f64;
                if !inside
                    || parallax(&place, &camera.position(), &point).to_degrees() < ANGLES_MIN[0]
                {
                    continue;
                }
                seen += 1;
                let Some(reading) = theirs.map.at(shown, f64::INFINITY) else {
                    continue;
                };
                let back = maps
                    .map
                    .camera
                    .error(&camera.unproject(&shown, reading), &from);
                if back <= RETURN_MAX {
                    agree += 1;
                } else if reading > camera.place(&point)[2] * THROUGH {
                    through += 1;
                }
            }
            // Where a single other view sees a place at all, it is enough.
            let needed = if seen <= 1 { 1 } else { agreement.confirming };
            if agree >= needed && through <= agree {
                maps.map.depths[at]
            } else {
                0.0
            }
        };
        kept.push(Some((0..maps.map.depths.len()).map(judge).collect()));
        finish_unit(work)?;
    }
    for (maps, kept) in views.iter_mut().zip(kept) {
        if let (Some(maps), Some(kept)) = (maps, kept) {
            maps.map.depths = kept;
        }
    }
    Ok(())
}

/// What fell into one cell.
#[derive(Default)]
struct Cell {
    point: Vector,
    normal: Vector,
    grey: f64,
    count: u32,
    views: Vec<usize>,
}

/// Joins the depths of all views to one cloud: a depth on which enough views agree becomes a point, and points in one cell become their mean. `greys` are the photos. Each view is one work unit.
///
/// # Errors
/// Returns that the work was stopped.
pub fn fuse(
    views: &[Option<Depths>],
    greys: &[&[u8]],
    agreement: &Agreement,
    work: &dyn Work,
) -> Result<Vec<Fused>, ReconError> {
    // The size of a pixel on the surface, the middle one of all views.
    let mut sizes: Vec<f64> = views
        .iter()
        .flatten()
        .filter_map(|maps| {
            let mut depths: Vec<f64> = maps
                .map
                .depths
                .iter()
                .filter(|depth| **depth > 0.0)
                .map(|depth| f64::from(*depth))
                .collect();
            (!depths.is_empty())
                .then(|| crate::registration::median(&mut depths) / maps.map.camera.focal)
        })
        .collect();
    if sizes.is_empty() {
        return Ok(Vec::new());
    }
    let side = crate::registration::median(&mut sizes);
    let mut cells: BTreeMap<[i64; 3], Cell> = BTreeMap::new();
    for (own, maps) in views.iter().enumerate() {
        let Some(maps) = maps else { continue };
        let place = maps.map.camera.position();
        let back = transpose(&maps.map.camera.rotation);
        for (at, depth) in maps
            .map
            .depths
            .iter()
            .enumerate()
            .filter(|(_, depth)| **depth > 0.0)
        {
            if maps.costs[at] > agreement.cost_max {
                continue;
            }
            let point = maps
                .map
                .camera
                .unproject(&pixel(maps, at), f64::from(*depth));
            let (mut seen, mut widest, mut agreeing) = (0, 0.0f64, vec![own]);
            for (other, theirs) in views.iter().enumerate() {
                let Some(theirs) = theirs.as_ref().filter(|_| other != own) else {
                    continue;
                };
                let camera = &theirs.map.camera;
                let Some([x, y]) = camera.project(&point) else {
                    continue;
                };
                let there = camera.place(&point)[2];
                let angle = parallax(&place, &camera.position(), &point).to_degrees();
                if theirs.map.contains([x, y]) && angle >= ANGLES_MIN[1] {
                    seen += 1;
                }
                let near = (-AROUND..=AROUND).any(|v| {
                    (-AROUND..=AROUND).any(|u| {
                        let reading = theirs.map.nearest([x + f64::from(u), y + f64::from(v)]);
                        reading.is_some_and(|reading| (reading - there).abs() <= DEPTH_OFF * there)
                    })
                });
                if near {
                    agreeing.push(other);
                    widest = widest.max(angle);
                }
            }
            let needed = if seen <= 1 { 1 } else { agreement.agreeing };
            if agreeing.len() <= needed || widest < ANGLES_MIN[1] {
                continue;
            }
            let way = unit(&subtract(&place, &point));
            let mut normal = unit(&apply(&back, &maps.normals[at].map(f64::from)));
            if dot(&normal, &way) < 0.0 {
                normal = normal.map(|part| -part);
            }
            if dot(&normal, &way) < SLANT_MAX.to_radians().cos() {
                continue;
            }
            let cell = cells
                .entry(point.map(|part| (part / side).floor() as i64))
                .or_default();
            cell.point = add(&cell.point, &point);
            cell.normal = add(&cell.normal, &normal);
            cell.grey += f64::from(greys[own][at]);
            cell.count += 1;
            if agreeing.len() > cell.views.len() {
                cell.views = agreeing;
            }
        }
        finish_unit(work)?;
    }
    // A cell with little in it and nothing around it is a stray.
    let alone = |key: &[i64; 3], cell: &Cell| {
        let around = (0..27i64).filter(|at| *at != 13);
        let near = around.filter(|at| {
            cells.contains_key(&[
                key[0] + at / 9 - 1,
                key[1] + at / 3 % 3 - 1,
                key[2] + at % 3 - 1,
            ])
        });
        cell.count <= 2 && near.take(2).count() < 2
    };
    let points = cells
        .iter()
        .filter(|(key, cell)| !alone(key, cell))
        .map(|(_, cell)| {
            let share = 1.0 / f64::from(cell.count);
            let normal = if norm(&cell.normal) > 1e-9 {
                unit(&cell.normal)
            } else {
                [0.0, 0.0, 1.0]
            };
            Fused {
                point: scale(&cell.point, share),
                normal,
                grey: (cell.grey * share).round() as u8,
                views: cell.views.clone(),
            }
        });
    Ok(points.collect())
}
