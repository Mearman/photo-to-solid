//! Scores one component of the Phase 1 table on one rendered fixture of `tests/fixtures/phase1/benchmark.json` (`A-030`): `phase1_component COMPONENT FIXTURE [WEIGHT=FILE]...`.
//!
//! `scripts/phase1_baseline.py` calls it. It prints one line of JSON with the error of the result, in the unit of the slot's metric, and the most memory that the component held at once.

use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::cpu::steal::StealOrder;
use compute_backend::model::StoredModels;
use core_contracts::component::{InferenceRuntime, ReconstructionModel, Segmenter, SegmenterImage};
use core_contracts::ladder::MemoryTier;
use core_contracts::limits::Limits;
use core_contracts::names::ElementType;
use core_contracts::schema::{ArrayRef, Click, ImagePoint, RawInput};
use core_contracts::stage::{ReconstructedShape, ReconstructionOutput, StageError};
use measured_recon::camera::Camera;
use measured_recon::components::{
    GraphCutSegmenter, InflationModel, MeasuredModel, ReconLimits, planned,
};
use measured_recon::hull::Field;
use measured_recon::linear::{Vector, add, apply, dot, norm, scale, subtract, unit};
use measured_recon::silhouette::Mask;
use orchestrator::adapters::{ClickModel, MaskingModel, TripoModel};
use orchestrator::inference::GraphRuntime;
use recon_testkit::models::{Bench, Stored};
use recon_testkit::networks::{TestEngine, graphs};
use recon_testkit::scene::{
    Solid, around, block, bowl, hit, looking, mask, normal, paint, surface,
};
use recon_testkit::weight_free::{Form, normals, offered, overlap};
use serde::Deserialize;
use solid_testkit::context::finish;
use solid_testkit::counting::{Allocator, most};

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

type Failure = Box<dyn std::error::Error>;

/// One rendered fixture.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "kebab-case")]
enum Fixture {
    /// One photograph of an object before a background.
    Photo {
        object: String,
        /// The turn of the camera around the object and its height, in degrees.
        turn: f64,
        height: f64,
        /// How much of the background's brightness varies.
        clutter: f64,
        /// Clicks as shares of the way from the outline into the object, or out of it where negative.
        #[serde(default)]
        clicks: Vec<f64>,
    },
    /// Photographs of a relief under several lights.
    Lights {
        form: String,
        /// The number of photographs, each under a light of its own.
        lights: usize,
    },
    /// Many photographs around a small object, whose longest side has this many millimetres.
    Round {
        object: String,
        views: usize,
        step: f64,
        size: f64,
    },
}

/// The size of a tile, which is the threshold `tile_min`.
const TILE: u64 = 16 << 20;
const SIZE: [usize; 2] = [640, 480];
const FOCAL: f64 = 900.0;
const DISTANCE: f64 = 230.0;

/// Balls that run into each other, with nothing flat.
fn pebble(point: &Vector) -> f64 {
    let ball = |at: Vector, radius: f64| norm(&subtract(point, &at)) - radius;
    let blend = |one: f64, two: f64| {
        let part = (0.5 + 0.5 * (two - one) / 12.0).clamp(0.0, 1.0);
        two + (one - two) * part - 12.0 * part * (1.0 - part)
    };
    let body = blend(ball([-14.0, 0.0, -4.0], 22.0), ball([16.0, 4.0, 0.0], 17.0));
    0.8 * blend(body, ball([22.0, 6.0, 20.0], 10.0))
}

/// A cup with a handle, open at the top.
fn cup(point: &Vector) -> f64 {
    let far = point[0].hypot(point[1]);
    let shell = (far - 20.0).max(point[2].abs() - 24.0);
    let hollow = (far - 17.0).max(-point[2] - 20.0);
    let ring = (point[0] - 22.0).hypot(point[2] * 0.8) - 13.0;
    let handle = (ring.hypot(point[1]) - 3.0).max(18.5 - far);
    0.9 * shell.max(-hollow).min(handle)
}

fn object(name: &str) -> Result<Solid, Failure> {
    Ok(match name {
        "block" => block,
        "bowl" => bowl,
        "pebble" => pebble,
        "cup" => cup,
        name => return Err(format!("no object is called {name}").into()),
    })
}

