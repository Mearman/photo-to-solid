//! Renders the sets of photographs that the parity suite gives to the applications: `parity_photographs FOLDER` writes a folder for each set, and `sets.json`, which holds for each set its files, the sides of the object that they show, and the outline in each of the region that is to have exact faces, as shares of the width and height.

use std::path::Path;
use std::process::ExitCode;

use fiducial::Family;
use measured_recon::camera::Camera;
use measured_recon::linear::{Vector, add, cross, scale};
use recon_testkit::files::{focal, png};
use recon_testkit::scene::{Solid, around, block, looking, paint, ray};
use recon_testkit::weight_free::{Form, apart, stack};
use serde_json::json;

/// The size of each photograph.
const SIZE: [usize; 2] = [320, 240];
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
) -> Result<Vec<u8>, String> {
    let from = camera.position();
    let pixel = |at: usize| {
        let place = [(at % SIZE[0]) as f64 + 0.5, (at / SIZE[0]) as f64 + 0.5];
        let along = ray(camera, place);
        // The background is black, and no paint is.
        hit(solid, &from, &along).map_or(0, |far| {
            64 + (paint(&add(&from, &scale(&along, far))) * 190.0) as u8
        })
    };
    let pixels: Vec<u8> = (0..SIZE[0] * SIZE[1])
        .flat_map(|at| [pixel(at); 3])
        .collect();
    png(&pixels, SIZE, Some(film)).map_err(|error| error.to_string())
}

/// Photographs of the block, each `step` degrees after the last.
fn walk(paint: fn(&Vector) -> f64, count: usize, step: f64) -> Result<Vec<Vec<u8>>, String> {
    let cameras = around(count, step, 28.0, 210.0, focal(FILM, SIZE), SIZE);
    let photographs = cameras
        .iter()
        .map(|camera| photograph(block, paint, camera, FILM));
    photographs.collect()
}

/// A light by its turn around the camera's axis and its height over the relief in degrees, with its strength.
type Light = (f64, f64, f64);

/// The photographs of a relief, one under each light. Black is kept for what lies outside a relief.
fn lit(form: Form, lights: &[Light]) -> Result<Vec<Vec<u8>>, String> {
    let stack = stack(form, lights);
    let files = stack.photos.iter().map(|photo| {
        let grey = photo.iter().map(|value| {
            // The brightness is linear, and a file holds it as a screen shows it.
            let shown = if *value <= 0.003_130_8 {
                12.92 * value
            } else {
                1.055 * value.powf(1.0 / 2.4) - 0.055
            };
            (shown * 255.0).round().clamp(1.0, 255.0) as u8
        });
        let pixels: Vec<u8> = grey.flat_map(|grey| [grey; 3]).collect();
        png(&pixels, [stack.width, stack.height], None).map_err(|error| error.to_string())
    });
    files.collect()
}

/// Lights far apart, with these strengths.
fn lights(strengths: &[f64]) -> Vec<Light> {
    let mut lights = apart(strengths.len());
    for (light, strength) in lights.iter_mut().zip(strengths) {
        light.2 = *strength;
    }
    lights
}

/// The width and height of a photograph of printed markers.
const SHEET: usize = 1000;
/// How many places of each pixel are looked at along each axis.
const SAMPLES: usize = 3;

/// A printed marker by the middle and the side of its black square in pixels.
struct Printed {
    family: Family,
    middle: [f64; 2],
    side: f64,
}

/// A photograph of white sheets with a marker each on a grey wall. `black` is the brightness of the ink. Without a camera it sees them squarely.
fn sheets(
    printed: &[Printed],
    black: f64,
    film: Option<u16>,
    camera: Option<&Camera>,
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
    let half = SHEET as f64 / 2.0;
    let seen = |place: [f64; 2]| {
        let Some(camera) = camera else {
            return place;
        };
        let (from, along) = (camera.position(), ray(camera, place));
        let far = -from[2] / along[2];
        let [x, y, _] = add(&from, &scale(&along, far));
        [x + half, half - y]
    };
    let brightness = |place: [f64; 2]| {
        for (marker, cells) in &drawn {
            let count = cells.len() as f64;
            let [u, v] = [0, 1]
                .map(|axis| ((place[axis] - marker.middle[axis]) / marker.side + 0.5) * count);
            if [u, v]
                .iter()
                .all(|at| (-MARGIN..=count + MARGIN).contains(at))
            {
                let row = cells.get(v.floor() as usize).filter(|_| v >= 0.0);
                let cell = row.and_then(|row| row.get(u.floor() as usize).filter(|_| u >= 0.0));
                return if cell == Some(&false) { black } else { WHITE };
            }
        }
        wall
    };
    let mut pixels = Vec::with_capacity(SHEET * SHEET * 3);
    for at in 0..SHEET * SHEET {
        let sum: f64 = (0..SAMPLES * SAMPLES)
            .map(|sample| {
                let part = |index: usize| (index as f64 + 0.5) / SAMPLES as f64;
                brightness(seen([
                    (at % SHEET) as f64 + part(sample % SAMPLES),
                    (at / SHEET) as f64 + part(sample / SAMPLES),
                ]))
            })
            .sum();
        pixels.extend([(sum / (SAMPLES * SAMPLES) as f64).round() as u8; 3]);
    }
    png(&pixels, [SHEET; 2], film).map_err(|error| error.to_string())
}

