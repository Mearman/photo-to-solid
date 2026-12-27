//! The contracts, and the committed lists that must agree with the architecture and the plan.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod plan;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use core_contracts::artefact::{
    ArtefactRef, CodecError, ContentAddress, Schema, decode, encode, schema_name,
};
use core_contracts::choices::{
    MarkedRectangle, MarkedRegion, Placement, RouteReport, UserChoices, ViewAxis, ViewUse,
};
use core_contracts::component::contract_version;
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::limits::{LimitValue, Limits};
use core_contracts::names::{
    Capability, ComponentKind, ElementType, ExportFormat, JobState, Notice, ProvenanceTag, Route,
    SignalType, StageKind, Verdict, ViewStatus,
};
use core_contracts::schema::{
    self, ArrayRef, BooleanOperation, BuildSettings, CalibrationResult, CalibrationSignal,
    CameraPose, CameraPoses, Click, ClickPrompts, CompileAttempt, CompileReport, CompiledFace,
    DepthPrior, Diagnostic, ExactKernelRecord, Export, ExportSidecar, Feature, FeatureOperation,
    GateDefect, GatePredicate, GateVerdict, Grid, ImagePoint, Mask, MeasurementEndpoints, Mesh,
    Metric, NormalMap, OccupancyField, OverhangZone, ParametricRepresentation, PickView,
    PrintabilityReport, PrinterThresholds, ProvenanceRegion, ProvenanceTags, RawInput,
    RejectedInput, SignalDecision, SignalReading, SignalVerdict, SignedDistanceField, Sketch,
    SketchCurve, SketchLoop, WallSampling,
};
use core_contracts::stage::{
    CalibrationInput, CalibrationOutput, CalibrationStage, ExportInput, ExportOutput, ExportStage,
    IngestionInput, IngestionOutput, IngestionStage, InvalidDeclaration, PeakEstimate, Progress,
    ReconstructedShape, ReconstructionInput, ReconstructionOutput, ReconstructionStage,
    STAGE_CONTRACT, SolidExport, SolidificationInput, SolidificationOutput, SolidificationStage,
    StageContext, StageDeclaration, StageError,
};
use core_contracts::version::ContractVersion;
use serde_json::{Value, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn parsed(path: &str) -> Value {
    serde_json::from_str(&text(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn strings(value: &Value) -> BTreeSet<String> {
    let items = value.as_array().unwrap();
    let set: BTreeSet<_> = items
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(set.len(), items.len(), "a repeated item in {value}");
    set
}

fn address(seed: u8) -> ContentAddress {
    ContentAddress::from_digest([seed; 32])
}

fn array(element: ElementType, shape: &[u64]) -> ArrayRef {
    ArrayRef {
        address: address(9),
        element,
        shape: shape.to_vec(),
    }
}

fn pose() -> CameraPose {
    CameraPose {
        image: address(1),
        rotation: [[1.0, 0.0, 0.0], [0.0, 0.6, -0.8], [0.0, 0.8, 0.6]],
        translation: [0.1, -0.2, 3.0],
        focal_length_px: 2900.5,
        principal_point: [2016.0, 1512.0],
        reprojection_error_px: Some(0.4),
    }
}

fn point(x: f64) -> ImagePoint {
    ImagePoint {
        image: address(1),
        position: [x, 0.5],
    }
}

fn sketch() -> Sketch {
    Sketch {
        origin: [0.0; 3],
        x_axis: [1.0, 0.0, 0.0],
        normal: [0.0, 0.0, 1.0],
        outer: SketchLoop::Path {
            start: [0.0, 0.0],
            curves: vec![
                SketchCurve::Line { to: [20.0, 0.0] },
                SketchCurve::Arc {
                    through: [25.0, 5.0],
                    to: [20.0, 10.0],
                },
                SketchCurve::Line { to: [0.0, 0.0] },
            ],
        },
        inner: vec![SketchLoop::Circle {
            centre: [15.0, 4.0],
            radius: 1.5,
        }],
    }
}

fn metric(verdict: Verdict, value: Option<f64>) -> Metric {
    Metric { verdict, value }
}

/// Writes one populated example and proves that it reads back equal.
fn survives<T: Schema + PartialEq + std::fmt::Debug>(value: &T) -> (String, Vec<u8>) {
    let bytes = encode(value).unwrap();
    assert_eq!(&decode::<T>(&bytes).unwrap(), value);
    assert_eq!(encode(value).unwrap(), bytes);
    (schema_name(&bytes).unwrap(), bytes)
}

/// Every schema's populated examples, in their stored form.
fn examples() -> Vec<(String, Vec<u8>)> {
    let mesh = ArtefactRef::<Mesh>::new(address(3));
    let failure = Diagnostic {
        stage: StageKind::Reconstruction,
        reason: "the fillet does not fit".to_owned(),
        subject: Some("rim".to_owned()),
    };
    let grid = Grid {
        origin: [-1.0, -1.0, 0.0],
        spacing: 0.01,
    };
    let feature = |name: &str, operation| Feature {
        name: name.to_owned(),
        operation,
    };
    vec![
        survives(&RawInput {
            image: address(1),
            display_name: "front.jpg".to_owned(),
            width: 4032,
            height: 3024,
            focal_length_px: Some(2900.5),
            subject_distance_m: Some(0.35),
        }),
        survives(&RejectedInput {
            image: address(2),
            display_name: "back.heic".to_owned(),
            reason: "convert the file to JPEG, PNG, or WebP".to_owned(),
        }),
        survives(&ClickPrompts {
            clicks: vec![Click {
                point: point(1.5),
                foreground: true,
            }],
        }),
        survives(&Mask {
            image: address(1),
            coverage: array(ElementType::U8, &[3024, 4032]),
        }),
        survives(&CalibrationSignal {
            reading: SignalReading::Measurement {
                millimetres: 42.5,
                endpoints: MeasurementEndpoints::PosedViews([
                    [point(1.5), point(2.5)],
                    [point(3.5), point(4.5)],
                ]),
            },
        }),
        survives(&CalibrationSignal {
            reading: SignalReading::Measurement {
                millimetres: 42.5,
                endpoints: MeasurementEndpoints::Object {
                    points: [[0.0; 3], [1.0, 0.0, 0.0]],
                    view: PickView {
                        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                        translation: [0.0, 0.0, 2.0],
                        focal_length_px: 2000.0,
                    },
                },
            },
        }),
        survives(&CalibrationSignal {
            reading: SignalReading::Target {
                family: "tag36h11".to_owned(),
                identifier: 7,
                side_millimetres: 40.0,
                corners: [point(0.5), point(1.5), point(2.5), point(3.5)],
                contrast: 0.75,
                bow_px: 0.125,
            },
        }),
        survives(&CalibrationSignal {
            reading: SignalReading::Depth {
                prior: ArtefactRef::new(address(4)),
            },
        }),
        survives(&CalibrationResult::Calibrated {
            millimetres_per_unit: 103.25,
            signals: vec![ArtefactRef::new(address(5))],
            verdicts: vec![SignalVerdict {
                signal: ArtefactRef::new(address(5)),
                decision: SignalDecision::Accepted {
                    millimetres_per_unit: 103.25,
                },
            }],
        }),
        survives(&CalibrationResult::Conflicting {
            verdicts: vec![SignalVerdict {
                signal: ArtefactRef::new(address(5)),
                decision: SignalDecision::Provisional {
                    millimetres_per_unit: Some(103.25),
                },
            }],
            pairs: vec![[0, 1]],
        }),
        survives(&CalibrationResult::Unsettled {
            verdicts: vec![SignalVerdict {
                signal: ArtefactRef::new(address(5)),
                decision: SignalDecision::Refused {
                    reason: "the marker has no declared size".to_owned(),
                },
            }],
        }),
        survives(&CalibrationResult::Uncalibrated),
        survives(&CameraPoses {
            views: vec![pose()],
            unregistered: vec![address(2)],
        }),
        survives(&DepthPrior {
            image: address(1),
            sensor_model: "sensor".to_owned(),
            depth: array(ElementType::F32, &[192, 256]),
            focal_length_px: 210.0,
            pose: Some(pose()),
        }),
        survives(&NormalMap {
            image: address(1),
            normals: array(ElementType::F32, &[512, 512, 3]),
        }),
        survives(&SignedDistanceField {
            grid: grid.clone(),
            distances: array(ElementType::F32, &[64, 64, 64]),
        }),
        survives(&OccupancyField {
            grid,
            occupancies: array(ElementType::F32, &[64, 64, 64]),
        }),
        survives(&Mesh {
            positions: array(ElementType::F64, &[8, 3]),
            triangles: array(ElementType::U32, &[12, 3]),
        }),
        survives(&ParametricRepresentation {
            features: vec![
                feature(
                    "plate",
                    FeatureOperation::Extrusion {
                        sketch: sketch(),
                        depth: 4.0,
                        boolean: BooleanOperation::Union,
                    },
                ),
                feature(
                    "groove",
                    FeatureOperation::Revolution {
                        sketch: sketch(),
                        axis_origin: [0.0, 0.0],
                        axis_direction: [0.0, 1.0],
                        angle_degrees: 360.0,
                        boolean: BooleanOperation::Difference,
                    },
                ),
                feature(
                    "rim",
                    FeatureOperation::Fillet {
                        edges: vec![[0.0, 0.0, 4.0]],
                        radius: 1.0,
                    },
                ),
                feature(
                    "foot",
                    FeatureOperation::Chamfer {
                        edges: vec![[0.0; 3]],
                        distance: 0.5,
                    },
                ),
            ],
        }),
        survives(&GateVerdict {
            solid: mesh,
            defects: vec![GateDefect {
                predicate: GatePredicate::Watertight,
                detail: "3 open edges".to_owned(),
            }],
            tested_pairs: 12,
        }),
        survives(&PrintabilityReport {
            solid: mesh,
            wall_thickness: metric(Verdict::Fail, Some(0.6)),
            wall_sampling: Some(WallSampling {
                samples: 4096,
                spacing: 0.4,
                omitted: vec![[1.0, 2.0, 3.0]],
            }),
            overhang: metric(Verdict::Pass, Some(0.02)),
            overhang_zones: vec![OverhangZone {
                centre: [4.0, 5.0, 6.0],
                share: 0.02,
            }],
            bodies: metric(Verdict::Pass, Some(1.0)),
            enclosed_voids: 1,
            stability: metric(Verdict::Incomplete, None),
            body_stability: vec![12.5],
            build_volume: metric(Verdict::BlockedUncalibrated, None),
            notices: vec![Notice::ReliefOnly],
        }),
        survives(&CompileReport {
            attempts: vec![CompileAttempt {
                representation: ArtefactRef::new(address(6)),
                error: Some(failure.clone()),
            }],
            solid: Some(mesh),
            faces: vec![CompiledFace {
                declared: Some(2),
                first_face: 0,
                faces: 4,
            }],
            faceted_features: vec!["rim".to_owned()],
        }),
        survives(&failure),
        survives(&ProvenanceTags {
            solid: address(3),
            regions: vec![ProvenanceRegion {
                first_face: 0,
                faces: 8,
                tag: ProvenanceTag::Measured,
            }],
        }),
        survives(&Export {
            format: ExportFormat::ThreeMf,
            file: address(7),
            sidecar: address(8),
            kernel: Some(ExactKernelRecord {
                kernel: "OCCT".to_owned(),
                version: "8".to_owned(),
                digest: "ab".to_owned(),
                payload: 3,
                boundary: "thread".to_owned(),
                refused: Some("it lacks a part".to_owned()),
            }),
        }),
        survives(&UserChoices {
            regions: vec![MarkedRegion {
                image: address(1),
                coverage: array(ElementType::U8, &[2, 2]),
            }],
            axes: vec![ViewAxis {
                image: address(1),
                towards: [0.0, 0.0, 1.0],
                up: [0.0, 1.0, 0.0],
            }],
            extrusion_depth: Some(4.5),
            rectangle: Some(MarkedRectangle {
                corners: [[0.5, 0.5], [3.5, 0.5], [3.5, 2.5], [0.5, 2.5]].map(|position| {
                    ImagePoint {
                        image: address(1),
                        position,
                    }
                }),
                side_ratio: 1.5,
            }),
            target_is_level: true,
            relief_shape: Some(1),
            sparse_view_accepted: true,
        }),
        survives(&Placement {
            rotation: [0.5, 0.5, 0.5, 0.5],
            scale: 0.25,
            translation: [1.0, -2.0, 3.0],
        }),
        survives(&RouteReport {
            route: Some(Route::SparseView),
            manual: true,
            components: vec!["silhouette-carving".to_owned()],
            views: vec![ViewUse {
                image: address(1),
                status: ViewStatus::Unused,
                diagnostic: Some("it has no pose".to_owned()),
            }],
            notices: vec!["hollows stay filled".to_owned()],
        }),
        survives(&BuildSettings {
            rotation: [0.5, 0.5, 0.5, 0.5],
            thresholds: PrinterThresholds {
                wall_min: 0.8,
                overhang_max: 45.0,
                components_max: 1,
                topple_min: 10.0,
                build_volume: [220.0, 220.0, 250.0],
            },
        }),
        survives(&ExportSidecar {
            format: ExportFormat::Stl,
            file: address(7),
            size: 684,
            chunk_size: 1 << 22,
            facets: 12,
            regions: vec![ProvenanceRegion {
                first_face: 0,
                faces: 8,
                tag: ProvenanceTag::Measured,
            }],
        }),
    ]
}

#[test]
fn expected_names() {
    let expected = parsed("tests/fixtures/contracts/expected.json");
    let mut lists: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    macro_rules! list {
        ($key:literal, $names:ty) => {
            lists.insert($key, <$names>::ALL.iter().map(|item| item.name()).collect());
        };
    }
    list!("capabilities", Capability);
    list!("routes", Route);
    list!("signal_types", SignalType);
    list!("job_states", JobState);
    list!("components", ComponentKind);
    let schemas = schema::ALL.iter().map(|(name, _)| *name).collect();
    lists.insert("schemas", schemas);
    assert_eq!(json!(lists), expected);

    let shown: BTreeSet<_> = examples().into_iter().map(|(name, _)| name).collect();
    assert_eq!(shown, strings(&expected["schemas"]));
}

#[test]
fn version_compat() {
    fn check<T: Schema + PartialEq + std::fmt::Debug>(name: &str, bytes: &[u8]) {
        if T::NAME != name {
            return;
        }
        let original = decode::<T>(bytes).unwrap();
        let mut stored: Value = serde_json::from_slice(bytes).unwrap();
        // A later minor version adds a field that this build does not know.
        stored["version"]["minor"] = json!(T::VERSION.minor + 1);
        stored["body"]["added_later"] = json!({"any": [1, 2]});
        let newer = serde_json::to_vec(&stored).unwrap();
        assert_eq!(decode::<T>(&newer).unwrap(), original, "{name}");
        stored["version"]["major"] = json!(T::VERSION.major + 1);
        let incompatible = serde_json::to_vec(&stored).unwrap();
        assert!(
            matches!(decode::<T>(&incompatible), Err(CodecError::Version(_))),
            "{name}"
        );
        // A reader one minor version later accepts what this build writes.
        let later = ContractVersion::new(T::VERSION.major, T::VERSION.minor + 1);
        assert!(later.accepts(T::VERSION), "{name}");
    }
    macro_rules! check_each {
        ($name:expr, $bytes:expr, $($schema:ty),+) => { $(check::<$schema>($name, $bytes);)+ };
    }
    let mut seen = BTreeSet::new();
    for (name, bytes) in examples() {
        // `added_later` needs an object, which the unit form of an enumeration also has through its tag.
        check_each!(
            &name,
            &bytes,
            RawInput,
            RejectedInput,
            ClickPrompts,
            Mask,
            CalibrationSignal,
            CalibrationResult,
            CameraPoses,
            DepthPrior,
            NormalMap,
            SignedDistanceField,
            OccupancyField,
            Mesh,
            ParametricRepresentation,
            GateVerdict,
            PrintabilityReport,
            CompileReport,
            Diagnostic,
            ProvenanceTags,
            Export,
            BuildSettings,
            ExportSidecar,
            UserChoices,
            Placement,
            RouteReport
        );
        seen.insert(name);
    }
    assert_eq!(seen.len(), schema::ALL.len());

    for kind in ComponentKind::ALL {
        let own = contract_version(*kind);
        let minor = ContractVersion::new(own.major, own.minor + 1);
        let major = ContractVersion::new(own.major + 1, own.minor);
        assert!(own.check(kind.name(), minor).is_ok());
        assert!(minor.check(kind.name(), own).is_ok());
        assert!(own.check(kind.name(), major).is_err());
        assert!(major.check(kind.name(), own).is_err());
    }
}

#[test]
fn provenance_round_trip() {
    let mut tags = ProvenanceTags {
        solid: address(3),
        regions: vec![
            ProvenanceRegion {
                first_face: 0,
                faces: 4,
                tag: ProvenanceTag::Measured,
            },
            ProvenanceRegion {
                first_face: 4,
                faces: 2,
                tag: ProvenanceTag::Inferred,
            },
        ],
    };
    tags.add_region(6, 3);
    let read: ProvenanceTags = decode(&encode(&tags).unwrap()).unwrap();
    let expected = [
        (0, ProvenanceTag::Measured),
        (3, ProvenanceTag::Measured),
        (4, ProvenanceTag::Inferred),
        (6, ProvenanceTag::Inferred),
        (8, ProvenanceTag::Inferred),
        (99, ProvenanceTag::Inferred),
    ];
    for (face, tag) in expected {
        assert_eq!(read.tag(face), tag, "face {face}");
    }

    // A region that a writer left untagged is inferred as well.
    let mut stored: Value = serde_json::from_slice(&encode(&tags).unwrap()).unwrap();
    let region = stored["body"]["regions"][0].as_object_mut().unwrap();
    region.remove("tag");
    let untagged: ProvenanceTags = decode(&serde_json::to_vec(&stored).unwrap()).unwrap();
    assert_eq!(untagged.tag(0), ProvenanceTag::Inferred);
}

/// The cells of the table whose header starts with `header`.
fn table(document: &str, header: &str) -> Vec<Vec<String>> {
    let mut lines = document
        .lines()
        .skip_while(|line| !line.starts_with(header));
    lines.next().expect("the table exists");
    lines.next();
    lines
        .take_while(|line| line.starts_with('|'))
        .map(|line| {
            let cells = line.trim_matches(['|', ' ']).split(" | ");
            cells.map(|cell| cell.trim().to_owned()).collect()
        })
        .collect()
}

/// Reads a value cell of the threshold table into numbers and a unit.
fn threshold(cell: &str) -> (Vec<f64>, &'static str) {
    let cell = cell.replace([',', '`'], "");
    if let Some(extents) = cell.strip_suffix(" mm")
        && extents.contains(" x ")
    {
        let numbers = extents.split(" x ").map(|n| n.parse().unwrap());
        return (numbers.collect(), "mm");
    }
    if let Some(rest) = cell.strip_prefix("10^") {
        let (power, unit) = rest.split_once(' ').unwrap();
        assert_eq!(unit, "multiply-accumulates");
        return (
            vec![format!("1e{power}").parse().unwrap()],
            "multiply-accumulates",
        );
    }
    let cell = cell.replace("half of", "0.5 of");
    let split = cell.find([' ', '%']).unwrap_or(cell.len());
    let number: f64 = cell[..split].parse().unwrap();
    let (factor, unit) = match cell[split..].trim() {
        "%" => (0.01, "ratio"),
        "% of D" => (0.01, "D"),
        "% of wall_min" => (0.01, "wall_min"),
        "% of peak stage memory" => (0.01, "peak stage memory"),
        "of D" => (1.0, "D"),
        "of D squared" => (1.0, "D^2"),
        "of D cubed" => (1.0, "D^3"),
        "of wall_min" => (1.0, "wall_min"),
        "percentage points" => (0.01, "ratio"),
        "MB" => (1e6, "bytes"),
        "MiB" => (1_048_576.0, "bytes"),
        "GiB" => (1_073_741_824.0, "bytes"),
        "bytes" => (1.0, "bytes"),
        "megapixels" => (1e6, "pixels"),
        "min" => (60.0, "seconds"),
        "s" => (1.0, "seconds"),
        "ms" => (0.001, "seconds"),
        "billion" => (1e9, "count"),
        "" => (1.0, "number"),
        "pixels" => (1.0, "pixels"),
        "degrees" => (1.0, "degrees"),
        "degrees from vertical" => (1.0, "degrees from vertical"),
        "views" => (1.0, "views"),
        "images" => (1.0, "images"),
        "objects" => (1.0, "objects"),
        "features" => (1.0, "features"),
        "body" => (1.0, "body"),
        "mm" => (1.0, "mm"),
        unit => panic!("unknown unit {unit}"),
    };
    (vec![number * factor], unit)
}

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() <= right.abs() * 1e-12
}

#[test]
fn limits_match_architecture() {
    let architecture = text("ARCHITECTURE.md");
    let limits = Limits::parse(&text("configs/limits.json")).unwrap();
    let rows = table(&architecture, "| Key | Value |");
    let keys: BTreeSet<_> = rows.iter().map(|row| row[0].trim_matches('`')).collect();
    assert_eq!(keys, limits.iter().map(|(key, _)| key).collect());
    for row in &rows {
        let limit = limits.get(row[0].trim_matches('`')).unwrap();
        let (numbers, unit) = threshold(&row[1]);
        let stored = match &limit.value {
            LimitValue::Scalar(value) => vec![*value],
            LimitValue::Vector(values) => values.clone(),
        };
        assert_eq!(stored.len(), numbers.len(), "{}", row[0]);
        assert!(
            stored
                .iter()
                .zip(&numbers)
                .all(|(left, right)| close(*left, *right)),
            "{}: {stored:?} is not {numbers:?}",
            row[0]
        );
        assert_eq!(
            (limit.unit.as_str(), limit.basis.as_str()),
            (unit, row[2].as_str())
        );
    }

    // Every number that a tolerance states, a percentile's rank aside, is stored once, under the name that the text gives it if it gives one.
    let tolerances = parsed("configs/parity_tolerances.json");
    let stored = tolerances.as_object().unwrap();
    let rows = table(&architecture, "| Artefact | Tolerance |");
    assert_eq!(stored.len(), rows.len());
    for row in &rows {
        let entry = stored
            .values()
            .find(|entry| entry["artefact"] == json!(row[0]));
        let entry = entry.unwrap_or_else(|| panic!("no tolerance for {}", row[0]));
        assert_eq!(entry["tolerance"], json!(row[1]));
        let words: Vec<_> = row[1]
            .split([' ', ','])
            .filter(|word| !word.is_empty())
            .collect();
        let mut stated = Vec::new();
        for (index, word) in words.iter().enumerate() {
            let (number, percent) = match word.strip_suffix('%') {
                Some(number) => (number, true),
                None => (*word, false),
            };
            let Ok(number) = number.parse::<f64>() else {
                continue;
            };
            let unit = match words.get(index + 1..) {
                Some(["of", "`D`", ..]) => "D",
                Some(["degree" | "degrees", ..]) => "degrees",
                _ => "ratio",
            };
            stated.push((if percent { number / 100.0 } else { number }, unit));
        }
        let values = entry["values"].as_object().unwrap();
        assert_eq!(values.len(), stated.len(), "{}", row[0]);
        for (name, value) in values {
            let stored = (
                value["value"].as_f64().unwrap(),
                value["unit"].as_str().unwrap(),
            );
            let place = words.iter().position(|word| word == name);
            let named = place.map(|place| {
                words[..place]
                    .iter()
                    .filter(|word| word.ends_with('%'))
                    .count()
            });
            let place = named.or_else(|| {
                let same =
                    |(number, unit): &(f64, &str)| close(stored.0, *number) && stored.1 == *unit;
                stated.iter().position(same)
            });
            let place = place.unwrap_or_else(|| panic!("{}: {name} is not stated", row[0]));
            let (number, unit) = stated[place];
            assert!(
                close(stored.0, number) && stored.1 == unit,
                "{}: {name}",
                row[0]
            );
        }
    }
}

#[test]
fn signers() {
    let signers = text("configs/signers");
    let mut keys = BTreeSet::new();
    let mut roles = Vec::new();
    for line in signers.lines() {
        let fields: Vec<_> = line.split(' ').collect();
        let [principal, namespaces, "ssh-ed25519", key] = fields[..] else {
            panic!("not one principal, one option, and one key: {line}");
        };
        assert!(keys.insert(key), "{principal} shares its key");
        roles.push((principal, namespaces));
    }
    let maintainer = |role: &&(&str, &str)| role.1 == "namespaces=\"git\"";
    assert_eq!(roles.iter().filter(maintainer).count(), 1, "one approves");
    // Several machines may report for one host, each with its own key.
    roles.dedup();
    assert_eq!(
        roles,
        [
            ("joseph@mearman.co.uk", "namespaces=\"git\""),
            ("mac-local", "namespaces=\"report\""),
            ("slurm-gpu", "namespaces=\"report\""),
        ]
    );
}

#[test]
fn benchmark_jobs() {
    let job = |mode: &str, photos: u32| json!({"mode": mode, "photos": photos, "megapixels": 12});
    let mut relief = job("organic", 4);
    relief["route"] = json!("relief");
    let mut benchmark = job("organic", 30);
    benchmark["memory_tier"] = json!(MemoryTier::Balanced.name());
    benchmark["quality_tier"] = json!(QualityTier::Balanced.name());
    let desktop = json!({"limit": "desktop_memory_bound", "times": 1});
    let mobile = json!({"limit": "inflight_cap", "times": 2});
    let expected = json!({
        "reference_hosts": {
            "desktop": {"environment": "mac-local"},
            "mobile": {"environment": "linux-ci", "host": "android-emulator", "memory_gib": 4},
        },
        "benchmark_multi_view": benchmark,
        "baseline": {
            "organic-single": job("organic", 1),
            "organic-small-set": job("organic", 8),
            "organic-dense": job("organic", 30),
            "organic-relief": relief,
            "parametric-single-view": job("parametric", 1),
            "parametric-multi-view": job("parametric", 4),
            "hybrid-single-view": job("hybrid", 1),
            "hybrid-multi-view": job("hybrid", 4),
            "exact-export": {"declared_features": 20, "includes": ["fillet", "chamfer"]},
        },
        "minimum_memory": {
            "desktop": desktop,
            "desktop_browser": desktop,
            "mobile": mobile,
            "mobile_browser": mobile,
        },
    });
    assert_eq!(parsed("configs/benchmark.json"), expected);
}

/// A stage of every kind that returns one declaration and never runs.
struct Declares(StageDeclaration);

macro_rules! declares {
    ($($contract:ident($input:ty) -> $output:ty;)+) => {
        $(impl $contract for Declares {
            fn contract(&self) -> ContractVersion {
                STAGE_CONTRACT
            }

            fn declare(&self, _: &$input, _: &Configuration) -> StageDeclaration {
                self.0.clone()
            }

            fn run<'a>(
                &'a self,
                _: &'a dyn StageContext,
                _: &'a $input,
            ) -> core_contracts::LocalFuture<'a, Result<$output, StageError>> {
                Box::pin(async { Err(StageError::Cancelled) })
            }
        })+
    };
}

declares! {
    IngestionStage(IngestionInput) -> IngestionOutput;
    CalibrationStage(CalibrationInput) -> CalibrationOutput;
    ReconstructionStage(ReconstructionInput) -> ReconstructionOutput;
    SolidificationStage(SolidificationInput) -> SolidificationOutput;
    ExportStage(ExportInput) -> ExportOutput;
}

#[test]
fn stage_declarations() {
    let configuration = Configuration {
        memory_tier: MemoryTier::Full,
        quality_tier: QualityTier::Full,
        backend: "cpu".to_owned(),
    };
    let calibration = ArtefactRef::new(address(1));
    let provenance = ArtefactRef::new(address(2));
    // Asks each stage through its own contract, as the runner does.
    let ask = |stage: &Declares, kind: StageKind| match kind {
        StageKind::Ingestion => IngestionStage::declare(
            stage,
            &IngestionInput {
                images: Vec::new(),
                clicks: None,
            },
            &configuration,
        ),
        StageKind::Calibration => {
            let input = CalibrationInput {
                images: Vec::new(),
                masks: Vec::new(),
                signals: Vec::new(),
                priors: Vec::new(),
                choices: None,
                mode: None,
            };
            CalibrationStage::declare(stage, &input, &configuration)
        }
        StageKind::Reconstruction => {
            let input = ReconstructionInput {
                images: Vec::new(),
                masks: Vec::new(),
                poses: None,
                calibration,
                priors: Vec::new(),
                choices: None,
                route: None,
                mode: None,
            };
            ReconstructionStage::declare(stage, &input, &configuration)
        }
        StageKind::Solidification => {
            let input = SolidificationInput::of(
                ReconstructedShape::Relief(ArtefactRef::new(address(3))),
                provenance,
                calibration,
                ExportFormat::Stl,
            );
            SolidificationStage::declare(stage, &input, &configuration)
        }
        StageKind::Export => {
            let input = ExportInput::Solid(SolidExport {
                solid: ArtefactRef::new(address(3)),
                verdict: ArtefactRef::new(address(4)),
                report: ArtefactRef::new(address(5)),
                provenance,
                format: ExportFormat::Stl,
            });
            ExportStage::declare(stage, &input, &configuration)
        }
    };
    let complete = StageDeclaration {
        peak: PeakEstimate {
            bytes: 1 << 20,
            derivation: "one tile of 1 MiB".to_owned(),
        },
        work: 1000,
        progress: Progress::WorkUnits { expected: 4 },
    };
    type Change = fn(&mut StageDeclaration);
    let incomplete: [(Change, InvalidDeclaration); 5] = [
        (|d| d.peak.bytes = 0, InvalidDeclaration::MissingPeak),
        (
            |d| d.peak.derivation.clear(),
            InvalidDeclaration::MissingDerivation,
        ),
        (
            |d| d.peak.derivation = " ".to_owned(),
            InvalidDeclaration::MissingDerivation,
        ),
        (|d| d.work = 0, InvalidDeclaration::MissingWork),
        (
            |d| d.progress = Progress::WorkUnits { expected: 0 },
            InvalidDeclaration::MissingProgress,
        ),
    ];
    assert_eq!(StageKind::ALL.len(), 5);
    for kind in StageKind::ALL {
        let declared = ask(&Declares(complete.clone()), *kind);
        assert_eq!(declared, complete);
        assert_eq!(declared.validate(*kind), Ok(()));
        for (change, expected) in incomplete {
            let mut declaration = complete.clone();
            change(&mut declaration);
            let declared = ask(&Declares(declaration), *kind);
            assert_eq!(declared.validate(*kind), Err(expected), "{kind}");
        }
        let mut silent = complete.clone();
        silent.progress = Progress::Deadline;
        let expected = match kind {
            StageKind::Export => Ok(()),
            _ => Err(InvalidDeclaration::MissingProgress),
        };
        assert_eq!(
            ask(&Declares(silent), *kind).validate(*kind),
            expected,
            "{kind}"
        );
    }
}

#[test]
fn tier_step_down() {
    let levels = ["minimum", "reduced", "balanced", "full"];
    assert!(MemoryTier::ALL.iter().map(|tier| tier.name()).eq(levels));
    assert!(QualityTier::ALL.iter().map(|tier| tier.name()).eq(levels));
    let start = Configuration {
        memory_tier: MemoryTier::Full,
        quality_tier: QualityTier::Full,
        backend: "metal".to_owned(),
    };

    let mut current = start.clone();
    for level in MemoryTier::ALL.iter().rev().skip(1) {
        let next = current.step_down_memory().unwrap();
        assert!(next.memory_tier < current.memory_tier);
        assert_eq!(next.memory_tier, *level);
        assert_eq!(
            (next.quality_tier, &next.backend),
            (start.quality_tier, &start.backend)
        );
        current = next;
    }
    assert_eq!(current.memory_tier, MemoryTier::Minimum);
    assert_eq!(current.step_down_memory(), None);

    for level in QualityTier::ALL.iter().rev().skip(1) {
        let next = current.step_down_quality().unwrap();
        assert!(next.quality_tier < current.quality_tier);
        assert_eq!(next.quality_tier, *level);
        assert_eq!(
            (next.memory_tier, &next.backend),
            (MemoryTier::Minimum, &start.backend)
        );
        current = next;
    }
    assert_eq!(current.step_down_quality(), None);
}

/// The suites of a task and what each must run on, against `configs/suites.json`.
fn check_suites(id: &str, task: &plan::PlanTask, landed: &Value) {
    let landed = landed.as_object().unwrap();
    let names: BTreeSet<_> = task
        .suites
        .iter()
        .map(|suite| suite.name.as_str())
        .collect();
    let mut stored: BTreeSet<_> = landed.keys().map(String::as_str).collect();
    if id == "T-002" {
        assert!(stored.remove(plan::LICENCE_MODULE));
    }
    assert_eq!(names, stored, "{id}");
    // What each word of an environment cell stands for: an environment, and a host in it.
    let words: &[(&str, &[(&str, &str)])] = &[
        ("`linux-ci`", &[("linux-ci", "")]),
        ("`linux-arm-ci`", &[("linux-arm-ci", "native")]),
        ("`windows-ci`", &[("windows-ci", "")]),
        ("`macos-ci`", &[("macos-ci", "")]),
        ("`mac-local`", &[("mac-local", "")]),
        ("`slurm-gpu`", &[("slurm-gpu", "native")]),
        ("`collected`", &[("collected", "native")]),
        (
            "Real GPUs",
            &[("mac-local", "native"), ("slurm-gpu", "native")],
        ),
        (
            "All hosts",
            &[
                ("linux-ci", "native"),
                ("linux-ci", "android-emulator"),
                ("windows-ci", "native"),
                ("macos-ci", "native"),
                ("macos-ci", "ios-simulator"),
            ],
        ),
        (
            "all browsers",
            &[
                ("linux-ci", "chromium"),
                ("linux-ci", "firefox"),
                ("linux-ci", "webkit"),
                ("linux-ci", "android-chrome"),
                ("macos-ci", "mobile-safari"),
            ],
        ),
        ("iOS Simulator", &[("macos-ci", "ios-simulator")]),
        ("Android Emulator", &[("linux-ci", "")]),
        ("Mobile Safari", &[("macos-ci", "mobile-safari")]),
        (
            "Chrome on the Android Emulator",
            &[("linux-ci", "android-chrome")],
        ),
        ("WebKit", &[("linux-ci", "webkit"), ("mac-local", "webkit")]),
        (
            "Chromium and Firefox on `windows-ci`",
            &[("windows-ci", "firefox")],
        ),
        (
            "Tauri",
            &[
                ("windows-ci", "tauri"),
                ("macos-ci", "tauri"),
                ("mac-local", "tauri"),
            ],
        ),
    ];
    for suite in &task.suites {
        let hosts = landed[&suite.name]["environments"].as_object().unwrap();
        let conventional: &[(&str, &str)] = match suite.name.as_str() {
            "web" => &[
                ("linux-ci", "chromium"),
                ("linux-ci", "firefox"),
                ("linux-ci", "webkit"),
            ],
            "webmobile" => &[
                ("linux-ci", "android-chrome"),
                ("macos-ci", "mobile-safari"),
            ],
            "licence" | "targets" => &[
                ("linux-ci", "native"),
                ("windows-ci", "native"),
                ("macos-ci", "native"),
            ],
            _ => &[("linux-ci", "native")],
        };
        let mut expected: BTreeSet<_> = words
            .iter()
            .filter(|(word, _)| suite.environments.contains(word))
            .flat_map(|(_, places)| places.iter().copied())
            .collect();
        if suite.environments == "Conventions" {
            expected.extend(conventional);
        }
        assert!(!expected.is_empty(), "{id} {}", suite.name);
        let environments: BTreeSet<_> = expected
            .iter()
            .map(|(environment, _)| *environment)
            .collect();
        assert_eq!(
            environments,
            hosts.keys().map(String::as_str).collect(),
            "{id} {}",
            suite.name
        );
        for (environment, host) in expected {
            let known = strings(&hosts[environment]);
            assert!(!known.is_empty());
            assert!(
                host.is_empty() || known.contains(host),
                "{id} {} {host}",
                suite.name
            );
        }
        // The command is the cell itself, or the conventional one with every name that the cell gives.
        let command = landed[&suite.name]["command"].as_str().unwrap();
        let whole = command == suite.command;
        let conventional = suite.command.starts_with("Conventions")
            && match suite.name.as_str() {
                "licence" => command.ends_with(&format!("tests.licence.test_t{}", &id[2..])),
                "boundary" => command.contains("scripts/check_geometry_boundary.py"),
                _ => false,
            };
        let expanded = plan::quoted(&suite.command)
            .iter()
            .take(1)
            .all(|name| command.contains(name));
        assert!(
            whole || conventional || expanded,
            "{id} {}: {command}",
            suite.name
        );
    }
}

/// The clauses and written faults of a task, against `tests/faults/index.json`.
fn check_faults(id: &str, task: &plan::PlanTask, landed: &Value) {
    let names: BTreeSet<_> = task.tests.iter().map(|test| test.name.as_str()).collect();
    assert_eq!(names.len(), task.tests.len(), "{id} defines a test twice");
    let stored = landed.as_object().unwrap();
    assert_eq!(names, stored.keys().map(String::as_str).collect(), "{id}");
    let mut patterns = BTreeSet::new();
    for test in &task.tests {
        let entry = &stored[&test.name];
        assert_eq!(entry["claims"], json!(test.claims), "{}", test.name);
        let faults = entry["faults"].as_array().unwrap();
        let of = |key: &str| -> Vec<_> {
            faults
                .iter()
                .filter_map(|fault| fault[key].as_str())
                .collect()
        };
        assert_eq!(of("clause"), test.clauses, "{}", test.name);
        assert_eq!(of("written"), test.faults, "{}", test.name);
        assert_eq!(faults.len(), test.clauses.len() + test.faults.len());
        for fault in faults {
            if id == "T-002" {
                assert!(fault.get("patches").is_none());
            } else {
                let pattern = fault["patches"].as_str().unwrap();
                let folder = format!("{id}/{}/", test.name.replace("::", "/"));
                assert!(pattern.starts_with(&folder), "{pattern}");
                assert!(
                    patterns.insert(pattern.to_owned()),
                    "{pattern} is used twice"
                );
            }
        }
    }
    let claimed: BTreeSet<_> = task
        .tests
        .iter()
        .flat_map(|test| test.claims.clone())
        .collect();
    assert_eq!(claimed, task.implements, "{id}");
}

/// The paths that the conventions' rule takes from the plan.
fn named_paths(document: &str) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for token in plan::quoted(document)
        .into_iter()
        .flat_map(|quote| quote.split(' '))
    {
        let placeholder =
            token.contains(['<', '>']) || token.contains("NNN") || token.contains("/X.");
        if placeholder || token == "tests.x" || token == "tests/x.py" {
            continue;
        }
        let word = |part: &str| {
            let allowed =
                |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
            !part.is_empty() && part.bytes().all(allowed)
        };
        if let Some(module) = token.strip_prefix("tests.")
            && module.split('.').all(word)
        {
            paths.insert(format!("tests/{}.py", module.replace('.', "/")));
        }
        for folder in ["configs/", "scripts/", "tests/"] {
            if token.len() > folder.len() && token.starts_with(folder) {
                paths.insert(token.to_owned());
            }
        }
    }
    paths
}

