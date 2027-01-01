//! Renders the sets of photographs that the parity suite gives to the applications: `parity_photographs FOLDER` writes a folder for each set, or with `baseline` as a second argument one for each baseline job of `configs/benchmark.json`, and `sets.json`, which holds for each set its files, the sides of the object that they show, and the outline in each of the region that is to have exact faces, as shares of the width and height.

use std::path::Path;
use std::process::ExitCode;

use fiducial::Family;
use measured_recon::camera::Camera;
use measured_recon::linear::{Vector, add, cross, scale};
use recon_testkit::files::{abreast, focal, png};
use recon_testkit::scene::{Solid, around, block, looking, paint, ray};
use recon_testkit::weight_free::{Form, apart, stack};
use serde_json::json;

/// The size of each photograph.
const SIZE: [usize; 2] = [320, 240];
/// That of a photograph of a baseline job, which has 12 megapixels.
const LARGE: [usize; 2] = [4000, 3000];
/// The side of a square photograph with as many.
const LARGE_SIDE: usize = 3464;
/// The focal length in 35 mm film of a camera beside the object.
const FILM: u16 = 60;
/// That of a camera so far away that it sees an object as a drawing shows it.
const FAR_FILM: u16 = 900;
/// How far away that camera stands.
const FAR: f64 = 2400.0;
/// Half the sides of the plate.
const PLATE: Vector = [30.0, 20.0, 10.0];

fn plate(point: &Vector) -> f64 {
    let past: Vector = std::array::from_fn(|axis| point[axis].abs() - PLATE[axis]);
    let outside = past.map(|part| part.max(0.0).powi(2)).iter().sum::<f64>();
    outside.sqrt() + past[0].max(past[1]).max(past[2]).min(0.0)
}

/// The height halfway between the bottom of the plate and the top of the ball, at which a camera beside [`topped`] looks so that no photograph cuts it off.
const TOPPED_MIDDLE: f64 = (38.0 - PLATE[2]) / 2.0;

/// The plate with a ball in its top.
fn topped(point: &Vector) -> f64 {
    let away = [point[0], point[1], point[2] - 22.0];
    let ball = away.map(|part| part * part).iter().sum::<f64>().sqrt() - 16.0;
    plate(point).min(ball)
}

/// How far along a ray a solid begins.
fn hit(solid: Solid, from: &Vector, along: &Vector) -> Option<f64> {
    let mut far = 0.0;
    while far < 2.0 * FAR {
        let near = solid(&add(from, &scale(along, far)));
        if near < 1e-4 {
            return Some(far);
        }
        far += near;
    }
    None
}

/// Paint of one brightness, on which nothing can be recognised.
fn plain(_: &Vector) -> f64 {
    0.7
}

/// A plate that stands where no photograph of the block expects it.
fn stranger(point: &Vector) -> f64 {
    let turned = [point[2], point[0], point[1]];
    plate(&turned)
}

/// Paint that nothing on the block resembles.
fn striped(at: &Vector) -> f64 {
    0.5 + 0.5 * (at[0] * 0.9).sin() * (at[1] * 1.7).cos() * (at[2] * 1.3 + 0.7).sin()
}

fn photograph(
    solid: Solid,
    paint: fn(&Vector) -> f64,
    camera: &Camera,
    film: u16,
    size: [usize; 2],
) -> Result<Vec<u8>, String> {
    let from = camera.position();
    let pixel = |at: usize| {
        let place = [(at % size[0]) as f64 + 0.5, (at / size[0]) as f64 + 0.5];
        let along = ray(camera, place);
        // The background is black, and no paint is.
        hit(solid, &from, &along).map_or(0, |far| {
            64 + (paint(&add(&from, &scale(&along, far))) * 190.0) as u8
        })
    };
    let pixels: Vec<u8> = (0..size[0] * size[1])
        .flat_map(|at| [pixel(at); 3])
        .collect();
    png(&pixels, size, Some(film)).map_err(|error| error.to_string())
}

