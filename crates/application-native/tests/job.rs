//! One whole job through the program, whose stages run in helper processes of it.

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
