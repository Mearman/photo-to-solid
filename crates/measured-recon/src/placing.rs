//! Puts a generated shape in the camera of a photograph and compares outlines (`A-008`, `A-093`).

use core_contracts::choices::Placement;
use orchestrator::reconstruction::Agreement;

use crate::camera::Camera;
use crate::linear::{
    IDENTITY, Matrix, Vector, add, apply, multiply, rotation, scale, subtract, transpose,
};
use crate::silhouette::Mask;
use crate::work::{ReconError, Work, finish_unit};

/// The longest side in pixels at which a placement is searched for.
const SEARCHED: usize = 160;
/// The rounds of the search, each with half the steps of the one before.
const ROUNDS: usize = 7;
/// By how much another orientation has to fit better than the model's own before it is taken.
const TURN_GAIN: f64 = 0.02;

/// A surface by its corners.
#[derive(Clone, Copy, Debug)]
pub struct Surface<'a> {
    /// The corners.
    pub corners: &'a [Vector],
    /// Three corners for each face.
    pub faces: &'a [[u32; 3]],
}

/// Which pixels a surface covers in a camera, judged at their centres. A face that is not wholly in front of the camera covers none.
#[must_use]
pub fn silhouette(surface: Surface<'_>, camera: &Camera, [width, height]: [usize; 2]) -> Mask {
    let seen: Vec<Option<[f64; 2]>> = surface
        .corners
        .iter()
        .map(|corner| camera.project(corner))
        .collect();
    let mut inside = vec![false; width * height];
    for face in surface.faces {
        let [Some(a), Some(b), Some(c)] = face.map(|corner| seen[corner as usize]) else {
            continue;
        };
        let range = |axis: usize, side: usize| {
            let low = a[axis].min(b[axis]).min(c[axis]) - 0.5;
            let high = a[axis].max(b[axis]).max(c[axis]) - 0.5;
            let last = side as f64 - 1.0;
            (high >= 0.0 && low <= last)
                .then(|| low.max(0.0).ceil() as usize..=high.min(last).floor() as usize)
        };
        let (Some(columns), Some(rows)) = (range(0, width), range(1, height)) else {
            continue;
        };
        let edge = |from: [f64; 2], to: [f64; 2], x: f64, y: f64| {
            (to[0] - from[0]) * (y - from[1]) - (to[1] - from[1]) * (x - from[0])
        };
        for row in rows {
            let y = row as f64 + 0.5;
            for column in columns.clone() {
                let x = column as f64 + 0.5;
                let sides = [edge(a, b, x, y), edge(b, c, x, y), edge(c, a, x, y)];
                if sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0) {
                    inside[row * width + column] = true;
                }
            }
        }
    }
    Mask {
        width,
        height,
        inside,
    }
}

/// The intersection of two masks of one size divided by their union, 0 where both are empty.
#[must_use]
pub fn overlap(one: &Mask, two: &Mask) -> f64 {
    let pairs = || one.inside.iter().zip(&two.inside);
    let both = pairs().filter(|(one, two)| **one && **two).count();
    let any = pairs().filter(|(one, two)| **one || **two).count();
    if any == 0 {
        0.0
    } else {
        both as f64 / any as f64
    }
}

/// Compares the outline of a surface with that of a photograph.
#[must_use]
pub fn agreement(surface: Surface<'_>, camera: &Camera, mask: &Mask) -> Agreement {
    let own = silhouette(surface, camera, [mask.width, mask.height]);
    let share = mask.count() as f64 / own.count().max(1) as f64;
    Agreement {
        scale: share.sqrt(),
        overlap: overlap(&own, mask),
    }
}

/// A mask averaged down until its longest side is at most `longest`, with the camera that sees it.
fn smaller(mask: &Mask, camera: &Camera, longest: usize) -> (Mask, Camera) {
    let step = mask.width.max(mask.height).div_ceil(longest).max(1);
    let (width, height) = ((mask.width / step).max(1), (mask.height / step).max(1));
    let covered = |column: usize, row: usize| {
        let cells = (0..step * step).map(|at| (column * step + at % step, row * step + at / step));
        let held = cells.filter(|(x, y)| {
            *x < mask.width && *y < mask.height && mask.inside[y * mask.width + x]
        });
        2 * held.count() >= step * step
    };
    let inside = (0..width * height)
        .map(|at| covered(at % width, at / width))
        .collect();
    let share = 1.0 / step as f64;
    let camera = Camera {
        focal: camera.focal * share,
        centre: camera.centre.map(|part| part * share),
        ..*camera
    };
    (
        Mask {
            width,
            height,
            inside,
        },
        camera,
    )
}

