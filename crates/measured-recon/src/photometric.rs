//! Photometric stereo: the normals of a matt relief from photos of one viewpoint under different lights, whose directions are not known (`A-122`).
//!
//! Three or more such photos fix the relief only up to three parameters (Belhumeur, Kriegman, and Yuille, "The Bas-Relief Ambiguity", IJCV 35, 1999). Equally strong lights leave a few separate values of them, and every one that fits is offered.

use crate::linear::{
    Matrix, Vector, add, apply, cross, dot, eigen, eigen_of, norm, scale, solve, unit,
};
use crate::work::{ReconError, Work, filled, finish_unit};

/// What the user is told with every offer.
pub const NOTICE: &str = "These shapes assume that every photo was lit by an equally strong light from its own direction. Photos under unequal lights can fit a wrong shape, above all when there are only a few of them, so take more than the least number. Several shapes can fit the same photos, raised or sunk, and only you can tell which one is right.";
/// What the user is asked for when no shape fits, or too many do.
pub const RELIGHT: &str = "The photos do not fix the relief. Take them again with equally strong lights at differing heights: some low over the surface and some high above it.";
/// What the user is told about a relief that no lights can measure.
pub const ONE_WAY: &str = "The relief is flat or curves in one direction only. Photos from one viewpoint cannot measure such a relief under any lights. Take photos from several sides, or model it as a part.";

/// The photos of one relief.
#[derive(Clone, Debug)]
pub struct Stack {
    /// The width in pixels.
    pub width: usize,
    /// The height in pixels.
    pub height: usize,
    /// The pixels that show the relief.
    pub mask: Vec<bool>,
    /// The brightness of every pixel in each photo, in proportion to the light that arrived.
    pub photos: Vec<Vec<f32>>,
}

/// The thresholds that decide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReliefLimits {
    /// `relief_images_min`.
    pub images_min: usize,
    /// `light_spread_max`.
    pub spread_max: f64,
    /// `normal_error_max` in degrees.
    pub normal_max: f64,
}

/// One shape that fits the photos.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// The normals to the right, down, and into the scene, three for each pixel, or three zeros outside the relief.
    pub normals: Vec<f32>,
    /// The direction to the light of each photo.
    pub lights: Vec<Vector>,
    /// By how much the light strengths that the shape implies differ, as a share of their mean.
    pub spread: f64,
}

/// The shapes to choose from. None is passed on before the user has chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// The shapes, the one with the most equal lights first.
    pub shapes: Vec<Shape>,
    /// What the user is told with them.
    pub notice: &'static str,
}

/// The factors of the photos: a normal times its brightness for each pixel, and a light for each photo. Every admissible shape follows from them by three parameters.
struct Factors {
    pixels: Vec<usize>,
    surface: Vec<Vector>,
    lights: Vec<Vector>,
    /// Some of the surface, by which shapes are compared.
    sample: Vec<Vector>,
}

/// Which pixels are lit in every photo: neither in shadow nor beyond what the camera can record.
fn lit(stack: &Stack) -> Vec<bool> {
    let brightest = stack.photos.iter().map(|photo| {
        let own = photo.iter().zip(&stack.mask).filter(|(_, inside)| **inside);
        own.map(|(value, _)| *value).fold(0.0f32, f32::max)
    });
    let bounds: Vec<f32> = brightest.map(|most| 0.02 * most).collect();
    let usable = |at: usize| {
        let mut values = stack.photos.iter().zip(&bounds);
        stack.mask[at] && values.all(|(photo, bound)| photo[at] > *bound && photo[at] < 0.999)
    };
    (0..stack.mask.len()).map(usable).collect()
}

