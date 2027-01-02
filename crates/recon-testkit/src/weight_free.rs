//! Checks of the components that need no weights: the segmenter, inflation, and photometric stereo.

use measured_recon::hull::Field;
use measured_recon::inflate::inflate;
use measured_recon::linear::{Vector, angle, dot, scale, unit};
use measured_recon::photometric::{NOTICE, ONE_WAY, Offer, RELIGHT, ReliefLimits, Stack, offer};
use measured_recon::segment::{Picture, Seed, segment};
use measured_recon::silhouette::Mask;
use measured_recon::work::ReconError;

use crate::scene::{self, looking, mask, paint};
use crate::{Checked, Counter, ensure, told};

/// Numbers that look random and are the same on every host.
struct Grain(u64);

impl Grain {
    /// The next number, spread like a bell around 0 with a deviation of 1.
    fn next(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..12 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            sum += (self.0 >> 33) as f64 / f64::from(1u32 << 31);
        }
        sum - 6.0
    }
}

/// The share of two masks' pixels that both have.
#[must_use]
pub fn overlap(one: &Mask, two: &Mask) -> f64 {
    let pairs = || one.inside.iter().zip(&two.inside);
    let both = pairs().filter(|(one, two)| **one && **two).count();
    let either = pairs().filter(|(one, two)| **one || **two).count();
    both as f64 / either as f64
}

const PICTURE: [usize; 2] = [360, 270];

/// A painted block and a smaller ball beside it, before a plain grey wall with grain, and the mask of each.
pub fn still_life() -> (Vec<u8>, [Mask; 2]) {
    let [width, height] = PICTURE;
    let block = mask(
        scene::block,
        &looking([200.0, 120.0, 110.0], [0.0, 24.0, 0.0], 420.0, PICTURE),
        PICTURE,
    );
    let ball = |at: usize| ((at % width) as f64 - 300.0).hypot((at / width) as f64 - 190.0) < 34.0;
    let ball = Mask {
        width,
        height,
        inside: (0..width * height).map(ball).collect(),
    };
    let mut grain = Grain(5);
    let mut pixels = Vec::new();
    for at in 0..width * height {
        let shade = paint(&[(at % width) as f64 * 0.7, (at / width) as f64 * 0.7, 0.0]);
        let colour = if block.inside[at] {
            [
                60.0 + 130.0 * shade,
                40.0 + 60.0 * shade,
                30.0 + 40.0 * shade,
            ]
        } else if ball.inside[at] {
            [
                30.0 + 30.0 * shade,
                70.0 + 60.0 * shade,
                110.0 + 100.0 * shade,
            ]
        } else {
            [172.0, 176.0, 170.0]
        };
        pixels
            .extend(colour.map(|part| (part + 3.0 * grain.next()).round().clamp(0.0, 255.0) as u8));
    }
    (pixels, [block, ball])
}

/// The segmenter's masks without a click, with one on each object, and with one beside the object that corrects it.
///
/// # Errors
/// Returns why there is none.
pub fn masks() -> Checked<Vec<Mask>> {
    let (pixels, _) = still_life();
    let picture = Picture {
        width: PICTURE[0],
        height: PICTURE[1],
        pixels: &pixels,
    };
    let click = |x: f64, y: f64| Seed {
        place: [x, y],
        on_object: true,
    };
    [vec![], vec![click(170.0, 140.0)], vec![click(300.0, 190.0)]]
        .iter()
        .map(|seeds| told(segment(&picture, seeds, &Counter::new())))
        .collect()
}

/// The segmenter reaches `least` with and without clicks, and a click selects the object that it falls on.
///
/// # Errors
/// Returns the overlaps if one is too small.
pub fn segments(least: f64) -> Checked {
    let (_, [block, ball]) = still_life();
    let found = masks()?;
    let overlaps = [
        overlap(&found[0], &block),
        overlap(&found[1], &block),
        overlap(&found[2], &ball),
    ];
    ensure(overlaps.iter().all(|own| *own >= least), || {
        format!("overlaps of {overlaps:?}")
    })?;
    // A plain wall holds no object, and the user is asked for a click.
    let wall: Vec<u8> = (0..PICTURE[0] * PICTURE[1])
        .flat_map(|_| [172, 176, 170])
        .collect();
    let picture = Picture {
        width: PICTURE[0],
        height: PICTURE[1],
        pixels: &wall,
    };
    let refused = segment(&picture, &[], &Counter::new());
    ensure(matches!(refused, Err(ReconError::Unfit(_))), || {
        "a plain wall has an object".to_owned()
    })
}

