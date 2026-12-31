//! The desktop shell of `A-032`: a window whose page asks the application for jobs and shows what it answers. The application is not shared between threads, so one thread owns it and takes the requests in turn.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, OnceLock};

use application::request::{Choices, Options, Photo};
use application::weights::Offered;
use application_native::{Application, Places, Remote, Status, helper};
use serde::Deserialize;
use tauri::{Manager, State};

/// A photograph as the page hands it in.
#[derive(Deserialize)]
struct Picked {
    name: String,
    file: Vec<u8>,
}

enum Request {
    Submit(Vec<Photo>, Options, Sender<Result<Status, String>>),
    Export(PathBuf, Sender<Result<(), String>>),
    Object(usize, Sender<Result<Vec<u8>, String>>),
    Measure(usize, [[f64; 2]; 2], f64, Sender<Result<Status, String>>),
    Take(String, Sender<Result<Status, String>>),
    Components(Sender<Result<Vec<Offered>, String>>),
    Download(String, Sender<Result<(), String>>),
}

/// The file that lists the licences of what the bundle holds.
struct Licences(PathBuf);

/// The thread that owns the application, and what stops the job that keeps it busy, once the application is open.
struct Jobs(Sender<Request>, Arc<OnceLock<Remote>>);

impl Jobs {
    fn start(places: Places) -> Self {
        let (send, receive) = channel::<Request>();
        let remote = Arc::new(OnceLock::new());
        let opened = Arc::clone(&remote);
        std::thread::spawn(move || {
            let application = Application::open(&places, "desktop");
            if let Ok(application) = &application {
                opened.get_or_init(|| application.remote());
            }
            for request in receive {
                // A page that has gone away takes no answer.
                match (request, &application) {
                    (Request::Submit(photos, options, answer), Ok(application)) => {
                        let _ = answer.send(application.submit(&photos, &options));
                    }
                    (Request::Export(file, answer), Ok(application)) => {
                        let _ = answer.send(application.export_to(&file));
                    }
                    (Request::Object(view, answer), Ok(application)) => {
                        let _ = answer.send(application.object(view));
                    }
                    (Request::Measure(view, places, length, answer), Ok(application)) => {
                        let _ = answer.send(application.measure(view, places, length));
                    }
                    (Request::Object(_, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                    (Request::Measure(_, _, _, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                    (Request::Take(action, answer), Ok(application)) => {
                        let _ = answer.send(application.take(&action));
                    }
                    (Request::Take(_, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                    (Request::Components(answer), Ok(application)) => {
                        let _ = answer.send(application.components());
                    }
                    (Request::Download(id, answer), Ok(application)) => {
                        let _ = answer.send(application.download(&id));
                    }
                    (Request::Components(answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                    (Request::Submit(_, _, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                    (Request::Export(_, answer) | Request::Download(_, answer), Err(reason)) => {
                        let _ = answer.send(Err(reason.clone()));
                    }
                }
            }
        });
        Self(send, remote)
    }

    fn ask<T>(
        &self,
        request: impl FnOnce(Sender<Result<T, String>>) -> Request,
    ) -> Result<T, String> {
        let (answer, answered) = channel();
        let gone = "the application has stopped";
        self.0.send(request(answer)).map_err(|_| gone.to_owned())?;
        answered.recv().map_err(|_| gone.to_owned())?
    }
}

#[tauri::command]
async fn submit(
    jobs: State<'_, Jobs>,
    photos: Vec<Picked>,
    choices: Choices,
) -> Result<Status, String> {
    let options = Options::from(choices);
    let photos = photos
        .into_iter()
        .map(|picked| Photo {
            name: picked.name,
            file: picked.file,
            frame: None,
        })
        .collect();
    jobs.ask(|answer| Request::Submit(photos, options, answer))
}

/// The licence texts of what the bundle holds, in JSON (`A-044`).
#[tauri::command]
async fn licences(list: State<'_, Licences>) -> Result<String, String> {
    std::fs::read_to_string(&list.0).map_err(|error| format!("{}: {error}", list.0.display()))
}

/// Asks the running job to stop. Its own call then answers how it stands.
#[tauri::command]
fn cancel(jobs: State<'_, Jobs>) {
    if let Some(remote) = jobs.1.get() {
        remote.cancel();
    }
}

/// A picture of the solid.
#[tauri::command]
async fn object(jobs: State<'_, Jobs>, view: usize) -> Result<Vec<u8>, String> {
    jobs.ask(|answer| Request::Object(view, answer))
}

/// Sets the scale by a length between two places of a picture.
#[tauri::command]
async fn measure(
    jobs: State<'_, Jobs>,
    view: usize,
    places: [[f64; 2]; 2],
    millimetres: f64,
) -> Result<Status, String> {
    jobs.ask(|answer| Request::Measure(view, places, millimetres, answer))
}

/// Does what the user chose about a job that has stopped.
#[tauri::command]
async fn take(jobs: State<'_, Jobs>, action: String) -> Result<Status, String> {
    jobs.ask(|answer| Request::Take(action, answer))
}

/// The neural components that the user can choose.
#[tauri::command]
async fn components(jobs: State<'_, Jobs>) -> Result<Vec<Offered>, String> {
    jobs.ask(Request::Components)
}

/// Fetches the weights of a component.
#[tauri::command]
async fn download(jobs: State<'_, Jobs>, id: String) -> Result<(), String> {
    jobs.ask(|answer| Request::Download(id, answer))
}

/// Writes the finished export into the user's downloads and says where, or why it could not.
#[tauri::command]
async fn export(
    app: tauri::AppHandle,
    jobs: State<'_, Jobs>,
    name: String,
) -> Result<String, String> {
    let downloads = app
        .path()
        .download_dir()
        .map_err(|error| error.to_string())?;
    let file = downloads.join(PathBuf::from(name).file_name().ok_or("no file name")?);
    let written = file.display().to_string();
    let ended = jobs.ask(|answer| Request::Export(file, answer));
    ended.map_err(|reason| format!("The file could not be saved as {written}: {reason}"))?;
    Ok(format!("Saved as {written}"))
}

/// The folder of the exact kernel, whose files a user may replace (`A-016`). The bundle holds it at `occt`, and this program at `photo-to-solid/desktop`.
fn kernel_folder(program: &Path) -> PathBuf {
    let bundle = program.ancestors().nth(3).unwrap_or(program);
    bundle.join("occt")
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some(ended) = helper(&arguments) {
        return ExitCode::from(u8::from(ended.is_err()));
    }
    let run = tauri::Builder::default()
        .setup(|app| {
            let beside = std::env::current_exe()?;
            let own = beside
                .ancestors()
                .nth(2)
                .ok_or("the program lies in no bundle")?;
            app.manage(Licences(own.join("licences.json")));
            app.manage(Jobs::start(Places {
                data: app.path().app_data_dir()?,
                libraries: kernel_folder(&beside),
                weights: beside.ancestors().nth(2).map(|own| own.join("weights")),
                program: Some(beside.clone()),
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            submit, cancel, licences, export, take, object, measure, components, download
        ])
        .run(tauri::generate_context!());
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_lies_in_a_folder_of_the_bundle() {
        let program = Path::new("bundle/photo-to-solid/desktop/photo-to-solid");
        assert_eq!(kernel_folder(program), Path::new("bundle/occt"));
    }
}
