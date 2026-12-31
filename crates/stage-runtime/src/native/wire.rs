//! Messages between the orchestrator and a helper process, one on each line of a pipe.
//!
//! A native library may print to the standard output on its own, so each message starts with a mark, and whatever has none is passed on to the standard error stream.

use std::io::{self, BufRead, Write};

use orchestrator::host::{Answer, Assignment, Message};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::meter::Exchange;

/// No text that a library prints is likely to hold this.
const MARK: &str = "\u{1e}p2s\u{1f}";

/// What the orchestrator sends to a helper.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum ToHelper {
    /// The work. The helper starts it only after [`ToHelper::Go`].
    Assignment(Box<Assignment>),
    /// The orchestrator has seen that the helper holds its lock, so an orphan can be found.
    Go,
    /// An answer to the message that the helper waits on.
    Answer(Answer),
    /// The attempt should stop at its next checkpoint.
    Cancel,
}

/// What a helper sends to the orchestrator.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum FromHelper {
    /// The helper holds its lock.
    Ready,
    /// The time that the exchange of artefacts took since the last such message.
    Exchange(Exchange),
    /// A message of the work.
    Message(Message),
}

pub(crate) fn send(to: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut line = format!("{MARK}{}", serde_json::to_string(value)?);
    line.push('\n');
    to.write_all(line.as_bytes())?;
    to.flush()
}

/// The next message, or `None` once the pipe is closed or holds something that no version of this program writes.
pub(crate) fn receive<T: DeserializeOwned>(from: &mut impl BufRead) -> Option<T> {
    loop {
        let mut line = Vec::new();
        if from.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        let line = String::from_utf8_lossy(&line);
        match line.split_once(MARK) {
            Some((before, message)) => {
                pass_on(before);
                return serde_json::from_str(message).ok();
            }
            None => pass_on(&line),
        }
    }
}

fn pass_on(printed: &str) {
    if !printed.is_empty() {
        // The library's own output matters to nobody but a developer, so a closed error stream loses nothing.
        drop(io::stderr().write_all(printed.as_bytes()));
    }
}