fn check_paths(document: &str) {
    let files = parsed("configs/check_files.json");
    let (landed, listed) = (strings(&files["landed"]), strings(&files["listed"]));
    assert_eq!(files.as_object().unwrap().len(), 2);
    for path in &landed {
        assert!(root().join(path).is_file(), "{path} has not landed");
        assert!(!listed.contains(path), "{path} is in both lists");
    }
    let mut expected: BTreeSet<_> = named_paths(document).difference(&landed).cloned().collect();
    expected.insert("apps/android/jni.json".to_owned());
    assert_eq!(listed, expected);
}

/// The browser and device targets of the parity suite.
fn parity_targets(suites: &Value) -> BTreeSet<String> {
    let environments = suites["T-010"]["parity"]["environments"]
        .as_object()
        .unwrap();
    let hosts = environments.iter().flat_map(|(environment, hosts)| {
        strings(hosts)
            .into_iter()
            .map(move |host| format!("{host}@{environment}"))
    });
    hosts.collect()
}

fn check_core_tests(tasks: &BTreeMap<String, plan::PlanTask>, targets: &BTreeSet<String>) {
    const CORE: [&str; 8] = [
        "core-contracts",
        "artefact-store",
        "orchestrator",
        "ingestion-calibration",
        "fiducial",
        "solid-engine",
        "cad-ir",
        "measured-recon",
    ];
    const REASONS: [&str; 5] = [
        "reads the repository",
        "starts another program",
        "ends a process",
        "needs provisioned weights",
        "names other environments",
    ];
    let list = parsed("tests/parity/core_tests.json");
    assert_eq!(&strings(&list["targets"]), targets);
    let mut due = BTreeMap::new();
    for task in tasks.values() {
        for test in &task.tests {
            let suite = test.name.split("::").next();
            let suite = task
                .suites
                .iter()
                .find(|row| Some(row.name.as_str()) == suite);
            let command = suite.map_or("", |row| row.command.as_str());
            let package = command.strip_prefix("`cargo test -p ").unwrap_or_default();
            let package = package.split([' ', '`']).next().unwrap();
            if CORE.contains(&package) {
                let shown = format!("{} {} {command}", test.place, test.clauses.join(" "));
                due.insert(test.name.clone(), (test, shown));
            }
        }
    }
    let mut listed = strings(&list["tests"]);
    for entry in list["left_out"].as_array().unwrap() {
        let name = entry["test"].as_str().unwrap();
        let (test, shown) = &due[name];
        assert!(
            REASONS.contains(&entry["reason"].as_str().unwrap()),
            "{name}"
        );
        assert!(shown.contains(entry["quote"].as_str().unwrap()), "{name}");
        for claim in ["A-082", "A-092", "A-137", "A-138"] {
            assert!(!test.claims.iter().any(|own| own == claim), "{name}");
        }
        assert!(
            listed.insert(name.to_owned()),
            "{name} is both run and left out"
        );
    }
    assert_eq!(listed, due.into_keys().collect());
}

