//! The tests that need the application: a helper process that can end, a watchdog, and a folder of libraries that a user changes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use artefact_store::digest::{Digest as _, Sha256};
use cad_testkit::cases::{self, boundary_of, job, stepped};
use cad_testkit::exact::{faces, filleted};
use cad_testkit::struck::Supply;
use cad_testkit::{Checked, ensure};
use core_contracts::schema::ExactKernelRecord;
use occt_adapter::Occt;
use runtime_testkit::rig::{Rig, complete, find};
use runtime_testkit::scenario::{Step, reported};

use crate::host::{self, folder};
use crate::rig::NativeRig;

const SHIPPED: &str = "PHOTO_TO_SOLID_OCCT";
const MARKED: &str = "PHOTO_TO_SOLID_OCCT_MARKED";
const OPENED: &str = "PHOTO_TO_SOLID_OCCT_OPENED";

pub const NAMES: &[&str] = &[
    "exact_gate",
    "export_rerun",
    "export_timeout",
    "isolated_worker",
    "isolation_mode",
    "measurements_recorded",
    "runtime_failure_prompt",
    "step_conformance",
    "step_export_sidecar",
    "swap_library",
    "worker_unavailable",
];

/// The test of the application that a relink kit gave. The script starts it there and nowhere else.
pub const RELINKED: &str = "relink_kit";

pub async fn run(name: &str, rig: &NativeRig) -> Checked {
    match name {
        "exact_gate" => cases::exact_gate_ends(rig).await,
        "export_rerun" | "export_timeout" => cases::export_ends(rig).await,
        "isolated_worker" => cases::isolated_worker(rig).await,
        "isolation_mode" => isolation_mode(rig).await,
        "measurements_recorded" => measurements_recorded(rig).await,
        RELINKED => relink_kit(rig).await,
        "runtime_failure_prompt" => cases::runtime_failure_prompt(rig).await,
        "step_conformance" => step_conformance(rig).await,
        "step_export_sidecar" => cases::step_export_sidecar(rig).await,
        "swap_library" => swap_library(rig).await,
        "worker_unavailable" => cases::worker_unavailable(rig).await,
        name => Err(format!("no test {name}")),
    }
}

fn shown(error: impl ToString) -> String {
    error.to_string()
}

/// Exports the filleted block as a job of the application, and gives the log, the kernel, and the file.
async fn export(
    rig: &NativeRig,
    supply: Supply,
) -> Checked<(Vec<String>, ExactKernelRecord, Vec<u8>)> {
    rig.fresh().await?;
    let steps = vec![Step::Run, Step::Report];
    let log = complete(rig, &job(&filleted(), supply, &[], steps)?).await?;
    let report = log.iter().find(|line| line.starts_with("report "));
    let report = reported(report.ok_or("no report")?)?;
    let (kernel, file) = stepped(rig, &report).await?;
    Ok((log, kernel, file))
}

/// The kernel runs in a process of its own wherever the host permits one, and in a thread of the application on iOS (`A-144`).
async fn isolation_mode(rig: &NativeRig) -> Checked {
    let (log, kernel, _) = export(rig, Supply::Shipped).await?;
    let opened = "the exact kernel is opened in process ";
    let at = find(&log, opened, 0)?;
    let process = log[at].trim_start_matches(opened);
    let (_, boundary) = boundary_of(&log, at)?;
    let threaded = cfg!(target_os = "ios");
    let right = if threaded {
        ("thread".to_owned(), "thread")
    } else {
        (format!("process {process}"), "helper-process")
    };
    ensure(
        (boundary.as_str(), kernel.boundary.as_str()) == (right.0.as_str(), right.1),
        || {
            format!(
                "a kernel in process {process} of {boundary}, recorded as {}",
                kernel.boundary
            )
        },
    )
}

/// The names of OCCT's own libraries begin like this, after the system's own prefix.
fn is_kernel(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    name.trim_start_matches("lib").starts_with("TK")
}

