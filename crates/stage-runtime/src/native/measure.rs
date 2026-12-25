//! Measures whether mapping pays on this host, in a process of its own under a watchdog (`A-080`).

use std::io::{self, BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use core_contracts::stage::Chunk;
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
    let unit = || {
        // A reader that is gone has ended this process or is about to.
        drop(writeln!(io::stdout(), "{UNIT}"));
    };
    let measured = workload.measure(folder, mapped, &unit)?;
    writeln!(
        io::stdout(),
        "{RESULT}{}",
        serde_json::to_string(&measured)?
    )
}

/// Runs the measurement if this host is due one, and stores its result. `command` starts a process that calls [`run`]. The process is ended once it reads no chunk for `heartbeat`, and mapping then stays off.
///
/// # Errors
/// Returns why the measurement could not be started, stored, or finished. Mapping then stays off, too.
pub fn measure(
    gate: &MappingGate,
    mut command: Command,
    heartbeat: Duration,
) -> Result<Measured, String> {
    let text = |error: io::Error| error.to_string();
    if !gate.is_due() {
        return gate
            .measured()
            .ok_or_else(|| "an earlier measurement did not finish".to_owned());
    }
    gate.begin().map_err(text)?;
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
                    break serde_json::from_str(result).map_err(|error| error.to_string());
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
    let measured = found?;
    gate.finish(measured).map_err(text)?;
    Ok(measured)
}