/// Whether a sentence uses a form of a verb that promises the user something. Quoted names do not count.
fn speaks(sentence: &str) -> bool {
    const FORMS: &str = "ask asks asked asking block blocks blocked blocking diagnose diagnoses diagnosed diagnosing diagnosis explain explains explained explaining name names named naming offer offers offered offering recommend recommends recommended recommending refuse refuses refused refusing reject rejects rejected rejecting report reports reported reporting request requests requested requesting show shows showed shown showing state states stated stating tell tells told telling warn warns warned warning";
    let forms: BTreeSet<_> = FORMS.split(' ').collect();
    let spoken: String = sentence.split('`').step_by(2).collect::<Vec<_>>().join(" ");
    let mut words = spoken.split(|c: char| !(c.is_alphanumeric() || c == '_'));
    words.any(|word| forms.contains(word.to_lowercase().as_str()))
}

fn check_notices(document: &str, architecture: &str, targets: &BTreeSet<String>) {
    let heading = " `parity::notices`: on every target";
    let line = document
        .lines()
        .find(|line| line.contains(heading))
        .unwrap();
    let (claims, _) = line.split_once(heading).unwrap();
    let claims: BTreeSet<_> = claims
        .split([' ', ','])
        .filter(|word| word.starts_with("A-"))
        .collect();
    let mut due = Vec::new();
    let mut current = "";
    for line in architecture.lines() {
        let item = if let Some(claim) = line.strip_prefix("- A-") {
            current = &line[2..7];
            &claim[5..]
        } else if let Some(item) = line.strip_prefix("  - ") {
            item.split_once(": ").map_or(item, |(_, text)| text)
        } else {
            current = "";
            continue;
        };
        if claims.contains(current) {
            let spoken = plan::pieces(item, '.')
                .into_iter()
                .filter(|text| speaks(text));
            due.extend(spoken.map(|text| (current.to_owned(), text.to_owned())));
        }
    }

    let list = parsed("tests/parity/notices.json");
    assert_eq!(&strings(&list["targets"]), targets);
    let triggers = list["triggers"].as_object().unwrap();
    let mut used = BTreeSet::new();
    let mut quoted = Vec::new();
    for entry in list["sentences"].as_array().unwrap() {
        let field = |name: &str| entry[name].as_str();
        quoted.push((
            field("claim").unwrap().to_owned(),
            field("quote").unwrap().to_owned(),
        ));
        match (field("trigger"), field("excused")) {
            (Some(trigger), None) => {
                assert!(triggers.contains_key(trigger), "{trigger}");
                used.insert(trigger);
            }
            (None, Some(reason)) => assert!(!reason.is_empty()),
            _ => panic!("neither triggered nor excused, or both: {entry}"),
        }
    }
    assert_eq!(quoted, due);
    assert_eq!(used, triggers.keys().map(String::as_str).collect());
    for (name, trigger) in triggers {
        assert!(!trigger["when"].as_str().unwrap().is_empty(), "{name}");
        let mut all = strings(&trigger["targets"]);
        assert!(!all.is_empty(), "{name}");
        if let Some(out) = trigger.get("ruled_out") {
            let quote = trigger["by"].as_str().unwrap();
            assert!(
                quote.len() > 10 && architecture.contains(quote),
                "{name}: {quote}"
            );
            for target in strings(out) {
                assert!(all.insert(target), "{name}");
            }
        }
        assert_eq!(&all, targets, "{name}");
    }
}

