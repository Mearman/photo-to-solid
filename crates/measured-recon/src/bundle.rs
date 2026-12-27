//! Moves cameras and points together until the features lie as close as they can to where the points are shown.
//!
//! The points are eliminated from each step, as in `crates/reconstruction/src/bundle` of WebSfM 1.2.0, without that crate's lens, rig, and survey terms.

use crate::camera::Camera;
use crate::linear::{Matrix, Vector, add, apply, multiply, rotation, skew, solve, solve_symmetric};
use crate::tracks::Tracks;
use crate::work::{ReconError, Work, finish_unit};

/// The error in pixels at which a feature has half of its weight.
const DOUBTFUL: f64 = 1.0;

/// One adjustment.
#[derive(Clone, Copy, Debug)]
pub struct Adjustment<'a> {
    /// The places of each view's features.
    pub features: &'a [Vec<[f64; 2]>],
    /// The group of each view whose cameras share one focal length, or `None` where it is held.
    pub groups: &'a [Option<usize>],
    /// The focal length that is expected of each group.
    pub expected: &'a [f64],
    /// By which share it is expected to be wrong.
    pub focal_error: f64,
    /// The most steps.
    pub steps: usize,
}

/// One feature with the slots of its camera and focal length.
struct Seen {
    camera: Option<usize>,
    view: usize,
    group: Option<usize>,
    place: [f64; 2],
}

struct Point {
    index: usize,
    place: Vector,
    seen: Vec<Seen>,
}

/// What a step needs of one feature: the errors, their slopes for the camera, for the focal length, and for the point, and the weight.
struct Slopes {
    off: [f64; 2],
    camera: [[f64; 6]; 2],
    focal: [f64; 2],
    point: [[f64; 3]; 2],
    weight: f64,
}

fn slopes(camera: &Camera, point: &Vector, seen: &[f64; 2]) -> Option<Slopes> {
    let turned = apply(&camera.rotation, point);
    let [x, y, z] = add(&turned, &camera.translation);
    if z <= 0.0 {
        return None;
    }
    let (u, v) = (x / z, y / z);
    let factor = camera.focal / z;
    let off = [
        camera.focal * u + camera.centre[0] - seen[0],
        camera.focal * v + camera.centre[1] - seen[1],
    ];
    let moved = [[factor, 0.0, -factor * u], [0.0, factor, -factor * v]];
    let turn = skew(&turned);
    let by = |matrix: &Matrix, row: &Vector| -> Vector {
        std::array::from_fn(|column| (0..3).map(|k| row[k] * matrix[k][column]).sum())
    };
    let camera_slopes = moved.map(|row| {
        let around = by(&turn, &row);
        [row[0], row[1], row[2], -around[0], -around[1], -around[2]]
    });
    let far = off[0] * off[0] + off[1] * off[1];
    Some(Slopes {
        off,
        camera: camera_slopes,
        focal: [u, v],
        point: moved.map(|row| by(&camera.rotation, &row)),
        weight: 1.0 / (1.0 + far / (DOUBTFUL * DOUBTFUL)),
    })
}

/// Adjusts the cameras and the points. The first placed camera stays where it is. Each step is one work unit.
///
/// # Errors
/// Returns that the work was stopped.
pub fn adjust(
    cameras: &mut [Option<Camera>],
    tracks: &mut Tracks,
    adjustment: &Adjustment<'_>,
    work: &dyn Work,
) -> Result<(), ReconError> {
    let placed: Vec<usize> = (0..cameras.len())
        .filter(|view| cameras[*view].is_some())
        .collect();
    let slot = |view: usize| placed.iter().skip(1).position(|other| *other == view);
    let free = placed.len().saturating_sub(1) * 6;
    let mut points: Vec<Point> = tracks
        .iter()
        .map(|(index, track)| Point {
            index,
            place: track.point,
            seen: track
                .seen
                .iter()
                .filter(|(view, _)| cameras[**view].is_some())
                .map(|(view, feature)| Seen {
                    camera: slot(*view).map(|slot| slot * 6),
                    view: *view,
                    group: adjustment.groups[*view].map(|group| free + group),
                    place: adjustment.features[*view][*feature as usize],
                })
                .collect(),
        })
        .collect();
    let size = free + adjustment.expected.len();
    let mut current: Vec<Option<Camera>> = cameras.to_vec();
    let mut cost = total(&current, &points, adjustment);
    let mut damping = 1e-4;
    for _ in 0..adjustment.steps {
        let step = reduced(&current, &points, adjustment, size, free, damping);
        finish_unit(work)?;
        let Some((shifts, moves)) = step else {
            damping *= 10.0;
            if damping > 1e8 {
                break;
            }
            continue;
        };
        let mut next = current.clone();
        for (view, camera) in next.iter_mut().enumerate() {
            let Some(camera) = camera else { continue };
            if let Some(slot) = slot(view).map(|slot| slot * 6) {
                let at = |k: usize| shifts[slot + k];
                camera.translation = add(&camera.translation, &[at(0), at(1), at(2)]);
                camera.rotation = multiply(&rotation(&[at(3), at(4), at(5)]), &camera.rotation);
            }
            if let Some(group) = adjustment.groups[view] {
                camera.focal += shifts[free + group];
            }
        }
        for (point, step) in points.iter_mut().zip(&moves) {
            point.place = add(&point.place, step);
        }
        let after = total(&next, &points, adjustment);
        if after < cost {
            let gain = (cost - after) / cost;
            (current, cost) = (next, after);
            damping = (damping * 0.2).max(1e-12);
            if gain < 1e-9 {
                break;
            }
        } else {
            for (point, step) in points.iter_mut().zip(&moves) {
                point.place = add(&point.place, &step.map(|part| -part));
            }
            damping *= 8.0;
            if damping > 1e8 {
                break;
            }
        }
    }
    cameras.copy_from_slice(&current);
    for point in points {
        tracks.place(point.index, point.place);
    }
    Ok(())
}

