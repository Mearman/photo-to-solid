//! The suite `fiducial` of T-005.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::array::from_fn;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use calibration_testkit::fixtures::{Manifest, Origin, load_grey};
use calibration_testkit::render::{Sheet, Shot, looking, photograph, shown, tones, turned};
use core_contracts::limits::Limits;
use fiducial::{CELLS, Detection, Family, GreyImage, Point, detect, distance};
use ingestion_calibration::geometry::rotation;
use serde::Deserialize;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn calibration() -> PathBuf {
    root().join("tests/fixtures/calibration")
}

fn corner_error_max() -> f64 {
    let text = fs::read_to_string(root().join("configs/limits.json")).unwrap();
    Limits::parse(&text)
        .unwrap()
        .scalar("corner_error_max", "pixels")
        .unwrap()
}

/// One marker as the reference detectors or the render give it.
#[derive(Debug, Deserialize)]
struct Known {
    family: String,
    identifier: u32,
    corners: [Point; 4],
}

fn off(a: &[Point; 4], b: &[Point; 4]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| distance(*a, *b))
        .fold(0.0, f64::max)
}

/// Checks that exactly the known markers are found, each with its corners in the right order and place.
fn assert_found(name: &str, found: &[Detection], known: &[Known]) {
    let limit = corner_error_max();
    assert_eq!(found.len(), known.len(), "{name}: {found:?}");
    for marker in known {
        let own = found.iter().filter(|own| {
            own.family.name() == marker.family && own.identifier == marker.identifier
        });
        let nearest = own
            .map(|own| off(&own.corners, &marker.corners))
            .fold(f64::INFINITY, f64::min);
        assert!(
            nearest <= limit,
            "{name}: {} {} is {nearest} pixels off",
            marker.family,
            marker.identifier
        );
    }
}

fn shot(degrees: f64, distance: f64) -> Shot {
    Shot {
        camera: looking(degrees, distance, 1200.0, [320.0, 320.0]),
        width: 640,
        height: 640,
        tones: tones(0.7),
        distortion: 0.0,
        noise: 2.0,
        seed: 3,
    }
}

/// Dark shapes of many sizes on a bright ground, squares among them, and the outlines of markers with no valid code.
fn clutter() -> GreyImage {
    let mut pixels = vec![210_u8; 640 * 640];
    let mut state = 11_u32;
    let mut next = |below: u32| {
        // The generator of ANSI C, whose high bits are good enough here.
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) % below
    };
    for shape in 0..160 {
        let [left, top, width] = [next(600), next(600), 8 + next(60)];
        let height = if shape % 3 == 0 { width } else { 8 + next(60) };
        let tone = next(256) as u8;
        for row in top..(top + height).min(640) {
            for column in left..(left + width).min(640) {
                pixels[(row * 640 + column) as usize] = tone;
            }
        }
    }
    GreyImage::new(640, 640, pixels).unwrap()
}