/// The mean place of the pixels inside a mask, or `None` for an empty one.
#[must_use]
pub fn middle(mask: &Mask) -> Option<[f64; 2]> {
    let mut sum = [0.0; 2];
    for (at, _) in mask.inside.iter().enumerate().filter(|(_, held)| **held) {
        sum[0] += (at % mask.width) as f64 + 0.5;
        sum[1] += (at / mask.width) as f64 + 0.5;
    }
    let count = mask.count();
    (count > 0).then(|| sum.map(|part| part / count as f64))
}

/// A shape in the frame of the camera: turned about its middle, scaled, and shifted across the line of sight.
#[derive(Clone, Copy, Debug)]
struct Pose {
    turn: Matrix,
    scale: f64,
    shift: [f64; 2],
}

/// One step of the search.
type Change = Box<dyn Fn(&Pose) -> Pose>;

/// The rotations that carry the axes onto axes, the identity first.
fn quarter_turns() -> Vec<Matrix> {
    let quarter = std::f64::consts::FRAC_PI_2;
    let mut turns = vec![IDENTITY];
    for tip in [
        [0.0; 3],
        [quarter, 0.0, 0.0],
        [2.0 * quarter, 0.0, 0.0],
        [-quarter, 0.0, 0.0],
        [0.0, quarter, 0.0],
        [0.0, -quarter, 0.0],
    ] {
        for spin in 0..4 {
            let spun = rotation(&[0.0, 0.0, f64::from(spin) * quarter]);
            let turn = multiply(&spun, &rotation(&tip));
            // Whole numbers but for rounding.
            let turn = turn.map(|row| row.map(f64::round));
            if !turns.contains(&turn) {
                turns.push(turn);
            }
        }
    }
    turns
}

/// A rotation as a unit quaternion, its real part first.
#[must_use]
pub fn quaternion(turn: &Matrix) -> [f64; 4] {
    let trace = turn[0][0] + turn[1][1] + turn[2][2];
    let largest = (0..3).max_by(|a, b| turn[*a][*a].total_cmp(&turn[*b][*b]));
    let raw = match largest {
        Some(i) if trace <= turn[i][i] => {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let mut parts = [0.0; 4];
            parts[0] = turn[k][j] - turn[j][k];
            parts[i + 1] = 1.0 + turn[i][i] - turn[j][j] - turn[k][k];
            parts[j + 1] = turn[j][i] + turn[i][j];
            parts[k + 1] = turn[k][i] + turn[i][k];
            parts
        }
        _ => [
            1.0 + trace,
            turn[2][1] - turn[1][2],
            turn[0][2] - turn[2][0],
            turn[1][0] - turn[0][1],
        ],
    };
    let length = raw.iter().map(|part| part * part).sum::<f64>().sqrt();
    raw.map(|part| part / length)
}

