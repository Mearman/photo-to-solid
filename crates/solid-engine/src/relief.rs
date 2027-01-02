//! Turns the normals of a relief into a closed field: integration that keeps depth steps, and a flat slab behind (`A-140`).
//!
//! The heights fit the slopes that the normals give for each height step, but a step may be wholly wrong at a bounded cost. Unlike the sum of squares, this leaves the other steps right, so the error gathers where the surface breaks. The fit is found by least squares with weights that are renewed from the last result (iteratively reweighted least squares). The first rounds minimise the sum of absolute differences, which has a single minimum. The later ones bring the cost of a break closer and closer to a constant, since a tear that opens slowly has long breaks, whose sum of differences would cost more than a slope that is wrong everywhere.

use core_contracts::ladder::QualityTier;

use crate::extraction::{Field, FieldKind};
use crate::work::{EngineError, Work, filled, finish_unit};

/// Normals in the camera's frame, as `NormalMap` stores them.
#[derive(Clone, Debug, PartialEq)]
pub struct Normals {
    /// The number of pixels across and down.
    pub size: [usize; 2],
    /// Three numbers for each pixel, row by row: to the right, down, and into the scene.
    pub values: Vec<[f32; 3]>,
    /// Which pixels are `measured`, or empty if none is.
    pub measured: Vec<bool>,
}

/// A relief as heights and as a closed field, in units of one pixel of the normal map.
#[derive(Clone, Debug, PartialEq)]
pub struct Relief {
    /// The number of heights across and down.
    pub size: [usize; 2],
    /// The number of pixels between neighbouring heights.
    pub pitch: usize,
    /// The height towards the camera at each place, row by row, or `None` where there is no surface.
    pub heights: Vec<Option<f64>>,
    /// The slab with these heights as its front. Its first axis runs to the right, its second one up, and its third one towards the camera.
    pub field: Field,
}

/// The steepest slope that a normal is taken to state. Beyond it the surface is all but edge-on, and the normal says little.
const SLOPE_MAX: f64 = 20.0;

/// The thickness of the slab behind the lowest point, as a share of the diagonal of the map, and the least number of cells that it spans.
const SLAB: (f64, f64) = (0.05, 4.0);

/// The number of times that the weights are renewed for absolute differences, and then for breaks of constant cost.
const ROUNDS: [usize; 2] = [12, 16];

/// The difference between a height step and its slope, in units of the pitch, beyond which the surface is taken to break there.
const BREAK: f64 = 0.02;

/// The largest number of samples of a relief's field.
const SAMPLES_MAX: usize = 1 << 27;

/// The number of solver iterations that make one work unit.
pub const SOLVER_BATCH: usize = 32;

/// The largest number of heights along a side at each quality tier.
#[must_use]
pub const fn side_max(tier: QualityTier) -> usize {
    match tier {
        QualityTier::Minimum => 64,
        QualityTier::Reduced => 96,
        QualityTier::Balanced => 160,
        QualityTier::Full => 256,
    }
}

