//! Clean-room contour tracing by Marching Squares on whole numbers (`A-060`), so that one raster gives the same bytes on every target (`A-136`).

use std::collections::BTreeMap;

use solid_engine::work::{EngineError, Work, finish_unit};

/// The number of steps in one pixel. Every coordinate is a whole number of them.
pub const STEPS: i64 = 256;

/// The level between the values that count as outside and inside, doubled so that no value ever lies on it.
const LEVEL_TWICE: i64 = 255;

/// A raster of coverage, row by row from the top: 0 is outside the object and 255 inside.
#[derive(Clone, Copy, Debug)]
pub struct Raster<'a> {
    /// The width and the height in pixels.
    pub size: [usize; 2],
    /// One value for each pixel.
    pub values: &'a [u8],
}

/// A closed loop of points in steps, whose last point joins the first. The first axis points right, the second one up, and the origin is the lower left corner of the raster.
pub type Loop = Vec<[i64; 2]>;

/// One connected part of the raster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    /// Its outline, anticlockwise.
    pub outer: Loop,
    /// The outlines of its holes, clockwise.
    pub holes: Vec<Loop>,
}

/// A side of a cell between two samples: the sample's row and column, and whether the next sample lies below it rather than to its right. Samples count from the border that surrounds the raster, so the first pixel is at 1.
type Side = (usize, usize, bool);

/// Twice the area that a loop encloses, positive if it runs anticlockwise.
#[must_use]
pub fn doubled_area(points: &[[i64; 2]]) -> i128 {
    let next = points.iter().cycle().skip(1);
    let parts = points.iter().zip(next).map(|([ax, ay], [bx, by])| {
        i128::from(*ax) * i128::from(*by) - i128::from(*bx) * i128::from(*ay)
    });
    parts.sum()
}

impl Raster<'_> {
    /// The sample at a row and a column of the bordered raster.
    fn sample(&self, row: usize, column: usize) -> i64 {
        let [width, height] = self.size;
        if (1..=height).contains(&row) && (1..=width).contains(&column) {
            i64::from(self.values[(row - 1) * width + column - 1])
        } else {
            0
        }
    }

    /// Where the level crosses a side.
    fn crossing(&self, (row, column, down): Side) -> [i64; 2] {
        let from = self.sample(row, column);
        let to = if down {
            self.sample(row + 1, column)
        } else {
            self.sample(row, column + 1)
        };
        // The share of the way, rounded to the nearest step. Both numbers have the same sign.
        let (part, whole) = ((LEVEL_TWICE - 2 * from).abs(), 2 * (to - from).abs());
        let along = (2 * STEPS * part + whole) / (2 * whole);
        let height = self.size[1] as i64;
        // The centre of the first pixel lies half a pixel from the raster's edge.
        let x = column as i64 * STEPS - STEPS / 2;
        let y = (height - row as i64) * STEPS + STEPS / 2;
        if down { [x, y - along] } else { [x + along, y] }
    }
}

/// Traces the boundary between the samples below and above the middle level.
///
/// The regions are in the order of the topmost, then leftmost crossing of their outlines, where each outline starts, and so are the holes of each. One work unit is one row of cells.
///
/// # Errors
/// Returns [`EngineError::Input`] if the raster has not the size that it states, or the refusal of `work`.
pub fn trace(raster: &Raster<'_>, work: &dyn Work) -> Result<Vec<Region>, EngineError> {
    let [width, height] = raster.size;
    if width.checked_mul(height) != Some(raster.values.len()) {
        return Err(EngineError::Input(
            "the mask has not the size that it states".to_owned(),
        ));
    }
    let mut next: BTreeMap<Side, Side> = BTreeMap::new();
    for row in 0..=height {
        for column in 0..=width {
            // The corners and the sides of the cell, both anticlockwise from the lower left corner. Each side follows its corner.
            let corners = [
                raster.sample(row + 1, column),
                raster.sample(row + 1, column + 1),
                raster.sample(row, column + 1),
                raster.sample(row, column),
            ];
            let sides = [
                (row + 1, column, false),
                (row, column + 1, true),
                (row, column, false),
                (row, column, true),
            ];
            let inside = corners.map(|value| 2 * value > LEVEL_TWICE);
            let leaves = |side: usize| inside[side] && !inside[(side + 1) % 4];
            let enters = |side: usize| !inside[side] && inside[(side + 1) % 4];
            // Two opposite corners inside: they belong together if the mean of all four is inside.
            let joined = corners.iter().sum::<i64>() > 2 * LEVEL_TWICE;
            for side in (0..4).filter(|side| leaves(*side)) {
                let step = if joined { 1 } else { 3 };
                let end = (1..4).map(|count| (side + count * step) % 4);
                if let Some(end) = end.into_iter().find(|end| enters(*end)) {
                    next.insert(sides[side], sides[end]);
                }
            }
        }
        finish_unit(work)?;
    }
    let mut regions: Vec<Region> = Vec::new();
    let mut holes = Vec::new();
    while let Some((start, mut at)) = next.pop_first() {
        let mut points = vec![raster.crossing(start)];
        while at != start {
            points.push(raster.crossing(at));
            // Every side that a segment ends on is where another one starts.
            let Some(following) = next.remove(&at) else {
                break;
            };
            at = following;
        }
        if doubled_area(&points) > 0 {
            regions.push(Region {
                outer: points,
                holes: Vec::new(),
            });
        } else {
            holes.push(points);
        }
    }
    for hole in holes {
        // The innermost outline round a hole is the smallest one that holds any point of it, since outlines never cross.
        let around = regions
            .iter_mut()
            .filter(|region| holds(&region.outer, hole[0]))
            .min_by_key(|region| doubled_area(&region.outer));
        if let Some(region) = around {
            region.holes.push(hole);
        }
    }
    Ok(regions)
}