/// The inflated field of a rendered mask.
///
/// # Errors
/// Returns why there is none.
pub fn inflated() -> Checked<(Mask, Field)> {
    let own = mask(
        scene::block,
        &looking([200.0, 120.0, 110.0], [0.0; 3], 420.0, PICTURE),
        PICTURE,
    );
    let field = told(inflate(&own, 128, &Counter::new()))?;
    Ok((own, field))
}

/// Inflation gives a closed field whose silhouette has at least `least` of its pixels in common with the mask, and which is thickest inside it.
///
/// # Errors
/// Names what does not hold.
pub fn inflates(least: f64) -> Checked {
    let (own, field) = inflated()?;
    let [nx, ny, nz] = field.size;
    let at = |i: usize, j: usize, k: usize| field.values[(k * ny + j) * nx + i];
    let open = (0..nx * ny * nz).any(|index| {
        let [i, j, k] = [index % nx, index / nx % ny, index / nx / ny];
        let edge = i == 0 || j == 0 || k == 0 || i + 1 == nx || j + 1 == ny || k + 1 == nz;
        edge && at(i, j, k) <= 0.0
    });
    ensure(!open, || "the field is open at its border".to_owned())?;
    // The thickness that the field has at the middle of a pixel, in samples.
    let depth = |x: f64, y: f64| {
        let inside = (0..nz).filter(|k| {
            let place = [x, y, field.origin[2] + *k as f64 * field.spacing];
            field.at(&place).is_some_and(|value| value < 0.0)
        });
        inside.count()
    };
    let depths: Vec<usize> = (0..own.inside.len())
        .map(|at| depth((at % own.width) as f64 + 0.5, (at / own.width) as f64 + 0.5))
        .collect();
    let shown = Mask {
        inside: depths.iter().map(|depth| *depth > 0).collect(),
        ..own.clone()
    };
    let share = overlap(&own, &shown);
    ensure(share >= least, || {
        format!("the silhouette overlaps the mask by {share}")
    })?;
    // The thickest place lies well inside, and the rim is thin.
    let outline = told(measured_recon::silhouette::Outline::new(
        &own,
        &Counter::new(),
    ))?;
    let deep =
        |at: usize| -outline.at([(at % own.width) as f64 + 0.5, (at / own.width) as f64 + 0.5]);
    let most = depths.iter().copied().max().unwrap_or_default();
    let widest = (0..depths.len()).map(deep).fold(0.0, f64::max);
    let thickest = (0..depths.len()).filter(|at| depths[*at] == most);
    ensure(thickest.clone().all(|at| deep(at) > 0.7 * widest), || {
        "it is thickest near the outline".to_owned()
    })?;
    let rim = (0..depths.len())
        .filter(|at| (0.0..1.5).contains(&deep(*at)))
        .map(|at| depths[at])
        .max();
    ensure(rim.is_some_and(|rim| 3 * rim < 2 * most), || {
        format!("the rim is {rim:?} of {most} thick")
    })
}

/// The size of a rendered relief.
const RELIEF: usize = 120;

/// Which relief is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Hills that rise towards the camera.
    Raised,
    /// The same, hollow.
    Sunk,
    /// Without any height.
    Flat,
    /// Curved along one axis only.
    OneWay,
}