/// The names of the sides as the applications read them, with the axis towards the camera and the one that points up.
const SIDES: [(&str, Vector, Vector); 4] = [
    ("front", [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ("above", [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ("right", [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ("back", [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
];

fn along(towards: Vector, up: Vector) -> Camera {
    let (down, ahead) = (up.map(|part| -part), towards.map(|part| -part));
    Camera {
        rotation: [cross(&down, &ahead), down, ahead],
        translation: [0.0, 0.0, FAR],
        focal: focal(FAR_FILM, SIZE),
        centre: SIZE.map(|side| side as f64 / 2.0),
    }
}

/// The outline of the plate in a photograph from one of its sides.
fn outline(camera: &Camera) -> Vec<[f64; 2]> {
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
            let share = shown[axis] / SIZE[axis] as f64;
            low[axis] = low[axis].min(share);
            high[axis] = high[axis].max(share);
        }
    }
    vec![low, [high[0], low[1]], high, [low[0], high[1]]]
}

/// Photographs of a solid, the sides that they show, and the outline of the plate in each.
type Sided = (Vec<Vec<u8>>, Vec<&'static str>, Vec<Vec<[f64; 2]>>);

fn sided(solid: Solid, sides: &[(&'static str, Vector, Vector)]) -> Result<Sided, String> {
    let cameras: Vec<Camera> = sides
        .iter()
        .map(|(_, towards, up)| along(*towards, *up))
        .collect();
    let files = cameras
        .iter()
        .map(|camera| photograph(solid, paint, camera, FAR_FILM))
        .collect::<Result<_, _>>()?;
    let names = sides.iter().map(|(name, ..)| *name).collect();
    Ok((files, names, cameras.iter().map(outline).collect()))
}

fn run(folder: &Path) -> Result<(), String> {
    let mut sets = serde_json::Map::new();
    let mut write = |name: &str, files: Vec<Vec<u8>>, sides: Vec<&str>, regions| {
        let own = folder.join(name);
        std::fs::create_dir_all(&own).map_err(|error| error.to_string())?;
        let mut names = Vec::new();
        for (at, file) in files.iter().enumerate() {
            let file_name = format!("{name}-{at:02}.png");
            std::fs::write(own.join(&file_name), file).map_err(|error| error.to_string())?;
            names.push(format!("{name}/{file_name}"));
        }
        let regions: Vec<Vec<[f64; 2]>> = regions;
        sets.insert(
            name.to_owned(),
            json!({"files": names, "sides": sides, "regions": regions}),
        );
        Ok::<(), String>(())
    };
    let mut bare = |name: &str, files: Vec<Vec<u8>>| write(name, files, Vec::new(), Vec::new());
    // Too close together to be carved, wide enough for that, and as many as the measured route takes.
    let few = walk(paint, 3, 13.0)?;
    bare("few", few.clone())?;
    bare("wide", walk(paint, 9, 15.0)?)?;
    bare("dense", walk(paint, 30, 6.0)?)?;
    // As many, which all look from almost the same place, and as many on which nothing can be recognised.
    bare("narrow", walk(paint, 30, 1.0)?)?;
    bare("plain", walk(plain, 30, 6.0)?)?;
    // One more photograph, which shows another object.
    let eye = around(1, 0.0, 28.0, 210.0, focal(FILM, SIZE), SIZE);
    let mut stray = few;
    for camera in &eye {
        stray.push(photograph(stranger, striped, camera, FILM)?);
    }
    bare("stray", stray)?;
    let ring: Vec<Light> = (0..4)
        .map(|at| (f64::from(at) * 90.0 + 20.0, 50.0 + f64::from(at % 2), 1.0))
        .collect();
    let unequal = lights(&[1.0, 0.55, 0.8, 1.15, 0.65, 1.1, 0.5, 0.9]);
    bare("relief", lit(Form::Raised, &lights(&[1.0; 4]))?)?;
    // No shape fits the first, and too many fit the second.
    bare("unequal", lit(Form::Raised, &unequal)?)?;
    bare("ring", lit(Form::Raised, &ring)?)?;
    bare("flat", lit(Form::Flat, &lights(&[1.0; 4]))?)?;
    bare("one-way", lit(Form::OneWay, &lights(&[1.0; 4]))?)?;
    let one = |family: Family, middle: [f64; 2], side: f64| Printed {
        family,
        middle,
        side,
    };
    let lens = Some(31);
    let ink = 25.0;
    let square = [one(Family::Aruco6x6, [500.0; 2], 250.0)];
    bare("square", vec![sheets(&square, ink, lens, None)?])?;
    // Its file does not state the lens, which one view from the front cannot show.
    bare("frontal", vec![sheets(&square, ink, None, None)?])?;
    bare("faint", vec![sheets(&square, 150.0, lens, None)?])?;
    // Two markers that are said to have the same size, and have not, which only photographs from two sides show.
    let two = [
        one(Family::Aruco6x6, [300.0; 2], 250.0),
        one(Family::Tag36h11, [720.0; 2], 200.0),
    ];
    let slanted = [-600.0, 600.0].map(|side| {
        let film = focal(31, [SHEET; 2]);
        looking([side, -500.0, 700.0], [0.0; 3], film, [SHEET; 2])
    });
    let views = slanted.map(|camera| sheets(&two, ink, lens, Some(&camera)));
    bare("conflict", views.into_iter().collect::<Result<_, _>>()?)?;
    let (files, names, _) = sided(plate, &SIDES)?;
    write("sides", files, names, Vec::new())?;
    // From above the ball hides the middle of the plate, whose outline there would mark the ball, too.
    let level: Vec<_> = SIDES
        .into_iter()
        .filter(|(name, ..)| *name != "above")
        .collect();
    let (files, names, outlines) = sided(topped, &level)?;
    write("topped", files, names, outlines)?;
    let text = serde_json::to_string_pretty(&sets).map_err(|error| error.to_string())?;
    std::fs::write(folder.join("sets.json"), text).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let done = match arguments.as_slice() {
        [folder] => run(Path::new(folder)),
        _ => Err("usage: parity_photographs FOLDER".to_owned()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
