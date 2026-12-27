//! Rasters whose contours are known.

use cad_ir::contour::Raster;

/// A raster that owns its values.
#[derive(Clone, Debug)]
pub struct Drawn {
    /// The width and the height in pixels.
    pub size: [usize; 2],
    /// One value for each pixel, row by row from the top.
    pub values: Vec<u8>,
}

impl Drawn {
    /// Draws what `inside` holds, which it tells for a point in pixels from the lower left corner. A pixel's value is its covered share, taken at 16 by 16 points.
    #[must_use]
    pub fn of(size: [usize; 2], inside: impl Fn(f64, f64) -> bool) -> Self {
        const POINTS: usize = 16;
        let [width, height] = size;
        let mut values = Vec::with_capacity(width * height);
        for row in 0..height {
            for column in 0..width {
                let covered = (0..POINTS * POINTS).filter(|at| {
                    let share = |part: usize| (part as f64 + 0.5) / POINTS as f64;
                    let x = column as f64 + share(at % POINTS);
                    let y = (height - row) as f64 - share(at / POINTS);
                    inside(x, y)
                });
                values.push((covered.count() * 255 / (POINTS * POINTS)) as u8);
            }
        }
        Self { size, values }
    }

    /// The raster as the tracer takes it.
    #[must_use]
    pub fn raster(&self) -> Raster<'_> {
        Raster {
            size: self.size,
            values: &self.values,
        }
    }
}

/// The radius of the round end of [`part`], in pixels.
pub const ROUND: f64 = 20.0;

/// A shape that is concave, holed, and curved: an angle of two bars, one with a round end, and a square hole. A second, separate square lies beside it.
#[must_use]
pub fn part() -> Drawn {
    Drawn::of([140, 120], |x, y| {
        let lying = (10.0..80.0).contains(&x) && (10.0..50.0).contains(&y);
        let end = (x - 80.0).powi(2) + (y - 30.0).powi(2) < ROUND * ROUND && x >= 80.0;
        let standing = (10.0..40.0).contains(&x) && (50.0..110.0).contains(&y);
        let hole = (20.0..32.0).contains(&x) && (60.0..80.0).contains(&y);
        let beside = (110.0..130.0).contains(&x) && (90.0..100.0).contains(&y);
        (lying || end || (standing && !hole)) || beside
    })
}

/// The covered area of the main shape of [`part`] in square pixels, and that of its hole.
#[must_use]
pub fn areas() -> [f64; 2] {
    let round = std::f64::consts::PI * ROUND * ROUND / 2.0;
    [70.0 * 40.0 + 30.0 * 60.0 + round, 12.0 * 20.0]
}
