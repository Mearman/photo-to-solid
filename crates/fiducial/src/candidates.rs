//! Finds dark regions whose outline is a convex quadrilateral.

use crate::family::CELLS;
use crate::image::GreyImage;
use crate::plane::{Homography, Point, area, distance};

/// The half width of the window whose darkest and brightest pixels decide what is dark, in pixels of the level. A marker's border is one eighth of its side, so on some level the window reaches across it.
const WINDOW: usize = 5;
/// The least difference in brightness inside a window that shows an edge and no noise.
const EDGE_MIN: u8 = 12;
/// The least length of a candidate's longest side in pixels of its level: below one and a half pixels for each cell no code can be read.
const SIDE_MIN: f64 = 12.0;
/// The same for its shortest side, which a steep view foreshortens.
const FORESHORTENED_MIN: f64 = 6.0;
/// The least share of the quadrilateral that the outline of its region fills.
const FILLED_MIN: f64 = 0.85;

/// The least or greatest value in the window round each pixel, along rows and then along columns.
fn extreme(image: &GreyImage, pick: fn(u8, u8) -> u8) -> Vec<u8> {
    let [width, height] = [image.width(), image.height()];
    let mut along = vec![0; width * height];
    for (row, line) in image.pixels().chunks_exact(width).enumerate() {
        for column in 0..width {
            let window = &line[column.saturating_sub(WINDOW)..(column + WINDOW + 1).min(width)];
            along[row * width + column] = window.iter().copied().fold(line[column], pick);
        }
    }
    let mut whole = along.clone();
    for row in 0..height {
        for other in row.saturating_sub(WINDOW)..(row + WINDOW + 1).min(height) {
            for column in 0..width {
                let slot = &mut whole[row * width + column];
                *slot = pick(*slot, along[other * width + column]);
            }
        }
    }
    whole
}

/// Which pixels are darker than the middle of their surroundings, where those have an edge at all.
fn dark(image: &GreyImage) -> Vec<bool> {
    let [least, most] = [extreme(image, u8::min), extreme(image, u8::max)];
    let bounds = least.into_iter().zip(most);
    image
        .pixels()
        .iter()
        .zip(bounds)
        .map(|(pixel, (least, most))| {
            most - least >= EDGE_MIN && u16::from(*pixel) * 2 < u16::from(least) + u16::from(most)
        })
        .collect()
}

/// The leftmost and rightmost pixel of each row of one region, which hold its convex outline.
#[derive(Default)]
struct Region {
    rows: Vec<(usize, usize, usize)>,
}

/// Collects the regions of dark pixels that touch along an edge.
fn regions(dark: &[bool], width: usize) -> Vec<Region> {
    fn root(parents: &mut [usize], mut label: usize) -> usize {
        while parents[label] != label {
            parents[label] = parents[parents[label]];
            label = parents[label];
        }
        label
    }
    let mut parents: Vec<usize> = Vec::new();
    // Each run is its row, its first column, the column after its last, and its label.
    let mut runs: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut above = 0..0;
    for (row, line) in dark.chunks_exact(width).enumerate() {
        let begin = runs.len();
        let mut column = 0;
        let mut other = above.start;
        while column < width {
            if !line[column] {
                column += 1;
                continue;
            }
            let from = column;
            while column < width && line[column] {
                column += 1;
            }
            let label = parents.len();
            parents.push(label);
            while other < above.end && runs[other].2 <= from {
                other += 1;
            }
            let mut touching = other;
            while touching < above.end && runs[touching].1 < column {
                let [a, b] = [
                    root(&mut parents, label),
                    root(&mut parents, runs[touching].3),
                ];
                parents[a.max(b)] = a.min(b);
                touching += 1;
            }
            runs.push((row, from, column, label));
        }
        above = begin..runs.len();
    }
    let mut found: Vec<Region> = (0..parents.len()).map(|_| Region::default()).collect();
    for (row, from, to, label) in runs {
        let region = &mut found[root(&mut parents, label)];
        match region.rows.last_mut() {
            Some(last) if last.0 == row => last.2 = to,
            _ => region.rows.push((row, from, to)),
        }
    }
    found
}