/// The normals of a form, in the frame of the contracts.
pub fn normals(form: Form) -> Vec<Vector> {
    let hills = [
        (-18.0, -12.0, 13.0, 9.0),
        (20.0, 6.0, 17.0, 11.0),
        (-6.0, 26.0, 11.0, 6.0),
        (12.0, -28.0, 9.0, 5.0),
    ];
    let slope = |x: f64, y: f64| -> [f64; 2] {
        match form {
            Form::Flat => [0.0, 0.0],
            Form::OneWay => [0.6 * (x / 11.0).sin(), 0.0],
            Form::Raised | Form::Sunk => {
                let sign = if form == Form::Raised { 1.0 } else { -1.0 };
                hills.iter().fold([0.0; 2], |sum, (cx, cy, wide, high)| {
                    let (dx, dy) = (x - cx, y - cy);
                    let height = high * (-(dx * dx + dy * dy) / (2.0 * wide * wide)).exp();
                    [
                        sum[0] - sign * height * dx / (wide * wide),
                        sum[1] - sign * height * dy / (wide * wide),
                    ]
                })
            }
        }
    };
    let middle = RELIEF as f64 / 2.0;
    (0..RELIEF * RELIEF)
        .map(|at| {
            // The height rises towards the camera, so the normal leans away from the slope and towards the camera.
            let [p, q] = slope(
                (at % RELIEF) as f64 + 0.5 - middle,
                (at / RELIEF) as f64 + 0.5 - middle,
            );
            unit(&[-p, -q, -1.0])
        })
        .collect()
}

/// A light by its turn around the camera's axis and its height over the relief in degrees, with its strength.
type Light = (f64, f64, f64);

/// Renders a relief under some lights, with grain.
#[must_use]
pub fn stack(form: Form, lights: &[Light]) -> Stack {
    let normals = normals(form);
    let mut grain = Grain(11);
    let photos = lights.iter().map(|(turn, height, strength)| {
        let (turn, height) = (turn.to_radians(), height.to_radians());
        let light = [
            height.cos() * turn.cos(),
            height.cos() * turn.sin(),
            -height.sin(),
        ];
        let mut shade = |(at, normal): (usize, &Vector)| {
            // Paint that varies gently, so that brightness alone tells no slope.
            let own =
                0.55 + 0.2 * paint(&[(at % RELIEF) as f64 * 0.3, (at / RELIEF) as f64 * 0.3, 3.0]);
            ((strength * own * dot(normal, &light)).max(0.0) + 0.002 * grain.next()).clamp(0.0, 1.0)
                as f32
        };
        normals.iter().enumerate().map(&mut shade).collect()
    });
    let photos = photos.collect();
    Stack {
        width: RELIEF,
        height: RELIEF,
        mask: vec![true; RELIEF * RELIEF],
        photos,
    }
}

/// Lights at well-separated heights, as many as `count`.
#[must_use]
pub fn apart(count: usize) -> Vec<Light> {
    let heights = [35.0, 70.0, 45.0, 60.0, 40.0, 75.0, 50.0, 65.0];
    (0..count)
        .map(|at| {
            (
                at as f64 * 360.0 / count as f64 + 20.0,
                heights[at % 8],
                1.0,
            )
        })
        .collect()
}

/// What is offered for a relief with well-separated lights.
///
/// # Errors
/// Returns the refusal.
pub fn offered(form: Form, limits: &ReliefLimits) -> Checked<Offer> {
    told(offer(
        &stack(form, &apart(limits.images_min)),
        limits,
        &Counter::new(),
    ))
}

/// The mean angle in degrees between a shape's normals and the true ones.
fn error(shape: &[f32], form: Form) -> f64 {
    let normals = normals(form);
    let own = shape
        .as_chunks::<3>()
        .0
        .iter()
        .map(|normal| normal.map(f64::from));
    let sum: f64 = own
        .zip(&normals)
        .map(|(own, normal)| angle(&own, normal))
        .sum();
    (sum / normals.len() as f64).to_degrees()
}

