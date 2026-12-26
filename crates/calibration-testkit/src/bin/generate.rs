//! Writes the rendered calibration fixtures, their images, and the accepted ranges that follow from them.
//!
//! `generate` is run from the root of the workspace. The photographs and their entries come from `tests/fixtures/calibration/photographs.json`, which it copies into the manifest.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use calibration_testkit::fixtures::{Fixture, Manifest, Origin, load, save_grey, sensors};
use core_contracts::limits::Limits;
use ingestion_calibration::conditions::{
    AcceptedConditions, AcceptedRange, Bound, Condition, JudgedType, Measured,
};
use ingestion_calibration::settings::Settings;
use ingestion_calibration::signals::Rules;
use ingestion_calibration::support::QualifiedSensors;

use Condition::{Contrast, SpanPx, TiltDegrees, ViewAngleDegrees};

/// The object's sizes in millimetres, a factor of more than three apart.
const SIZES: [f64; 3] = [25.0, 100.0, 400.0];

/// The limits of one type of signal: each condition with its least and greatest accepted value.
struct Plan {
    signal: JudgedType,
    limits: &'static [(Condition, Option<f64>, Option<f64>)],
    /// A condition inside every range, and one in which the signal misses the bar.
    inside: &'static [f64],
    outside: &'static [f64],
    samples: u32,
}

const PLANS: [Plan; 3] = [
    Plan {
        signal: JudgedType::MarkedMeasurement,
        limits: &[
            (SpanPx, Some(450.0), None),
            (ViewAngleDegrees, Some(20.0), Some(120.0)),
        ],
        inside: &[1000.0, 60.0],
        outside: &[300.0, 60.0],
        samples: 4,
    },
    Plan {
        signal: JudgedType::PickedMeasurement,
        limits: &[(SpanPx, Some(500.0), None), (TiltDegrees, None, Some(60.0))],
        inside: &[1000.0, 30.0],
        outside: &[300.0, 30.0],
        samples: 2,
    },
    Plan {
        signal: JudgedType::PrintedTarget,
        limits: &[
            (SpanPx, Some(60.0), None),
            (TiltDegrees, None, Some(60.0)),
            (Contrast, Some(0.25), None),
            (ViewAngleDegrees, Some(10.0), Some(90.0)),
        ],
        inside: &[120.0, 45.0, 0.7, 45.0],
        outside: &[30.0, 45.0, 0.7, 0.2],
        samples: 8,
    },
];

/// Every combination of the limits, a condition without a limit at one end only having the other.
fn combinations(plan: &Plan) -> Vec<Vec<f64>> {
    let mut all = vec![Vec::new()];
    for (_, least, greatest) in plan.limits {
        let ends: Vec<_> = least.iter().chain(greatest).collect();
        all = all
            .iter()
            .flat_map(|begun| {
                ends.iter()
                    .map(|end| begun.iter().copied().chain([**end]).collect())
            })
            .collect();
    }
    all
}

fn slug(signal: JudgedType) -> &'static str {
    match signal {
        JudgedType::MarkedMeasurement => "marked",
        JudgedType::PickedMeasurement => "picked",
        JudgedType::PrintedTarget => "target",
        JudgedType::DepthPrior => "depth",
    }
}

fn rendered() -> Vec<Fixture> {
    let mut all = Vec::new();
    for plan in &PLANS {
        let families: &[Option<&str>] = match plan.signal {
            JudgedType::PrintedTarget => &[Some("DICT_6X6_250"), Some("tag36h11")],
            _ => &[None],
        };
        let mut cases = combinations(plan);
        cases.extend([plan.inside.to_vec(), plan.outside.to_vec()]);
        for family in families {
            for (number, values) in cases.iter().enumerate() {
                let kind = family.map_or_else(String::new, |family| {
                    format!("-{}", family.to_lowercase().replace('_', "-"))
                });
                let stem = format!("{}{kind}-{number}", slug(plan.signal));
                for size in SIZES {
                    all.push(Fixture {
                        name: format!("{stem}-{size}mm"),
                        signal: plan.signal,
                        family: family.map(str::to_owned),
                        origin: Origin::Rendered,
                        object_size_mm: size,
                        nominal_size: false,
                        sample_count: plan.samples,
                        conditions: plan
                            .limits
                            .iter()
                            .map(|(condition, _, _)| *condition)
                            .zip(values.iter().copied())
                            .collect(),
                        range_mm: None,
                        depth_error: None,
                        // The photographs of a target do not show how large it is, so the sizes share them.
                        images: family.map_or_else(Vec::new, |_| {
                            (0..2).map(|index| format!("{stem}-{index}.png")).collect()
                        }),
                        photo: None,
                    });
                }
            }
        }
    }
    // The ranges of a depth sensor's record: near both ends, where the readings with their error still lie in it, and between them. A reading off by a tenth less than the bar passes, and one off by a tenth more does not.
    for size in SIZES {
        for (number, (range, error)) in [
            (300.0, 0.009),
            (2970.0, 0.009),
            (1000.0, 0.009),
            (1000.0, 0.011),
        ]
        .into_iter()
        .enumerate()
        {
            all.push(Fixture {
                name: format!("depth-{number}-{size}mm"),
                signal: JudgedType::DepthPrior,
                family: None,
                origin: Origin::Rendered,
                object_size_mm: size,
                nominal_size: false,
                sample_count: 96 * 128,
                conditions: BTreeMap::new(),
                range_mm: Some(range),
                depth_error: Some(error),
                images: Vec::new(),
                photo: None,
            });
        }
    }
    all
}

