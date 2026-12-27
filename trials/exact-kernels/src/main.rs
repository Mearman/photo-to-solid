//! `exact-kernel-trials KERNEL PART FILE` builds one part with one candidate and writes it as a STEP file.
//!
//! The last line of the output is the result in JSON: `{"written": true}`, `{"missing": <operation>}` for one that the candidate's public interface does not have, or `{"failed": <words>, "function": <path>}` for a call that gave an error. A candidate that panics gives `{"panicked": <words>, "place": <file and line>}`.

mod monstertruck_kernel;
mod part;
mod truck_kernel;

use std::io::Write as _;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use part::Part;

/// Why a candidate gives no file.
#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum Stop {
    /// Its public interface has no such operation.
    Missing {
        /// The operation.
        missing: &'static str,
    },
    /// One of its functions gave an error or nothing.
    Failed {
        /// Its words.
        failed: String,
        /// The function, by its path in the candidate's crates.
        function: &'static str,
    },
}

/// The error of a candidate's function.
pub(crate) fn failed(function: &'static str) -> impl Fn(String) -> Stop {
    move |failed| Stop::Failed { failed, function }
}

/// The distance within which a candidate takes two points for one, relative to the size of the parts of the fixture.
pub(crate) const TOLERANCE: f64 = 0.01;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [kernel, part, file] = arguments.as_slice() else {
        eprintln!("usage: exact-kernel-trials KERNEL PART FILE");
        return ExitCode::from(2);
    };
    let build = match kernel.as_str() {
        "truck" => truck_kernel::step,
        "monstertruck" => monstertruck_kernel::step,
        _ => {
            eprintln!("no candidate {kernel}");
            return ExitCode::from(2);
        }
    };
    let text = std::fs::read_to_string(part).map_err(|error| error.to_string());
    let part = text.and_then(|text| Part::read(&text));
    let part = match part {
        Ok(part) => part,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let place = Arc::new(Mutex::new(String::new()));
    let told = Arc::clone(&place);
    std::panic::set_hook(Box::new(move |panic| {
        if let (Some(at), Ok(mut told)) = (panic.location(), told.lock()) {
            // The first panic is the cause of any other.
            if told.is_empty() {
                *told = format!("{}:{}", at.file(), at.line());
            }
        }
    }));
    let built = std::panic::catch_unwind(|| build(&part));
    let result = match built {
        Ok(Ok(text)) => match std::fs::write(file, text) {
            Ok(()) => serde_json::json!({ "written": true }),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::from(2);
            }
        },
        Ok(Err(stop)) => serde_json::json!(stop),
        Err(panic) => {
            let words = panic.downcast_ref::<String>().cloned();
            let words = words.or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string));
            let place = place.lock().map(|place| place.clone()).unwrap_or_default();
            serde_json::json!({ "panicked": words, "place": place })
        }
    };
    drop(writeln!(std::io::stdout(), "{result}"));
    ExitCode::SUCCESS
}