#[test]
fn detects_both_families() {
    // Rendered targets, against the corners of the render.
    let mut seen = BTreeSet::new();
    for family in Family::ALL {
        for degrees in [30.0, 45.0, 60.0] {
            let sheets = [(-0.8, 5), (0.8, 87)].map(|(across, identifier)| {
                let mut sheet = Sheet::flat(family, identifier, 1.0);
                sheet.corner[1] += across;
                turned(&rotation([0.0, 0.0, 0.3]), sheet)
            });
            let shot = shot(degrees, 7.0);
            let known: Vec<_> = sheets
                .iter()
                .map(|sheet| Known {
                    family: family.name().to_owned(),
                    identifier: sheet.identifier,
                    corners: sheet.corners().map(|corner| shown(&shot, corner)),
                })
                .collect();
            let name = format!("{} at {degrees} degrees", family.name());
            assert_found(&name, &detect(&photograph(&sheets, &shot)), &known);
        }
    }

    // The stored images, photographs among them, against the reference detectors.
    let stored: BTreeMap<String, Vec<Known>> = serde_json::from_str(
        &fs::read_to_string(calibration().join("reference_corners.json")).unwrap(),
    )
    .unwrap();
    let manifest: Manifest =
        serde_json::from_str(&fs::read_to_string(calibration().join("manifest.json")).unwrap())
            .unwrap();
    for fixture in &manifest.fixtures {
        for image in &fixture.images {
            seen.insert((
                fixture.family.clone().unwrap(),
                fixture.origin == Origin::Photograph,
            ));
            assert!(!stored[image].is_empty(), "{image} shows no target");
        }
    }
    assert_eq!(
        seen.len(),
        4,
        "both families are rendered and photographed: {seen:?}"
    );
    for (image, known) in &stored {
        assert_found(
            image,
            &detect(&load_grey(&calibration().join("images").join(image)).unwrap()),
            known,
        );
    }

    // Images without a target of either family.
    let negatives = fs::read_dir(calibration().join("negatives")).unwrap();
    let negatives: Vec<_> = negatives.map(|entry| entry.unwrap().path()).collect();
    assert!(!negatives.is_empty());
    for path in negatives {
        assert_eq!(detect(&load_grey(&path).unwrap()), [], "{}", path.display());
    }
    assert_eq!(detect(&clutter()), [], "clutter");
}

/// The side of a cell in [`sheet_of`], in pixels, and the places of a marker with its margin, in cells.
const CELL: usize = 6;
const PLACE: usize = CELLS + 4;

/// Sixteen markers from `first` on, painted cell by cell, each turned clockwise by one quarter more than the one before it.
fn sheet_of(family: Family, first: u32, turns: usize) -> (GreyImage, Vec<Known>) {
    let side = 4 * PLACE * CELL;
    let mut pixels = vec![220_u8; side * side];
    let mut known = Vec::new();
    for identifier in first..(first + 16).min(family.markers()) {
        let place = (identifier - first) as usize;
        let [left, top] = [place % 4, place / 4].map(|place| (place * PLACE + 2) * CELL);
        let mut cells = family.cells(identifier).unwrap();
        let quarters = (place + turns) % 4;
        for _ in 0..quarters {
            // The first column, read from below, becomes the first row.
            cells = std::array::from_fn(|row| {
                std::array::from_fn(|column| cells[CELLS - 1 - column][row])
            });
        }
        for row in 0..CELLS * CELL {
            for column in 0..CELLS * CELL {
                if !cells[row / CELL][column / CELL] {
                    pixels[(top + row) * side + left + column] = 30;
                }
            }
        }
        let [left, top, far] = [left, top, CELLS * CELL].map(|value| value as f64);
        let mut corners = [
            [left, top],
            [left + far, top],
            [left + far, top + far],
            [left, top + far],
        ];
        // The upright marker's first corner has moved on with every turn.
        corners.rotate_left(quarters);
        known.push(Known {
            family: family.name().to_owned(),
            identifier,
            corners,
        });
    }
    (GreyImage::new(side, side, pixels).unwrap(), known)
}

/// The fewest cells in which two markers of a family differ, or a marker and its own turned copy.
fn least_difference(family: Family) -> u32 {
    let markers = || (0..family.markers()).map(|identifier| family.cells(identifier).unwrap());
    let packed = |cells: [[bool; CELLS]; CELLS]| {
        let cells = cells.into_iter().flatten();
        cells.fold(0_u64, |code, white| code << 1 | u64::from(white))
    };
    let upright: Vec<u64> = markers().map(packed).collect();
    let mut least = u32::MAX;
    for (own, mut cells) in markers().enumerate() {
        for turns in 0..4 {
            for (other, code) in upright.iter().enumerate() {
                if (own, turns) != (other, 0) {
                    least = least.min((packed(cells) ^ code).count_ones());
                }
            }
            cells = from_fn(|row| from_fn(|column| cells[CELLS - 1 - column][row]));
        }
    }
    least
}