#[test]
fn all_tasks_landed() {
    let document = text("PLAN.md");
    let tasks = plan::parse(&document);
    let suites = parsed("configs/suites.json");
    let index = parsed("tests/faults/index.json");
    let ids: BTreeSet<_> = tasks.keys().map(String::as_str).collect();
    assert_eq!(ids.len(), 11);
    for landed in [&suites, &index] {
        let stored = landed.as_object().unwrap();
        assert_eq!(ids, stored.keys().map(String::as_str).collect());
    }
    for (id, task) in &tasks {
        check_suites(id, task, &suites[id]);
        check_faults(id, task, &index[id]);
    }

    let paths = |list: &Value| -> Vec<String> {
        let entries = list.as_array().unwrap().iter();
        entries
            .map(|entry| entry["path"].as_str().unwrap().to_owned())
            .collect()
    };
    let boundary = parsed("configs/language_boundary.json");
    let folders = [
        "vendor/",
        "apps/",
        "packages/brep-worker/",
        "crates/*/shim/",
    ];
    assert_eq!(paths(&boundary["directories"]), folders);
    let sentence = document
        .lines()
        .find(|line| line.contains("The directories are `vendor/`"))
        .unwrap();
    let (_, sentence) = sentence.split_once("The directories are ").unwrap();
    for name in [
        "`vendor/`",
        "`apps/`",
        "`packages/brep-worker`",
        "each adapter crate's `shim/`",
    ] {
        assert!(sentence.contains(name), "{name}");
    }

    let adapters = parsed("configs/kernel_adapters.json");
    let sentence = document
        .lines()
        .find(|line| line.contains("The adapters are "))
        .unwrap();
    let (_, sentence) = sentence.split_once("The adapters are ").unwrap();
    let named: BTreeSet<_> = plan::quoted(plan::pieces(sentence, '.')[0])
        .into_iter()
        .collect();
    let stored = adapters.as_object().unwrap();
    assert_eq!(named, stored.keys().map(String::as_str).collect());
    for adapter in stored.values() {
        assert!(adapter["native_library"].is_string() || adapter["browser_module"].is_string());
    }

    check_paths(&document);
    let targets = parity_targets(&suites);
    check_core_tests(&tasks, &targets);
    check_notices(&document, &text("ARCHITECTURE.md"), &targets);
}