/// Photographs of the block, each `step` degrees after the last.
fn walk(
    paint: fn(&Vector) -> f64,
    count: usize,
    step: f64,
    size: [usize; 2],
) -> Result<Vec<Vec<u8>>, String> {
    let cameras = around(count, step, 28.0, 210.0, focal(FILM, size), size);
    abreast(&cameras, |camera| {
        photograph(block, paint, camera, FILM, size)
    })
}

/// A light by its turn around the camera's axis and its height over the relief in degrees, with its strength.
type Light = (f64, f64, f64);

/// The part of each side of a relief's photograph that lies outside the relief.
const MARGIN: f64 = 0.125;

/// The photographs of a relief, one under each light, with the relief on black. The relief keeps off black, by which it is told from what lies outside it.
fn lit(form: Form, lights: &[Light], side: Option<usize>) -> Result<Vec<Vec<u8>>, String> {
    let stack = stack(form, lights);
    let own = [stack.width, stack.height];
    let whole = side.unwrap_or_else(|| (own[0] as f64 / (1.0 - 2.0 * MARGIN)).round() as usize);
    let margin = (whole as f64 * MARGIN).round() as usize;
    let inner = whole - 2 * margin;
    abreast(&stack.photos, |photo| {
        let shown = if inner == own[0] && inner == own[1] {
            photo.clone()
        } else {
            enlarged(photo, own, inner)
        };
        let grey = shown.iter().map(|value| {
            // The brightness is linear, and a file holds it as a screen shows it.
            let shown = if *value <= 0.003_130_8 {
                12.92 * value
            } else {
                1.055 * value.powf(1.0 / 2.4) - 0.055
            };
            (shown * 255.0).round().clamp(1.0, 255.0) as u8
        });
        let grey: Vec<u8> = grey.collect();
        let mut canvas = vec![0_u8; whole * whole];
        for (row, line) in grey.chunks(inner).enumerate() {
            let from = (margin + row) * whole + margin;
            canvas[from..from + inner].copy_from_slice(line);
        }
        let pixels: Vec<u8> = canvas.into_iter().flat_map(|grey| [grey; 3]).collect();
        png(&pixels, [whole; 2], None).map_err(|error| error.to_string())
    })
}

/// A photograph with this many pixels along each side, which lie between those of the one given.
fn enlarged(photo: &[f32], [width, height]: [usize; 2], side: usize) -> Vec<f32> {
    // The two pixels beside a place, and how far it lies from the first towards the second.
    let beside = |at: usize, count: usize| {
        let last = count - 1;
        let place = (at as f64 + 0.5) * count as f64 / side as f64 - 0.5;
        let place = place.clamp(0.0, last as f64);
        let first = place.floor() as usize;
        (first, (first + 1).min(last), (place - place.floor()) as f32)
    };
    let columns: Vec<_> = (0..side).map(|x| beside(x, width)).collect();
    let mut pixels = Vec::with_capacity(side * side);
    for y in 0..side {
        let (upper, lower, down) = beside(y, height);
        for &(left, right, along) in &columns {
            let row = |row: usize| {
                let [from, to] = [left, right].map(|column| photo[row * width + column]);
                from + (to - from) * along
            };
            pixels.push(row(upper) + (row(lower) - row(upper)) * down);
        }
    }
    pixels
}

/// Lights far apart, with these strengths.
fn lights(strengths: &[f64]) -> Vec<Light> {
    let mut lights = apart(strengths.len());
    for (light, strength) in lights.iter_mut().zip(strengths) {
        light.2 = *strength;
    }
    lights
}

/// The size of a photograph of printed markers.
const SHEET: [usize; 2] = [1000; 2];
/// How many places of each pixel are looked at along each axis.
const SAMPLES: usize = 3;

/// A printed marker by the middle and the side of its black square in pixels.
struct Printed {
    family: Family,
    middle: [f64; 2],
    side: f64,
    /// How many teeth its paper has along its upper edge.
    teeth: usize,
}

