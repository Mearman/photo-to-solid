//! One whole job through the program, whose stages run in helper processes of it.

use std::path::Path;
use std::process::Command;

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
