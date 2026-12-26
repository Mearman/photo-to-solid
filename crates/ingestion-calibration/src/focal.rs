//! The pose of a square target, and the focal length of a view that shows one (`A-176`).

use fiducial::Homography;

use crate::geometry::{Camera, Vector, cross, least_squares, length, rotation, times, unit};

/// The corners of a square of side one in the plane of a target, in the order of a detection.
const SQUARE: [Vector; 4] = [
    [0.0, 0.0, 0.0],
    [1.0, 0.0, 0.0],
    [1.0, 1.0, 0.0],
    [0.0, 1.0, 0.0],
];

/// Where a view shows the corners of a target.
pub type Corners = [[f64; 2]; 4];

/// Why a view gives no focal length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    /// The corners are those of no square.
    NoSquare,
    /// The edges bow, so the lens distorts.
    Distorted,
    /// The view is too close to frontal, or shows the target too small, to fix the focal length well enough.
    Uncertain,
}

impl std::fmt::Display for Unfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoSquare => "the corners are those of no square that a camera can show",
            Self::Distorted => "the edges of the target bow, so the lens distorts: take the photo from farther away or without a wide angle",
            Self::Uncertain => "the target does not fix the focal length: take a photo that shows it larger, and at a slant of about 45 degrees",
        })
    }
}

/// A focal length that agrees with the corners by plane geometry, from the constraint that is the better conditioned one.
fn closed_form(corners: &Corners, centre: [f64; 2]) -> Option<f64> {
    let moved = corners.map(|corner| [corner[0] - centre[0], corner[1] - centre[1]]);
    let map = Homography::from_unit_square(&moved)?.0;
    let [a, b] = [0, 1].map(|column: usize| [map[0][column], map[1][column], map[2][column]]);
    // The two edges of a square are at right angles, and they are equally long. Each condition alone gives the square of the focal length.
    let orthogonal = (-(a[0] * b[0] + a[1] * b[1]), a[2] * b[2]);
    let equal = (
        a[0] * a[0] + a[1] * a[1] - b[0] * b[0] - b[1] * b[1],
        b[2] * b[2] - a[2] * a[2],
    );
    let (over, under) = if orthogonal.1.abs() > equal.1.abs() {
        orthogonal
    } else {
        equal
    };
    let square = over / under;
    (square > 0.0 && square.is_finite()).then(|| square.sqrt())
}

/// The pose of a square of side one that a camera shows with these corners, by the least squares of their errors in the image, with the root of their mean.
fn pose(corners: &Corners, focal: f64, centre: [f64; 2]) -> Option<(Camera, f64)> {
    let level = corners.map(|corner| {
        [
            (corner[0] - centre[0]) / focal,
            (corner[1] - centre[1]) / focal,
        ]
    });
    let map = Homography::from_unit_square(&level)?.0;
    let column = |index: usize| [map[0][index], map[1][index], map[2][index]];
    let scale = 2.0 / (length(column(0)) + length(column(1)));
    // The square lies before the camera.
    let scale = if map[2][2] < 0.0 { -scale } else { scale };
    let [first, second, translation] =
        [0, 1, 2].map(|index| column(index).map(|value| value * scale));
    // The two axes of the square, made orthogonal without a preference for either.
    let [sum, difference] = [
        unit(crate::geometry::plus(unit(first)?, 1.0, unit(second)?))?,
        unit(crate::geometry::plus(unit(first)?, -1.0, unit(second)?))?,
    ];
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let x = [0, 1, 2].map(|index| half * (sum[index] + difference[index]));
    let y = [0, 1, 2].map(|index| half * (sum[index] - difference[index]));
    let z = cross(x, y);
    let turned = [0, 1, 2].map(|row| [x[row], y[row], z[row]]);
    let camera = |values: &[f64; 6]| Camera {
        rotation: times(&rotation([values[0], values[1], values[2]]), &turned),
        translation: [values[3], values[4], values[5]],
        focal,
        centre,
    };
    let start = [
        0.0,
        0.0,
        0.0,
        translation[0],
        translation[1],
        translation[2],
    ];
    let (found, off) = least_squares(start, |values| errors(&camera(values), corners))?;
    let found = camera(&found);
    SQUARE
        .iter()
        .all(|corner| found.local(*corner)[2] > 0.0)
        .then_some((found, off))
}