/// A photograph of white sheets with a marker each on a grey wall. `black` is the brightness of the ink. Without a camera it sees them squarely.
fn sheets(
    printed: &[Printed],
    black: f64,
    film: Option<u16>,
    camera: Option<&Camera>,
    size: [usize; 2],
) -> Result<Vec<u8>, String> {
    /// That of the paper.
    const WHITE: f64 = 230.0;
    /// The markers' identifier, which both families have.
    const IDENTIFIER: u32 = 7;
    /// How far the paper reaches past the black square, in cells of the marker.
    const MARGIN: f64 = 2.0;
    let mut drawn = Vec::with_capacity(printed.len());
    for marker in printed {
        let cells = marker.family.cells(IDENTIFIER);
        drawn.push((marker, cells.ok_or("the family lacks the marker")?));
    }
    let wall = (black + WHITE) / 2.0;
    // The wall is the plane of the first two axes, with the middle of the sheets at the origin.
    let half = size.map(|side| side as f64 / 2.0);
    let seen = |place: [f64; 2]| {
        let Some(camera) = camera else {
            return place;
        };
        let (from, along) = (camera.position(), ray(camera, place));
        let far = -from[2] / along[2];
        let [x, y, _] = add(&from, &scale(&along, far));
        [x + half[0], half[1] - y]
    };
    let brightness = |place: [f64; 2]| {
        for (marker, cells) in &drawn {
            let count = cells.len() as f64;
            let [u, v] = [0, 1]
                .map(|axis| ((place[axis] - marker.middle[axis]) / marker.side + 0.5) * count);
            // Each tooth is as wide as each of the gaps between and beside them.
            let width = (count + 2.0 * MARGIN) / (2 * marker.teeth + 1) as f64;
            let place = ((u + MARGIN) / width).floor().max(0.0) as usize;
            // The far edge belongs to the last gap.
            let tooth = place.min(2 * marker.teeth) % 2 == 1;
            let top = if tooth { 2.0 * MARGIN } else { MARGIN };
            if (-MARGIN..=count + MARGIN).contains(&u) && (-top..=count + MARGIN).contains(&v) {
                let row = cells.get(v.floor() as usize).filter(|_| v >= 0.0);
                let cell = row.and_then(|row| row.get(u.floor() as usize).filter(|_| u >= 0.0));
                return if cell == Some(&false) { black } else { WHITE };
            }
        }
        wall
    };
    let mut pixels = Vec::with_capacity(size[0] * size[1] * 3);
    for at in 0..size[0] * size[1] {
        let sum: f64 = (0..SAMPLES * SAMPLES)
            .map(|sample| {
                let part = |index: usize| (index as f64 + 0.5) / SAMPLES as f64;
                brightness(seen([
                    (at % size[0]) as f64 + part(sample % SAMPLES),
                    (at / size[0]) as f64 + part(sample / SAMPLES),
                ]))
            })
            .sum();
        pixels.extend([(sum / (SAMPLES * SAMPLES) as f64).round() as u8; 3]);
    }
    png(&pixels, size, film).map_err(|error| error.to_string())
}