/// Red, green, and blue of a photograph with a lamp over the camera's shoulder, before a background that varies.
fn colours(solid: Solid, camera: &Camera, clutter: f64) -> Vec<u8> {
    let from = camera.position();
    let lamp = unit(&add(&from, &[40.0, -60.0, 160.0]));
    let mut pixels = Vec::with_capacity(SIZE[0] * SIZE[1] * 3);
    for at in 0..SIZE[0] * SIZE[1] {
        let place = [(at % SIZE[0]) as f64 + 0.5, (at / SIZE[0]) as f64 + 0.5];
        let along = unit(&subtract(&camera.unproject(&place, 1.0), &from));
        let colour = match hit(solid, &from, &along).filter(|far| *far < 1000.0) {
            Some(far) => {
                let there = add(&from, &scale(&along, far));
                let light = 0.3 + 0.7 * dot(&normal(solid, &there), &lamp).max(0.0);
                let own = 0.75 + 0.25 * paint(&there);
                [0.85, 0.5, 0.3].map(|part| part * own * light)
            }
            None => {
                let wave = (place[0] / 37.0).sin() * (place[1] / 23.0).cos();
                let grain = paint(&[place[0] * 0.2, place[1] * 0.2, 7.0]) - 0.5;
                let own = 0.55 + clutter * (0.25 * wave + 0.4 * grain);
                [0.8, 0.95, 1.0].map(|part| part * own)
            }
        };
        pixels.extend(colour.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8));
    }
    pixels
}

fn towards(turn: f64, height: f64) -> Camera {
    let (turn, height) = (turn.to_radians(), height.to_radians());
    let from = [
        DISTANCE * height.cos() * turn.cos(),
        DISTANCE * height.cos() * turn.sin(),
        DISTANCE * height.sin(),
    ];
    looking(from, [0.0; 3], FOCAL, SIZE)
}

/// Places along a line through the middle of the object, at shares of the way from the outline to the middle.
fn clicked(mask: &Mask, shares: &[f64]) -> Vec<([f64; 2], bool)> {
    let inside = || (0..mask.inside.len()).filter(|at| mask.inside[*at]);
    let count = inside().count().max(1);
    let row = inside().map(|at| at / mask.width).sum::<usize>() / count;
    let line = &mask.inside[row * mask.width..][..mask.width];
    let first = line.iter().position(|own| *own).unwrap_or(0) as f64;
    let last = line.iter().rposition(|own| *own).unwrap_or(0) as f64;
    let middle = f64::midpoint(first, last);
    let place = |share: &f64| {
        let column = (first + share * (middle - first)).round();
        let on = line[column.max(0.0) as usize];
        ([column + 0.5, row as f64 + 0.5], on)
    };
    shares.iter().map(place).collect()
}

/// The field that a model gave, negative inside.
fn field(stored: &Stored, output: &ReconstructionOutput) -> Result<Field, Failure> {
    let (grid, array, occupied) = match output.shape {
        ReconstructedShape::SignedDistance(own) => {
            let own = stored.memory.load(own)?;
            (own.grid, own.distances, false)
        }
        ReconstructedShape::Occupancy(own) => {
            let own = stored.memory.load(own)?;
            (own.grid, own.occupancies, true)
        }
        _ => return Err("the model gave no field".into()),
    };
    let bytes = stored.memory.bytes(array.address)?;
    let numbers = bytes.as_chunks::<4>().0.iter();
    let numbers = numbers.map(|own| f32::from_le_bytes(*own));
    let [z, y, x] = array.shape[..] else {
        return Err("the field has no three axes".into());
    };
    Ok(Field {
        origin: grid.origin,
        spacing: grid.spacing,
        size: [x, y, z].map(|side| side as usize),
        values: numbers
            .map(|own| if occupied { 0.5 - own } else { own })
            .collect(),
    })
}

/// At most `count` of some places, evenly spread among them.
fn some(places: &[Vector], count: usize) -> Vec<Vector> {
    let step = places.len().div_ceil(count).max(1);
    places.iter().step_by(step).copied().collect()
}