/// Photometric stereo offers only fitting shapes, one of them right, for a raised and a sunk relief, and refuses what `A-122` says it refuses.
///
/// # Errors
/// Names the first stack that is judged wrongly.
pub fn reliefs(limits: &ReliefLimits) -> Checked {
    for form in [Form::Raised, Form::Sunk] {
        let offer = offered(form, limits)?;
        ensure(offer.notice == NOTICE, || {
            "the offer has no notice".to_owned()
        })?;
        let spread = offer
            .shapes
            .iter()
            .map(|shape| shape.spread)
            .fold(0.0, f64::max);
        ensure(spread <= limits.spread_max, || {
            format!("{form:?}: a shape needs lights {spread} apart")
        })?;
        let errors: Vec<f64> = offer
            .shapes
            .iter()
            .map(|shape| error(&shape.normals, form))
            .collect();
        ensure(
            errors.iter().any(|error| *error <= limits.normal_max),
            || format!("{form:?}: {errors:?} degrees off"),
        )?;
        ensure(
            errors.iter().any(|error| *error > limits.normal_max),
            || format!("{form:?}: only the right shape is offered"),
        )?;
    }
    let ring = |lean: f64| -> Vec<Light> {
        (0..limits.images_min)
            .map(|at| (at as f64 * 90.0 + 20.0, 50.0 + lean * (at % 2) as f64, 1.0))
            .collect()
    };
    let strengths = [1.0, 0.55, 0.8, 1.15, 0.65, 1.1, 0.5, 0.9];
    let mut unequal = apart(2 * limits.images_min);
    unequal
        .iter_mut()
        .zip(strengths)
        .for_each(|(light, strength)| light.2 = strength);
    let refused =
        |name: &str, stack: &Stack, text: &str| match offer(stack, limits, &Counter::new()) {
            Err(ReconError::Unfit(reason)) if reason == text => Ok(()),
            Err(other) => Err(format!("{name}: {other}")),
            Ok(offer) => Err(format!("{name}: {} shapes are offered", offer.shapes.len())),
        };
    for form in [Form::Raised, Form::Sunk] {
        refused("a level ring", &stack(form, &ring(0.0)), RELIGHT)?;
        refused("a nearly level ring", &stack(form, &ring(1.0)), RELIGHT)?;
        refused("unequal lights", &stack(form, &unequal), RELIGHT)?;
    }
    for form in [Form::Flat, Form::OneWay] {
        for (name, lights) in [
            ("apart", apart(limits.images_min)),
            ("a ring", ring(0.0)),
            ("unequal", unequal.clone()),
        ] {
            refused(
                &format!("{form:?} under {name}"),
                &stack(form, &lights),
                ONE_WAY,
            )?;
        }
    }
    let few = stack(Form::Raised, &apart(limits.images_min - 1));
    ensure(offer(&few, limits, &Counter::new()).is_err(), || {
        "too few photos are taken".to_owned()
    })
}

/// The least spread of the strengths of `lights` over a grid of the three parameters, for the stored search that shows no shape to fit.
#[must_use]
pub fn least_spread(lights: &[Light]) -> f64 {
    let lights: Vec<Vector> = lights
        .iter()
        .map(|(turn, height, strength)| {
            let (turn, height) = (turn.to_radians(), height.to_radians());
            scale(
                &[
                    height.cos() * turn.cos(),
                    height.cos() * turn.sin(),
                    -height.sin(),
                ],
                *strength,
            )
        })
        .collect();
    let mut best = f64::INFINITY;
    let steps = 60i32;
    for i in -steps..=steps {
        for j in -steps..=steps {
            for k in 1..=steps {
                let v = [
                    f64::from(i) / 20.0,
                    f64::from(j) / 20.0,
                    f64::from(k) / 20.0,
                ];
                let strengths = lights.iter().map(|light| {
                    (light[0].powi(2) + light[1].powi(2) + dot(&v, light).powi(2)).sqrt()
                });
                let (least, most, sum) = strengths
                    .fold((f64::INFINITY, 0.0f64, 0.0), |(least, most, sum), own| {
                        (least.min(own), most.max(own), sum + own)
                    });
                best = best.min((most - least) * lights.len() as f64 / sum);
            }
        }
    }
    best
}

/// The unequal lights of [`reliefs`] fit no shape at all.
///
/// # Errors
/// Returns the least spread if it fits.
pub fn nothing_fits(limits: &ReliefLimits) -> Checked {
    let strengths = [1.0, 0.55, 0.8, 1.15, 0.65, 1.1, 0.5, 0.9];
    let mut unequal = apart(2 * limits.images_min);
    unequal
        .iter_mut()
        .zip(strengths)
        .for_each(|(light, strength)| light.2 = strength);
    let least = least_spread(&unequal);
    // The grid is coarse, so what fits would lie within a few steps of the bound.
    ensure(least > 3.0 * limits.spread_max, || {
        format!("a shape fits with a spread of {least}")
    })
}