/// Integrates normals and closes the result onto a slab.
///
/// # Errors
/// Returns [`EngineError::Input`] for a map without a surface, or the refusal of the host or of `work`.
pub fn relief(
    normals: &Normals,
    tier: QualityTier,
    work: &dyn Work,
) -> Result<Relief, EngineError> {
    let [across, down] = normals.size;
    let fault = |reason: &str| Err(EngineError::Input(reason.to_owned()));
    if across.checked_mul(down) != Some(normals.values.len()) {
        return fault("the normal map has not one normal for each pixel");
    }
    if !normals.measured.is_empty() && normals.measured.len() != normals.values.len() {
        return fault("the normal map has not one tag for each pixel");
    }
    if normals
        .values
        .iter()
        .flatten()
        .any(|part| !part.is_finite())
    {
        return fault("a normal is no finite direction");
    }
    let pitch = across.max(down).div_ceil(side_max(tier)).max(1);
    let size = [across / pitch, down / pitch];
    let pixel = |x: usize, y: usize| (y * pitch + pitch / 2) * across + x * pitch + pitch / 2;
    let count = size[0] * size[1];
    let mut slopes: Vec<Option<[f64; 2]>> = filled(count, None)?;
    for y in 0..size[1] {
        for x in 0..size[0] {
            let [right, below, into] = normals.values[pixel(x, y)].map(f64::from);
            // A surface that the camera sees faces against its view.
            if into < 0.0 {
                let slope = |part: f64| (part / into).clamp(-SLOPE_MAX, SLOPE_MAX);
                slopes[y * size[0] + x] = Some([slope(right), slope(below)]);
            }
        }
    }
    if slopes.iter().all(Option::is_none) {
        return fault("the normal map shows no surface");
    }
    let mut graph = Graph::new(size, &slopes)?;
    let heights = graph.solve(work)?;
    let tags = (0..count).map(|at| {
        let tagged =
            !normals.measured.is_empty() && normals.measured[pixel(at % size[0], at / size[0])];
        // Beside a break the front is a wall that no normal describes.
        tagged && !graph.broken(at)
    });
    let tags: Vec<bool> = tags.collect();
    let surface = slopes.iter().zip(&heights);
    let heights: Vec<_> = surface
        .map(|(slope, height)| slope.map(|_| height * pitch as f64))
        .collect();
    let field = slab(size, pitch as f64, &heights, &tags)?;
    Ok(Relief {
        size,
        pitch,
        heights,
        field,
    })
}

/// A step between two neighbouring heights.
struct Step {
    from: u32,
    to: u32,
    /// The difference that the normals give for it.
    wanted: f64,
    weight: f64,
}

struct Graph {
    count: usize,
    steps: Vec<Step>,
}

impl Graph {
    fn new(size: [usize; 2], slopes: &[Option<[f64; 2]>]) -> Result<Self, EngineError> {
        let mut steps = Vec::new();
        for (at, slope) in slopes.iter().enumerate() {
            let Some(slope) = slope else { continue };
            let (x, y) = (at % size[0], at / size[0]);
            for (axis, other) in [
                (x + 1 < size[0]).then_some(at + 1),
                (y + 1 < size[1]).then_some(at + size[0]),
            ]
            .into_iter()
            .enumerate()
            {
                let Some(other) = other else { continue };
                if let Some(beyond) = slopes[other] {
                    steps.push(Step {
                        from: at as u32,
                        to: other as u32,
                        wanted: f64::midpoint(slope[axis], beyond[axis]),
                        weight: 1.0,
                    });
                }
            }
        }
        Ok(Self {
            count: slopes.len(),
            steps,
        })
    }

    /// Whether the surface breaks beside a height.
    fn broken(&self, at: usize) -> bool {
        self.steps
            .iter()
            .any(|step| step.weight == 0.0 && (step.from as usize == at || step.to as usize == at))
    }

    fn solve(&mut self, work: &dyn Work) -> Result<Vec<f64>, EngineError> {
        let mut heights = filled(self.count, 0.0)?;
        self.fit(&mut heights, work)?;
        for (phase, rounds) in ROUNDS.into_iter().enumerate() {
            for round in 0..rounds {
                // The rounding of the cost sharpens in each phase from about one pitch to below a break.
                let blunt = 0.7_f64.powf(round as f64);
                for step in &mut self.steps {
                    let off = heights[step.to as usize] - heights[step.from as usize] - step.wanted;
                    let share = blunt * blunt / (off * off + blunt * blunt);
                    step.weight = if phase == 0 { share.sqrt() } else { share };
                }
                self.fit(&mut heights, work)?;
            }
        }
        // Across a break the normals say nothing, so it is cut. Everywhere else they count alike, which squares do best.
        for step in &mut self.steps {
            let off = heights[step.to as usize] - heights[step.from as usize] - step.wanted;
            step.weight = if off.abs() > BREAK { 0.0 } else { 1.0 };
        }
        self.fit(&mut heights, work)?;
        Ok(heights)
    }

