//! Renders the photographs of the benchmark multi-view job (`configs/benchmark.json`): `benchmark_photographs FOLDER COUNT MEGAPIXELS` walks around a painted block, from low and high places by turns that differ little, so that neighbours share most of what they show. The same arguments give the same files.

use std::path::Path;
use std::process::ExitCode;

use measured_recon::camera::Camera;
use measured_recon::linear::{add, scale};
use recon_testkit::files::{focal, png};
use recon_testkit::scene::{around, block, hit, paint, ray};

/// The focal length in 35 mm film that every file states.
const FILM: u16 = 35;
/// How far the camera stands from the block, whose diagonal is about 100.
const DISTANCE: f64 = 190.0;

fn photograph(camera: &Camera, size: [usize; 2]) -> Result<Vec<u8>, String> {
    let from = camera.position();
    let pixel = |at: usize| {
        let place = [(at % size[0]) as f64 + 0.5, (at / size[0]) as f64 + 0.5];
        let along = ray(camera, place);
        // The background is black, and no paint is.
        hit(block, &from, &along).map_or(0, |far| {
            64 + (paint(&add(&from, &scale(&along, far))) * 190.0) as u8
        })
    };
    let pixels: Vec<u8> = (0..size[0] * size[1])
        .flat_map(|at| [pixel(at); 3])
        .collect();
    png(&pixels, size, Some(FILM)).map_err(|error| error.to_string())
}

fn run(folder: &Path, count: usize, megapixels: f64) -> Result<(), String> {
    // Four units wide and three high.
    let unit = (megapixels * 1e6 / 12.0).sqrt().round() as usize;
    let size = [4 * unit, 3 * unit];
    let circle = |height| {
        let step = 360.0 / count as f64;
        around(count, step, height, DISTANCE, focal(FILM, size), size)
    };
    let cameras: Vec<Camera> = circle(25.0)
        .into_iter()
        .zip(circle(33.0))
        .enumerate()
        .map(|(at, (low, high))| if at % 2 == 0 { low } else { high })
        .collect();
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let share = &|worker: usize| {
        for (at, camera) in cameras.iter().enumerate().skip(worker).step_by(workers) {
            let file = folder.join(format!("view-{at:02}.png"));
            std::fs::write(file, photograph(camera, size)?).map_err(|error| error.to_string())?;
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        let started: Vec<_> = (0..workers)
            .map(|worker| scope.spawn(move || share(worker)))
            .collect();
        started.into_iter().try_for_each(|worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err("a photograph was not rendered".to_owned()))
        })
    })
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let done = match arguments.as_slice() {
        [folder, count, megapixels] => match (count.parse(), megapixels.parse()) {
            (Ok(count), Ok(megapixels)) => run(Path::new(folder), count, megapixels),
            _ => Err("COUNT and MEGAPIXELS are numbers".to_owned()),
        },
        _ => Err("usage: benchmark_photographs FOLDER COUNT MEGAPIXELS".to_owned()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