fn middle(places: &[Vector]) -> Vector {
    let sum = places.iter().fold([0.0; 3], |sum, own| add(&sum, own));
    scale(&sum, 1.0 / places.len().max(1) as f64)
}

fn nearest(place: &Vector, others: &[Vector]) -> (usize, f64) {
    let far = |other: &Vector| {
        let apart = subtract(place, other);
        dot(&apart, &apart)
    };
    let distances = others.iter().map(far).enumerate();
    let (at, square) = distances
        .min_by(|one, two| one.1.total_cmp(&two.1))
        .unwrap_or((0, f64::INFINITY));
    (at, square.sqrt())
}

/// The rotation, scale, and shift that bring some places closest to others, pair by pair (Horn's method).
fn fit(pairs: &[(Vector, Vector)]) -> ([Vector; 3], f64, Vector) {
    let (own, other): (Vec<Vector>, Vec<Vector>) = pairs.iter().copied().unzip();
    let (from, to) = (middle(&own), middle(&other));
    let mut sums = [[0.0; 3]; 3];
    let (mut size, mut reach) = (0.0, 0.0);
    for (own, other) in pairs {
        let (own, other) = (subtract(own, &from), subtract(other, &to));
        size += dot(&own, &own);
        reach += dot(&other, &other);
        for (row, part) in sums.iter_mut().zip(own) {
            for (sum, other) in row.iter_mut().zip(other) {
                *sum += part * other;
            }
        }
    }
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = sums;
    let matrix = [
        [xx + yy + zz, yz - zy, zx - xz, xy - yx],
        [yz - zy, xx - yy - zz, xy + yx, zx + xz],
        [zx - xz, xy + yx, yy - xx - zz, yz + zy],
        [xy - yx, zx + xz, yz + zy, zz - xx - yy],
    ];
    // The largest eigenvalue belongs to the rotation. The shift makes it the largest by size too.
    let shift = (size * reach).sqrt() * 1.5;
    let mut turn = [1.0, 0.0, 0.0, 0.0];
    for _ in 0..500 {
        let mut next = [0.0; 4];
        for (next, (row, own)) in next.iter_mut().zip(matrix.iter().zip(turn)) {
            *next = row.iter().zip(turn).map(|(a, b)| a * b).sum::<f64>() + shift * own;
        }
        let length = next.iter().map(|part| part * part).sum::<f64>().sqrt();
        turn = next.map(|part| part / length);
    }
    let [w, x, y, z] = turn;
    let rotation = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let factor = (reach / size).sqrt();
    let shift = subtract(&to, &scale(&apply(&rotation, &from), factor));
    (rotation, factor, shift)
}

/// The surface error of `A-031` as a share of the reference's diagonal: the mean distance to the other surface over places of both, after the motion and scale that fit the result best.
fn surface_error(result: &[Vector], reference: &[Vector]) -> f64 {
    let (own, reference) = (some(result, 2500), some(reference, 2500));
    if own.is_empty() {
        return 1.0;
    }
    let spread = |places: &[Vector]| {
        let middle = middle(places);
        let squares = places.iter().map(|own| {
            let apart = subtract(own, &middle);
            dot(&apart, &apart)
        });
        (squares.sum::<f64>() / places.len() as f64).sqrt()
    };
    let factor = spread(&reference) / spread(&own);
    let shift = subtract(&middle(&reference), &scale(&middle(&own), factor));
    let mut moved: Vec<Vector> = own
        .iter()
        .map(|place| add(&scale(place, factor), &shift))
        .collect();
    let error = |moved: &[Vector]| {
        let one = moved.iter().map(|place| nearest(place, &reference).1);
        let two = reference.iter().map(|place| nearest(place, moved).1);
        one.chain(two).sum::<f64>() / (moved.len() + reference.len()) as f64
    };
    let mut best = error(&moved);
    for _ in 0..40 {
        let one = moved
            .iter()
            .map(|place| (*place, reference[nearest(place, &reference).0]));
        let two = reference
            .iter()
            .map(|place| (moved[nearest(place, &moved).0], *place));
        let (rotation, factor, shift) = fit(&one.chain(two).collect::<Vec<_>>());
        for place in &mut moved {
            *place = add(&scale(&apply(&rotation, place), factor), &shift);
        }
        best = best.min(error(&moved));
    }
    let bounds = |axis: usize| {
        let along = reference.iter().map(|place| place[axis]);
        along.clone().fold(f64::NEG_INFINITY, f64::max) - along.fold(f64::INFINITY, f64::min)
    };
    best / norm(&[0, 1, 2].map(bounds))
}

