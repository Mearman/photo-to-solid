//! Measures whether mapping pays on this host, in a process of its own under a watchdog (`A-080`).

use std::io::{self, BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use core_contracts::LocalFuture;
use core_contracts::stage::Chunk;
use orchestrator::gate::{self, Journal, Measurer, Subject};
use store_native::mapping::{MappingGate, Measured, Workload};

/// The line that a measuring process prints for each chunk that it has read.
const UNIT: &str = "unit";
/// The start of its last line.
const RESULT: &str = "measured ";

/// Measures `workload` in `folder` and prints the result for [`measure`], which has started this process.
///
/// # Errors
/// Returns the host's error.
pub fn run(
    workload: &Workload,
    folder: &Path,
    mapped: &dyn Fn(&Path) -> io::Result<Chunk>,
) -> io::Result<()> {
    let measured = workload.measure(folder, mapped, &unit_done)?;
    finished(&serde_json::to_string(&measured)?)
}

/// Runs the measurement if this host is due one, and stores its result. `command` starts a process that calls [`run`]. The process is ended once it reads no chunk for `heartbeat`, and mapping then stays off.
///
/// # Errors
/// Returns why the measurement could not be started, stored, or finished. Mapping then stays off, too.
pub fn measure(
    gate: &MappingGate,
    command: Command,
    heartbeat: Duration,
) -> Result<Measured, String> {
    let text = |error: io::Error| error.to_string();
    if !gate.is_due() {
        return gate
            .measured()
            .ok_or_else(|| "an earlier measurement did not finish".to_owned());
    }
    gate.begin().map_err(text)?;
    let measured = supervise(command, heartbeat)?;
    let measured = serde_json::from_str(&measured).map_err(|error| error.to_string())?;
    gate.finish(measured).map_err(text)?;
    Ok(measured)
}

/// Runs a measuring process and returns the text that it passes to [`finished`]. The process is ended once it calls [`unit_done`] no more for `heartbeat`.
///
/// # Errors
/// Returns why there is no result.
pub fn supervise(mut command: Command, heartbeat: Duration) -> Result<String, String> {
    let text = |error: io::Error| error.to_string();
    let mut child = command.stdout(Stdio::piped()).spawn().map_err(text)?;
    let output = child
        .stdout
        .take()
        .ok_or("the measuring process has no output")?;
    let (sender, lines) = channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    let found = loop {
        match lines.recv_timeout(heartbeat) {
            Ok(line) => {
                if let Some(result) = line.strip_prefix(RESULT) {
                    break Ok(result.to_owned());
                }
            }
            Err(RecvTimeoutError::Timeout) => break Err("the measurement hangs".to_owned()),
            Err(RecvTimeoutError::Disconnected) => {
                break Err("the measuring process ended early".to_owned());
            }
        }
    };
    // It has nothing left to do, or never will.
    drop(child.kill());
    child.wait().map_err(text)?;
    drop(reader.join());
    found
}

/// Tells [`supervise`] that the measuring process has got on.
pub fn unit_done() {
    // A reader that is gone has ended this process or is about to.
    drop(writeln!(io::stdout(), "{UNIT}"));
}

/// Hands the result of a measuring process to [`supervise`].
///
/// # Errors
/// Returns the host's error.
pub fn finished(result: &str) -> io::Result<()> {
    writeln!(io::stdout(), "{RESULT}{result}")
}

/// Measures each backend for the governor's gate in a process of its own, as [`measure`] does for mapping.
pub struct ProcessMeasurer {
    /// Makes the command of the process that measures a subject and passes its result to [`finished`].
    pub command: Box<dyn Fn(&Subject) -> Command>,
    /// `heartbeat_timeout`.
    pub heartbeat: Duration,
}

impl Measurer for ProcessMeasurer {
    fn measure<'a>(
        &'a self,
        subject: &'a Subject,
    ) -> LocalFuture<'a, Result<gate::Measured, String>> {
        let found = supervise((self.command)(subject), self.heartbeat);
        let found =
            found.and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()));
        Box::pin(std::future::ready(found))
    }
}

/// Keeps the gate's records as files of one folder.
#[derive(Clone, Debug)]
pub struct FileJournal(pub PathBuf);

impl FileJournal {
    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        std::fs::create_dir_all(&self.0)?;
        let staged = self.0.join(format!("{name}.partial"));
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(staged, self.0.join(format!("{name}.json")))
    }
}

impl Journal for FileJournal {
    fn load<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Option<String>> {
        let read = std::fs::read_to_string(self.0.join(format!("{name}.json")));
        Box::pin(std::future::ready(read.ok()))
    }

    fn store<'a>(&'a self, name: &'a str, text: &'a str) -> LocalFuture<'a, Result<(), String>> {
        let written = self.write(name, text).map_err(|error| error.to_string());
        Box::pin(std::future::ready(written))
    }
}