/// OCCT is linked dynamically, is loaded only by an export, comes from the folder of the host, and is built from its own source alone. Its file has the analytic surfaces of the part (`A-063`).
async fn step_conformance(rig: &NativeRig) -> Checked {
    let (log, _, file) = export(rig, Supply::Shipped).await?;
    let mapped = |when: &str| {
        let start = format!("mapped {when} ");
        let lines = log.iter().filter_map(|line| line.strip_prefix(&start));
        lines.map(str::to_owned).collect::<Vec<_>>()
    };
    let (before, after) = (mapped("before"), mapped("after"));
    ensure(!before.is_empty(), || {
        "the system names no library of the process".to_owned()
    })?;
    let early: Vec<_> = before.iter().filter(|path| is_kernel(path)).collect();
    ensure(early.is_empty(), || {
        format!("OCCT is loaded before it is asked for: {early:?}")
    })?;
    let own = fs::canonicalize(folder(SHIPPED)).map_err(shown)?;
    let kernels: Vec<_> = after.iter().filter(|path| is_kernel(path)).collect();
    ensure(kernels.len() > 1, || {
        format!("OCCT is not linked dynamically: {after:?}")
    })?;
    for path in kernels {
        let path = fs::canonicalize(path).map_err(|error| format!("{path}: {error}"))?;
        ensure(path.starts_with(&own), || {
            format!("{} is not the host's own copy", path.display())
        })?;
    }
    let kernel = Occt::new(folder(SHIPPED), "test");
    let read = faces(&kernel, &file).await?;
    let mut kinds: Vec<_> = read.iter().map(|face| face.surface.kind()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    // The block, its bore, and its rounded rim.
    ensure(kinds == ["cylinder", "plane"], || {
        format!("the file has the surfaces {kinds:?}")
    })?;
    own_sources()
}

/// Whether every file that the compiler opened for the libraries belongs to OCCT's pinned source, to the shim, or to the toolchain. The script writes the list, with the folders of each of these in its first lines.
fn own_sources() -> Checked {
    let list = fs::read_to_string(folder(OPENED)).map_err(shown)?;
    let (mut allowed, mut opened) = (Vec::new(), Vec::new());
    for line in list.lines() {
        match line.split_once('\t') {
            Some(("allowed", path)) => allowed.push(path),
            Some(("opened", path)) => opened.push(path),
            _ => return Err(format!("the list of opened files has the line {line:?}")),
        }
    }
    let sources = opened.iter().filter(|path| path.ends_with(".cxx")).count();
    ensure(allowed.len() > 1 && sources > 100, || {
        format!("only {sources} sources of OCCT were compiled")
    })?;
    let within = |path: &str| {
        let mut folders = allowed.iter();
        folders.any(|folder| Path::new(path).starts_with(folder))
    };
    let foreign: Vec<_> = opened.iter().filter(|path| !within(path)).collect();
    ensure(foreign.is_empty(), || {
        format!("OCCT was built with files of others: {foreign:?}")
    })
}

/// A user puts one changed library in the place of the shipped one, and the next export of the same application says so (`A-016`).
async fn swap_library(rig: &NativeRig) -> Checked {
    let own = rig.root.0.with_extension("kernel");
    drop(fs::remove_dir_all(&own));
    fs::create_dir_all(&own).map_err(shown)?;
    let swapped = swapped(rig, &own).await;
    drop(fs::remove_dir_all(&own));
    swapped
}

async fn swapped(rig: &NativeRig, own: &Path) -> Checked {
    for entry in fs::read_dir(folder(SHIPPED)).map_err(shown)? {
        let entry = entry.map_err(shown)?;
        // A link becomes a copy of its library, so that a file system without links serves too.
        fs::copy(entry.path(), own.join(entry.file_name())).map_err(shown)?;
    }
    let supply = || Supply::Folder(own.display().to_string());
    let (_, shipped, _) = export(rig, supply()).await?;
    ensure(shipped.version == host::RELEASE, || {
        format!("the shipped library calls itself {}", shipped.version)
    })?;
    let library = own.join(Occt::library_name());
    let changed = folder(MARKED).join(Occt::library_name());
    // A process that still ran could have the old file mapped, so the new one takes its name and not its bytes.
    fs::remove_file(&library).map_err(shown)?;
    fs::copy(changed, &library).map_err(shown)?;
    if cfg!(target_os = "macos") {
        resign(&library)?;
    }
    let (_, marked, _) = export(rig, supply()).await?;
    let version = format!("{} marked by the user", host::RELEASE);
    ensure(marked.version == version, || {
        format!("the changed library calls itself {}", marked.version)
    })?;
    ensure(marked.digest != shipped.digest, || {
        "both libraries have one digest".to_owned()
    })?;
    // It stays in use, also in an application that is started later.
    let (_, later, _) = export(rig, supply()).await?;
    ensure(later == marked, || {
        format!("a later export records {later:?}")
    })?;

    // A library that does not load and one that lacks an operation are each told, and the shipped one exports again.
    let whole = fs::read(folder(SHIPPED).join(Occt::library_name())).map_err(shown)?;
    let broken = b"this is no library".to_vec();
    for (bytes, words) in [
        (broken, "does not load"),
        (without_writing(&whole)?, WRITING),
    ] {
        put(&library, &bytes)?;
        let reason = refused(rig, supply()).await?;
        ensure(reason.contains(words), || {
            format!("{reason:?} does not say {words:?}")
        })?;
    }
    put(&library, &whole)?;
    let (_, restored, _) = export(rig, supply()).await?;
    ensure(restored == shipped, || format!("{restored:?} is restored"))
}

/// The shim's function that writes a file.
const WRITING: &str = "p2s_write";

/// The library with another name for the function that writes.
fn without_writing(library: &[u8]) -> Checked<Vec<u8>> {
    // Apple's linker keeps the start that several names share apart from their ends.
    let (name, other): (&[u8], &[u8]) = if cfg!(target_vendor = "apple") {
        (b"write\0", b"wrote\0")
    } else {
        (b"p2s_write\0", b"p2s_wrote\0")
    };
    let mut changed = library.to_vec();
    let places: Vec<_> = library
        .windows(name.len())
        .enumerate()
        .filter_map(|(at, bytes)| (bytes == name).then_some(at))
        .collect();
    ensure(!places.is_empty(), || {
        "the library does not name the function".to_owned()
    })?;
    for at in places {
        changed[at..at + name.len()].copy_from_slice(other);
    }
    Ok(changed)
}

/// Puts these bytes in the place of a library that a process may still have mapped.
fn put(library: &Path, bytes: &[u8]) -> Checked {
    fs::remove_file(library).map_err(shown)?;
    fs::write(library, bytes).map_err(shown)?;
    // What is no library at all cannot be signed, and does not have to be.
    if cfg!(target_os = "macos") {
        drop(resign(library));
    }
    Ok(())
}

/// Why an export left out its STEP file.
async fn refused(rig: &NativeRig, supply: Supply) -> Checked<String> {
    rig.fresh().await?;
    let steps = vec![Step::Run, Step::Report];
    let log = complete(rig, &job(&filleted(), supply, &[], steps)?).await?;
    let report = log.iter().find(|line| line.starts_with("report "));
    let report = reported(report.ok_or("no report")?)?;
    cases::meshed(rig, &report).await?;
    let omitted = report.omitted.ok_or("nothing was left out")?;
    Ok(omitted.reason)
}

/// Signs a library for this machine alone, without any identity, as its user can. The copy loses its signature first, so an unsigned one would not load.
fn resign(library: &Path) -> Checked {
    for arguments in [
        ["--remove-signature"].as_slice(),
        &["--force", "--sign", "-"],
    ] {
        let mut command = Command::new("codesign");
        let ended = command.args(arguments).arg(library).output();
        let ended = ended.map_err(shown)?;
        ensure(ended.status.success(), || {
            String::from_utf8_lossy(&ended.stderr).into_owned()
        })?;
    }
    Ok(())
}

/// The application whose kernel its user has built, relinked, and signed exports with that kernel and says so (`A-016`).
async fn relink_kit(rig: &NativeRig) -> Checked {
    let (_, kernel, _) = export(rig, Supply::Shipped).await?;
    let version = format!("{} relinked by the user", host::RELEASE);
    ensure(kernel.version == version, || {
        format!("the kernel calls itself {}", kernel.version)
    })
}

/// The digest and the size of the kernel are those of the built files.
async fn measurements_recorded(rig: &NativeRig) -> Checked {
    let measured = cases::measurements_recorded(rig).await?;
    let own = folder(SHIPPED);
    let library = fs::read(own.join(Occt::library_name())).map_err(shown)?;
    let digest = Sha256.digest(&library).await?;
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut size = 0;
    for entry in fs::read_dir(own).map_err(shown)? {
        let path: PathBuf = entry.map_err(shown)?.path();
        let metadata = fs::symlink_metadata(path).map_err(shown)?;
        size += if metadata.is_file() {
            metadata.len()
        } else {
            0
        };
    }
    let kernel = &measured.kernel;
    ensure((&kernel.digest, kernel.payload) == (&digest, size), || {
        format!("{kernel:?} where {digest} and {size} bytes are right")
    })?;
    // `scripts/verify_task.py` puts this line into the report of the environment.
    let text = serde_json::to_string(&measured).map_err(shown)?;
    println!("measured occt {text}");
    Ok(())
}
