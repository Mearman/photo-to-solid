//! Silhouettes: how far each place of an image lies from the outline, and which view is the primary one (`A-066`).

use core_contracts::artefact::ContentAddress;

use crate::work::{ReconError, Work, filled, finish_unit};

/// One mask in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    /// The width in pixels.
    pub width: usize,
    /// The height in pixels.
    pub height: usize,
    /// Whether each pixel shows the object, row by row.
    pub inside: Vec<bool>,
}

impl Mask {
    /// The number of pixels that show the object.
    #[must_use]
    pub fn count(&self) -> usize {
        self.inside.iter().filter(|inside| **inside).count()
    }

    /// Whether the silhouette is closed and clear of the image border: it is not empty, and no pixel of it lies on the border.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        let (width, height) = (self.width, self.height);
        let border = |index: usize| {
            let (x, y) = (index % width, index / width);
            x == 0 || y == 0 || x + 1 == width || y + 1 == height
        };
        let mut own = self
            .inside
            .iter()
            .enumerate()
            .filter(|(_, inside)| **inside)
            .peekable();
        own.peek().is_some() && !own.any(|(index, _)| border(index))
    }

    /// The share of the photo's pixels that show the object.
    #[must_use]
    pub fn share(&self) -> f64 {
        self.count() as f64 / self.inside.len() as f64
    }
}

/// What decides whether a photo is the primary view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    /// The digest of the photo.
    pub image: ContentAddress,
    /// Whether it has a pose.
    pub posed: bool,
    /// Whether the user assigned it an axis.
    pub has_axis: bool,
    /// Whether its silhouette is closed and clear of the image border.
    pub closed: bool,
    /// The share of its pixels that show the object.
    pub share: f64,
}

/// The place of the primary view among the accepted photos, or `None` where there is no photo (`A-066`).
#[must_use]
pub fn primary_view(photos: &[Candidate]) -> Option<usize> {
    let rank = |photo: &Candidate| match (photo.posed, photo.has_axis) {
        (true, _) => 2,
        (false, true) => 1,
        (false, false) => 0,
    };
    let best = photos.iter().map(rank).max()?;
    let mut order: Vec<usize> = (0..photos.len())
        .filter(|at| rank(&photos[*at]) == best)
        .collect();
    order.sort_by(|one, two| {
        let (one, two) = (&photos[*one], &photos[*two]);
        let larger = two
            .closed
            .cmp(&one.closed)
            .then(two.share.total_cmp(&one.share));
        larger.then(one.image.cmp(&two.image))
    });
    order.first().copied()
}

/// For each pixel its distance to the outline of a mask, negative inside. The outline runs halfway between a pixel inside and one outside.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    width: usize,
    height: usize,
    distances: Vec<f32>,
}

/// The squared distance of each place of a line to the lowest of the parabolas that stand on it, after Felzenszwalb and Huttenlocher.
fn lower_envelope(
    heights: &[f64],
    result: &mut [f64],
    places: &mut Vec<usize>,
    starts: &mut Vec<f64>,
) {
    places.clear();
    starts.clear();
    for (place, height) in heights
        .iter()
        .enumerate()
        .filter(|(_, height)| height.is_finite())
    {
        loop {
            let Some(last) = places.last().copied() else {
                places.push(place);
                starts.push(f64::NEG_INFINITY);
                break;
            };
            let (p, q) = (last as f64, place as f64);
            let meet = ((height + q * q) - (heights[last] + p * p)) / (2.0 * (q - p));
            if starts.last().is_some_and(|start| meet <= *start) {
                places.pop();
                starts.pop();
            } else {
                places.push(place);
                starts.push(meet);
                break;
            }
        }
    }
    let mut own = 0;
    for (place, result) in result.iter_mut().enumerate() {
        while starts
            .get(own + 1)
            .is_some_and(|start| *start < place as f64)
        {
            own += 1;
        }
        *result = places.get(own).map_or(f64::INFINITY, |at| {
            (place as f64 - *at as f64).powi(2) + heights[*at]
        });
    }
}

/// For each pixel the distance to the nearest one that is `wanted`, or infinity where there is none.
///
/// # Errors
/// Returns the host's refusal of memory.
pub fn distances(
    width: usize,
    height: usize,
    wanted: impl Fn(usize) -> bool,
) -> Result<Vec<f64>, ReconError> {
    let mut field = filled(width * height, 0.0)?;
    let (mut places, mut starts) = (Vec::new(), Vec::new());
    let (mut line, mut result) = (vec![0.0; height], vec![0.0; height]);
    for x in 0..width {
        for (y, cell) in line.iter_mut().enumerate() {
            *cell = if wanted(y * width + x) {
                0.0
            } else {
                f64::INFINITY
            };
        }
        lower_envelope(&line, &mut result, &mut places, &mut starts);
        for (y, value) in result.iter().enumerate() {
            field[y * width + x] = *value;
        }
    }
    let mut result = vec![0.0; width];
    for row in field.chunks_exact_mut(width) {
        lower_envelope(row, &mut result, &mut places, &mut starts);
        for (cell, value) in row.iter_mut().zip(&result) {
            *cell = value.sqrt();
        }
    }
    Ok(field)
}

impl Outline {
    /// Measures a mask. It is one work unit.
    ///
    /// # Errors
    /// Returns the host's refusal of memory, or that the work was stopped.
    pub fn new(mask: &Mask, work: &dyn Work) -> Result<Self, ReconError> {
        let (width, height) = (mask.width, mask.height);
        let to_inside = distances(width, height, |index| mask.inside[index])?;
        let to_outside = distances(width, height, |index| !mask.inside[index])?;
        let mut signed = filled(width * height, 0.0f32)?;
        for (index, cell) in signed.iter_mut().enumerate() {
            *cell = if mask.inside[index] {
                0.5 - to_outside[index]
            } else {
                to_inside[index] - 0.5
            } as f32;
        }
        finish_unit(work)?;
        Ok(Self {
            width,
            height,
            distances: signed,
        })
    }

    /// The distance of a place in pixels to the outline, negative inside. Beyond the border the way back to the image is added.
    #[must_use]
    pub fn at(&self, [x, y]: [f64; 2]) -> f64 {
        let (right, bottom) = ((self.width - 1) as f64, (self.height - 1) as f64);
        // The centre of the first pixel is at one half.
        let (u, v) = (x - 0.5, y - 0.5);
        let (near, low) = (u.clamp(0.0, right), v.clamp(0.0, bottom));
        let (column, row) = (near as usize, low as usize);
        let (next, below) = (
            (column + 1).min(self.width - 1),
            (row + 1).min(self.height - 1),
        );
        let (fx, fy) = (near - column as f64, low - row as f64);
        let at = |x: usize, y: usize| f64::from(self.distances[y * self.width + x]);
        let upper = at(column, row) * (1.0 - fx) + at(next, row) * fx;
        let lower = at(column, below) * (1.0 - fx) + at(next, below) * fx;
        upper * (1.0 - fy) + lower * fy + (u - near).hypot(v - low)
    }
}
