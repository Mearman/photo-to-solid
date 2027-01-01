//! The suite `fetch` of T-008: the client of this system against the mock registry that `scripts/native_fetch.sh` starts.

#![cfg_attr(target_family = "wasm", allow(unused))]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use core_contracts::LocalFuture;
use fetch_native::NativeRegistry;
use orchestrator::registry::{DownloadLimits, Registry};
use runtime_testkit::fetch_cases::{self, Checked, LIMITS, NAMES, Site, content};

/// The time limits of the case that asks for `behaviour`. A request on a busy iOS simulator takes half a second and more before anything arrives, and Windows takes about two seconds to tell of a refused connection, so those wait longer where the mock registry's paces leave the case its meaning.
fn patient(behaviour: &str) -> DownloadLimits {
    let (chunk, stall) = match behaviour {
        // The whole of `steady` takes longer than a chunk may, which is what it shows, so a chunk gets less than that.
        "steady" if cfg!(target_os = "ios") => (2, 3),
        "refused" if cfg!(windows) => (5, 5),
        _ if cfg!(target_os = "ios") => (3, 3),
        _ => (1, 1),
    };
    DownloadLimits {
        chunk: LIMITS.chunk * chunk,
        stall: LIMITS.stall * stall,
        chunk_bytes: LIMITS.chunk_bytes,
    }
}

/// The mock registry, by the variables that the script sets.
struct Native {
    /// The address of the registry, whose certificate `authorities` vouches for.
    registry: String,
    /// The address of a server whose certificate nobody vouches for.
    untrusted: String,
    /// An address at which nobody listens.
    refused: String,
    authorities: PathBuf,
    /// Every folder in which the client could leave something.
    folders: Vec<PathBuf>,
}

impl Native {
    fn new() -> Result<Self, String> {
        let named = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
        let folders = named("PHOTO_TO_SOLID_FOLDERS")?;
        let site = Self {
            registry: named("PHOTO_TO_SOLID_REGISTRY")?,
            untrusted: named("PHOTO_TO_SOLID_UNTRUSTED")?,
            refused: named("PHOTO_TO_SOLID_REFUSED")?,
            authorities: named("PHOTO_TO_SOLID_AUTHORITIES")?.into(),
            folders: std::env::split_paths(&folders).collect(),
        };
        site.warm()?;
        Ok(site)
    }

    /// Asks once with generous limits, so that the cases time a download and not the first use of the system's client, which takes seconds on a busy simulator.
    fn warm(&self) -> Result<(), String> {
        let generous = DownloadLimits {
            chunk: 60_000,
            stall: 60_000,
            chunk_bytes: LIMITS.chunk_bytes,
        };
        let log = NativeRegistry {
            limits: generous,
            ..self.at(&self.registry, "log")
        };
        pollster::block_on(async {
            let mut body = log.open("log").await.map_err(|error| error.to_string())?;
            while body
                .next()
                .await
                .map_err(|error| error.to_string())?
                .is_some()
            {}
            Ok(())
        })
    }

    fn at(&self, base: &str, behaviour: &str) -> NativeRegistry {
        NativeRegistry {
            base: base.to_owned(),
            limits: patient(behaviour),
            authorities: Some(self.authorities.clone()),
        }
    }
}

/// Whether a file below `folder` holds a piece of `content`.
fn holds(folder: &Path, content: &[u8]) -> std::io::Result<Option<PathBuf>> {
    let piece = &content[..64];
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            if let Some(found) = holds(&path, content)? {
                return Ok(Some(found));
            }
        } else if path.is_file() {
            let bytes = std::fs::read(&path)?;
            if bytes.windows(piece.len()).any(|part| part == piece) {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

impl Site for Native {
    fn registry(&self, behaviour: &str) -> Box<dyn Registry> {
        let base = match behaviour {
            "untrusted" => self.untrusted.clone(),
            "refused" => self.refused.clone(),
            behaviour => format!("{}/{behaviour}", self.registry),
        };
        Box::new(self.at(&base, behaviour))
    }

    fn asked(&self) -> LocalFuture<'_, Checked<Vec<String>>> {
        Box::pin(async move {
            // The registry's own log is a text with one address in each line.
            let log = self.at(&self.registry, "log");
            let mut body = log.open("log").await.map_err(|error| error.to_string())?;
            let mut text = Vec::new();
            while let Some(piece) = body.next().await.map_err(|error| error.to_string())? {
                text.extend(piece);
            }
            let text = String::from_utf8(text).map_err(|error| error.to_string())?;
            Ok(text
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect())
        })
    }

    fn kept_nothing<'a>(&'a self, _: &'a str, weight: &'a str) -> LocalFuture<'a, Checked> {
        let content = content(weight);
        let mut searched = self.folders.iter().map(|folder| holds(folder, &content));
        let found = searched.find_map(|found| match found {
            Ok(None) => None,
            Ok(Some(path)) => Some(format!("{} holds a part of the weight", path.display())),
            Err(error) => Some(error.to_string()),
        });
        Box::pin(std::future::ready(found.map_or(Ok(()), Err)))
    }

    fn has_origins(&self) -> bool {
        false
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(u8::from(!passes(&arguments)))
}

/// Runs the tests that the arguments choose, prints a line for each, and says whether all of them passed.
pub fn passes(arguments: &[String]) -> bool {
    let exact = arguments.iter().any(|argument| argument == "--exact");
    let filters = || {
        arguments
            .iter()
            .filter(|argument| !argument.starts_with('-'))
    };
    let place = std::env::var("PHOTO_TO_SOLID_HOST")
        .map_or_else(|_| String::new(), |host| format!(" [{host}]"));
    let mut failed = false;
    for name in NAMES {
        let full = format!("fetch::{name}");
        let chosen = |filter: &String| {
            if exact {
                *filter == full
            } else {
                full.contains(filter.as_str())
            }
        };
        if filters().count() > 0 && !filters().any(chosen) {
            continue;
        }
        let ended =
            Native::new().and_then(|site| pollster::block_on(fetch_cases::run(name, &site)));
        let verdict = if ended.is_ok() { "ok" } else { "FAILED" };
        println!("test {full}{place} ... {verdict}");
        if let Err(reason) = ended {
            eprintln!("{full}: {reason}");
            failed = true;
        }
    }
    !failed
}