fn factorise(stack: &Stack, work: &dyn Work) -> Result<Factors, ReconError> {
    let usable = lit(stack);
    let pixels: Vec<usize> = (0..usable.len()).filter(|at| usable[*at]).collect();
    if pixels.len() < 100 {
        return Err(ReconError::Unfit(RELIGHT.to_owned()));
    }
    let count = stack.photos.len();
    let mut products = vec![vec![0.0; count]; count];
    for one in 0..count {
        for two in one..count {
            let sum: f64 = pixels
                .iter()
                .map(|at| f64::from(stack.photos[one][*at]) * f64::from(stack.photos[two][*at]))
                .sum();
            products[one][two] = sum;
            products[two][one] = sum;
        }
        finish_unit(work)?;
    }
    let found = eigen_of(products);
    let largest = [1, 2, 3].map(|place| &found[count - place]);
    // The fourth value is what noise alone gives, and the third one of a relief that curves in both directions lies far above it.
    let noise = if count > 3 {
        found[count - 4].0.max(0.0)
    } else {
        0.0
    };
    if largest[2].0 <= 4.0 * noise || largest[2].0 <= 1e-7 * largest[0].0 {
        return Err(ReconError::Unfit(ONE_WAY.to_owned()));
    }
    let sizes = largest.map(|(value, _)| value.sqrt() / (pixels.len() as f64).sqrt());
    let mut surface = filled(stack.mask.len(), [0.0; 3])?;
    for at in &pixels {
        surface[*at] = [0, 1, 2].map(|part| {
            let own = stack.photos.iter().zip(&largest[part].1);
            own.map(|(photo, factor)| f64::from(photo[*at]) * factor)
                .sum::<f64>()
                / sizes[part]
        });
    }
    let lights: Vec<Vector> = (0..count)
        .map(|photo| [0, 1, 2].map(|part| largest[part].1[photo] * sizes[part]))
        .collect();
    let turn = continuous(
        &smoothed(&surface, &usable, stack.width),
        &usable,
        stack.width,
    )
    .ok_or_else(|| ReconError::Unfit(RELIGHT.to_owned()))?;
    finish_unit(work)?;
    let [a, b, c] = turn;
    let own: Vec<Vector> = pixels
        .iter()
        .map(|at| apply(&turn, &surface[*at]))
        .collect();
    // Lights turn with the inverse of the transpose, so that every brightness stays as it is.
    let size = dot(&a, &cross(&b, &c));
    let back = [cross(&b, &c), cross(&c, &a), cross(&a, &b)].map(|row| scale(&row, 1.0 / size));
    let mut lights: Vec<Vector> = lights.iter().map(|light| apply(&back, light)).collect();
    // A surface that is seen turns towards the camera, so its normal has a negative third part.
    let facing = own.iter().map(|normal| normal[2].signum()).sum::<f64>();
    let sign = if facing > 0.0 { -1.0 } else { 1.0 };
    let surface: Vec<Vector> = own.iter().map(|normal| scale(normal, sign)).collect();
    lights = lights.iter().map(|light| scale(light, sign)).collect();
    let every = surface.len().div_ceil(500);
    let sample = surface.iter().step_by(every).copied().collect();
    Ok(Factors {
        pixels,
        surface,
        lights,
        sample,
    })
}

/// The half-width of the squares over which directions are averaged, and the distance from a pixel at which they are compared.
const BLUR: usize = 3;

/// Mean directions over squares of pixels, so that differences of neighbours show the surface more than the noise. The length of a factor is the paint's brightness, which would sway the mean, so it is left out.
fn smoothed(surface: &[Vector], usable: &[bool], width: usize) -> Vec<Vector> {
    let height = surface.len() / width;
    let mut directions: Vec<Vector> = surface.iter().map(unit).collect();
    for (own, usable) in directions.iter_mut().zip(usable) {
        if !usable {
            *own = [0.0; 3];
        }
    }
    let mut result = vec![[0.0; 3]; surface.len()];
    for (at, result) in result.iter_mut().enumerate().filter(|(at, _)| usable[*at]) {
        let (x, y) = (at % width, at / width);
        for v in y.saturating_sub(BLUR)..=(y + BLUR).min(height - 1) {
            for u in x.saturating_sub(BLUR)..=(x + BLUR).min(width - 1) {
                *result = add(result, &directions[v * width + u]);
            }
        }
    }
    result
}

