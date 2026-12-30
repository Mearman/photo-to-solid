//! The desktop shell of `A-032`: a window whose page asks the application for jobs and shows what it answers. The application is not shared between threads, so one thread owns it and takes the requests in turn.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};

use application::request::{Options, Photo};
use application_native::{Application, Places, Status, helper};
use core_contracts::names::{ExportFormat, JobMode};
use serde::{Deserialize, Serialize};
use tauri::{Manager, State};

/// A photograph as the page hands it in.
#[derive(Deserialize)]
struct Picked {
    name: String,
    file: Vec<u8>,
}

/// What the page shows of a job.
#[derive(Serialize)]
struct Shown {
    state: &'static str,
    ended: Vec<&'static str>,
    diagnostic: Option<String>,
}

impl From<Status> for Shown {
    fn from(status: Status) -> Self {
        Self {
            state: status.state.name(),
            ended: status.ended.iter().map(|stage| stage.name()).collect(),
            diagnostic: status.diagnostic,
        }
    }
}

enum Request {
    Submit(Vec<Photo>, Options, Sender<Result<Status, String>>),
    Export(PathBuf, Sender<Result<(), String>>),
}

struct Jobs(Sender<Request>);

impl Jobs {
    fn start(places: Places) -> Self {
        let (send, receive) = channel::<Request>();
        std::thread::spawn(move || {
            let application = Application::open(&places, "desktop");
            for request in receive {
                // A page that has gone away takes no answer.
                match (request, &application) {
                    (Request::Submit(photos, options, answer), Ok(application)) => {
                        let _ = answer.send(application.submit(&photos, &options));
                    }
                    (Request::Export(file, answer), Ok(application)) => {
                        let _ = answer.send(application.export_to(&file));
                    }
                    (Request::Submit(_, _, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                    (Request::Export(_, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                }
            }
        });
        Self(send)
    }

    fn ask<T>(&self, request: impl FnOnce(Sender<Result<T, String>>) -> Request) -> Result<T, String> {
        let (answer, answered) = channel();
        let gone = "the application has stopped";
        self.0.send(request(answer)).map_err(|_| gone.to_owned())?;
        answered.recv().map_err(|_| gone.to_owned())?
    }
}

fn named<T: Copy>(all: &[T], name: &str, of: fn(T) -> &'static str) -> Result<T, String> {
    let found = all.iter().copied().find(|value| of(*value) == name);
    found.ok_or_else(|| format!("{name} is not known"))
}

#[tauri::command]
async fn submit(
    jobs: State<'_, Jobs>,
    photos: Vec<Picked>,
    mode: String,
    format: String,
    depth: Option<f64>,
) -> Result<Shown, String> {
    let options = Options {
        mode: Some(named(JobMode::ALL, &mode, JobMode::name)?),
        route: None,
        format: named(ExportFormat::ALL, &format, ExportFormat::name)?,
        extrusion_depth: depth,
    };
    let photos = photos
        .into_iter()
        .map(|picked| Photo {
            name: picked.name,
            file: picked.file,
        })
        .collect();
    jobs.ask(|answer| Request::Submit(photos, options, answer))
        .map(Shown::from)
}

/// Writes the finished export into the user's downloads and gives where.
#[tauri::command]
async fn export(
    app: tauri::AppHandle,
    jobs: State<'_, Jobs>,
    name: String,
) -> Result<String, String> {
    let downloads = app.path().download_dir().map_err(|error| error.to_string())?;
    let file = downloads.join(PathBuf::from(name).file_name().ok_or("no file name")?);
    let written = file.display().to_string();
    jobs.ask(|answer| Request::Export(file, answer))?;
    Ok(written)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some(ended) = helper(&arguments) {
        return ExitCode::from(u8::from(ended.is_err()));
    }
    let run = tauri::Builder::default()
        .setup(|app| {
            let beside = std::env::current_exe()?;
            app.manage(Jobs::start(Places {
                data: app.path().app_data_dir()?,
                libraries: beside.parent().map(PathBuf::from).unwrap_or_default(),
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![submit, export])
        .run(tauri::generate_context!());
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