/// The surface of an object as a camera sees it, or in its own frame.
fn reference(solid: Solid, camera: Option<&Camera>) -> Vec<Vector> {
    const STEPS: usize = 128;
    let spacing = 100.0 / (STEPS - 1) as f64;
    let place = |index: usize| index as f64 * spacing - 50.0;
    let values = (0..STEPS.pow(3))
        .map(|at| solid(&[at % STEPS, at / STEPS % STEPS, at / STEPS / STEPS].map(place)) as f32);
    let field = Field {
        origin: [-50.0; 3],
        spacing,
        size: [STEPS; 3],
        values: values.collect(),
    };
    let places = surface(&field);
    match camera {
        Some(camera) => places
            .iter()
            .map(|own| add(&apply(&camera.rotation, own), &camera.translation))
            .collect(),
        None => places,
    }
}

/// The bytes that a component states that it holds at most: the plan of the stage for its photographs, and for a network beside it the largest of its graphs.
fn estimate(fixture: &Fixture, weights: &[String]) -> Result<u64, Failure> {
    let views = match fixture {
        Fixture::Photo { .. } => 1,
        Fixture::Lights { lights, .. } => *lights,
        Fixture::Round { views, .. } => *views,
    };
    let mut largest = 0;
    for weight in weights {
        let (_, path) = weight.split_once('=').ok_or("a weight has no file")?;
        for graph in graphs(&std::fs::read(path)?)? {
            largest = largest.max(graph.peak(TILE));
        }
    }
    let pixels = (SIZE[0] * SIZE[1]) as u64;
    Ok(planned(MemoryTier::Balanced, views, pixels) + largest)
}