fn total(cameras: &[Option<Camera>], points: &[Point], adjustment: &Adjustment<'_>) -> f64 {
    let mut sum = 0.0;
    for point in points {
        for seen in &point.seen {
            let Some(camera) = &cameras[seen.view] else {
                continue;
            };
            let far = camera.error(&point.place, &seen.place);
            // The cost whose slope has the weight above. A point behind its camera costs as much as one that is very far off.
            sum += (far.min(1e6) / DOUBTFUL).powi(2).ln_1p();
        }
    }
    let mut known = vec![false; adjustment.expected.len()];
    for (camera, group) in cameras.iter().zip(adjustment.groups) {
        if let (Some(camera), Some(group)) = (camera, group)
            && !std::mem::replace(&mut known[*group], true)
        {
            let expected = adjustment.expected[*group];
            sum += ((camera.focal - expected) / (adjustment.focal_error * expected)).powi(2);
        }
    }
    sum
}

/// One damped step for the cameras and focal lengths, and one for each point.
fn reduced(
    cameras: &[Option<Camera>],
    points: &[Point],
    adjustment: &Adjustment<'_>,
    size: usize,
    free: usize,
    damping: f64,
) -> Option<(Vec<f64>, Vec<Vector>)> {
    let mut square = vec![0.0; size * size];
    let mut right = vec![0.0; size];
    let mut parts = Vec::with_capacity(points.len());
    for point in points {
        let (mut own, mut pull) = ([[0.0; 3]; 3], [0.0; 3]);
        // The products of the point's slopes with those of each slot that sees it.
        let mut shared: Vec<(usize, Vector)> = Vec::new();
        for seen in &point.seen {
            let Some(camera) = &cameras[seen.view] else {
                continue;
            };
            let Some(slope) = slopes(camera, &point.place, &seen.place) else {
                continue;
            };
            for axis in 0..2 {
                let (off, weight, by_point) = (slope.off[axis], slope.weight, slope.point[axis]);
                for row in 0..3 {
                    pull[row] -= weight * by_point[row] * off;
                    for column in 0..3 {
                        own[row][column] += weight * by_point[row] * by_point[column];
                    }
                }
                let mut slots: Vec<(usize, f64)> = Vec::with_capacity(7);
                if let Some(slot) = seen.camera {
                    slots.extend((0..6).map(|k| (slot + k, slope.camera[axis][k])));
                }
                slots.extend(seen.group.map(|slot| (slot, slope.focal[axis])));
                for (a, one) in &slots {
                    right[*a] -= weight * one * off;
                    for (b, two) in &slots {
                        square[a * size + b] += weight * one * two;
                    }
                    let add = by_point.map(|part| weight * one * part);
                    match shared.iter_mut().find(|(slot, _)| slot == a) {
                        Some((_, sum)) => *sum = crate::linear::add(sum, &add),
                        None => shared.push((*a, add)),
                    }
                }
            }
        }
        for (index, row) in own.iter_mut().enumerate() {
            row[index] = row[index] * (1.0 + damping) + 1e-12;
        }
        let inverse = [0, 1, 2].map(|k| {
            solve(
                own,
                std::array::from_fn(|row| f64::from(u8::from(row == k))),
            )
        });
        let [Some(a), Some(b), Some(c)] = inverse else {
            parts.push(None);
            continue;
        };
        let inverse = [a, b, c];
        let along = apply(&inverse, &pull);
        for (a, one) in &shared {
            let through = apply(&inverse, one);
            right[*a] -= crate::linear::dot(one, &along);
            for (b, two) in &shared {
                square[a * size + b] -= crate::linear::dot(&through, two);
            }
        }
        parts.push(Some((inverse, pull, shared)));
    }
    for (group, expected) in adjustment.expected.iter().enumerate() {
        let weight = (adjustment.focal_error * expected).powi(-2);
        let slot = free + group;
        let member = cameras
            .iter()
            .zip(adjustment.groups)
            .find_map(|(camera, own)| camera.filter(|_| *own == Some(group)));
        square[slot * size + slot] += weight;
        if let Some(camera) = member {
            right[slot] -= weight * (camera.focal - expected);
        }
    }
    for k in 0..size {
        square[k * size + k] = square[k * size + k] * (1.0 + damping) + 1e-9;
    }
    let shifts = solve_symmetric(square, right)?;
    let moves = parts.into_iter().map(|part| {
        part.map_or([0.0; 3], |(inverse, mut pull, shared)| {
            for (slot, slope) in shared {
                pull = add(&pull, &slope.map(|part| -part * shifts[slot]));
            }
            apply(&inverse, &pull)
        })
    });
    let moves = moves.collect();
    Some((shifts, moves))
}