/// The convex outline of a region, clockwise as an image shows it, through the outer corners of its pixels.
fn outline(region: &Region) -> Vec<Point> {
    let mut points = Vec::with_capacity(4 * region.rows.len());
    for (row, from, to) in &region.rows {
        let [top, left, right] = [*row as f64, *from as f64, *to as f64];
        points.extend([
            [left, top],
            [right, top],
            [left, top + 1.0],
            [right, top + 1.0],
        ]);
    }
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    let turn = |a: Point, b: Point, c: Point| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let half = |points: &mut dyn Iterator<Item = Point>| {
        let mut chain: Vec<Point> = Vec::new();
        for point in points {
            while chain.len() >= 2
                && turn(chain[chain.len() - 2], chain[chain.len() - 1], point) <= 0.0
            {
                chain.pop();
            }
            chain.push(point);
        }
        chain.pop();
        chain
    };
    let mut hull = half(&mut points.iter().copied());
    hull.extend(half(&mut points.iter().rev().copied()));
    hull
}

/// The largest quadrilateral with its corners among the points of a convex outline.
///
/// For each of its diagonals, the two other corners are the points farthest from it on either side, and those only move on as the diagonal turns, so every pair of points is looked at once.
fn quadrilateral(outline: &[Point]) -> Option<[Point; 4]> {
    let count = outline.len();
    let at = |index: usize| outline[index % count];
    // Twice the area of a triangle.
    let triangle = |a: Point, b: Point, c: Point| {
        ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
    };
    let mut best = (0.0, None);
    for first in 0..count {
        let [mut between, mut beyond] = [first + 1, first + 3];
        for second in first + 2..(first + count).saturating_sub(1) {
            let [a, b] = [at(first), at(second)];
            let away = |index: usize| triangle(a, b, at(index));
            while between + 1 < second && away(between + 1) >= away(between) {
                between += 1;
            }
            beyond = beyond.max(second + 1);
            while beyond + 1 < first + count && away(beyond + 1) >= away(beyond) {
                beyond += 1;
            }
            let area = away(between) + away(beyond);
            if area > best.0 {
                best = (area, Some([a, at(between), b, at(beyond)]));
            }
        }
    }
    best.1
}

/// Whether most of the cells along the inside of the outline are darker than those along its outside, which few chance regions pass.
fn is_ringed(image: &GreyImage, corners: &[Point; 4]) -> bool {
    let Some(map) = Homography::from_unit_square(corners) else {
        return false;
    };
    let cell = 1.0 / CELLS as f64;
    let [mut darker, mut seen] = [0, 0];
    for index in 0..CELLS {
        let along = (index as f64 + 0.5) * cell;
        for side in 0..4 {
            // The same place on each side in turn, half a cell inside and outside the outline.
            let place = |across: f64| match side {
                0 => [along, across],
                1 => [1.0 - across, along],
                2 => [along, 1.0 - across],
                _ => [across, along],
            };
            let [inside, outside] =
                [cell / 2.0, -cell / 2.0].map(|across| image.sample(map.apply(place(across))));
            if let (Some(inside), Some(outside)) = (inside, outside) {
                seen += 1;
                darker += usize::from(inside + f64::from(EDGE_MIN) / 2.0 < outside);
            }
        }
    }
    darker * 4 >= seen * 3 && seen >= 2 * CELLS
}

/// Every convex quadrilateral that the outline of a dark region fills, clockwise as an image shows it.
pub(crate) fn find(image: &GreyImage) -> Vec<[Point; 4]> {
    let dark = dark(image);
    let mut found = Vec::new();
    for region in regions(&dark, image.width()) {
        if (region.rows.len() as f64) < FORESHORTENED_MIN / 2.0 {
            continue;
        }
        let outline = outline(&region);
        let Some(corners) = quadrilateral(&outline) else {
            continue;
        };
        let sides = (0..4).map(|index| distance(corners[index], corners[(index + 1) % 4]));
        let [least, most] = sides.fold([f64::INFINITY, 0.0_f64], |[least, most], side| {
            [least.min(side), most.max(side)]
        });
        if least >= FORESHORTENED_MIN
            && most >= SIDE_MIN
            && area(&corners) >= FILLED_MIN * area(&outline)
            && is_ringed(image, &corners)
        {
            found.push(corners);
        }
    }
    found
}