/// A matrix that turns the factors into the normals of a continuous surface, one of the family that three parameters span.
///
/// On a continuous surface the height's slope along one axis changes along the other just as the other's does along it. In terms of the matrix's rows `a`, `b`, and `c` this is linear in `c × a` and `c × b`.
fn continuous(surface: &[Vector], usable: &[bool], width: usize) -> Option<Matrix> {
    let height = surface.len() / width;
    // A square that reaches beyond the usable pixels has its middle elsewhere.
    let whole = |x: usize, y: usize| {
        let inside = x >= BLUR && y >= BLUR && x + BLUR < width && y + BLUR < height;
        inside
            && (y - BLUR..=y + BLUR).all(|v| {
                usable[v * width + x - BLUR..=v * width + x + BLUR]
                    .iter()
                    .all(|own| *own)
            })
    };
    let whole: Vec<bool> = (0..surface.len())
        .map(|at| whole(at % width, at / width))
        .collect();
    let mut square = [[0.0; 6]; 6];
    for y in BLUR..height.saturating_sub(BLUR) {
        for x in BLUR..width.saturating_sub(BLUR) {
            let at = y * width + x;
            let around = [at - BLUR, at + BLUR, at - BLUR * width, at + BLUR * width];
            if !around.iter().all(|other| whole[*other]) {
                continue;
            }
            let [left, right, above, below] = around.map(|other| unit(&surface[other]));
            let (along, down) = (cross(&left, &right), cross(&above, &below));
            let row = [down[0], down[1], down[2], -along[0], -along[1], -along[2]];
            for (target, one) in square.iter_mut().zip(row) {
                for (cell, two) in target.iter_mut().zip(row) {
                    *cell += one * two;
                }
            }
        }
    }
    let [(_, [a, b, c, d, e, f]), ..] = eigen(square);
    let (p, q) = ([a, b, c], [d, e, f]);
    let third = cross(&p, &q);
    let size = dot(&third, &third);
    if size.sqrt() <= 1e-9 {
        return None;
    }
    let rows = [
        scale(&cross(&p, &third), 1.0 / size),
        scale(&cross(&q, &third), 1.0 / size),
        scale(&third, 1.0 / size.sqrt()),
    ];
    rows.iter()
        .flatten()
        .all(|number| number.is_finite())
        .then_some(rows)
}

impl Factors {
    /// The squared strength of each light for one value of the three parameters.
    fn strengths(&self, v: &Vector) -> Vec<f64> {
        self.lights
            .iter()
            .map(|light| light[0] * light[0] + light[1] * light[1] + dot(v, light).powi(2))
            .collect()
    }

    /// By how much the strengths differ, as a share of their mean.
    fn spread(&self, v: &Vector) -> f64 {
        let strengths: Vec<f64> = self.strengths(v).into_iter().map(f64::sqrt).collect();
        let mean = strengths.iter().sum::<f64>() / strengths.len() as f64;
        let (least, most) = strengths
            .iter()
            .fold((f64::INFINITY, 0.0f64), |(least, most), own| {
                (least.min(*own), most.max(*own))
            });
        (most - least) / mean
    }

    /// How far each squared strength is from their mean, as a share of it, with the slopes for the three parameters.
    fn residuals(&self, v: &Vector) -> (Vec<f64>, Vec<Vector>) {
        let strengths = self.strengths(v);
        let count = strengths.len() as f64;
        let mean = strengths.iter().sum::<f64>() / count;
        let slopes: Vec<Vector> = self
            .lights
            .iter()
            .map(|light| scale(light, 2.0 * dot(v, light)))
            .collect();
        let middle = scale(
            &slopes.iter().fold([0.0; 3], |sum, slope| add(&sum, slope)),
            1.0 / count,
        );
        let off = strengths.iter().map(|own| own / mean - 1.0).collect();
        let slope = |(own, slope): (&f64, &Vector)| {
            add(
                &scale(slope, 1.0 / mean),
                &scale(&middle, -own / (mean * mean)),
            )
        };
        (off, strengths.iter().zip(&slopes).map(slope).collect())
    }

    /// The products of the residuals' slopes with each other and with the residuals.
    fn normal(&self, v: &Vector) -> (Matrix, Vector, f64) {
        let (off, slopes) = self.residuals(v);
        let (mut square, mut right) = ([[0.0; 3]; 3], [0.0; 3]);
        for (off, slope) in off.iter().zip(&slopes) {
            for row in 0..3 {
                right[row] -= slope[row] * off;
                for column in 0..3 {
                    square[row][column] += slope[row] * slope[column];
                }
            }
        }
        (square, right, off.iter().map(|off| off * off).sum())
    }