fn main() -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    let read = |path: &str| fs::read_to_string(path).map_err(|error| format!("{path}: {error}"));
    let limits = Limits::parse(&read("configs/limits.json")?).map_err(|error| error.to_string())?;
    let settings = Settings::read(&limits).map_err(|error| error.to_string())?;
    let mark_error = limits
        .scalar("mark_error_max", "pixels")
        .map_err(|error| error.to_string())?;
    let folder = Path::new("tests/fixtures/calibration");
    let images = folder.join("images");
    fs::create_dir_all(&images).map_err(text)?;

    let fixtures = rendered();
    let everything = AcceptedConditions { ranges: Vec::new() };
    let mut errors = BTreeMap::new();
    let mut written = BTreeMap::new();
    for fixture in &fixtures {
        if fixture
            .images
            .iter()
            .any(|name| !written.contains_key(name))
        {
            for (name, image) in fixture.images.iter().zip(fixture.render()) {
                save_grey(&images.join(name), &image)?;
                written.insert(name.clone(), image);
            }
        }
        let own = load(folder, fixture)?;
        let qualified = sensors(fixture, 300.0, 3000.0);
        let rules = Rules {
            settings: &settings,
            conditions: &everything,
            sensors: &qualified,
        };
        let judged = fixture.judge(rules, &own, mark_error)?;
        println!("{} {:?}", fixture.name, judged.error);
        errors.insert(fixture.name.clone(), judged.error);
    }

    let mut ranges = Vec::new();
    for plan in &PLANS {
        for (condition, least, greatest) in plan.limits {
            let bound = |limit: &Option<f64>| {
                limit.map(|value| {
                    let at = fixtures.iter().filter(|fixture| {
                        fixture.signal == plan.signal
                            && fixture.conditions.get(condition) == Some(&value)
                    });
                    // The fixture outside the ranges shares some of their limits, and its error belongs to none.
                    let accepted =
                        at.filter(|fixture| fixture.conditions.values().ne(outside(plan).values()));
                    let measured = accepted.filter_map(|fixture| {
                        Some(Measured {
                            fixture: fixture.name.clone(),
                            error: errors.get(&fixture.name).copied().flatten()?,
                        })
                    });
                    Bound {
                        value,
                        measured: measured.collect(),
                    }
                })
            };
            ranges.push(AcceptedRange {
                signal: plan.signal,
                condition: *condition,
                least: bound(least),
                greatest: bound(greatest),
            });
        }
    }
    let conditions = AcceptedConditions { ranges };
    let photographs: Manifest =
        serde_json::from_str(&read("tests/fixtures/calibration/photographs.json")?)
            .map_err(|error| error.to_string())?;
    let manifest = Manifest {
        fixtures: fixtures.into_iter().chain(photographs.fixtures).collect(),
    };
    let none = QualifiedSensors::default();
    for fixture in manifest
        .fixtures
        .iter()
        .filter(|fixture| fixture.origin == Origin::Photograph)
    {
        let judged = fixture.judge(
            Rules {
                settings: &settings,
                conditions: &conditions,
                sensors: &none,
            },
            &load(folder, fixture)?,
            mark_error,
        )?;
        println!("{} {judged:?}", fixture.name);
    }
    let store = |path: &Path, text: Result<String, serde_json::Error>| {
        fs::write(path, text.map_err(|error| error.to_string())? + "\n")
            .map_err(|error| error.to_string())
    };
    store(
        &folder.join("manifest.json"),
        serde_json::to_string_pretty(&manifest),
    )?;
    store(
        Path::new("configs/calibration_conditions.json"),
        serde_json::to_string_pretty(&conditions),
    )
}

fn outside(plan: &Plan) -> BTreeMap<Condition, f64> {
    plan.limits
        .iter()
        .map(|(condition, _, _)| *condition)
        .zip(plan.outside.iter().copied())
        .collect()
}