#[test]
fn whole_families() {
    for family in Family::ALL {
        // Both families were chosen for this distance, so a wrong code comes too close to another. The images below are drawn from the same codes and cannot show one.
        assert_eq!(least_difference(family), 11, "{}", family.name());
        assert_eq!(family.cells(family.markers()), None);
        assert_eq!(Family::named(family.name()), Some(family));
        for first in (0..family.markers()).step_by(16) {
            for turns in 0..4 {
                let (image, known) = sheet_of(family, first, turns);
                assert_found(
                    &format!("{} from {first}, turned by {turns}", family.name()),
                    &detect(&image),
                    &known,
                );
            }
        }
    }
    assert_eq!(Family::Aruco6x6.markers(), 250);
    assert_eq!(Family::Tag36h11.markers(), 587);
}

/// The record of a component that was written without copyleft sources.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanRoom {
    component: String,
    entry_point: String,
    files: BTreeSet<String>,
    sources: Vec<Source>,
    no_copyleft_source: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    title: String,
    url: String,
    licence: String,
}

fn check_record(text: &str) -> Result<(), String> {
    let record: CleanRoom = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let fields = [&record.component, &record.entry_point];
    let sources = record
        .sources
        .iter()
        .flat_map(|source| [&source.title, &source.url, &source.licence]);
    if fields
        .into_iter()
        .chain(sources)
        .any(|field| field.trim().is_empty())
        || record.sources.is_empty()
        || record.files.is_empty()
    {
        return Err("an empty field".to_owned());
    }
    if !record.no_copyleft_source
        || record
            .sources
            .iter()
            .any(|source| source.licence.contains("GPL"))
    {
        return Err("a copyleft source".to_owned());
    }
    let folder = root().join(&record.component);
    if !record.files.contains(&record.entry_point) {
        return Err("an entry point that is no file of the record".to_owned());
    }
    for file in &record.files {
        if !folder.join(file).is_file() {
            return Err(format!("no file {file}"));
        }
    }
    let present = fs::read_dir(folder.join("src")).map_err(|error| error.to_string())?;
    for entry in present {
        let name = format!(
            "src/{}",
            entry
                .map_err(|error| error.to_string())?
                .file_name()
                .to_string_lossy()
        );
        if !record.files.contains(&name) {
            return Err(format!("{name} is not in the record"));
        }
    }
    Ok(())
}

#[test]
fn clean_room_record() {
    let text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("clean-room.json")).unwrap();
    assert_eq!(check_record(&text), Ok(()));
    let changed = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        change(&mut value);
        check_record(&value.to_string())
    };
    assert!(
        changed(&|value| value["sources"][0]["licence"] = "".into()).is_err(),
        "an empty field"
    );
    assert!(
        changed(&|value| value["sources"][0]["licence"] = "GPL-3.0-only".into()).is_err(),
        "a copyleft source"
    );
    assert!(
        changed(&|value| value["no_copyleft_source"] = false.into()).is_err(),
        "no confirmation"
    );
    assert!(
        changed(&|value| value["files"]
            .as_array_mut()
            .unwrap()
            .push("src/none.rs".into()))
        .is_err(),
        "a missing file"
    );
    assert!(
        changed(&|value| drop(value["files"].as_array_mut().unwrap().remove(0))).is_err(),
        "an omitted file"
    );
    assert!(
        changed(&|value| value["entry_point"] = "src/main.rs".into()).is_err(),
        "another entry point"
    );
}

#[test]
fn reference_corners() {
    // Both detectors run again, and fail this test where they are missing or of another version.
    let pins: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root().join("tests/fixtures/setup/tools.json")).unwrap(),
    )
    .unwrap();
    let python = |arguments: &[&str]| {
        let output = Command::new("python3")
            .args(arguments)
            .current_dir(root())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        text
    };
    let versions = python(&[
        "-c",
        "from importlib.metadata import version; print(version('opencv-python-headless'), version('pupil-apriltags'))",
    ]);
    let pinned =
        ["opencv", "apriltag"].map(|tool| pins["linux-ci"][tool].as_str().unwrap().to_owned());
    assert_eq!(versions.trim(), pinned.join(" "));
    let report = python(&["tests/fixtures/calibration/reference.py"]);
    assert!(!report.contains("0 markers"), "{report}");
}