    /// Moves the parameters to where the strengths differ least, without moving along `held`.
    fn settle(&self, mut v: Vector, held: Option<&Vector>) -> Vector {
        let mut damping = 1e-3;
        let (mut square, mut right, mut cost) = self.normal(&v);
        for _ in 0..60 {
            let mut system = square;
            let size = (0..3).map(|k| square[k][k]).sum::<f64>();
            for (row, line) in system.iter_mut().enumerate() {
                line[row] += damping * (square[row][row] + 1e-9 * size);
                if let Some(held) = held {
                    for (column, cell) in line.iter_mut().enumerate() {
                        *cell += 1e6 * size * held[row] * held[column];
                    }
                }
            }
            let Some(step) = solve(system, right) else {
                break;
            };
            let moved = add(&v, &step);
            let next = self.normal(&moved);
            if next.2 < cost {
                let gain = cost - next.2;
                (v, (square, right, cost)) = (moved, next);
                damping = (damping * 0.2).max(1e-12);
                if gain < 1e-18 || norm(&step) < 1e-12 * norm(&v) {
                    break;
                }
            } else {
                damping *= 10.0;
                if damping > 1e12 {
                    break;
                }
            }
        }
        v
    }

    /// The mean angle in degrees between the normals of two shapes.
    fn apart(&self, one: &Vector, two: &Vector) -> f64 {
        let (one, two) = (shape(one), shape(two));
        let angles = self
            .sample
            .iter()
            .map(|own| crate::linear::angle(&apply(&one, own), &apply(&two, own)));
        angles.sum::<f64>().to_degrees() / self.sample.len() as f64
    }

    /// Follows the parameters that fit away from `start` in the two directions in which the strengths change least, and gives every value passed, or `None` where one of them is a shape more than `limits.normal_max` away from the best.
    fn range(
        &self,
        start: &Vector,
        limits: &ReliefLimits,
        work: &dyn Work,
    ) -> Result<Option<Vec<Vector>>, ReconError> {
        let mut passed = vec![*start];
        let (square, _, _) = self.normal(start);
        let directions = eigen(square);
        for (_, first) in &directions[..2] {
            for sign in [1.0, -1.0] {
                let mut along = scale(first, sign);
                let mut v = *start;
                // Steps of about one degree, far more than enough of which reach the bound.
                for _ in 0..4 * limits.normal_max.ceil() as usize {
                    let mut step = 1e-3 * norm(&v);
                    let turned = self.apart(&v, &add(&v, &scale(&along, step)));
                    step *= if turned > 0.0 {
                        (1.0 / turned).min(200.0)
                    } else {
                        200.0
                    };
                    let mut moved = self.settle(add(&v, &scale(&along, step)), Some(&along));
                    while self.apart(&v, &moved) > 2.0 && step > 1e-9 * norm(&v) {
                        step /= 2.0;
                        moved = self.settle(add(&v, &scale(&along, step)), Some(&along));
                    }
                    if self.spread(&moved) > limits.spread_max || moved[2] * v[2] <= 0.0 {
                        break;
                    }
                    finish_unit(work)?;
                    along = unit(&add(&moved, &scale(&v, -1.0)));
                    v = moved;
                    passed.push(v);
                    if self.apart(start, &v) > limits.normal_max {
                        return Ok(None);
                    }
                }
            }
        }
        Ok(Some(passed))
    }
}

/// The matrix that turns the factors into the shape of the given parameters. It keeps the sides of a normal that face the camera.
fn shape(v: &Vector) -> Matrix {
    let third = 1.0 / v[2];
    let sign = third.signum();
    [
        [sign, 0.0, -sign * v[0] * third],
        [0.0, sign, -sign * v[1] * third],
        [0.0, 0.0, third.abs()],
    ]
}