fn main() -> Result<(), Failure> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [component, fixture, weights @ ..] = arguments.as_slice() else {
        return Err("usage: phase1_component COMPONENT FIXTURE [WEIGHT=FILE]...".into());
    };
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let limits = Limits::parse(&std::fs::read_to_string(format!(
        "{root}/configs/limits.json"
    ))?)
    .map_err(|error| format!("{error:?}"))?;
    let limits = ReconLimits::read(&limits)?;
    let workers = std::thread::available_parallelism()?.get().min(32) as u32;
    let backend = CpuBackend::new().with_workers(workers, StealOrder::Even);
    let engine = TestEngine::new(&[Rc::new(backend)], TILE, None);
    let runtime: Rc<dyn InferenceRuntime> =
        Rc::new(GraphRuntime::new(engine, Rc::new(StoredModels)));
    let (error, peak) = match &fixture {
        Fixture::Photo {
            object: name,
            turn,
            height,
            clutter,
            clicks,
        } => {
            let (solid, camera) = (object(name)?, towards(*turn, *height));
            let pixels = colours(solid, &camera, *clutter);
            let shown = mask(solid, &camera, SIZE);
            let stored = Stored::new(
                SIZE,
                std::slice::from_ref(&pixels),
                std::slice::from_ref(&shown),
                Some(FOCAL),
            )?;
            for weight in weights {
                let (name, path) = weight.split_once('=').ok_or("a weight has no file")?;
                stored.memory.give_weight(name, &std::fs::read(path)?);
            }
            let model: Option<Box<dyn ReconstructionModel>> = match component.as_str() {
                "silhouette-inflation" => Some(Box::new(InflationModel)),
                "triposr" => Some(Box::new(TripoModel::new(Rc::clone(&runtime)))),
                _ => None,
            };
            if let Some(model) = model {
                let (output, peak) = most(|| stored.reconstruct(model.as_ref()));
                let output = output?.map_err(|error| error.to_string())?;
                let own = surface(&field(&stored, &output)?);
                (surface_error(&own, &reference(solid, Some(&camera))), peak)
            } else {
                let runtime = Rc::clone(&runtime);
                let segmenter: Box<dyn Segmenter> = match component.as_str() {
                    "graph-cut-segmenter" => Box::new(GraphCutSegmenter),
                    "ormbg" => Box::new(MaskingModel::ormbg(runtime)),
                    "birefnet-lite" => Box::new(MaskingModel::birefnet_lite(runtime)),
                    name if name.starts_with("sam2.1-tiny-") => Box::new(ClickModel::new(runtime)),
                    name => return Err(format!("no component is called {name}").into()),
                };
                let raw = stored.memory.load(stored.views.images[0])?;
                let image = SegmenterImage {
                    image: stored.views.images[0],
                    pixels: ArrayRef {
                        address: stored.memory.put(&pixels)?,
                        element: ElementType::U8,
                        shape: vec![SIZE[1] as u64, SIZE[0] as u64, 3],
                    },
                };
                let RawInput { image: own, .. } = raw;
                let clicks: Vec<Click> = clicked(&shown, clicks)
                    .into_iter()
                    .map(|(position, foreground)| Click {
                        point: ImagePoint {
                            image: own,
                            position,
                        },
                        foreground,
                    })
                    .collect();
                let (found, peak) =
                    most(|| finish(segmenter.segment(&stored.memory, &image, &clicks)));
                let found = stored
                    .memory
                    .load(found?.map_err(|error| error.to_string())?)?;
                let coverage = stored.memory.bytes(found.coverage.address)?;
                let found = Mask {
                    width: SIZE[0],
                    height: SIZE[1],
                    inside: coverage.iter().map(|own| *own >= 128).collect(),
                };
                (1.0 - overlap(&found, &shown), peak)
            }
        }
        Fixture::Lights { form, lights } => {
            if component != "photometric-stereo" {
                return Err(format!("no component is called {component}").into());
            }
            let form = match form.as_str() {
                "raised" => Form::Raised,
                "sunk" => Form::Sunk,
                form => return Err(format!("no relief is called {form}").into()),
            };
            let (offer, peak) = most(|| offered(form, *lights, &limits.relief));
            let truth = normals(form);
            // The user picks the shape that looks right among those offered.
            let errors = offer?.shapes.into_iter().map(|shape| {
                let own = shape.normals.as_chunks::<3>().0.iter();
                let far = own.zip(&truth).map(|(own, truth)| {
                    let own = unit(&own.map(f64::from));
                    dot(&own, truth).clamp(-1.0, 1.0).acos().to_degrees()
                });
                far.sum::<f64>() / truth.len() as f64
            });
            (errors.fold(180.0, f64::min), peak)
        }
        Fixture::Round {
            object: name,
            views,
            step,
            size,
        } => {
            if component != "websfm" {
                return Err(format!("no component is called {component}").into());
            }
            let solid = object(name)?;
            let _ = size;
            let cameras: Vec<Camera> = around(*views, *step, 30.0, DISTANCE, FOCAL, SIZE);
            let photos: Vec<_> = cameras
                .iter()
                .map(|camera| colours(solid, camera, 0.0))
                .collect();
            let masks: Vec<_> = cameras
                .iter()
                .map(|camera| mask(solid, camera, SIZE))
                .collect();
            let stored = Stored::new(SIZE, &photos, &masks, Some(FOCAL))?;
            let model = MeasuredModel {
                limits,
                host: Bench::new(),
                kept: Default::default(),
            };
            let (output, peak) = most(|| stored.reconstruct(&model));
            match output? {
                Ok(output) => {
                    let own = surface(&field(&stored, &output)?);
                    (surface_error(&own, &reference(solid, None)), peak)
                }
                // A route that finds no shape misses all of the object, which is an error of its whole size.
                Err(StageError::Diagnosed(diagnostic)) => {
                    eprintln!("{}", diagnostic.reason);
                    (1.0, peak)
                }
                Err(error) => return Err(error.to_string().into()),
            }
        }
    };
    let estimate = estimate(&fixture, weights)?;
    println!("{{\"error\": {error}, \"peak\": {peak}, \"estimate\": {estimate}}}");
    Ok(())
}
