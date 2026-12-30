//! One whole job through the program, whose stages run in helper processes of it.

use std::path::Path;
use std::process::Command;

#[test]
fn a_photograph_becomes_a_printable_file() {
    let folder = std::env::temp_dir().join(format!("application-native-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // A photograph of a printed marker, which gives the job its scale.
    let photo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/calibration/images/photo-dict-6x6-250-iphone.png");
    let output = folder.join("marker.3mf");
    let ran = Command::new(env!("CARGO_BIN_EXE_application-native"))
        .args([
            folder.join("data"),
            folder.join("libraries"),
            output.clone(),
            "40".into(),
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
