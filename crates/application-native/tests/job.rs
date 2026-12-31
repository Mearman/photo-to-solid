//! One whole job through the program, whose stages run in helper processes of it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use application_native::Mobile;

#[test]
fn a_photograph_becomes_a_printable_file() {
    let folder = std::env::temp_dir().join(format!("application-native-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // A photograph of a printed marker, which gives the job its scale.
    let photo =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/marker/marker.png");
    let output = folder.join("marker.3mf");
    let ran = Command::new(env!("CARGO_BIN_EXE_application-native"))
        .args([
            folder.join("data"),
            folder.join("libraries"),
            output.clone(),
            "60".into(),
            photo,
        ])
        .output()
        .unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(std::fs::metadata(&output).unwrap().len() > 0);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_benchmark_tells_the_time_of_the_exchange() {
    let folder = std::env::temp_dir().join(format!("application-benchmark-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let photo =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/marker/marker.png");
    let ran = Command::new(env!("CARGO_BIN_EXE_application-native"))
        .args(["--benchmark", "organic"])
        .args([folder.join("data"), folder.join("libraries"), photo])
        .output()
        .unwrap();
    let told = String::from_utf8(ran.stdout).unwrap();
    let time = |name: &str| {
        let (_, rest) = told.split_once(&format!("\"{name}\": ")).expect(&told);
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u64>().unwrap()
    };
    // The stages run one after another, each in a process of its own, whose times reach the orchestrator.
    assert!(time("digests") > 0 && time("storage") > 0, "{told}");
    assert!(
        time("digests") + time("storage") < time("elapsed"),
        "{told}"
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

/// An application of its own with the photograph of the printed marker, which reaches from 0.3125 to 0.6875 of either side.
fn opened(name: &str) -> (PathBuf, Mobile) {
    let folder = std::env::temp_dir().join(format!("application-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let places = [folder.join("data"), folder.join("libraries")];
    let [data, libraries] = places.map(|place| place.to_str().unwrap().to_owned());
    let program = env!("CARGO_BIN_EXE_application-native");
    let mobile = Mobile::open(&data, &libraries, Some(program)).unwrap();
    let photo =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/marker/marker.png");
    mobile.add_photo("marker", &std::fs::read(photo).unwrap());
    (folder, mobile)
}

/// The ends of the middle row of the object in a picture of 24 bits, as shares of its sides.
fn ends(picture: &[u8]) -> [f64; 4] {
    let number = |at: usize| u32::from_le_bytes(picture[at..at + 4].try_into().unwrap()) as usize;
    let (start, width, height) = (number(10), number(18), number(22));
    let row = (width * 3).next_multiple_of(4);
    let middle = &picture[start + height / 2 * row..][..width * 3];
    let object = |at: &usize| middle[at * 3] != middle[0];
    let first = (0..width).find(object).unwrap();
    let last = (0..width).rev().find(object).unwrap();
    let share = |at: usize| (at as f64 + 0.5) / width as f64;
    let middle = 0.5 - 0.5 / height as f64;
    [share(first), middle, share(last), middle]
}

#[test]
fn a_length_measured_on_the_object_sets_its_scale() {
    let (folder, mobile) = opened("measured");
    let told = mobile
        .submit(r#"{"mode": "organic", "format": "stl", "markerLevel": false}"#)
        .unwrap();
    assert!(told.contains(r#""measurable":true"#), "{told}");
    let picture = folder.join("object.bmp");
    mobile.object(0, picture.to_str().unwrap()).unwrap();
    let ends = ends(&std::fs::read(&picture).unwrap());
    // Two places near each other are no measurement of the object, and the user learns why.
    let near = [0.49, ends[1], 0.51, ends[3]];
    let told = mobile.measure(0, &near, 80.0).unwrap();
    assert!(told.contains("is accurate enough"), "{told}");
    let told = mobile.measure(0, &ends, 80.0).unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn half_of_one_photograph_gets_exact_faces() {
    let (folder, mobile) = opened("hybrid");
    let told = mobile.submit(
        r#"{"mode": "hybrid", "format": "stl", "depth": 5, "markerSide": 60, "markerLevel": true,
            "regions": [{"photo": 0, "corners": [[0.3, 0.3], [0.5, 0.3], [0.5, 0.7], [0.3, 0.7]]}]}"#,
    );
    let told = told.unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

const PART: &str =
    r#"{"mode": "parametric", "format": "stl", "depth": 5, "markerSide": 60, "markerLevel": true}"#;

/// The application over the same data, as if it were started again.
fn reopened(folder: &Path) -> Mobile {
    let places = [folder.join("data"), folder.join("libraries")];
    let [data, libraries] = places.map(|place| place.to_str().unwrap().to_owned());
    let program = env!("CARGO_BIN_EXE_application-native");
    Mobile::open(&data, &libraries, Some(program)).unwrap()
}

/// Every file of the store whose path holds this folder.
fn kept(folder: &Path, within: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut open = vec![folder.join("data")];
    while let Some(next) = open.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else if path.iter().any(|part| part == within) {
                files.push(path);
            }
        }
    }
    assert!(!files.is_empty(), "the store has no {within}");
    files
}

#[test]
fn the_log_names_each_stage_and_its_process() {
    let (folder, mobile) = opened("log");
    let told = mobile.submit(PART).unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    let log = std::fs::read_to_string(folder.join("data/log.txt")).unwrap();
    let launched = log.lines().filter(|line| line.starts_with("launch "));
    let stages: Vec<&str> = launched
        .filter_map(|line| line.split(" for ").nth(1)?.split(' ').next())
        .filter(|work| *work != "image-decoding")
        .collect();
    let wanted = [
        "ingestion-and-masking",
        "camera-and-scale-calibration",
        "geometry-reconstruction",
        "solidifying-and-printability",
        "export",
    ];
    assert_eq!(stages, wanted, "{log}");
    assert!(log.contains("started process"), "{log}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_damaged_record_is_reported_and_leaves_the_application_usable() {
    let (folder, mobile) = opened("damaged");
    mobile.submit(PART).unwrap();
    drop(mobile);
    for record in kept(&folder, "manifest") {
        std::fs::write(record, "no record").unwrap();
    }
    let mobile = reopened(&folder);
    let told = mobile.standing().unwrap();
    assert!(told.contains("is damaged"), "{told}");
    let photo =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/marker/marker.png");
    mobile.add_photo("marker", &std::fs::read(photo).unwrap());
    let told = mobile.submit(PART).unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_job_names_what_it_lost() {
    let (folder, mobile) = opened("evicted");
    mobile.submit(PART).unwrap();
    drop(mobile);
    for blob in kept(&folder, "blobs") {
        std::fs::remove_file(blob).unwrap();
    }
    let told = reopened(&folder).standing().unwrap();
    assert!(told.contains(r#""state":"artefact-evicted""#), "{told}");
    assert!(told.contains("missing or unreadable"), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[cfg(unix)]
#[test]
fn a_refused_write_is_named_and_the_job_can_go_on_later() {
    use std::os::unix::fs::PermissionsExt;

    let (folder, mobile) = opened("refused");
    let mut folders = Vec::new();
    let mut open = vec![folder.join("data/durable")];
    while let Some(next) = open.pop() {
        let entries = std::fs::read_dir(&next).unwrap();
        open.extend(
            entries
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.is_dir()),
        );
        folders.push(next);
    }
    let allow = |mode| {
        for folder in &folders {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    allow(0o500);
    let told = mobile.submit(PART).unwrap();
    allow(0o700);
    assert!(told.contains(r#""state":"storage-error""#), "{told}");
    assert!(told.contains("ermission denied"), "{told}");
    let told = mobile.submit(PART).unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_mesh_takes_the_place_of_an_exact_file_that_fails() {
    // The folder of the libraries holds no exact kernel.
    let (folder, mobile) = opened("exact");
    let told = mobile.submit(&PART.replace("stl", "step")).unwrap();
    assert!(told.contains(r#""state":"awaiting-choice""#), "{told}");
    assert!(
        told.contains("Save a mesh in place of the exact file"),
        "{told}"
    );
    let told = mobile.take("export-stl").unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    // A delivery that fails names its destination and the reason.
    let missing = folder.join("missing");
    let refused = mobile.export_to(missing.join("solid.stl").to_str().unwrap());
    let refused = refused.unwrap_err();
    assert!(refused.contains(missing.to_str().unwrap()), "{refused}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_length_of_zero_is_refused_as_a_signal() {
    let (folder, mobile) = opened("zero");
    let told = mobile.submit(&PART.replace("60", "0")).unwrap();
    assert!(told.contains("not above zero"), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_job_is_deleted_once_the_user_is_sure() {
    let (folder, mobile) = opened("deleted");
    mobile.submit(PART).unwrap();
    let told = mobile.take("storage").unwrap();
    let mut actions = told
        .split(r#""action":""#)
        .filter_map(|rest| rest.split('"').next());
    let action = actions.find(|action| action.starts_with("delete-job-"));
    let action = action.unwrap().to_owned();
    let told = mobile.take(&action).unwrap();
    assert!(told.contains("Delete it for good"), "{told}");
    let told = mobile.take(&format!("sure-{action}")).unwrap();
    assert!(told.contains("no job yet"), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}