/// Whether a loop holds a point that is not on it.
#[must_use]
pub fn holds(outline: &[[i64; 2]], [x, y]: [i64; 2]) -> bool {
    let mut inside = false;
    for (at, [bx, by]) in outline.iter().enumerate() {
        let [ax, ay] = outline[(at + outline.len() - 1) % outline.len()];
        if (ay > y) != (*by > y) {
            let turn =
                i128::from(bx - ax) * i128::from(y - ay) - i128::from(x - ax) * i128::from(by - ay);
            inside ^= (turn > 0) == (*by > ay);
        }
    }
    inside
}

/// Leaves out the points of a loop that lie within `reach` steps of the line between those that stay. A `reach` of zero drops only the points on straight runs.
#[must_use]
pub fn simplified(points: &[[i64; 2]], reach: i64) -> Loop {
    let Some(first) = points.first() else {
        return Loop::new();
    };
    let squared = |[ax, ay]: [i64; 2], [bx, by]: [i64; 2]| {
        i128::from(bx - ax).pow(2) + i128::from(by - ay).pow(2)
    };
    // The loop is cut where it starts and at the point farthest from there, which both stay. The first of several stays.
    let far = (0..points.len())
        .rev()
        .max_by_key(|at| squared(*first, points[*at]))
        .unwrap_or(0);
    let mut kept = vec![false; points.len()];
    kept[0] = true;
    kept[far] = true;
    let mut open = vec![(0, far), (far, points.len())];
    while let Some((from, to)) = open.pop() {
        let [a, b] = [points[from], points[to % points.len()]];
        let whole = squared(a, b);
        // The squared distance from the segment, times its squared length where the foot lies on it.
        let distance = |at: usize| {
            let p = points[at];
            let along = i128::from(p[0] - a[0]) * i128::from(b[0] - a[0])
                + i128::from(p[1] - a[1]) * i128::from(b[1] - a[1]);
            if along <= 0 {
                squared(a, p) * whole.max(1)
            } else if along >= whole {
                squared(b, p) * whole.max(1)
            } else {
                let across = i128::from(b[0] - a[0]) * i128::from(p[1] - a[1])
                    - i128::from(b[1] - a[1]) * i128::from(p[0] - a[0]);
                across * across
            }
        };
        let farthest = (from + 1..to).rev().max_by_key(|at| distance(*at));
        if let Some(at) = farthest
            && distance(at) > i128::from(reach).pow(2) * whole.max(1)
        {
            kept[at] = true;
            open.extend([(from, at), (at, to)]);
        }
    }
    let stay = points.iter().zip(kept).filter(|(_, kept)| *kept);
    stay.map(|(point, _)| *point).collect()
}

/// The bytes of a contour: for each region its number of loops, and for each loop its number of points and their coordinates, all as eight bytes with the lowest first.
#[must_use]
pub fn bytes(regions: &[Region]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for region in regions {
        bytes.extend((1 + region.holes.len() as u64).to_le_bytes());
        for points in std::iter::once(&region.outer).chain(&region.holes) {
            bytes.extend((points.len() as u64).to_le_bytes());
            let numbers = points.iter().flatten();
            bytes.extend(numbers.flat_map(|number| number.to_le_bytes()));
        }
    }
    bytes
}
