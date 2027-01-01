//! Jobs that go wrong on purpose, which only a test build can make them do.

#![cfg(feature = "fault-injection")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use application_native::Mobile;

const ORGANIC: &str =
    r#"{"mode": "organic", "format": "stl", "markerSide": 60, "markerLevel": false}"#;

/// An application with the photographs of a printed marker and the faults of `trial`.
fn opened(name: &str, trial: &str) -> (PathBuf, Mobile) {
    let folder = std::env::temp_dir().join(format!("application-{name}-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("data")).unwrap();
    std::fs::write(folder.join("data/trial.json"), trial).unwrap();
    let places = [folder.join("data"), folder.join("libraries")];
    let [data, libraries] = places.map(|place| place.to_str().unwrap().to_owned());
    let program = env!("CARGO_BIN_EXE_application-native");
    let mobile = Mobile::open(&data, &libraries, None, Some(program)).unwrap();
    let photo =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/marker/marker.png");
    mobile.add_photo("marker", &std::fs::read(photo).unwrap());
    (folder, mobile)
}

#[test]
fn a_job_without_memory_goes_on_elsewhere() {
    // A photograph that does not decode is rejected by its name, so the memory halts a job only where decoding fits and a later stage does not.
    let mut probed = (1..64).map(|mebibytes: u64| {
        let trial = format!(r#"{{"memory": {}}}"#, mebibytes << 20);
        let (folder, mobile) = opened(&format!("halted-{mebibytes}"), &trial);
        let told = mobile.submit(ORGANIC).unwrap();
        println!("{mebibytes} MiB: {told}");
        (folder, mobile, told)
    });
    let found = probed.find(|(.., told)| !told.contains(r#""state":"failed""#));
    let (folder, mobile, told) = found.unwrap();
    assert!(told.contains(r#""state":"halted""#), "{told}");
    assert!(told.contains("bytes of memory"), "{told}");
    let saved = folder.join("job.p2s-job");
    let saved = saved.to_str().unwrap();
    mobile.save("bundle", saved).unwrap();
    let (other, roomy) = opened("roomy", "{}");
    let told = roomy.bring(saved).unwrap();
    assert!(told.contains(r#""action":"rerun""#), "{told}");
    let told = roomy.take("rerun").unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    for folder in [folder, other] {
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

#[test]
fn a_lost_device_leaves_the_work_to_the_cpu() {
    let (folder, mobile) = opened("lost", r#"{"backend": "cpu;lose=1;reacquire=fail"}"#);
    let told = mobile.submit(ORGANIC).unwrap();
    assert!(told.contains(r#""state":"completed""#), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_blend_that_no_mesh_holds_is_named() {
    let (folder, mobile) = opened("blend", r#"{"further": [{"chamfer": 0.1}]}"#);
    let level = r#""markerLevel": true, "depth": 5"#;
    let choices = ORGANIC.replace(r#""markerLevel": false"#, level);
    let told = mobile
        .submit(&choices.replace("organic", "parametric"))
        .unwrap();
    println!("{told}");
    assert!(told.contains("chamfer 1"), "{told}");
    std::fs::remove_dir_all(&folder).unwrap();
}
