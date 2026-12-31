//! The application without a user interface: `application-native DATA LIBRARIES OUTPUT MARKER_MM PHOTO...` makes a parametric part of the photographs, whose printed markers have that side and lie level with the face that they show, and writes it. The parity suite and the desktop shell build on the same library.

use std::process::ExitCode;

use application::request::{Options, Photo};
use application_native::{Application, Places, helper};
use core_contracts::names::{ExportFormat, JobMode};

fn run(arguments: &[String]) -> Result<(), String> {
    let [data, libraries, output, marker, photos @ ..] = arguments else {
        return Err(
            "usage: application-native DATA LIBRARIES OUTPUT MARKER_MM PHOTO...".to_owned(),
        );
    };
    let places = Places {
        data: data.into(),
        libraries: libraries.into(),
        program: Some(std::env::current_exe().map_err(|error| error.to_string())?),
    };
    let photos = photos
        .iter()
        .map(|path| {
            let file = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
            Ok(Photo {
                name: path.clone(),
                file,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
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

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some(ended) = helper(&arguments) {
        return ExitCode::from(u8::from(ended.is_err()));
    }
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
