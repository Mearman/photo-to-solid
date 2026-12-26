//! Refines the outline of each candidate and reads its code.

use crate::candidates;
use crate::family::{self, CELLS, CODED, Family};
use crate::image::GreyImage;
use crate::plane::{Homography, Line, Point, distance};

/// One detected marker.
#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    /// The family.
    pub family: Family,
    /// The marker's identifier within it.
    pub identifier: u32,
    /// The outer corners of the black border, clockwise from the one that is at the top left of the upright marker.
    pub corners: [Point; 4],
    /// The difference between the mean brightness of the white and of the black cells, divided by their sum.
    pub contrast: f64,
    /// The most by which an edge of the marker, which is straight, bows in the image, in pixels.
    pub bow: f64,
}

/// The fewest black cells of the border that are read as black, out of all of them. One may be soiled.
const BORDER_MIN: usize = 4 * (CELLS - 1) - 1;
/// The share of the cells next to the border that must be white, where the image shows them.
const MARGIN_MIN: f64 = 0.75;
/// The number of samples along one edge.
const ALONG: usize = 64;
/// The number of samples on each side of an edge, across it.
const ACROSS: i32 = 12;

/// The point of the steepest step from dark inside to bright outside across an edge, where one of the expected kind is within `reach`.
fn step(image: &GreyImage, at: Point, outward: Point, reach: f64) -> Option<Point> {
    let place = |offset: f64| [at[0] + outward[0] * offset, at[1] + outward[1] * offset];
    let offset = |index: i32| f64::from(index) * reach / f64::from(ACROSS);
    let mut values = [0.0; 2 * ACROSS as usize + 1];
    for (index, value) in (-ACROSS..=ACROSS).zip(&mut values) {
        *value = image.sample(place(offset(index)))?;
    }
    let least = values.iter().copied().fold(f64::INFINITY, f64::min);
    let most = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let middle = f64::midpoint(least, most);
    // The first sample is inside the border and the last one in the margin, or this is no edge of a marker.
    if values[0] >= middle || values[2 * ACROSS as usize] <= middle {
        return None;
    }
    let crossings = (0..2 * ACROSS as usize)
        .filter(|index| values[*index] < middle && values[index + 1] >= middle);
    let nearest = crossings.min_by_key(|index| (*index as i32 - ACROSS).abs())?;
    let share = (middle - values[nearest]) / (values[nearest + 1] - values[nearest]);
    Some(place(
        offset(nearest as i32 - ACROSS) + share * reach / f64::from(ACROSS),
    ))
}

/// How far the middle of an edge lies from the line through its ends, by the parabola that fits its points best.
fn bow(points: &[(f64, f64)]) -> f64 {
    let mut matrix = [[0.0; 3]; 3];
    let mut right = [0.0; 3];
    for (t, offset) in points {
        let terms = [1.0, *t, 4.0 * t * (1.0 - t)];
        for (row, a) in terms.iter().enumerate() {
            right[row] += a * offset;
            for (column, b) in terms.iter().enumerate() {
                matrix[row][column] += a * b;
            }
        }
    }
    crate::plane::solve(matrix, right).map_or(0.0, |[_, _, bow]| bow.abs())
}

/// Moves the corners of a candidate onto its edges, and measures how far these bow. The candidate is up to `off` pixels wrong.
fn refine(image: &GreyImage, mut corners: [Point; 4], off: f64) -> Option<([Point; 4], f64)> {
    let mut most = 0.0_f64;
    for round in 0..3 {
        most = 0.0;
        let side = |index: usize| distance(corners[index], corners[(index + 1) % 4]);
        let cell = (0..4).map(side).fold(f64::INFINITY, f64::min) / CELLS as f64;
        // Across an edge, the border and the margin are each at least a cell wide, and a blurred step needs two pixels.
        let reach = if round == 0 { off.max(2.0) } else { 2.0 }
            .min(0.9 * cell)
            .max(1.0);
        let mut lines = Vec::with_capacity(4);
        for index in 0..4 {
            let [from, to] = [corners[index], corners[(index + 1) % 4]];
            let length = distance(from, to);
            let along = [(to[0] - from[0]) / length, (to[1] - from[1]) / length];
            // Clockwise in an image, the outside is on the left.
            let outward = [along[1], -along[0]];
            let mut points = Vec::with_capacity(ALONG);
            for sample in 0..ALONG {
                // Blur rounds the corners, so the ends of an edge do not count.
                let t = 0.06 + 0.88 * sample as f64 / (ALONG - 1) as f64;
                let at = [
                    from[0] + t * (to[0] - from[0]),
                    from[1] + t * (to[1] - from[1]),
                ];
                if let Some(point) = step(image, at, outward, reach) {
                    points.push((t, point));
                }
            }
            if points.len() < ALONG / 2 {
                return None;
            }
            let line = Line::fit(&points.iter().map(|(_, point)| *point).collect::<Vec<_>>())?;
            let offsets: Vec<_> = points
                .iter()
                .map(|(t, point)| (*t, line.offset(*point)))
                .collect();
            most = most.max(bow(&offsets));
            lines.push(line);
        }
        for index in 0..4 {
            let corner = lines[(index + 3) % 4].meet(&lines[index])?;
            // A corner that runs away belongs to edges that are no sides of one square.
            if distance(corner, corners[index]) > 4.0 * reach + 2.0 {
                return None;
            }
            corners[index] = corner;
        }
    }
    Some((corners, most))
}

