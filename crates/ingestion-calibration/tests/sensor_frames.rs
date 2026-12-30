//! The raw frames that `scripts/make_sensor_frames.py` renders, read into the core's depth and pose.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ingestion_calibration::sensor_frames::{Interface, RawFrame, read};
use serde_json::Value;

fn numbers<const N: usize>(value: &Value) -> [f64; N] {
    let listed: Vec<f64> = serde_json::from_value(value.clone()).unwrap();
    listed.try_into().unwrap()
}

fn bytes(hex: &str) -> Vec<u8> {
    let digits = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(digits).collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn frames() -> Vec<(RawFrame, Value)> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/sensor/bowl.json"
    );
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let listed = fixture["frames"].as_array().unwrap();
    let raw = |raw: &Value| RawFrame {
        interface: if raw["interface"] == "arkit" {
            Interface::ArKit
        } else {
            Interface::ArCore
        },
        sensor_model: raw["sensor_model"].as_str().unwrap().to_owned(),
        depth_size: ["width", "height"].map(|name| raw[name].as_u64().unwrap() as usize),
        image_size: ["image_width", "image_height"]
            .map(|name| raw[name].as_u64().unwrap() as usize),
        intrinsics: numbers(&raw["intrinsics"]),
        depth: bytes(raw["depth"].as_str().unwrap()),
        pose: serde_json::from_value(raw["pose"].clone()).unwrap(),
    };
    listed
        .iter()
        .map(|frame| (raw(&frame["raw"]), frame["truth"].clone()))
        .collect()
}

#[test]
fn rendered_frames_keep_depth_poses_and_intrinsics() {
    for (raw, truth) in frames() {
        let view = read(&raw).unwrap();
        assert_eq!(view.sensor_model, raw.sensor_model);
        let depth: Vec<f64> = serde_json::from_value(truth["depth"].clone()).unwrap();
        assert!(
            view.depth
                .iter()
                .zip(&depth)
                .all(|(a, b)| close(f64::from(*a), *b))
                && view.depth.len() == depth.len()
        );
        for (row, expected) in view
            .rotation
            .iter()
            .zip(truth["rotation"].as_array().unwrap())
        {
            assert!(
                row.iter()
                    .zip(numbers::<3>(expected))
                    .all(|(a, b)| close(*a, b))
            );
        }
        assert!(
            view.translation
                .iter()
                .zip(numbers::<3>(&truth["translation"]))
                .all(|(a, b)| close(*a, b))
        );
        assert!(close(
            view.depth_focal_px,
            truth["depth_focal_px"].as_f64().unwrap()
        ));
        assert!(close(
            view.image_focal_px,
            truth["image_focal_px"].as_f64().unwrap()
        ));
        assert!(
            view.principal_point
                .iter()
                .zip(numbers::<2>(&truth["principal_point"]))
                .all(|(a, b)| close(*a, b))
        );
    }
}

#[test]
fn a_frame_of_another_length_is_refused() {
    let (raw, _) = frames().remove(0);
    let mut short = raw.clone();
    short.depth.pop();
    assert!(read(&short).is_err());
    let mut posed = raw;
    posed.pose.pop();
    assert!(read(&posed).is_err());
}
