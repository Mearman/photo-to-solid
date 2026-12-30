//! The application without a user interface: `application-native DATA LIBRARIES OUTPUT PHOTO...` makes a parametric part of the photographs and writes it. The parity suite and the desktop shell build on the same library.

use std::process::ExitCode;

use application::request::{Options, Photo};
use application_native::{Application, Isolation, Places, helper};
use core_contracts::names::{ExportFormat, JobMode};

fn run(arguments: &[String]) -> Result<(), String> {
    let [data, libraries, output, photos @ ..] = arguments else {
        return Err("usage: application-native DATA LIBRARIES OUTPUT PHOTO...".to_owned());
    };
    let places = Places {
        data: data.into(),
        libraries: libraries.into(),
        isolation: Isolation::Boundary,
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
    };
    let application = Application::open(&places, "command-line")?;
    let status = application.submit(&photos, &options)?;
    println!("{}", status.state);
    if status.state != "completed" {
        return Err(status
            .diagnostic
            .unwrap_or_else(|| "the job did not complete".to_owned()));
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