/// Finds the orientation, scale, and place across the line of sight in which the outline of a surface overlaps a mask best, with the middle of the surface at `depth` in front of the camera. The model's own axes are taken for those of the camera, unless another quarter turn fits clearly better. Every round of the search is one work unit.
///
/// # Errors
/// Returns that the mask or the surface is empty, or that the work was stopped.
pub fn place(
    surface: Surface<'_>,
    camera: &Camera,
    mask: &Mask,
    depth: f64,
    work: &dyn Work,
) -> Result<(Placement, f64), ReconError> {
    let empty = || ReconError::Unfit("The photo's mask or the solid is empty.".to_owned());
    let (target, seen) = smaller(mask, camera, SEARCHED);
    let place = middle(&target).ok_or_else(empty)?;
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for corner in surface.corners {
        for axis in 0..3 {
            low[axis] = low[axis].min(corner[axis]);
            high[axis] = high[axis].max(corner[axis]);
        }
    }
    if surface.corners.is_empty() {
        return Err(empty());
    }
    let centre = scale(&add(&low, &high), 0.5);
    let centred: Vec<Vector> = surface
        .corners
        .iter()
        .map(|corner| subtract(corner, &centre))
        .collect();
    // The search runs in the camera's own frame.
    let own = Camera {
        rotation: IDENTITY,
        translation: [0.0; 3],
        ..seen
    };
    let size = [target.width, target.height];
    let drawn = |pose: &Pose, camera: &Camera, size: [usize; 2]| {
        let corners: Vec<Vector> = centred
            .iter()
            .map(|corner| {
                let turned = scale(&apply(&pose.turn, corner), pose.scale);
                add(&turned, &[pose.shift[0], pose.shift[1], depth])
            })
            .collect();
        let moved = Surface {
            corners: &corners,
            faces: surface.faces,
        };
        silhouette(moved, camera, size)
    };
    let extent = (0..3)
        .map(|axis| high[axis] - low[axis])
        .fold(0.0, f64::max);
    let area = target.count() as f64;
    // Fits scale and place of one orientation to the area and the middle of the mask.
    let fitted = |turn: Matrix| {
        let side = area.sqrt() * depth / own.focal;
        let line = own.normalise(&place);
        let mut pose = Pose {
            turn,
            scale: side / extent.max(f64::MIN_POSITIVE),
            shift: [line[0] * depth, line[1] * depth],
        };
        for _ in 0..4 {
            let image = drawn(&pose, &own, size);
            let Some(found) = middle(&image) else { break };
            pose.scale *= (area / image.count() as f64).sqrt();
            for axis in 0..2 {
                pose.shift[axis] += (place[axis] - found[axis]) * depth / own.focal;
            }
        }
        (pose, overlap(&drawn(&pose, &own, size), &target))
    };
    let (mut best, mut fit) = fitted(IDENTITY);
    let mut least = fit + TURN_GAIN;
    for turn in quarter_turns().into_iter().skip(1) {
        let (pose, own_fit) = fitted(turn);
        if own_fit > least {
            (best, fit, least) = (pose, own_fit, own_fit);
        }
        finish_unit(work)?;
    }
    let pixel = depth / own.focal;
    for round in 0..ROUNDS {
        let share = 0.5_f64.powi(round as i32);
        let mut tries: Vec<Change> = Vec::new();
        for sign in [1.0, -1.0] {
            for axis in 0..3 {
                let mut turn = [0.0; 3];
                turn[axis] = sign * share * 0.15;
                let turn = rotation(&turn);
                tries.push(Box::new(move |pose| Pose {
                    turn: multiply(&turn, &pose.turn),
                    ..*pose
                }));
            }
            for axis in 0..2 {
                tries.push(Box::new(move |pose| {
                    let mut moved = *pose;
                    moved.shift[axis] += sign * share * 4.0 * pixel;
                    moved
                }));
            }
            tries.push(Box::new(move |pose| Pose {
                scale: pose.scale * (1.0 + sign * share * 0.05),
                ..*pose
            }));
        }
        for change in tries {
            let pose = change(&best);
            let own_fit = overlap(&drawn(&pose, &own, size), &target);
            if own_fit > fit {
                (best, fit) = (pose, own_fit);
            }
        }
        finish_unit(work)?;
    }
    // The fit is judged at the size of the photo, since the threshold is.
    let whole = Camera {
        rotation: IDENTITY,
        translation: [0.0; 3],
        ..*camera
    };
    let fit = overlap(&drawn(&best, &whole, [mask.width, mask.height]), mask);
    // From the camera's frame to that of the poses: x = R^T (y - t).
    let back = transpose(&camera.rotation);
    let turn = multiply(&back, &best.turn);
    let own_middle = scale(&apply(&best.turn, &centre), best.scale);
    let there = subtract(&[best.shift[0], best.shift[1], depth], &own_middle);
    let placement = Placement {
        rotation: quaternion(&turn),
        scale: best.scale,
        translation: apply(&back, &subtract(&there, &camera.translation)),
    };
    Ok((placement, fit))
}

/// Moves a point as a placement says.
#[must_use]
pub fn moved(placement: &Placement, point: &Vector) -> Vector {
    let [w, x, y, z] = placement.rotation;
    let turn = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    add(
        &scale(&apply(&turn, point), placement.scale),
        &placement.translation,
    )
}