fn errors(camera: &Camera, corners: &Corners) -> Vec<f64> {
    let shown = SQUARE.iter().zip(corners);
    let errors = shown.flat_map(|(corner, seen)| {
        let shown = camera.project(*corner);
        [shown[0] - seen[0], shown[1] - seen[1]]
    });
    errors.collect()
}

/// The camera of a view in the frame of a target whose side is `side`, with the origin at its first corner, its first axis along its top edge, and its second one down its left edge. The number is the root mean square error of the corners in pixels.
#[must_use]
pub fn target_pose(
    corners: &Corners,
    side: f64,
    focal: f64,
    centre: [f64; 2],
) -> Option<(Camera, f64)> {
    let (mut camera, off) = pose(corners, focal, centre)?;
    camera.translation = camera.translation.map(|value| value * side);
    Some((camera, off))
}

/// The focal length for which a square fits the corners best.
fn solve(corners: &Corners, centre: [f64; 2]) -> Option<f64> {
    let start = closed_form(corners, centre)?;
    let (camera, _) = pose(corners, start, centre)?;
    // The logarithm keeps the focal length positive, and makes a step the same for a short and a long one.
    let place = |values: &[f64; 7]| Camera {
        rotation: times(
            &rotation([values[0], values[1], values[2]]),
            &camera.rotation,
        ),
        translation: [values[3], values[4], values[5]],
        focal: values[6].exp(),
        centre,
    };
    let [x, y, z] = camera.translation;
    let (found, _) = least_squares([0.0, 0.0, 0.0, x, y, z, start.ln()], |values| {
        errors(&place(values), corners)
    })?;
    Some(found[6].exp())
}

/// Recovers the focal length in pixels of a view with square pixels, a principal point at `centre`, and negligible distortion, from the corners of one target and the bow of its edges.
///
/// # Errors
/// Returns [`Unfit`] if moving the corners by `corner_error` pixels could change the result by more than the share `focal_error`, or an edge bows by more than `corner_error`.
pub fn focal_length(
    corners: &Corners,
    bow: f64,
    centre: [f64; 2],
    corner_error: f64,
    focal_error: f64,
) -> Result<f64, Unfit> {
    // Written so that a bow that is no number counts as one.
    if bow.is_nan() || bow > corner_error {
        return Err(Unfit::Distorted);
    }
    if !corners.iter().flatten().all(|value| value.is_finite())
        || Homography::from_unit_square(corners).is_none()
    {
        return Err(Unfit::NoSquare);
    }
    // A square seen from the front leaves no focal length to find, and noise may even give the square of one a minus.
    let focal = solve(corners, centre).ok_or(Unfit::Uncertain)?;
    // Each corner moves in the direction in which it changes the result most, all of them in the same sense.
    let step = corner_error / 100.0;
    let mut worst = [[0.0; 2]; 4];
    for (index, slope) in worst.iter_mut().enumerate() {
        for (axis, slope) in slope.iter_mut().enumerate() {
            let [mut above, mut below] = [*corners, *corners];
            above[index][axis] += step;
            below[index][axis] -= step;
            let [above, below] = [above, below].map(|corners| solve(&corners, centre));
            *slope = above.ok_or(Unfit::Uncertain)? - below.ok_or(Unfit::Uncertain)?;
        }
        let size = slope[0].hypot(slope[1]);
        if size > 0.0 {
            *slope = slope.map(|value| value / size * corner_error);
        }
    }
    for sense in [1.0, -1.0] {
        let moved = std::array::from_fn(|index| {
            [0, 1].map(|axis| corners[index][axis] + sense * worst[index][axis])
        });
        let other = solve(&moved, centre).ok_or(Unfit::Uncertain)?;
        if (other / focal - 1.0).abs() > focal_error {
            return Err(Unfit::Uncertain);
        }
    }
    Ok(focal)
}