/// The names of the sides as the applications read them, with the axis towards the camera and the one that points up.
const SIDES: [(&str, Vector, Vector); 5] = [
    ("front", [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ("above", [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ("right", [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ("back", [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ("left", [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
];

fn along(towards: Vector, up: Vector, size: [usize; 2]) -> Camera {
    let (down, ahead) = (up.map(|part| -part), towards.map(|part| -part));
    Camera {
        rotation: [cross(&down, &ahead), down, ahead],
        translation: [0.0, 0.0, FAR],
        focal: focal(FAR_FILM, size),
        centre: size.map(|side| side as f64 / 2.0),
    }
}

/// The outline of the plate in a photograph from one of its sides.
fn outline(camera: &Camera, size: [usize; 2]) -> Vec<[f64; 2]> {
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for corner in 0..8 {
        let place: Vector = std::array::from_fn(|axis| {
            if corner >> axis & 1 == 0 {
                -PLATE[axis]
            } else {
                PLATE[axis]
            }
        });
        // The camera stands far before every corner.
        let Some(shown) = camera.project(&place) else {
            continue;
        };
        for axis in 0..2 {
            let share = shown[axis] / size[axis] as f64;
            low[axis] = low[axis].min(share);
            high[axis] = high[axis].max(share);
        }
    }
    vec![low, [high[0], low[1]], high, [low[0], high[1]]]
}

/// Photographs of a solid, the sides that they show, and the outline of the plate in each.
type Sided = (Vec<Vec<u8>>, Vec<&'static str>, Vec<Vec<[f64; 2]>>);

/// Photographs from these sides by cameras that look at this height, which only a side with the third axis upwards can be above zero.
fn sided(solid: Solid, wanted: &[&str], middle: f64, size: [usize; 2]) -> Result<Sided, String> {
    let sides: Vec<_> = SIDES
        .into_iter()
        .filter(|(name, ..)| wanted.contains(name))
        .collect();
    let cameras: Vec<Camera> = sides
        .iter()
        .map(|(_, towards, up)| {
            let mut camera = along(*towards, *up, size);
            // The second row of the rotation is the direction downwards in the picture.
            camera.translation[1] = -camera.rotation[1][2] * middle;
            camera
        })
        .collect();
    let files = abreast(&cameras, |camera| {
        photograph(solid, paint, camera, FAR_FILM, size)
    })?;
    let names = sides.iter().map(|(name, ..)| *name).collect();
    let outlines = cameras.iter().map(|camera| outline(camera, size));
    Ok((files, names, outlines.collect()))
}

/// The photographs of a set, the sides that they show, and the outlines of its regions.
type Write<'a> = dyn FnMut(&str, Sided) -> Result<(), String> + 'a;

/// Photographs of which nothing is told.
fn bare(files: Vec<Vec<u8>>) -> Sided {
    (files, Vec::new(), Vec::new())
}

/// The sets of small photographs.
fn small(write: &mut Write<'_>) -> Result<(), String> {
    // Too close together to be carved, wide enough for that, and as many as the measured route takes.
    let few = walk(paint, 3, 13.0, SIZE)?;
    write("few", bare(few.clone()))?;
    write("wide", bare(walk(paint, 11, 15.0, SIZE)?))?;
    write("dense", bare(walk(paint, 30, 6.0, SIZE)?))?;
    // As many, which all look from almost the same place, and as many on which nothing can be recognised.
    write("narrow", bare(walk(paint, 30, 1.0, SIZE)?))?;
    write("plain", bare(walk(plain, 30, 6.0, SIZE)?))?;
    // One more photograph, which shows another object.
    let eye = around(1, 0.0, 28.0, 210.0, focal(FILM, SIZE), SIZE);
    let mut stray = few;
    for camera in &eye {
        stray.push(photograph(stranger, striped, camera, FILM, SIZE)?);
    }
    write("stray", bare(stray))?;
    let ring: Vec<Light> = (0..4)
        .map(|at| (f64::from(at) * 90.0 + 20.0, 50.0 + f64::from(at % 2), 1.0))
        .collect();
    let unequal = lights(&[1.0, 0.55, 0.8, 1.15, 0.65, 1.1, 0.5, 0.9]);
    let equal = lights(&[1.0; 4]);
    write("relief", bare(lit(Form::Raised, &equal, None)?))?;
    // No shape fits the first, and too many fit the second.
    write("unequal", bare(lit(Form::Raised, &unequal, None)?))?;
    write("ring", bare(lit(Form::Raised, &ring, None)?))?;
    write("flat", bare(lit(Form::Flat, &equal, None)?))?;
    write("one-way", bare(lit(Form::OneWay, &equal, None)?))?;
    let one = |family: Family, middle: [f64; 2], side: f64| Printed {
        family,
        middle,
        side,
        teeth: 0,
    };
    let lens = Some(31);
    let ink = 25.0;
    let square = [one(Family::Aruco6x6, [500.0; 2], 250.0)];
    write(
        "square",
        bare(vec![sheets(&square, ink, lens, None, SHEET)?]),
    )?;
    // Its file does not state the lens, which one view from the front cannot show.
    write(
        "frontal",
        bare(vec![sheets(&square, ink, None, None, SHEET)?]),
    )?;
    write(
        "faint",
        bare(vec![sheets(&square, 150.0, lens, None, SHEET)?]),
    )?;
    // Two markers that are said to have the same size, and have not, which only photographs from two sides show.
    let two = [
        one(Family::Aruco6x6, [300.0; 2], 250.0),
        one(Family::Tag36h11, [720.0; 2], 200.0),
    ];
    let slanted = [-600.0, 600.0].map(|side| {
        let film = focal(31, SHEET);
        looking([side, -500.0, 700.0], [0.0; 3], film, SHEET)
    });
    let views = slanted.map(|camera| sheets(&two, ink, lens, Some(&camera), SHEET));
    write(
        "conflict",
        bare(views.into_iter().collect::<Result<_, _>>()?),
    )?;
    let (files, names, _) = sided(plate, &["front", "above", "right", "back"], 0.0, SIZE)?;
    write("sides", (files, names, Vec::new()))?;
    // From above the ball hides the middle of the plate, whose outline there would mark the ball, too.
    let round = ["front", "right", "back", "left"];
    write("topped", sided(topped, &round, TOPPED_MIDDLE, SIZE)?)
}

/// The photographs of the baseline jobs.
fn baseline(write: &mut Write<'_>) -> Result<(), String> {
    write("single", bare(walk(paint, 1, 0.0, LARGE)?))?;
    write("small-set", bare(walk(paint, 8, 15.0, LARGE)?))?;
    write("dense", bare(walk(paint, 30, 6.0, LARGE)?))?;
    let relief = lit(Form::Raised, &lights(&[1.0; 4]), Some(LARGE_SIDE))?;
    write("relief", bare(relief))?;
    // The outline of its paper has a corner for each blend of a part with 20 features.
    let toothed = Printed {
        family: Family::Aruco6x6,
        middle: LARGE.map(|side| side as f64 / 2.0),
        side: 1200.0,
        teeth: 4,
    };
    write(
        "toothed",
        bare(vec![sheets(&[toothed], 25.0, Some(31), None, LARGE)?]),
    )?;
    let (files, names, _) = sided(plate, &["front", "above", "right", "back"], 0.0, LARGE)?;
    write("sides", (files, names, Vec::new()))?;
    write("face", sided(topped, &["front"], TOPPED_MIDDLE, LARGE)?)?;
    let round = ["front", "right", "back", "left"];
    write("topped", sided(topped, &round, TOPPED_MIDDLE, LARGE)?)
}

fn run(folder: &Path, sets: impl Fn(&mut Write<'_>) -> Result<(), String>) -> Result<(), String> {
    let mut listed = serde_json::Map::new();
    sets(&mut |name, (files, sides, regions)| {
        let own = folder.join(name);
        std::fs::create_dir_all(&own).map_err(|error| error.to_string())?;
        let mut names = Vec::new();
        for (at, file) in files.iter().enumerate() {
            let file_name = format!("{name}-{at:02}.png");
            std::fs::write(own.join(&file_name), file).map_err(|error| error.to_string())?;
            names.push(format!("{name}/{file_name}"));
        }
        listed.insert(
            name.to_owned(),
            json!({"files": names, "sides": sides, "regions": regions}),
        );
        Ok(())
    })?;
    let text = serde_json::to_string_pretty(&listed).map_err(|error| error.to_string())?;
    std::fs::write(folder.join("sets.json"), text).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let done = match arguments.as_slice() {
        [folder] => run(Path::new(folder), small),
        [folder, which] if which == "baseline" => run(Path::new(folder), baseline),
        _ => Err("usage: parity_photographs FOLDER [baseline]".to_owned()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