/// A brightness that changes evenly over the marker, so that a shadow or a lamp at one side does not turn cells.
struct Shade([f64; 3]);

impl Shade {
    fn fit(cells: &[([f64; 2], f64)]) -> Option<Self> {
        let mut matrix = [[0.0; 3]; 3];
        let mut right = [0.0; 3];
        for ([x, y], value) in cells {
            let terms = [1.0, *x, *y];
            for (row, a) in terms.iter().enumerate() {
                right[row] += a * value;
                for (column, b) in terms.iter().enumerate() {
                    matrix[row][column] += a * b;
                }
            }
        }
        crate::plane::solve(matrix, right).map(Self)
    }

    fn at(&self, [x, y]: Point) -> f64 {
        self.0[0] + self.0[1] * x + self.0[2] * y
    }
}

/// The mean brightness in the middle of a cell, which may lie next to the marker, or `None` if the image does not show it.
fn brightness(image: &GreyImage, map: &Homography, centre: Point) -> Option<f64> {
    let mut sum = 0.0;
    for x in [-0.2, 0.0, 0.2] {
        for y in [-0.2, 0.0, 0.2] {
            let point = [
                (centre[0] + x) / CELLS as f64,
                (centre[1] + y) / CELLS as f64,
            ];
            sum += image.sample(map.apply(point))?;
        }
    }
    Some(sum / 9.0)
}

fn decode(image: &GreyImage, corners: [Point; 4], bow: f64) -> Option<Detection> {
    let map = Homography::from_unit_square(&corners)?;
    let [mut border, mut margin, mut code] = [Vec::new(), Vec::new(), Vec::new()];
    let last = CELLS as i32;
    for row in -1..=last {
        for column in -1..=last {
            let centre = [f64::from(column) + 0.5, f64::from(row) + 0.5];
            let value = brightness(image, &map, centre);
            if [row, column]
                .iter()
                .any(|place| *place < 0 || *place == last)
            {
                margin.extend(value.map(|value| (centre, value)));
            } else if [row, column]
                .iter()
                .any(|place| *place == 0 || *place == last - 1)
            {
                border.push((centre, value?));
            } else {
                code.push((centre, value?));
            }
        }
    }
    let [black, white] = [Shade::fit(&border)?, Shade::fit(&margin)?];
    let is_white = |(centre, value): &(Point, f64)| {
        *value > f64::midpoint(black.at(*centre), white.at(*centre))
    };
    let brighter = code
        .iter()
        .chain(&border)
        .all(|(centre, _)| white.at(*centre) > black.at(*centre));
    let sound = border.iter().filter(|cell| !is_white(cell)).count() >= BORDER_MIN
        && margin.iter().filter(|cell| is_white(cell)).count() as f64
            >= MARGIN_MIN * margin.len() as f64;
    if !brighter || !sound {
        return None;
    }
    let bits = code
        .iter()
        .fold(0, |bits, cell| bits << 1 | u64::from(is_white(cell)));
    let read = family::read(bits)?;
    let mean = |white: bool| {
        let cells = code
            .iter()
            .chain(&border)
            .filter(|cell| is_white(cell) == white);
        let (sum, count) = cells.fold((0.0, 0), |(sum, count), (_, value)| {
            (sum + value, count + 1)
        });
        sum / f64::from(count)
    };
    let [bright, dim] = [mean(true), mean(false)];
    let mut upright = corners;
    upright.rotate_left(read.turns);
    debug_assert_eq!(code.len(), CODED * CODED);
    Some(Detection {
        family: read.family,
        identifier: read.identifier,
        corners: upright,
        contrast: (bright - dim) / (bright + dim),
        bow,
    })
}

/// Finds every marker of both families that the image shows whole.
#[must_use]
pub fn detect(image: &GreyImage) -> Vec<Detection> {
    let mut found: Vec<Detection> = Vec::new();
    let mut level = image.clone();
    let mut scale = 1.0;
    // The smallest level still shows a marker that fills the image.
    while level.width().min(level.height()) >= 2 * CELLS {
        for corners in candidates::find(&level) {
            let corners = corners.map(|corner| corner.map(|value| value * scale));
            let refined = refine(image, corners, 2.0 * scale);
            let Some(detection) = refined.and_then(|(corners, bow)| decode(image, corners, bow))
            else {
                continue;
            };
            // The same marker shows on several levels, always with the same edges.
            let near = distance(detection.corners[0], detection.corners[2]) / (2.0 * CELLS as f64);
            let same = |other: &Detection| {
                let gap = |index: usize| distance(other.corners[index], detection.corners[index]);
                other.identifier == detection.identifier
                    && other.family == detection.family
                    && (0..4).all(|index| gap(index) < near)
            };
            if !found.iter().any(same) {
                found.push(detection);
            }
        }
        level = level.halved();
        scale *= 2.0;
    }
    found
}
