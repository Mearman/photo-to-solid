//! Grey images and their reduced copies.

use std::fmt;

use crate::plane::Point;

/// An image with one brightness for each pixel, row by row from the top left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreyImage {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// The number of pixels is not the width times the height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongSize;

impl fmt::Display for WrongSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the number of pixels is not the width times the height")
    }
}

impl std::error::Error for WrongSize {}

impl GreyImage {
    /// Wraps `pixels`.
    ///
    /// # Errors
    /// Returns [`WrongSize`] if there are more or fewer of them than `width` times `height`.
    pub fn new(width: usize, height: usize, pixels: Vec<u8>) -> Result<Self, WrongSize> {
        if width.checked_mul(height) != Some(pixels.len()) {
            return Err(WrongSize);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// The width in pixels.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }

    /// The height in pixels.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    /// The brightness of every pixel, row by row.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The brightness at a point between pixel centres, or `None` outside the outermost centres.
    pub(crate) fn sample(&self, [x, y]: Point) -> Option<f64> {
        let [x, y] = [x - 0.5, y - 0.5];
        let inside = x >= 0.0
            && y >= 0.0
            && x <= (self.width as f64) - 1.0
            && y <= (self.height as f64) - 1.0;
        if !inside {
            return None;
        }
        let [column, row] = [x as usize, y as usize];
        let [right, below] = [
            (column + 1).min(self.width - 1),
            (row + 1).min(self.height - 1),
        ];
        let [u, v] = [x - column as f64, y - row as f64];
        let at = |column: usize, row: usize| f64::from(self.pixels[row * self.width + column]);
        let upper = at(column, row) * (1.0 - u) + at(right, row) * u;
        let lower = at(column, below) * (1.0 - u) + at(right, below) * u;
        Some(upper * (1.0 - v) + lower * v)
    }

    /// The image at half the size, each pixel the mean of four. An odd last row or column is left out.
    pub(crate) fn halved(&self) -> Self {
        let [width, height] = [self.width / 2, self.height / 2];
        let mut pixels = Vec::with_capacity(width * height);
        for row in 0..height {
            for column in 0..width {
                let at = |x: usize, y: usize| {
                    u16::from(self.pixels[(2 * row + y) * self.width + 2 * column + x])
                };
                pixels.push(((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8);
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }
}