/// Finds every shape that fits the photos, or tells why none can be offered. Each photo, each start of the search, and each step along a range is one work unit.
///
/// # Errors
/// Returns what the user is asked for or told instead of an offer, a refusal of memory, or that the work was stopped.
pub fn offer(stack: &Stack, limits: &ReliefLimits, work: &dyn Work) -> Result<Offer, ReconError> {
    if stack.photos.len() < limits.images_min {
        return Err(ReconError::Unfit(format!(
            "A relief needs at least {} photos of one viewpoint under different lights.",
            limits.images_min
        )));
    }
    let factors = factorise(stack, work)?;
    let refused = || ReconError::Unfit(RELIGHT.to_owned());
    let flat = factors
        .lights
        .iter()
        .map(|light| light[0].hypot(light[1]))
        .sum::<f64>();
    let deep = factors
        .lights
        .iter()
        .map(|light| light[2].abs())
        .sum::<f64>();
    let usual = flat / deep;
    let mut found: Vec<Vector> = Vec::new();
    for start in 0..27i32 {
        let direction = [start % 3 - 1, start / 3 % 3 - 1, start / 9 - 1].map(f64::from);
        // The opposite of a start leads to the opposite solution.
        if direction[2] <= 0.0 {
            continue;
        }
        for size in [0.2, 0.5, 1.0, 2.0, 5.0] {
            let v = factors.settle(scale(&direction, size * usual), None);
            let known = |other: &Vector| {
                [1.0, -1.0]
                    .iter()
                    .any(|sign| norm(&add(other, &scale(&v, *sign))) < 1e-4 * norm(&v))
            };
            if v[2] != 0.0 && factors.spread(&v) <= limits.spread_max && !found.iter().any(known) {
                found.push(v);
            }
            finish_unit(work)?;
        }
    }
    // The most equal strengths come first, so each range starts at its best shape.
    found.sort_by(|one, two| factors.spread(one).total_cmp(&factors.spread(two)));
    let mut ranges: Vec<Vec<Vector>> = Vec::new();
    for v in found {
        let covered = |range: &Vec<Vector>| {
            range.iter().any(|other| {
                factors.apart(other, &v) < 2.0 || factors.apart(other, &scale(&v, -1.0)) < 2.0
            })
        };
        if !ranges.iter().any(covered) {
            ranges.push(factors.range(&v, limits, work)?.ok_or_else(refused)?);
        }
    }
    if ranges.is_empty() {
        return Err(refused());
    }
    let mut shapes = Vec::new();
    for range in &ranges {
        for sign in [1.0, -1.0] {
            shapes.push(factors.build(stack, &scale(&range[0], sign))?);
        }
    }
    finish_unit(work)?;
    Ok(Offer {
        shapes,
        notice: NOTICE,
    })
}

impl Factors {
    fn build(&self, stack: &Stack, v: &Vector) -> Result<Shape, ReconError> {
        let turn = shape(v);
        let mut normals = filled(stack.mask.len() * 3, 0.0f32)?;
        for (at, own) in self.pixels.iter().zip(&self.surface) {
            let normal = unit(&apply(&turn, own));
            for (to, from) in normals[at * 3..at * 3 + 3].iter_mut().zip(normal) {
                *to = from as f32;
            }
        }
        fill(&mut normals, stack);
        let sign = v[2].signum();
        let light =
            |light: &Vector| unit(&[sign * light[0], sign * light[1], sign * dot(v, light)]);
        Ok(Shape {
            normals,
            lights: self.lights.iter().map(light).collect(),
            spread: self.spread(v),
        })
    }
}

/// Gives each pixel of the relief that lay in shadow in some photo the mean normal of its neighbours, from the edge of the shadow inwards.
fn fill(normals: &mut [f32], stack: &Stack) {
    let (width, height) = (stack.width, stack.height);
    let missing = |normals: &[f32], at: usize| normals[at * 3 + 2] == 0.0;
    let mut open: Vec<usize> = (0..stack.mask.len())
        .filter(|at| stack.mask[*at] && missing(normals, *at))
        .collect();
    while !open.is_empty() {
        let mut found = Vec::new();
        for at in &open {
            let (x, y) = (at % width, at / width);
            let mut sum = [0.0; 3];
            for v in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for u in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let other = (v * width + u) * 3;
                    sum = add(&sum, &[0, 1, 2].map(|k| f64::from(normals[other + k])));
                }
            }
            if sum[2] < 0.0 {
                found.push((*at, unit(&sum)));
            }
        }
        if found.is_empty() {
            return;
        }
        for (at, normal) in found {
            for (to, from) in normals[at * 3..at * 3 + 3].iter_mut().zip(normal) {
                *to = from as f32;
            }
        }
        open.retain(|at| missing(normals, *at));
    }
}

/// Turns red, green, and blue bytes of an ordinary photo into brightness in proportion to the light that arrived.
#[must_use]
pub fn brightness(pixels: &[u8]) -> Vec<f32> {
    let linear = |byte: u8| {
        let value = f32::from(byte) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let table: Vec<f32> = (0..=255).map(linear).collect();
    let colours = pixels.as_chunks::<3>().0.iter();
    colours
        .map(|[r, g, b]| {
            0.2126 * table[usize::from(*r)]
                + 0.7152 * table[usize::from(*g)]
                + 0.0722 * table[usize::from(*b)]
        })
        .collect()
}