    /// The gradient of the weighted squares at `heights`, without the slopes if `free`.
    fn residual(&self, heights: &[f64], free: bool, into: &mut [f64]) {
        into.fill(0.0);
        for step in &self.steps {
            let (from, to) = (step.from as usize, step.to as usize);
            let wanted = if free { 0.0 } else { step.wanted };
            let pull = step.weight * (heights[to] - heights[from] - wanted);
            into[from] += pull;
            into[to] -= pull;
        }
    }

    /// Minimises the weighted squares from `heights` on by conjugate gradients with a diagonal preconditioner. It never moves the mean of a part that no step joins to the rest.
    fn fit(&self, heights: &mut [f64], work: &dyn Work) -> Result<(), EngineError> {
        /// How far the squared residual falls before the solution counts as found.
        const FALL: f64 = 1e-18;
        let mut diagonal: Vec<f64> = filled(self.count, 0.0)?;
        for step in &self.steps {
            diagonal[step.from as usize] += step.weight;
            diagonal[step.to as usize] += step.weight;
        }
        let ease = |residual: &[f64], into: &mut [f64]| {
            for ((eased, part), own) in into.iter_mut().zip(residual).zip(&diagonal) {
                *eased = if *own > 0.0 { part / own } else { 0.0 };
            }
        };
        let product = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(a, b)| a * b).sum() };
        let mut residual = filled(self.count, 0.0)?;
        self.residual(heights, false, &mut residual);
        let mut eased = filled(self.count, 0.0)?;
        ease(&residual, &mut eased);
        let mut way = eased.clone();
        let mut slope = product(&residual, &eased);
        let goal = slope * FALL;
        let mut image = filled(self.count, 0.0)?;
        for turn in 0..self.count {
            if slope <= goal || slope <= f64::MIN_POSITIVE {
                break;
            }
            self.residual(&way, true, &mut image);
            let stride = -slope / product(&way, &image);
            for index in 0..self.count {
                heights[index] += stride * way[index];
                residual[index] += stride * image[index];
            }
            ease(&residual, &mut eased);
            let next = product(&residual, &eased);
            let keep = next / slope;
            for (way, eased) in way.iter_mut().zip(&eased) {
                *way = eased + keep * *way;
            }
            slope = next;
            if (turn + 1) % SOLVER_BATCH == 0 {
                finish_unit(work)?;
            }
        }
        finish_unit(work)
    }
}

/// A closed field with the heights as its front and a flat back.
fn slab(
    size: [usize; 2],
    pitch: f64,
    heights: &[Option<f64>],
    tags: &[bool],
) -> Result<Field, EngineError> {
    let known = heights.iter().flatten();
    let [low, high] = known.fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], height| {
        [low.min(*height), high.max(*height)]
    });
    let diagonal = (size[0] as f64).hypot(size[1] as f64) * pitch;
    let back = low - (SLAB.0 * diagonal).max(SLAB.1 * pitch);
    let layers = ((high - back) / pitch).ceil() as usize + 2;
    let area = size[0] * size[1];
    let count = area
        .checked_mul(layers)
        .filter(|count| *count <= SAMPLES_MAX);
    let count = count
        .ok_or_else(|| EngineError::Input("the relief is too deep for its size".to_owned()))?;
    // Half a cell below the back, so that the back crosses the grid between two layers.
    let start = back - pitch / 2.0;
    let mut samples = filled(count, pitch as f32)?;
    let mut measured = filled(if tags.contains(&true) { count } else { 0 }, false)?;
    for z in 0..layers {
        let level = start + z as f64 * pitch;
        for (at, height) in heights.iter().enumerate() {
            let Some(height) = height else { continue };
            // The second axis of the solid runs up, against the rows of the image.
            let row = size[1] - 1 - at / size[0];
            let sample = (z * size[1] + row) * size[0] + at % size[0];
            samples[sample] = (level - height).max(back - level) as f32;
            if !measured.is_empty() {
                measured[sample] = tags[at] && (level - height).abs() <= 2.0 * pitch;
            }
        }
    }
    Ok(Field {
        kind: FieldKind::SignedDistance,
        origin: [0.0, 0.0, start],
        spacing: pitch,
        size: [size[0], size[1], layers],
        samples,
        measured,
    })
}
