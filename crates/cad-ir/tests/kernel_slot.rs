//! The suite `kernelslot`: any crate fills the slot of the exact kernel, and the report on the permissively licensed candidates holds what this run found (`A-016`). `scripts/try_exact_kernels.sh` writes that report first.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use artefact_store::digest::{Digest as _, Sha256};
use pollster::block_on;
use serde::Deserialize;
use serde_json::Value;

const CONTROL: &str = "occt";
/// The permissively licensed candidates that the architecture names, with the start of the names of their crates.
const CANDIDATES: [(&str, &str); 2] = [("truck", "truck-"), ("monstertruck", "monstertruck")];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &str) -> String {
    let read = fs::read_to_string(root().join(path));
    read.unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn digest(bytes: &[u8]) -> String {
    let digest = block_on(Sha256.digest(bytes)).unwrap();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn cargo(arguments: &[&str]) -> String {
    let mut command = Command::new(env!("CARGO"));
    let ended = command.args(arguments).current_dir(root()).output();
    let ended = ended.unwrap();
    let told = String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success(), "cargo {arguments:?}: {told}");
    String::from_utf8(ended.stdout).unwrap()
}

// ---- The slot

/// The crates that a build of the slot with these settings has, and the program that it gives.
fn built(settings: &[&str]) -> (String, PathBuf) {
    let package = ["-p", "exact-slot", "--locked"];
    // The program is an example, so what the tests of the crate need is in it too.
    let tree = ["tree", "--edges", "normal,build,dev", "--prefix", "none"];
    let tree = cargo(&[tree.as_slice(), &package, settings].concat());
    let build = ["build", "--example", "export", "--message-format", "json"];
    let messages = cargo(&[build.as_slice(), &package, settings].concat());
    let messages = messages.lines().map(serde_json::from_str::<Value>);
    let mut programs = messages.filter_map(|message| {
        let message = message.unwrap();
        message["executable"].as_str().map(PathBuf::from)
    });
    (tree, programs.next_back().expect("cargo built no program"))
}

/// Whether a build has something of OCCT: its adapter among the crates, or its name, one of its classes, or a function of the shim in the program.
fn has_occt(tree: &str, program: &Path) -> bool {
    let bytes = fs::read(program).unwrap().to_ascii_lowercase();
    let holds = |word: &str| bytes.windows(word.len()).any(|at| at == word.as_bytes());
    let named = [
        "occt",
        "opencascade",
        "open cascade",
        "p2s_",
        "topods",
        "libtk",
    ];
    tree.contains("occt") || named.into_iter().any(holds)
}

fn export(program: &Path, libraries: &Path, file: &Path) -> Output {
    let mut command = Command::new(program);
    command.arg(libraries).arg(file).output().unwrap()
}

#[test]
fn replacement_kernel() {
    // The default build shows that the search finds OCCT where it is.
    let (tree, program) = built(&[]);
    assert!(has_occt(&tree, &program), "the search misses OCCT");
    let (tree, program) = built(&["--no-default-features", "--features", "mock"]);
    assert!(!has_occt(&tree, &program), "OCCT is in the build: {tree}");

    let folder = std::env::temp_dir().join(format!("photo-to-solid-slot-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("part.step");
    let ended = export(&program, &folder, &file);
    let told = String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success(), "{told}");
    let kernel: Value = serde_json::from_slice(&ended.stdout).unwrap();
    assert_eq!(kernel["kernel"], "mock");
    assert!(fs::read(&file).unwrap().starts_with(b"ISO-10303-21;"));

    // The same kernel with a solid that is open somewhere gets no file.
    fs::remove_file(&file).unwrap();
    fs::write(folder.join("open"), "").unwrap();
    let ended = export(&program, &folder, &file);
    let told = String::from_utf8_lossy(&ended.stderr);
    assert!(!ended.status.success() && told.contains("gate"), "{told}");
    assert!(!file.exists(), "a solid that is open was exported");
    fs::remove_dir_all(&folder).unwrap();
}

// ---- The candidates

#[derive(Clone, Debug, Deserialize)]
struct Report {
    run: String,
    fixture: Fixture,
    control: String,
    kernels: BTreeMap<String, Kernel>,
    store_signed: Option<String>,
    needs_commercial_licence: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Fixture {
    sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Kernel {
    version: String,
    lockfile: String,
    packages: Vec<Package>,
    cases: BTreeMap<String, Case>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
struct Package {
    name: String,
    version: String,
    sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Case {
    passed: bool,
    reason: Option<String>,
    file: Option<String>,
    sha256: Option<String>,
    /// An operation that the candidate does not have.
    missing: Option<String>,
    /// What one of its functions gave in place of a solid.
    failed: Option<String>,
    function: Option<String>,
    /// What it panicked with, and where.
    panicked: Option<String>,
    place: Option<String>,
}

/// The candidate that a report puts into the store-signed build: the first that passes every case.
fn chosen(report: &Report) -> Option<&str> {
    let mut candidates = CANDIDATES.iter().map(|(name, _)| *name);
    candidates.find(|name| report.kernels[*name].cases.values().all(|case| case.passed))
}

/// How `scripts/build_dist.py` has Cargo build the slot for a distribution that a store signs.
fn store_signed_settings() -> Vec<String> {
    let mut command = Command::new("python3");
    let script = [
        "scripts/build_dist.py",
        "ios",
        "--store-signed",
        "--print-slot",
    ];
    let ended = command.args(script).current_dir(root()).output().unwrap();
    let told = String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success(), "{told}");
    let settings = String::from_utf8(ended.stdout).unwrap();
    settings.lines().map(ToOwned::to_owned).collect()
}

/// Whether the report, and the setting that the store-signed build reads, name the right kernel, and ask for a licence only where there is none.
fn slot_is_filled(report: &Report, setting: Option<&str>) -> bool {
    let chosen = chosen(report);
    report.store_signed.as_deref() == chosen
        && setting == chosen
        && report.needs_commercial_licence == chosen.is_none()
}

/// The folders of a candidate's crates in Cargo's own copy of the registry, by `<name>-<version>`.
fn sources(packages: &[Package]) -> Vec<PathBuf> {
    let manifest = "tests/exact-kernels/Cargo.toml";
    let metadata = cargo(&[
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--manifest-path",
        manifest,
    ]);
    let metadata: Value = serde_json::from_str(&metadata).unwrap();
    let mut folders = Vec::new();
    for item in metadata["packages"].as_array().unwrap() {
        let own = |package: &Package| {
            item["name"] == package.name.as_str() && item["version"] == package.version.as_str()
        };
        if packages.iter().any(own) {
            let manifest = PathBuf::from(item["manifest_path"].as_str().unwrap());
            folders.push(manifest.parent().unwrap().to_owned());
        }
    }
    assert_eq!(folders.len(), packages.len(), "a crate has no source");
    folders
}

/// Every Rust file below a folder, its tests aside.
fn rust_files(folder: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() && name != "tests" {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|end| end == "rs") && name != "tests.rs" {
            found.push(fs::read_to_string(&path).unwrap());
        }
    }
}

/// Whether a crate among these has a public function or type whose name holds a word.
fn is_public(folders: &[PathBuf], word: &str) -> bool {
    let mut files = Vec::new();
    for folder in folders {
        rust_files(&folder.join("src"), &mut files);
    }
    let mut lines = files.iter().flat_map(|file| file.lines());
    lines.any(|line| {
        let item = line.trim_start().strip_prefix("pub ");
        let item = item.unwrap_or_default().to_lowercase();
        let kinds = ["fn ", "struct ", "enum ", "trait ", "mod ", "use "];
        kinds.iter().any(|kind| item.starts_with(kind)) && item.contains(word)
    })
}

/// Checks that a case without a file failed for a reason of the candidate's own.
fn failed_inside(name: &str, case: &Case, folders: &[PathBuf]) {
    if let Some(operation) = &case.missing {
        assert!(
            !is_public(folders, operation),
            "{name}: the candidate does have {operation}"
        );
        return;
    }
    if let (Some(_), Some(place)) = (&case.panicked, &case.place) {
        let (file, _) = place.rsplit_once(':').unwrap();
        let own = folders
            .iter()
            .any(|folder| Path::new(file).starts_with(folder));
        assert!(own, "{name}: the panic came from {file}");
        return;
    }
    let (Some(_), Some(function)) = (&case.failed, &case.function) else {
        panic!("{name}: the report gives no error of the candidate: {case:?}");
    };
    let parts: Vec<_> = function.split("::").collect();
    let own = |folder: &&PathBuf| {
        let folder = folder.file_name().unwrap().to_string_lossy();
        let krate = parts[0].replace('_', "-");
        folder
            .rsplit_once('-')
            .is_some_and(|(name, _)| name == krate)
    };
    let folder = folders.iter().find(own);
    let folder = folder.unwrap_or_else(|| panic!("{name}: {function} is not the candidate's"));
    let last = format!("fn {}", parts.last().unwrap());
    assert!(
        is_public(std::slice::from_ref(folder), &last.to_lowercase()[3..]),
        "{name}: {function} is not public"
    );
}

/// The packages of a candidate in the lockfile that built it.
fn locked(start: &str) -> BTreeSet<Package> {
    let lockfile = text("tests/exact-kernels/Cargo.lock");
    let entries = lockfile.split("[[package]]").skip(1);
    let packages = entries.map(|entry| {
        let value = |key: &str| {
            let start = format!("{key} = \"");
            let line = entry.lines().find_map(|line| line.strip_prefix(&start));
            line.unwrap_or_default().trim_end_matches('"').to_owned()
        };
        Package {
            name: value("name"),
            version: value("version"),
            sha256: value("checksum"),
        }
    });
    packages
        .filter(|package| package.name.starts_with(start))
        .collect()
}

#[test]
fn permissive_candidates() {
    let report: Report =
        serde_json::from_str(&text("reports/exact_kernel_candidates.json")).unwrap();
    assert_eq!(
        report.run,
        text("target/exact-kernels/run"),
        "the report is not from this run"
    );
    let fixture = text("tests/fixtures/brep/conformance.json");
    assert_eq!(report.fixture.sha256, digest(fixture.as_bytes()));
    let cases: Vec<Value> = serde_json::from_str(&fixture).unwrap();
    let cases: BTreeSet<_> = cases
        .iter()
        .map(|case| case["name"].as_str().unwrap().to_owned())
        .collect();
    let names = CANDIDATES.iter().map(|(name, _)| *name).chain([CONTROL]);
    assert_eq!(
        report
            .kernels
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        names.collect()
    );

    // Each verdict is found again on the stored files.
    let judge = cargo(&[
        "build",
        "--locked",
        "--message-format",
        "json",
        "-p",
        "occt-adapter",
        "--example",
        "judge",
    ]);
    let mut judge = judge.lines().filter_map(|line| {
        let message: Value = serde_json::from_str(line).unwrap();
        message["executable"].as_str().map(PathBuf::from)
    });
    let folder = root().join("target/exact-kernels");
    let mut command = Command::new(judge.next_back().unwrap());
    let judged = command
        .arg(folder.join("occt"))
        .arg(root().join("tests/fixtures/brep/conformance.json"))
        .arg(folder.join("files"));
    let judged = judged.output().unwrap();
    assert!(
        judged.status.success(),
        "{}",
        String::from_utf8_lossy(&judged.stderr)
    );
    let judged = String::from_utf8(judged.stdout).unwrap();
    let judged = judged.lines().map(|line| {
        let line: Value = serde_json::from_str(line).unwrap();
        let word = |key: &str| line[key].as_str().unwrap().to_owned();
        let passed = line["passed"].as_bool().unwrap();
        ((word("kernel"), word("case")), passed)
    });
    let judged: BTreeMap<_, _> = judged.collect();

    for (name, kernel) in &report.kernels {
        let found: BTreeSet<_> = kernel.cases.keys().cloned().collect();
        assert_eq!(found, cases, "{name} has not a result for every case");
        let start = CANDIDATES.iter().find(|(candidate, _)| candidate == name);
        let folders = match start {
            Some((_, start)) => {
                assert_eq!(kernel.lockfile, "tests/exact-kernels/Cargo.lock");
                let packages: BTreeSet<_> = kernel.packages.iter().cloned().collect();
                assert_eq!(packages, locked(start), "{name} is not what was locked");
                let own = |package: &&Package| package.version == kernel.version;
                assert!(packages.iter().any(|package| own(&package)), "{name}");
                sources(&kernel.packages)
            }
            None => {
                let script = text(&kernel.lockfile);
                let [package] = kernel.packages.as_slice() else {
                    panic!("the control is one package");
                };
                let release = kernel.version.replace('.', "_");
                assert!(script.contains(&format!("\nrelease={release}\n")));
                assert!(script.contains(&format!("\nsha256={}\n", package.sha256)));
                Vec::new()
            }
        };
        for (case_name, case) in &kernel.cases {
            let at = format!("{name} on {case_name}");
            let Some(file) = &case.file else {
                assert!(!case.passed, "{at} passes without a file");
                failed_inside(&at, case, &folders);
                continue;
            };
            let key = (name.clone(), case_name.clone());
            assert_eq!(judged.get(&key), Some(&case.passed), "{at} is judged anew");
            if name != CONTROL {
                // The control writes its files again, and each has the time in it.
                let bytes = fs::read(folder.join("files").join(file.trim_start_matches("files/")));
                assert_eq!(
                    case.sha256.as_deref(),
                    Some(digest(&bytes.unwrap()).as_str())
                );
            }
            assert!(
                case.passed || case.reason.is_some(),
                "{at} fails unexplained"
            );
        }
    }
    let control = &report.kernels[&report.control];
    assert_eq!(report.control, CONTROL);
    assert!(
        control.cases.values().all(|case| case.passed),
        "{control:?}"
    );

    let setting: Value = serde_json::from_str(&text("configs/exact_kernel_slot.json")).unwrap();
    let setting = setting["store_signed"].as_str();
    assert!(
        slot_is_filled(&report, setting),
        "the store-signed build has {setting:?} where {:?} is right",
        chosen(&report)
    );
    // That build is made with this very setting, and has no part of OCCT.
    let settings = store_signed_settings();
    let named = settings
        .iter()
        .skip_while(|word| *word != "--features")
        .nth(1);
    assert_eq!(named.map(String::as_str), chosen(&report));
    let settings: Vec<_> = settings.iter().map(String::as_str).collect();
    let (tree, program) = built(&settings);
    assert!(!has_occt(&tree, &program), "OCCT is in the build: {tree}");
    // A candidate that passed would have to be in the slot, and nobody would have to buy a licence.
    let mut passing = report;
    let candidate = passing.kernels.get_mut("monstertruck").unwrap();
    for case in candidate.cases.values_mut() {
        case.passed = true;
    }
    assert!(!slot_is_filled(&passing, None));
    assert!(!slot_is_filled(&passing, Some("monstertruck")));
    passing.store_signed = Some("monstertruck".to_owned());
    passing.needs_commercial_licence = false;
    assert!(slot_is_filled(&passing, Some("monstertruck")));
    assert!(!slot_is_filled(&passing, None));
}
