//! The application without a user interface: `application-native DATA LIBRARIES OUTPUT MARKER_MM PHOTO...` makes a parametric part of the photographs, whose printed markers have that side and lie level with the face that they show, and writes it. `application-native --benchmark MODE DATA LIBRARIES PHOTO...` runs a job of that mode and prints how long it took and how much of that went into the exchange of artefacts, in nanoseconds (`A-039`, `A-059`). The parity suite and the desktop shell build on the same library.

use std::process::ExitCode;
use std::time::Instant;

use application::request::{Options, Photo, Printer, Times};
use application_native::{Application, Places, helper};
use core_contracts::names::{ExportFormat, JobMode, StageKind};

fn run(arguments: &[String]) -> Result<(), String> {
    let [data, libraries, output, marker, photos @ ..] = arguments else {
        return Err(
            "usage: application-native DATA LIBRARIES OUTPUT MARKER_MM PHOTO...".to_owned(),
        );
    };
    let places = Places {
        data: data.into(),
        libraries: libraries.into(),
        weights: None,
        program: Some(std::env::current_exe().map_err(|error| error.to_string())?),
    };
    let photos = read(photos)?;
    let options = Options {
        mode: Some(JobMode::Parametric),
        route: None,
        format: ExportFormat::ThreeMf,
        extrusion_depth: Some(5.0),
        marker_side: Some(
            marker
                .parse()
                .map_err(|_| format!("{marker} is no length"))?,
        ),
        marker_level: true,
        marks: Vec::new(),
        regions: Vec::new(),
        sides: Vec::new(),
        rectangle: None,
        length: None,
        time_limits: Times::default(),
        printer: Printer::default(),
        component: None,
    };
    let application = Application::open(&places, "command-line")?;
    let status = application.submit(&photos, &options)?;
    println!("{}", status.state);
    if status.state != "completed" {
        let why = status.diagnostic.unwrap_or_default();
        return Err(format!(
            "the job is {} after the stages {:?}: {why}",
            status.state, status.ended
        ));
    }
    application.export_to(output.as_ref())
}

/// Reads the photographs into memory.
fn read(paths: &[String]) -> Result<Vec<Photo>, String> {
    let read = |path: &String| {
        let file = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        Ok(Photo {
            name: path.clone(),
            file,
            frame: None,
        })
    };
    paths.iter().map(read).collect()
}

/// Runs the benchmark job, whose photographs give no scale and so no format in millimetres, and prints what it measured as one JSON object.
fn benchmark(arguments: &[String]) -> Result<(), String> {
    let [mode, data, libraries, photos @ ..] = arguments else {
        return Err(
            "usage: application-native --benchmark MODE DATA LIBRARIES PHOTO...".to_owned(),
        );
    };
    let places = Places {
        data: data.into(),
        libraries: libraries.into(),
        weights: None,
        program: Some(std::env::current_exe().map_err(|error| error.to_string())?),
    };
    let options = Options::read(&format!(
        r#"{{"mode": "{mode}", "route": null, "format": "stl", "depth": null, "markerSide": null, "markerLevel": false}}"#
    ))?;
    let photos = read(photos)?;
    let application = Application::open(&places, "benchmark")?;
    let before = application.exchange();
    let started = Instant::now();
    let status = application.submit(&photos, &options)?;
    let elapsed = started.elapsed().as_nanos();
    let after = application.exchange();
    println!(
        "{{\"ended\": \"{}\", \"elapsed\": {elapsed}, \"digests\": {}, \"storage\": {}}}",
        status.ended.join(" "),
        after.digests - before.digests,
        after.storage - before.storage
    );
    // Without a scale a job ends with its gated solid, and nothing of it is exported.
    if status.ended.contains(&StageKind::Solidification.name()) {
        Ok(())
    } else {
        let why = status.diagnostic.unwrap_or_default();
        Err(format!("the job is {}: {why}", status.state))
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some(ended) = helper(&arguments) {
        return ExitCode::from(u8::from(ended.is_err()));
    }
    let done = match arguments.split_first() {
        Some((first, rest)) if first == "--benchmark" => benchmark(rest),
        _ => run(&arguments),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
