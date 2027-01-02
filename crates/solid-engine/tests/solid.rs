//! The claims of the solid engine.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::contract_version;
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::{
    ComponentKind, ElementType, ExportFormat, JobState, Notice, ProvenanceTag, StageKind, Verdict,
};
use core_contracts::schema::{
    ArrayRef, BooleanOperation, CalibrationResult, Export, ExportSidecar, GatePredicate,
    GateVerdict, Grid, NormalMap, OccupancyField, PrintabilityReport, ProvenanceRegion,
    ProvenanceTags, SignalDecision, SignalVerdict, SignedDistanceField,
};
use core_contracts::stage::{
    ExportInput, ExportStage, ReconstructedShape, SolidificationInput, SolidificationOutput,
    SolidificationStage, StageError, StageOutput,
};
use core_contracts::version::ContractVersion;
use manifold_adapter::Manifold;
use orchestrator::components::{Catalogue, ComponentError, Selection};
use orchestrator::supervisor::{Offer, Orchestrator, OwnedJob, THICKEN_WARNING};
use runtime_testkit::components::{Log, MockComponent, offer};
use runtime_testkit::fixture::{Order, anchor, own};
use runtime_testkit::memory_host::{MockHost, World};
use solid_engine::analysis::analyse;
use solid_engine::components::{FileExporter, RayCastAnalyser};
use solid_engine::extraction::{Field, FieldKind, extract};
use solid_engine::gate::judge;
use solid_engine::mesh::{Mesh, ROUNDING_BATCH, Solid};
use solid_engine::provenance::carry;
use solid_engine::relief::{Normals, Relief, relief};
use solid_engine::repair::{Method, moved_too_far, repair, revoxelise, thicken};
use solid_engine::settings::SolidLimits;
use solid_engine::sidecar;
use solid_engine::stage::{Batches, FileStage, SolidStage, write_solid};
use solid_engine::vector::{Vector, distance, length, normal, sub};
use solid_engine::work::EngineError;
use solid_testkit::checks::{self, CHUNK, constrained, deviation, failed, finned, judged, stage};
use solid_testkit::context::{Memory, Sink, finish};
use solid_testkit::counting::{Allocator, most};
use solid_testkit::given::Plan;
use solid_testkit::shapes::{
    ball, both, cuboid, inside_out, moved, prism, refined, round_outline, swept, without,
};
use solid_testkit::{Counter, exact, limits};

const PRINTABLE: [ExportFormat; 2] = [ExportFormat::ThreeMf, ExportFormat::Stl];
const AS_IT_LIES: [f64; 4] = [1.0, 0.0, 0.0, 0.0];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap()
}

fn settings() -> SolidLimits {
    limits(&text("configs/limits.json")).unwrap()
}

/// A tolerance of `configs/parity_tolerances.json`.
fn tolerance(artefact: &str, name: &str) -> f64 {
    let all: serde_json::Value =
        serde_json::from_str(&text("configs/parity_tolerances.json")).unwrap();
    all[artefact]["values"][name]["value"].as_f64().unwrap()
}

fn metric_tolerance() -> f64 {
    tolerance("printability_metrics", "relative_error_max")
}

fn mesh_tolerance() -> f64 {
    tolerance("fields_and_meshes", "surface_deviation_p95_max")
}

fn placed(mesh: &Mesh) -> Mesh {
    mesh.placed(AS_IT_LIES, 1.0).unwrap()
}

/// Asserts that a mesh passes the gate and returns it as it is stored.
fn sound(name: &str, mesh: &Mesh) -> Solid {
    let (solid, judgement) = judged(&placed(mesh), &settings()).unwrap();
    assert!(
        judgement.defects.is_empty(),
        "{name}: {:?}",
        judgement.defects
    );
    solid
}

fn roomy() -> Memory {
    Memory::new(MemoryTier::Full, QualityTier::Balanced, CHUNK)
}

// ---- Predicates, pairs, walls, and methods, which the WebAssembly suite shares

#[test]
fn exact_predicates() {
    exact::exact_predicates().unwrap();
}

#[test]
fn gate_predicates() {
    let verdicts = checks::gate_predicates(&settings()).unwrap();
    // The WebAssembly suite compares its verdicts with these.
    let stored: checks::Verdicts =
        serde_json::from_str(&text("tests/fixtures/solid/verdicts.json")).unwrap();
    assert_eq!(verdicts, stored);
}

#[test]
fn self_intersection_exhaustive() {
    let pairs = checks::self_intersection(&settings()).unwrap();
    println!("pairs of the densest fixture: {pairs}");
    let stored: serde_json::Value =
        serde_json::from_str(&text("tests/fixtures/solid/pairs.json")).unwrap();
    assert_eq!(stored["densest_fixture"], pairs);
}

#[test]
fn wall_sampling() {
    checks::wall_sampling(&settings()).unwrap();
}

#[test]
fn repair_methods() {
    let surfaces = checks::repair_methods(&settings(), mesh_tolerance(), None).unwrap();
    // These are the native results that the WebAssembly suite is held to.
    let stored: checks::Surfaces =
        serde_json::from_str(&text("tests/fixtures/solid/surfaces.json")).unwrap();
    assert!(surfaces.keys().eq(stored.keys()));
    checks::repair_methods(&settings(), mesh_tolerance(), Some(&stored)).unwrap();
}

// ---- Fields

/// Samples a function on a grid.
fn sampled(
    kind: FieldKind,
    origin: Vector,
    spacing: f64,
    size: [usize; 3],
    value: impl Fn(Vector) -> f64,
) -> Field {
    let mut samples = Vec::new();
    for z in 0..size[2] {
        for y in 0..size[1] {
            for x in 0..size[0] {
                let at = [x, y, z];
                let point = std::array::from_fn(|axis| origin[axis] + at[axis] as f64 * spacing);
                samples.push(value(point) as f32);
            }
        }
    }
    Field {
        kind,
        origin,
        spacing,
        size,
        samples,
        measured: Vec::new(),
    }
}

/// Turns numbers into a stored array.
fn array(memory: &Memory, element: ElementType, shape: &[u64], bytes: &[u8]) -> ArrayRef {
    ArrayRef {
        address: memory.put(bytes).unwrap(),
        element,
        shape: shape.to_vec(),
    }
}

fn floats(numbers: &[f32]) -> Vec<u8> {
    numbers
        .iter()
        .flat_map(|number| number.to_le_bytes())
        .collect()
}

/// Stores a field as the reconstruction stage does.
fn stored(memory: &Memory, field: &Field) -> ReconstructedShape {
    let [x, y, z] = field.size.map(|side| side as u64);
    let samples = array(
        memory,
        ElementType::F32,
        &[z, y, x],
        &floats(&field.samples),
    );
    let grid = Grid {
        origin: field.origin,
        spacing: field.spacing,
    };
    match field.kind {
        FieldKind::SignedDistance => ReconstructedShape::SignedDistance(
            memory
                .store(&SignedDistanceField {
                    grid,
                    distances: samples,
                })
                .unwrap(),
        ),
        FieldKind::Occupancy => ReconstructedShape::Occupancy(
            memory
                .store(&OccupancyField {
                    grid,
                    occupancies: samples,
                })
                .unwrap(),
        ),
    }
}

fn address(shape: ReconstructedShape) -> ContentAddress {
    match shape {
        ReconstructedShape::SignedDistance(shape) => shape.address(),
        ReconstructedShape::Occupancy(shape) => shape.address(),
        ReconstructedShape::Relief(shape) => shape.address(),
        ReconstructedShape::Parametric(shape) => shape.address(),
    }
}

/// The input of the fourth stage for a shape, with its tags and its scale.
fn input(
    memory: &Memory,
    shape: ReconstructedShape,
    regions: Vec<ProvenanceRegion>,
    millimetres_per_unit: Option<f64>,
) -> SolidificationInput {
    let calibration = millimetres_per_unit.map_or(CalibrationResult::Uncalibrated, |scale| {
        CalibrationResult::Calibrated {
            millimetres_per_unit: scale,
            signals: Vec::new(),
            verdicts: Vec::new(),
        }
    });
    let tags = ProvenanceTags {
        solid: address(shape),
        regions,
    };
    SolidificationInput {
        shape,
        provenance: memory.store(&tags).unwrap(),
        calibration: memory.store(&calibration).unwrap(),
        settings: None,
        format: ExportFormat::ThreeMf,
        thicken: false,
    }
}

fn run_stage(
    memory: &Memory,
    input: &SolidificationInput,
) -> Result<SolidificationOutput, StageError> {
    let stage = stage(&settings());
    finish(stage.run(memory, input)).unwrap()
}

#[test]
fn field_extraction() {
    let work = Counter::new();
    let round = |centre: Vector, radius: f64| move |point: Vector| distance(point, centre) - radius;
    let globe = round([0.0; 3], 0.8);
    let step = 0.1;
    let distances = sampled(FieldKind::SignedDistance, [-1.0; 3], step, [21; 3], globe);
    let shares = sampled(FieldKind::Occupancy, [-1.0; 3], step, [21; 3], |point| {
        (0.5 - globe(point) / step).clamp(0.0, 1.0)
    });
    let volume = 4.0 / 3.0 * std::f64::consts::PI * 0.8_f64.powi(3);
    // Shares are cut off half a step from the surface, so they place it only half as well along a diagonal.
    for (field, bound) in [(&distances, step / 4.0), (&shares, step / 2.0)] {
        let mesh = extract(field, &work).unwrap();
        sound("a globe", &mesh);
        let error = (mesh.volume() - volume).abs() / volume;
        assert!(
            error < 0.02,
            "{:?}: the volume is off by {error}",
            field.kind
        );
        let most = mesh
            .positions
            .iter()
            .map(|point| globe(*point).abs())
            .fold(0.0, f64::max);
        assert!(most < bound, "{:?}: {most}", field.kind);
        let stage = roomy();
        let shape = stored(&stage, field);
        let output = run_stage(&stage, &input(&stage, shape, Vec::new(), None)).unwrap();
        assert!(stage.load(output.verdict).unwrap().passed());
    }

    // A solid that reaches every side of its grid, and one that fills it.
    let cut = sampled(FieldKind::SignedDistance, [-0.5; 3], step, [11; 3], globe);
    sound("a globe cut by its grid", &extract(&cut, &work).unwrap());
    let full = sampled(FieldKind::Occupancy, [0.0; 3], 1.0, [4, 3, 5], |_| 1.0);
    let filled = extract(&full, &work).unwrap();
    sound("a full grid", &filled);
    let [low, high] = filled.bounds().unwrap();
    assert!((0..3).all(|axis| low[axis] < 0.0 && high[axis] > full.size[axis] as f64 - 1.0));

    // Signs that alternate meet in saddles on faces and inside cells.
    let mut numbers = exact::Numbers::new(9);
    let mut saddles = 0;
    for case in 0..200 {
        let kind = if case % 2 == 0 {
            FieldKind::SignedDistance
        } else {
            FieldKind::Occupancy
        };
        let mut noise = sampled(kind, [0.0; 3], 1.0, [5; 3], |_| 0.0);
        noise.samples.fill_with(|| match kind {
            FieldKind::SignedDistance => (numbers.share() * 2.0 - 1.0) as f32,
            FieldKind::Occupancy => numbers.share() as f32,
        });
        let threshold = |value: f32| match kind {
            FieldKind::SignedDistance => value < 0.0,
            FieldKind::Occupancy => value > 0.5,
        };
        let inside: Vec<bool> = noise
            .samples
            .iter()
            .map(|value| threshold(*value))
            .collect();
        for at in 0..100 {
            let corners = [at, at + 1, at + 5, at + 6].map(|index| inside[index]);
            saddles += usize::from(corners == [true, false, false, true] && at % 5 != 4);
        }
        sound(&format!("noise {case}"), &extract(&noise, &work).unwrap());
    }
    assert!(saddles > 100, "only {saddles} saddles");
    // Samples that lie exactly on the surface.
    let level = sampled(
        FieldKind::SignedDistance,
        [-2.0; 3],
        1.0,
        [5; 3],
        |[x, y, z]| x.abs().max(y.abs()).max(z.abs()) - 1.0,
    );
    sound("a cube on its samples", &extract(&level, &work).unwrap());

    // Meshes go through the field too.
    let limits = settings();
    let closed = placed(&prism(&round_outline(0.6, 24), 0.0, 24.0));
    let mut soup = closed.clone();
    soup.positions = (0..closed.triangles.len())
        .flat_map(|face| closed.corners(face))
        .collect();
    soup.triangles = (0..closed.triangles.len() as u32)
        .map(|face| [0, 1, 2].map(|at| face * 3 + at))
        .collect();
    for (name, mesh) in [("a closed mesh", &closed), ("a soup", &soup)] {
        let repaired = repair(mesh, &limits, &work).unwrap();
        assert!(repaired.moved.is_none(), "{name}");
        assert_ne!(
            repaired.mesh.triangles.len(),
            closed.triangles.len(),
            "{name} was passed on"
        );
        sound(name, &repaired.mesh);
        let apart = deviation(&closed.positions, &repaired.mesh).unwrap();
        assert!(
            apart <= limits.repair_deviation_max * closed.diagonal(),
            "{name}: {apart}"
        );
    }

    // A cloud of splats is neither a field nor a surface.
    let points = Mesh::inferred(closed.positions.clone(), Vec::new());
    assert!(matches!(
        repair(&points, &limits, &work),
        Err(EngineError::Input(_))
    ));
    let memory = roomy();
    let cloud = br#"{"schema":"splat-cloud","version":{"major":1,"minor":0},"body":{"splats":[]}}"#;
    let cloud = ReconstructedShape::SignedDistance(ArtefactRef::new(memory.put(cloud).unwrap()));
    let refused = run_stage(&memory, &input(&memory, cloud, Vec::new(), None));
    assert!(matches!(refused, Err(StageError::Artefact(reason)) if reason.contains("splat-cloud")));
}

// ---- Printability

/// Reports on a mesh in millimetres that lies as it is built.
fn report_with(mesh: &Mesh, limits: &SolidLimits, calibrated: bool) -> PrintabilityReport {
    let memory = constrained();
    let solid = Solid::round(mesh, &Counter::new()).unwrap();
    let name = finish(write_solid(&memory, &solid)).unwrap().unwrap();
    let batch = Batches::of(MemoryTier::Minimum).samples;
    analyse(
        name,
        &solid,
        calibrated,
        &limits.printer,
        limits,
        batch,
        &Counter::new(),
    )
    .unwrap()
}

fn report(mesh: &Mesh) -> PrintabilityReport {
    report_with(&placed(mesh), &settings(), true)
}

fn near(name: &str, found: Option<f64>, wanted: f64) {
    let found = found.unwrap();
    let apart = (found - wanted).abs();
    if wanted == 0.0 {
        assert_eq!(found, 0.0, "{name}");
    } else {
        assert!(
            apart <= metric_tolerance() * wanted,
            "{name}: {found} for {wanted}"
        );
    }
}

/// Checks thickness, the overhanging share, bodies, voids, and the least toppling angle.
fn measures(
    name: &str,
    mesh: &Mesh,
    thickness: f64,
    share: f64,
    bodies: f64,
    voids: u64,
    angle: f64,
) -> PrintabilityReport {
    let limits = settings();
    let report = report(mesh);
    let found = report.wall_thickness.value.unwrap();
    let error = limits.wall_error_max * limits.printer.wall_min;
    assert!(
        (found - thickness).abs() <= error,
        "{name}: {found} for {thickness}"
    );
    near(&format!("{name}: overhang"), report.overhang.value, share);
    assert_eq!(report.bodies.value, Some(bodies), "{name}");
    assert_eq!(report.enclosed_voids, voids, "{name}");
    near(&format!("{name}: angle"), report.stability.value, angle);
    assert_eq!(report.body_stability.len() as f64, bodies, "{name}");
    let parts: f64 = report.overhang_zones.iter().map(|zone| zone.share).sum();
    near(&format!("{name}: zones"), Some(parts), share);
    report
}

fn degrees(opposite: f64, adjacent: f64) -> f64 {
    opposite.atan2(adjacent).to_degrees()
}

/// A wedge whose two long faces meet at `angle` in an edge that points up, on a flat base.
fn wedge(angle: f64) -> Mesh {
    let half = (angle.to_radians() / 2.0).tan() * 20.0;
    swept(&[[0.0, 0.0], [2.0 * half, 0.0], [half, 20.0]], 0.0, 6.0)
}

#[test]
fn known_answers() {
    let limits = settings();
    let least = limits.printer.wall_min;
    measures(
        "a block",
        &cuboid([0.0; 3], [10.0, 6.0, 8.0]),
        6.0,
        0.0,
        1.0,
        0,
        degrees(3.0, 4.0),
    );
    let hollow = both(
        &cuboid([0.0; 3], [20.0; 3]),
        &inside_out(&cuboid([5.0; 3], [10.0; 3])),
    );
    let found = measures("a void", &hollow, 5.0, 100.0 / 3000.0, 1.0, 1, 45.0);
    let [zone] = found.overhang_zones.as_slice() else {
        panic!("{:?}", found.overhang_zones);
    };
    assert!(
        distance(zone.centre, [10.0, 10.0, 15.0]) < 1e-9,
        "{:?}",
        zone.centre
    );

    // An arm on each side of a post, whose undersides hang.
    let outline = [
        [5.0, 0.0],
        [15.0, 0.0],
        [15.0, 20.0],
        [30.0, 20.0],
        [30.0, 25.0],
        [0.0, 25.0],
        [0.0, 20.0],
        [5.0, 20.0],
    ];
    let arms = swept(&outline, 0.0, 10.0);
    let whole: f64 = (0..arms.triangles.len())
        .map(|face| length(normal(arms.corners(face))) / 2.0)
        .sum();
    // The post and the beam have areas of 200 and 150 at 10 and 15 along the first axis, and at 10 and 22.5 up.
    let (across, up) = (
        (200.0 * 10.0 + 150.0 * 15.0) / 350.0,
        (200.0 * 10.0 + 150.0 * 22.5) / 350.0,
    );
    let found = measures(
        "two arms",
        &arms,
        5.0,
        200.0 / whole,
        1.0,
        0,
        degrees(15.0 - across, up),
    );
    let mut zones = found.overhang_zones;
    zones.sort_by(|a, b| a.centre[0].total_cmp(&b.centre[0]));
    let [left, right] = zones.as_slice() else {
        panic!("{zones:?}");
    };
    assert!(distance(left.centre, [2.5, 5.0, 20.0]) < 1e-9);
    assert!(distance(right.centre, [22.5, 5.0, 20.0]) < 1e-9);
    near("the left arm", Some(left.share), 50.0 / whole);
    near("the right arm", Some(right.share), 150.0 / whole);

    // A point contact, and a solid that leans too far to stand.
    let octahedron = report(&ball(10.0, 0));
    assert_eq!(octahedron.stability.value, Some(0.0));
    assert_eq!(octahedron.stability.verdict, Verdict::Fail);
    let leaning = swept(
        &[[0.0, 0.0], [10.0, 0.0], [40.0, 10.0], [30.0, 10.0]],
        0.0,
        10.0,
    );
    assert_eq!(report(&leaning).stability.value, Some(0.0));
    let slim = cuboid([30.0, 0.0, 0.0], [4.0, 4.0, 30.0]);
    let pair = both(&cuboid([0.0; 3], [10.0; 3]), &slim);
    let found = measures("two bodies", &pair, 4.0, 0.0, 2.0, 0, degrees(2.0, 15.0));
    assert_eq!(found.bodies.verdict, Verdict::Fail);
    near("the first body", Some(found.body_stability[0]), 45.0);

    // Tapers on both sides of 45 degrees, however finely they are cut.
    for times in [0, 3] {
        let (below, above) = (
            report(&refined(&wedge(44.0), times)),
            report(&refined(&wedge(46.0), times)),
        );
        assert_eq!(
            below.wall_thickness.verdict,
            Verdict::Fail,
            "{times}: {below:?}"
        );
        assert!(below.wall_thickness.value.unwrap() < 0.05 * least);
        assert_eq!(
            above.wall_thickness.verdict,
            Verdict::Pass,
            "{times}: {:?}",
            above.wall_thickness
        );
        assert!(!above.wall_sampling.unwrap().omitted.is_empty());
    }
    let rod = prism(&round_outline(0.3, 3), 0.0, 5.0);
    assert_eq!(report(&rod).wall_thickness.verdict, Verdict::Fail);
    let strip = report(&cuboid([0.0; 3], [least * 0.9, least * 1.1, 20.0]));
    assert_eq!(strip.wall_thickness.verdict, Verdict::Fail);
    assert!(
        (strip.wall_thickness.value.unwrap() - least * 0.9).abs() <= limits.wall_error_max * least
    );

    // Thick blocks all round do not make up for a strip that they do not touch.
    let strip = cuboid([0.0; 3], [least * 0.5, least * 0.6, 20.0]);
    let blocks = [
        ([-23.0, 0.0], [20.0, 20.0]),
        ([3.0, 0.0], [20.0, 20.0]),
        ([-2.0, -23.0], [4.0, 20.0]),
        ([-2.0, 3.0], [4.0, 20.0]),
    ];
    let among = blocks.iter().fold(strip, |all, ([x, y], [a, b])| {
        both(&all, &cuboid([*x, *y, 0.0], [*a, *b, 20.0]))
    });
    assert_eq!(report(&among).wall_thickness.verdict, Verdict::Fail);

    let tall = report(&finned(0.3));
    assert_eq!(tall.wall_thickness.verdict, Verdict::Fail);
    assert!((tall.wall_thickness.value.unwrap() - 0.3).abs() <= limits.wall_error_max * least);
    let ridge = [
        [0.0, 0.0],
        [20.0, 0.0],
        [20.0, 10.0],
        [10.3, 10.0],
        [10.3, 10.2],
        [10.0, 10.2],
        [10.0, 10.0],
        [0.0, 10.0],
    ];
    let short = report(&swept(&ridge, 0.0, 20.0));
    assert_eq!(
        short.wall_thickness.verdict,
        Verdict::Pass,
        "{:?}",
        short.wall_thickness
    );
    let omitted = short.wall_sampling.unwrap().omitted;
    assert!(
        !omitted.is_empty()
            && omitted
                .iter()
                .all(|[x, _, z]| (9.9..=10.4).contains(x) && *z >= 9.2),
        "{omitted:?}"
    );

    // Every verdict, as given and after a quarter turn that lays a tall part down and hangs its foot.
    let foot = [
        [0.0, 0.0],
        [30.0, 0.0],
        [30.0, 5.0],
        [6.0, 5.0],
        [6.0, 240.0],
        [0.0, 240.0],
    ];
    let tower = swept(&foot, 0.0, 30.0);
    let verdicts = |report: &PrintabilityReport| {
        [
            &report.wall_thickness,
            &report.overhang,
            &report.bodies,
            &report.stability,
            &report.build_volume,
        ]
        .map(|metric| metric.verdict)
    };
    let (pass, fail) = (Verdict::Pass, Verdict::Fail);
    let upright = report(&tower);
    assert_eq!(
        verdicts(&upright),
        [pass, pass, pass, fail, pass],
        "{upright:?}"
    );
    near("the height", upright.build_volume.value, 240.0 / 250.0);
    let half = std::f64::consts::FRAC_1_SQRT_2;
    // The third axis goes to the first, so the long side lies on the plate and the foot stands up.
    let lying = report_with(
        &tower.placed([half, 0.0, -half, 0.0], 1.0).unwrap(),
        &limits,
        true,
    );
    assert_eq!(
        verdicts(&lying),
        [pass, pass, pass, pass, fail],
        "{lying:?}"
    );
    near("the length", lying.build_volume.value, 240.0 / 220.0);
    // The other way round it lies on the edge of its foot, and the long side hangs.
    let hanging = report_with(
        &tower.placed([half, 0.0, half, 0.0], 1.0).unwrap(),
        &limits,
        true,
    );
    assert_eq!(hanging.overhang.verdict, fail, "{hanging:?}");
    assert_eq!(hanging.build_volume.verdict, fail);

    // Each threshold turns its own verdict at a changed value, and no other.
    let part = both(&arms, &cuboid([50.0, 0.0, 0.0], [10.0; 3]));
    let mut wide = limits;
    wide.printer.wall_min = 2.0;
    wide.printer.components_max = 2;
    wide.printer.overhang_max = 90.0;
    let all = report_with(&placed(&part), &wide, true);
    assert_eq!(verdicts(&all), [pass; 5], "{all:?}");
    type Change = fn(&mut SolidLimits);
    let changes: [Change; 5] = [
        |limits| limits.printer.wall_min = 5.5,
        |limits| limits.printer.overhang_max = 80.0,
        |limits| limits.printer.components_max = 1,
        |limits| limits.printer.topple_min = 60.0,
        |limits| limits.printer.build_volume = [220.0, 9.0, 250.0],
    ];
    for (turned, change) in changes.into_iter().enumerate() {
        let mut limits = wide;
        change(&mut limits);
        let mut wanted = [pass; 5];
        wanted[turned] = fail;
        assert_eq!(
            verdicts(&report_with(&placed(&part), &limits, true)),
            wanted,
            "threshold {turned}"
        );
    }
    // The plate touches the lowest point in the orientation given.
    let turned = arms.placed([0.8, 0.3, -0.2, 0.5], 1.0).unwrap();
    let [low, high] = turned.bounds().unwrap();
    assert_eq!(low, [0.0; 3]);
    assert!(high[2] > 0.0);
    assert!((turned.volume() - arms.volume()).abs() < 1e-6 * arms.volume());
}

#[test]
fn uncalibrated_report() {
    let mesh = placed(&both(
        &finned(0.3),
        &cuboid([40.0, 0.0, 0.0], [5.0, 5.0, 40.0]),
    ));
    let calibrated = report_with(&mesh, &settings(), true);
    let blocked = report_with(&mesh, &settings(), false);
    for metric in [&blocked.wall_thickness, &blocked.build_volume] {
        assert_eq!(metric.verdict, Verdict::BlockedUncalibrated);
        assert_eq!(metric.value, None);
    }
    assert_eq!(blocked.wall_sampling, None);
    assert!(calibrated.wall_thickness.value.is_some());
    assert!(calibrated.build_volume.value.is_some());
    assert!(
        !calibrated
            .wall_sampling
            .as_ref()
            .unwrap()
            .omitted
            .is_empty()
    );
    for metric in [&blocked.overhang, &blocked.bodies, &blocked.stability] {
        assert!(metric.value.is_some() && metric.verdict != Verdict::BlockedUncalibrated);
    }
    // On one solid nothing else differs at all.
    let same = PrintabilityReport {
        wall_thickness: blocked.wall_thickness.clone(),
        wall_sampling: None,
        build_volume: blocked.build_volume.clone(),
        ..calibrated
    };
    assert_eq!(blocked, same);

    // A scale changes how the coordinates round, so through the stage the figures agree within the tolerance.
    let arms = [
        [5.0, 0.0],
        [15.0, 0.0],
        [15.0, 20.0],
        [30.0, 20.0],
        [30.0, 25.0],
        [0.0, 25.0],
        [0.0, 20.0],
        [5.0, 20.0],
    ];
    let shape = swept(&arms, 0.0, 10.0);
    let through = |scale: Option<f64>| {
        let memory = constrained();
        let nothing =
            ReconstructedShape::SignedDistance(ArtefactRef::new(memory.put(b"none").unwrap()));
        let input = input(&memory, nothing, Vec::new(), scale);
        let ran = finish(stage(&settings()).solidify_mesh(&memory, &input, shape.clone()));
        memory.load(ran.unwrap().unwrap().report).unwrap()
    };
    let (before, after) = (through(None), through(Some(0.123_456_7)));
    // Signals that disagree give no scale, although the job counts as calibrated, so nothing is reported in millimetres.
    let memory = constrained();
    let nothing = ArtefactRef::new(memory.put(b"none").unwrap());
    let accepted = |millimetres_per_unit| SignalVerdict {
        signal: ArtefactRef::new(memory.put(b"signal").unwrap()),
        decision: SignalDecision::Accepted {
            millimetres_per_unit,
        },
    };
    let conflicting = CalibrationResult::Conflicting {
        verdicts: vec![accepted(1.0), accepted(2.0)],
        pairs: vec![[0, 1]],
    };
    let shape_of = ReconstructedShape::SignedDistance(nothing);
    let mut disputed = input(&memory, shape_of, Vec::new(), None);
    disputed.calibration = memory.store(&conflicting).unwrap();
    let ran = finish(stage(&settings()).solidify_mesh(&memory, &disputed, shape.clone()));
    let disputed = memory.load(ran.unwrap().unwrap().report).unwrap();
    assert_eq!(disputed, before);
    assert_eq!(before.wall_thickness.verdict, Verdict::BlockedUncalibrated);
    assert_eq!(after.wall_thickness.verdict, Verdict::Fail);
    for (before, after) in [
        (&before.overhang, &after.overhang),
        (&before.bodies, &after.bodies),
        (&before.stability, &after.stability),
    ] {
        assert_eq!(before.verdict, after.verdict);
        near("a scaled figure", after.value, before.value.unwrap());
    }
    assert_eq!(before.enclosed_voids, after.enclosed_voids);
    assert_eq!(before.overhang_zones.len(), after.overhang_zones.len());
}

#[test]
fn report_repeatable() {
    let mesh = placed(&both(&finned(0.5), &moved(&ball(6.0, 4), [40.0, 6.0, 6.0])));
    let first = report_with(&mesh, &settings(), true);
    for _ in 0..3 {
        let again = report_with(&mesh, &settings(), true);
        assert_eq!(first, again);
        let texts = [&first, &again].map(|report| serde_json::to_string(report).unwrap());
        assert_eq!(texts[0], texts[1]);
    }
}

// ---- Repair and tags

#[test]
fn automatic_repair() {
    let limits = settings();
    // A slender block has little surface for its length, which keeps the grids of repair small.
    let block = cuboid([0.0; 3], [1.2, 1.0, 24.0]);
    let settle = |mesh: &Mesh| {
        let (stage, memory) = (stage(&settings()), constrained());
        finish(stage.settle(&memory, &placed(mesh)))
            .unwrap()
            .unwrap()
    };
    let mut turned = block.clone();
    turned.triangles[3].swap(0, 1);
    let mut doubled = block.clone();
    doubled.positions.push(doubled.positions[6]);
    let last = doubled.positions.len() as u32 - 1;
    let user = doubled
        .triangles
        .iter()
        .position(|face| face.contains(&6))
        .unwrap();
    doubled.triangles[user]
        .iter_mut()
        .filter(|vertex| **vertex == 6)
        .for_each(|vertex| *vertex = last);
    // Two blocks that share one edge.
    let touching = both(&block, &moved(&block, [1.2, 1.0, 0.0]));
    let cases = [
        (
            "a missing face",
            GatePredicate::Watertight,
            without(&block, |face| face == 0),
        ),
        (
            "two blocks on one edge",
            GatePredicate::NoSelfIntersection,
            touching,
        ),
        ("a turned face", GatePredicate::ConsistentlyOriented, turned),
        (
            "a block inside out",
            GatePredicate::PositiveVolume,
            inside_out(&block),
        ),
        (
            "blocks that cross",
            GatePredicate::NoSelfIntersection,
            both(&block, &moved(&block, [0.5, 0.4, 0.3])),
        ),
        (
            "a vertex twice",
            GatePredicate::NoDegenerateElement,
            doubled,
        ),
        (
            "an inner block",
            GatePredicate::ConsistentlyOriented,
            both(&block, &cuboid([0.4, 0.3, 8.0], [0.4, 0.4, 2.0])),
        ),
    ];
    std::thread::scope(|scope| {
        for (name, predicate, mesh) in cases {
            let (settle, limits) = (&settle, &limits);
            scope.spawn(move || {
                let (_, before) = judged(&placed(&mesh), limits).unwrap();
                assert!(
                    failed(&before).contains(&predicate),
                    "{name}: {:?}",
                    before.defects
                );
                let repaired = settle(&mesh);
                assert!(
                    repaired.judgement.defects.is_empty(),
                    "{name}: {:?}",
                    repaired.judgement.defects
                );
                assert_eq!(repaired, settle(&mesh), "{name}");
            });
        }
    });
    // Four faces round one edge.
    let crowded = {
        let mut joined = both(&block, &moved(&block, [1.2, 1.0, 0.0]));
        let near = |a: Vector, b: Vector| distance(a, b) < 1e-9;
        for vertex in 8..16 {
            let point = joined.positions[vertex];
            if let Some(same) = (0..8).find(|own| near(joined.positions[*own], point)) {
                joined
                    .triangles
                    .iter_mut()
                    .flatten()
                    .filter(|corner| **corner == vertex as u32)
                    .for_each(|corner| *corner = same as u32);
            }
        }
        joined
    };
    let (_, before) = judged(&placed(&crowded), &limits).unwrap();
    assert!(failed(&before).contains(&GatePredicate::TwoManifold));
    assert!(settle(&crowded).judgement.defects.is_empty());

    // A strip with half a twist closes no way round, so it has no orientation. Its thickness comes from a box round it.
    let twisted = {
        let count = 24_u32;
        let mut strip = Mesh::default();
        for at in 0..count {
            let angle = f64::from(at) * std::f64::consts::TAU / f64::from(count);
            for side in [-1.0, 1.0] {
                let out = 0.4 + 0.08 * side * (angle / 2.0).cos();
                strip.positions.push([
                    out * angle.cos(),
                    out * angle.sin(),
                    0.08 * side * (angle / 2.0).sin(),
                ]);
            }
        }
        for at in 0..count {
            let (a, b) = (2 * at, 2 * at + 1);
            let (c, d) = if at + 1 == count {
                (1, 0)
            } else {
                (a + 2, a + 3)
            };
            strip.triangles.extend([[a, b, c], [b, d, c]]);
        }
        strip.measured = vec![false; strip.triangles.len()];
        both(
            &strip,
            &moved(&cuboid([0.0; 3], [1.6, 1.6, 24.0]), [-0.8, -0.8, -2.0]),
        )
    };
    let repaired = repair(&twisted, &limits, &Counter::new()).unwrap();
    assert_eq!(repaired.method, Method::FloodFill);
    sound("a twisted strip in a box", &repaired.mesh);
    assert_eq!(
        repaired.mesh,
        repair(&twisted, &limits, &Counter::new()).unwrap().mesh
    );
    assert_eq!(
        repair(&block, &limits, &Counter::new()).unwrap().method,
        Method::WindingNumber
    );

    // A fin that the grid cannot hold, on a block with a hole.
    let fin = settle(&both(
        &without(&block, |face| face == 0),
        &cuboid([0.5, 0.8, 5.0], [0.001, 1.5, 4.0]),
    ));
    let kept = fin
        .judgement
        .defects
        .iter()
        .find(|defect| defect.predicate == GatePredicate::SurfaceKept);
    let kept = kept.expect("the fin was dropped without a word");
    assert!(kept.detail.contains("too far"), "{}", kept.detail);

    // The missing face of a block is far wider than the limit, and the inner block of the cases above lies deep inside.
    let reach = limits.repair_deviation_max * block.diagonal();
    assert!(1.0 > 10.0 * reach);

    // A roof whose corners stay where they are while its middle goes: only its edges are left of the result.
    let lid = without(&block, |face| {
        block.corners(face).iter().all(|corner| corner[2] == 24.0)
    });
    let whole = moved_too_far(&block, &block, reach, &Counter::new()).unwrap();
    assert_eq!(whole, None);
    let gone = moved_too_far(&block, &lid, reach, &Counter::new()).unwrap();
    let gone = gone.expect("only the corners were looked at");
    assert_eq!(gone[2], 24.0);
    assert!(
        block
            .positions
            .iter()
            .all(|corner| distance(*corner, gone) > reach)
    );
    let nearest = |point: &Vector| {
        lid.positions
            .iter()
            .any(|corner| distance(*corner, *point) == 0.0)
    };
    assert!(block.positions.iter().all(nearest));
}

/// A job on the mock host whose fourth stage works on the plan's mesh.
fn job(plan: &Rc<Plan>, format: ExportFormat) -> (Rc<MockHost>, Orchestrator, Box<OwnedJob>) {
    let world = World::new();
    world.workshop.replace(plan.workshop());
    let weight = finish(anchor(&Sha256, "mock/weight-1")).unwrap().unwrap();
    let (host, orchestrator) = finish(world.start(vec![weight])).unwrap().unwrap();
    let owned = finish(own(&orchestrator)).unwrap().unwrap();
    let mut order = Order::new();
    order.format = format;
    finish(order.submit(&orchestrator, &owned))
        .unwrap()
        .unwrap();
    (host, orchestrator, owned)
}

fn verdict_of(orchestrator: &Orchestrator, owned: &OwnedJob) -> (GateVerdict, PrintabilityReport) {
    let manifest = owned.manifest();
    let StageOutput::Solidification(output) = &manifest.stages[&StageKind::Solidification].output
    else {
        panic!("the fourth stage gave something else");
    };
    let bytes = |address| {
        finish(orchestrator.store().read(&manifest.artefacts[&address]))
            .unwrap()
            .unwrap()
    };
    (
        core_contracts::artefact::decode(&bytes(output.verdict.address())).unwrap(),
        core_contracts::artefact::decode(&bytes(output.report.address())).unwrap(),
    )
}

#[test]
fn thickened_rebuild() {
    let limits = settings();
    let sheet = without(&cuboid([0.0; 3], [2.0, 2.0, 40.0]), |face| {
        face != 4 && face != 5
    });
    for format in PRINTABLE {
        let plan = Plan::new(limits, sheet.clone());
        let (host, orchestrator, owned) = job(&plan, format);
        host.drive(orchestrator.run(&owned)).unwrap().unwrap();
        let offers = finish(orchestrator.offers(&owned)).unwrap().unwrap();
        let warning = offers.iter().find_map(|offer| match offer {
            Offer::ThickenedRebuild { warning } => Some(*warning),
            _ => None,
        });
        let warning = warning.expect("nothing was offered");
        assert_eq!(warning, THICKEN_WARNING);
        for word in ["penings", "clearances", "small parts", "close or vanish"] {
            assert!(warning.contains(word), "{warning}");
        }
        // Whoever declines gets nothing, however often the export is asked for.
        host.drive(orchestrator.export(&owned, format))
            .unwrap()
            .unwrap();
        assert!(!owned.manifest().stages.contains_key(&StageKind::Export));
        assert!(host.lines("launch export").is_empty());
        assert!(host.lines("step rebuild").is_empty());

        let state = host
            .drive(orchestrator.rebuild_thickened(&owned))
            .unwrap()
            .unwrap();
        assert_eq!(state, JobState::Completed);
        assert_eq!(host.lines("step rebuild").len(), 1);
        let (verdict, report) = verdict_of(&orchestrator, &owned);
        assert!(verdict.passed(), "{:?}", verdict.defects);
        assert!(report.notices.contains(&Notice::ThickenedRebuild));
        assert!(owned.manifest().stages.contains_key(&StageKind::Export));
        // Once is enough.
        let offers = finish(orchestrator.offers(&owned)).unwrap().unwrap();
        assert!(
            !offers
                .iter()
                .any(|offer| matches!(offer, Offer::ThickenedRebuild { .. }))
        );
    }

    // Under a gate that wants more volume than the shell has, the rebuild fails too.
    let mut strict = limits;
    strict.gate.volume_min = 1.0;
    let (host, orchestrator, owned) = job(&Plan::new(strict, sheet), ExportFormat::Stl);
    host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    host.drive(orchestrator.rebuild_thickened(&owned))
        .unwrap()
        .unwrap();
    assert_eq!(host.lines("step rebuild").len(), 1);
    assert!(!verdict_of(&orchestrator, &owned).0.passed());
    assert!(!owned.manifest().stages.contains_key(&StageKind::Export));
    assert!(host.lines("launch export").is_empty());

    // A sound solid is not offered another shape.
    let (host, orchestrator, owned) = job(
        &Plan::new(limits, cuboid([0.0; 3], [5.0; 3])),
        ExportFormat::Stl,
    );
    host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    host.drive(orchestrator.rebuild_thickened(&owned))
        .unwrap()
        .unwrap();
    assert!(host.lines("step rebuild").is_empty());
}

/// A block of which the half below `split` along the first axis is measured, cut finely enough to follow it.
fn mixed(split: f64) -> Mesh {
    let mut block = refined(&cuboid([0.0; 3], [24.0, 2.0, 1.6]), 4);
    block.measured = (0..block.triangles.len())
        .map(|face| block.corners(face).iter().all(|corner| corner[0] <= split))
        .collect();
    block
}

/// Asserts that the faces of `new` are measured exactly where the rule of `A-040` allows it, tested independently of the engine by comparing with every old face.
fn assert_tags(name: &str, old: &Mesh, new: &Mesh, limits: &SolidLimits) {
    let diagonal = old.diagonal();
    let (reach, spacing) = (
        limits.repair_deviation_max * diagonal,
        limits.support_depth_max * diagonal,
    );
    let nearest = |point: Vector, tag: bool| {
        let faces = (0..old.triangles.len()).filter(|face| old.measured[*face] == tag);
        let apart = faces.map(|face| {
            distance(
                point,
                solid_engine::vector::nearest_on_triangle(point, old.corners(face)),
            )
        });
        apart.fold(f64::INFINITY, f64::min)
    };
    let (mut kept, mut lost) = (0, 0);
    // Every face of a dense result would take too long, so faces from all over it are compared.
    let step = (new.triangles.len() / 400).max(1);
    for face in (0..new.triangles.len()).step_by(step) {
        let [a, b, c] = new.corners(face);
        let cuts = (length(sub(b, a))
            .max(length(sub(c, b)))
            .max(length(sub(a, c)))
            / spacing)
            .ceil()
            .max(1.0) as usize;
        let mut passes = true;
        for i in 0..=cuts {
            for j in 0..=cuts - i {
                let (u, v) = (i as f64 / cuts as f64, j as f64 / cuts as f64);
                let point = std::array::from_fn(|axis| {
                    a[axis] + u * (b[axis] - a[axis]) + v * (c[axis] - a[axis])
                });
                let (measured, inferred) = (nearest(point, true), nearest(point, false));
                passes &= measured <= reach && measured < inferred;
            }
        }
        if new.measured[face] {
            assert!(
                passes,
                "{name}: face {face} is measured without support at {a:?}"
            );
            kept += 1;
        } else if !passes {
            lost += 1;
        } else {
            // The engine tests the middle of a face as well, which only the thinnest margin can tell apart.
            let middle = solid_engine::vector::centre([a, b, c]);
            assert!(
                nearest(middle, true) >= nearest(middle, false),
                "{name}: face {face} lost its tag at {a:?}"
            );
        }
    }
    assert!(kept > 0 && lost > 0, "{name}: {kept} kept and {lost} lost");
}

#[test]
fn provenance_survives() {
    let limits = settings();
    let work = Counter::new();
    let old = mixed(12.0);
    let (reach, spacing) = (
        limits.repair_deviation_max * old.diagonal(),
        limits.support_depth_max * old.diagonal(),
    );

    // Repair of a block with a hole in its measured side.
    let hole = |face: usize| {
        old.corners(face)
            .iter()
            .all(|[x, y, z]| *x == 0.0 && (0.5..=1.5).contains(y) && (0.4..=1.2).contains(z))
    };
    let open = without(&old, hole);
    assert!(open.triangles.len() < old.triangles.len());
    let repaired = repair(&open, &limits, &work).unwrap();
    sound("the repaired block", &repaired.mesh);
    assert_tags("repair", &open, &repaired.mesh, &limits);
    let closing = |mesh: &Mesh, face: usize| {
        mesh.corners(face)
            .iter()
            .all(|[x, y, z]| *x < 0.3 && (0.65..=1.35).contains(y) && (0.55..=1.05).contains(z))
    };
    let faces = (0..repaired.mesh.triangles.len()).filter(|face| closing(&repaired.mesh, *face));
    let tags: Vec<bool> = faces.map(|face| repaired.mesh.measured[face]).collect();
    assert!(
        !tags.is_empty() && tags.iter().all(|tag| !tag),
        "a closed hole is measured"
    );

    // Extraction again on another grid, and a shell so thick that its surface has moved.
    let mut again = revoxelise(&old, Method::WindingNumber, reach, &work).unwrap();
    assert!(again.measured.iter().all(|tag| !tag));
    carry(&old, &mut again, spacing, reach, &work).unwrap();
    assert_tags("extraction", &old, &again, &limits);
    let shell = thicken(&open, &limits, None, &work).unwrap();
    sound("the shell", &shell);
    assert!(
        shell.measured.iter().all(|tag| !tag),
        "a surface that moved is measured"
    );

    // A Boolean with a block of the same kind.
    let other = moved(&mixed(10.0), [7.0, 0.5, 0.4]);
    for operation in [
        BooleanOperation::Union,
        BooleanOperation::Difference,
        BooleanOperation::Intersection,
    ] {
        let mut result = Manifold.combine(operation, &old, &other).unwrap();
        assert!(result.measured.iter().all(|tag| !tag));
        let sources = both(&old, &other);
        carry(&sources, &mut result, spacing, reach, &work).unwrap();
        assert_tags(&format!("{operation:?}"), &sources, &result, &limits);
    }

    // One large face across the boundary of the tags, and a face that moved just too far.
    let coarse = cuboid([0.0; 3], [24.0, 2.0, 1.6]);
    let mut crossing = coarse.clone();
    carry(&old, &mut crossing, spacing, reach, &work).unwrap();
    for face in 0..crossing.triangles.len() {
        let whole = crossing.corners(face).iter().all(|corner| corner[0] == 0.0);
        assert_eq!(crossing.measured[face], whole, "face {face}");
    }
    for (share, wanted) in [(0.9, true), (1.1, false)] {
        let mut near = moved(&coarse, [-share * reach, 0.0, 0.0]);
        carry(&old, &mut near, spacing, reach, &work).unwrap();
        let side = (0..near.triangles.len())
            .find(|face| near.corners(*face).iter().all(|corner| corner[0] < 0.0))
            .unwrap();
        assert_eq!(near.measured[side], wanted, "moved by {share} of the limit");
    }

    // Export keeps every tag, by the place of each facet in the file.
    let memory = roomy();
    let solid = Solid::round(&placed(&repaired.mesh), &work).unwrap();
    let count = repaired.mesh.measured.iter().filter(|tag| **tag).count();
    assert_eq!(solid.measured(), count);
    for format in PRINTABLE {
        let (export, sidecar, file) = exported(&memory, &solid, format);
        let found = parse(format, &file);
        assert_eq!(found.len(), solid.triangles().len());
        let size = file.len() as u64;
        for face in (0..found.len()).step_by(977) {
            let tag = sidecar::tag(&sidecar, (export.file, size), face as u64).unwrap();
            let own = repaired
                .mesh
                .triangles
                .iter()
                .zip(&repaired.mesh.measured)
                .filter(|(_, tag)| **tag)
                .count();
            assert_eq!(tag == ProvenanceTag::Measured, face < own);
        }
    }
}

// ---- Files

/// The names in the archive with the bytes of each entry, read by nothing of the engine: the entries are stored, so their bytes lie in the file as they are.
fn entries(file: &[u8]) -> Vec<(String, Vec<u8>)> {
    let half = |at: usize| usize::from(u16::from_le_bytes([file[at], file[at + 1]]));
    let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let end = (0..file.len() - 21)
        .rev()
        .find(|at| file[*at..].starts_with(b"PK\x05\x06"))
        .unwrap();
    let (count, mut at) = (half(end + 10), word(end + 16));
    let mut found = Vec::new();
    for _ in 0..count {
        assert!(file[at..].starts_with(b"PK\x01\x02"));
        assert_eq!(half(at + 10), 0, "an entry is compressed");
        let (size, name, extra, comment) =
            (word(at + 24), half(at + 28), half(at + 30), half(at + 32));
        let local = word(at + 42);
        let text = String::from_utf8(file[at + 46..at + 46 + name].to_vec()).unwrap();
        assert!(file[local..].starts_with(b"PK\x03\x04"));
        let start = local + 30 + half(local + 26) + half(local + 28);
        found.push((text, file[start..start + size].to_vec()));
        at += 46 + name + extra + comment;
    }
    found
}

/// An element of a document with its attributes.
#[derive(Debug)]
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    parent: Option<usize>,
}

impl Element {
    fn get(&self, name: &str) -> &str {
        let own = self.attributes.iter().find(|(own, _)| own == name);
        &own.unwrap_or_else(|| panic!("{} has no {name}", self.name))
            .1
    }
}

/// Reads XML without text content, which is all that a model part holds.
fn elements(document: &[u8]) -> Vec<Element> {
    let document = std::str::from_utf8(document).unwrap();
    let mut found: Vec<Element> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for tag in document.split('<').skip(1) {
        let (tag, _) = tag.split_once('>').unwrap();
        if tag.starts_with('?') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            assert_eq!(found[open.pop().unwrap()].name, name);
            continue;
        }
        let (tag, empty) = tag
            .strip_suffix('/')
            .map_or((tag, false), |tag| (tag, true));
        let (name, mut rest) = tag.split_once(' ').unwrap_or((tag, ""));
        let mut attributes = Vec::new();
        while let Some((name, after)) = rest.split_once("=\"") {
            let (value, after) = after.split_once('"').unwrap();
            attributes.push((name.trim().to_owned(), value.to_owned()));
            rest = after;
        }
        found.push(Element {
            name: name.to_owned(),
            attributes,
            parent: open.last().copied(),
        });
        if !empty {
            open.push(found.len() - 1);
        }
    }
    assert!(open.is_empty());
    found
}

/// The corners of every facet of a file, in the order of the file.
fn parse(format: ExportFormat, file: &[u8]) -> Vec<[[f32; 3]; 3]> {
    if format == ExportFormat::Stl {
        let (records, rest) = file[84..].as_chunks::<50>();
        assert!(rest.is_empty());
        let part = |record: &[u8; 50], at: usize| {
            f32::from_le_bytes(record[at..at + 4].try_into().unwrap())
        };
        let corner = |record: &[u8; 50], corner: usize| {
            [0, 1, 2].map(|axis| part(record, 12 + corner * 12 + axis * 4))
        };
        return records
            .iter()
            .map(|record| [0, 1, 2].map(|at| corner(record, at)))
            .collect();
    }
    let model = entries(file)
        .into_iter()
        .find(|(name, _)| name == "3D/3dmodel.model")
        .unwrap()
        .1;
    let elements = elements(&model);
    let points: Vec<[f32; 3]> = elements
        .iter()
        .filter(|element| element.name == "vertex")
        .map(|vertex| ["x", "y", "z"].map(|axis| vertex.get(axis).parse().unwrap()))
        .collect();
    let faces = elements.iter().filter(|element| element.name == "triangle");
    faces
        .map(|face| ["v1", "v2", "v3"].map(|at| points[face.get(at).parse::<usize>().unwrap()]))
        .collect()
}

/// Exports a solid through the export stage.
fn exported(
    memory: &Memory,
    solid: &Solid,
    format: ExportFormat,
) -> (Export, ExportSidecar, Vec<u8>) {
    let limits = settings();
    let mesh = finish(write_solid(memory, solid)).unwrap().unwrap();
    let tags = ProvenanceTags {
        solid: mesh.address(),
        regions: sidecar::regions(solid.measured() as u64, solid.triangles().len() as u64),
    };
    let verdict = GateVerdict {
        solid: mesh,
        defects: Vec::new(),
        tested_pairs: 0,
    };
    let input = ExportInput {
        solid: mesh,
        verdict: memory.store(&verdict).unwrap(),
        report: ArtefactRef::new(mesh.address()),
        provenance: memory.store(&tags).unwrap(),
        format,
    };
    let stage = FileStage {
        limits,
        exporter: Rc::new(FileExporter { limits }),
    };
    memory.most_held();
    let output = finish(stage.run(memory, &input)).unwrap().unwrap();
    let export = memory.load(output.export).unwrap();
    let sidecar = memory.load(ArtefactRef::new(export.sidecar)).unwrap();
    let file = memory.bytes(export.file).unwrap();
    (export, sidecar, file)
}

#[test]
fn export_round_trip() {
    let memory = roomy();
    let mesh = both(&finned(0.7), &moved(&ball(7.123_456, 3), [40.0, 8.0, 8.0]));
    let solid = Solid::round(&placed(&mesh), &Counter::new()).unwrap();
    let wanted: Vec<_> = (0..solid.triangles().len())
        .map(|face| solid.corners(face))
        .collect();
    for format in PRINTABLE {
        let (_, _, file) = exported(&memory, &solid, format);
        let found = parse(format, &file);
        assert_eq!(found, wanted, "{format}");
        let positions = found
            .iter()
            .flatten()
            .map(|corner| corner.map(f64::from))
            .collect();
        let triangles = (0..found.len() as u32)
            .map(|face| [0, 1, 2].map(|at| face * 3 + at))
            .collect();
        let read = Mesh::inferred(positions, triangles);
        assert_eq!(read.bounds(), solid.mesh().bounds());
        assert_eq!(read.volume(), solid.mesh().volume());
        assert!((read.volume() - mesh.volume()).abs() < 1e-5 * mesh.volume());

        if format == ExportFormat::Stl {
            assert!(
                !file.starts_with(b"solid"),
                "readers would take it for the text form"
            );
            assert_eq!(
                u32::from_le_bytes(file[80..84].try_into().unwrap()) as usize,
                wanted.len()
            );
            assert_eq!(file.len(), 84 + 50 * wanted.len());
            for (record, face) in file[84..].as_chunks::<50>().0.iter().zip(&wanted) {
                let facing = normal(face.map(|corner| corner.map(f64::from)));
                let size = length(facing);
                for axis in 0..3 {
                    let stored =
                        f32::from_le_bytes(record[axis * 4..axis * 4 + 4].try_into().unwrap());
                    assert!((f64::from(stored) - facing[axis] / size).abs() < 1e-6);
                }
                assert_eq!(record[48..], [0, 0]);
            }
            continue;
        }
        // The parts that the core specification requires, and how they refer to each other.
        let parts = entries(&file);
        let part = |name: &str| {
            elements(
                &parts
                    .iter()
                    .find(|(own, _)| own == name)
                    .unwrap_or_else(|| panic!("no {name}"))
                    .1,
            )
        };
        assert_eq!(parts[0].0, "[Content_Types].xml");
        let types = part("[Content_Types].xml");
        let kind = |extension: &str| {
            let own = types.iter().filter(|element| element.name == "Default");
            own.filter(|element| element.get("Extension") == extension)
                .map(|element| element.get("ContentType").to_owned())
                .next()
                .unwrap()
        };
        assert_eq!(
            kind("rels"),
            "application/vnd.openxmlformats-package.relationships+xml"
        );
        assert_eq!(
            kind("model"),
            "application/vnd.ms-package.3dmanufacturing-3dmodel+xml"
        );
        let relationships = part("_rels/.rels");
        let start = relationships
            .iter()
            .find(|element| element.name == "Relationship")
            .unwrap();
        assert_eq!(
            start.get("Type"),
            "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"
        );
        let model = part(start.get("Target").strip_prefix('/').unwrap());
        assert_eq!(model[0].name, "model");
        assert_eq!(model[0].get("unit"), "millimeter");
        assert_eq!(
            model[0].get("xmlns"),
            "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
        );
        let inside = |element: &Element| element.parent.map(|parent| model[parent].name.as_str());
        let only = |name: &str| {
            let own: Vec<_> = model
                .iter()
                .filter(|element| element.name == name)
                .collect();
            assert_eq!(own.len(), 1, "{name}");
            own[0]
        };
        assert_eq!(inside(only("object")), Some("resources"));
        assert_eq!(inside(only("mesh")), Some("object"));
        assert_eq!(inside(only("item")), Some("build"));
        assert_eq!(only("item").get("objectid"), only("object").get("id"));
        assert!(
            model
                .iter()
                .filter(|element| element.name == "vertex")
                .all(|vertex| inside(vertex) == Some("vertices"))
        );
    }
}

#[test]
fn writer_versions() {
    let lock = text("Cargo.lock");
    let versions = |name: &str| -> Vec<String> {
        let packages = lock
            .split("[[package]]")
            .filter(|package| package.contains(&format!("\nname = \"{name}\"\n")));
        packages
            .map(|package| {
                package
                    .split("version = \"")
                    .nth(1)
                    .unwrap()
                    .split('"')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(versions("zip"), ["9.10.1"]);
    assert_eq!(versions("quick-xml"), ["0.43.0"]);
    let own = lock
        .split("[[package]]")
        .find(|package| package.contains("\nname = \"solid-engine\"\n"))
        .unwrap();
    assert!(own.contains("\"zip\"") && own.contains("\"quick-xml\""));
    let sources: String = std::fs::read_dir(root().join("crates/solid-engine/src"))
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(sources.contains("ZipWriter::") && sources.contains("quick_xml::Writer"));
}

/// One record of `PROVENANCE.md`: its fields by name.
fn records(document: &str) -> Vec<(String, Vec<(String, String)>)> {
    let sections = document.split("\n## ").skip(1);
    sections
        .map(|section| {
            let (title, body) = section.split_once('\n').unwrap();
            let fields = body.lines().filter_map(|line| line.strip_prefix("- "));
            let fields = fields.map(|field| {
                let (name, value) = field.split_once(':').unwrap_or((field, ""));
                (name.to_owned(), value.trim().to_owned())
            });
            (title.to_owned(), fields.collect())
        })
        .collect()
}

/// What is wrong with a set of clean-room records, given the source files of their directory.
fn record_faults(document: &str, sources: &BTreeSet<String>) -> Vec<String> {
    let mut faults = Vec::new();
    let mut covered = BTreeSet::new();
    for (title, fields) in records(document) {
        for wanted in [
            "Directory",
            "Entry point",
            "Source files",
            "Sources consulted",
            "Confirmation",
        ] {
            let value = fields
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.as_str());
            if value.unwrap_or_default().is_empty() {
                faults.push(format!("{title}: {wanted} is empty"));
            }
        }
        let quoted = |wanted: &str| -> Vec<String> {
            let value = fields.iter().find(|(name, _)| name == wanted);
            let value = value.map(|(_, value)| value.as_str()).unwrap_or_default();
            value
                .split('`')
                .skip(1)
                .step_by(2)
                .map(ToOwned::to_owned)
                .collect()
        };
        let files = quoted("Source files");
        for file in files.iter().chain(&quoted("Entry point")) {
            let file = file.split("::").next().unwrap();
            if !sources.contains(file) {
                faults.push(format!("{title}: {file} does not exist"));
            }
        }
        for entry in quoted("Entry point") {
            if !files.iter().any(|file| entry.starts_with(file.as_str())) {
                faults.push(format!(
                    "{title}: the entry point {entry} is in no listed file"
                ));
            }
        }
        let confirmation = fields.iter().find(|(name, _)| name == "Confirmation");
        if !confirmation.is_some_and(|(_, value)| value.contains("none was copyleft code")) {
            faults.push(format!("{title}: copyleft code is not ruled out"));
        }
        covered.extend(files);
    }
    let missing = sources.difference(&covered);
    faults.extend(missing.map(|file| format!("{file} is in no record")));
    faults
}

#[test]
fn clean_room_records() {
    let folder = root().join("crates/solid-engine/src");
    let sources: BTreeSet<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| format!("src/{}", entry.unwrap().file_name().to_str().unwrap()))
        .collect();
    let document = text("crates/solid-engine/PROVENANCE.md");
    assert_eq!(record_faults(&document, &sources), Vec::<String>::new());
    let titles: Vec<String> = records(&document)
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    for wanted in [
        "Writers",
        "Extraction",
        "Repair",
        "Ray casting",
        "Self-intersection test",
        "Normal integration",
    ] {
        assert!(
            titles.iter().any(|title| title == wanted),
            "no record of {wanted}"
        );
    }
    // Entry points name what the code really offers.
    for (title, fields) in records(&document) {
        let (_, entry) = fields
            .iter()
            .find(|(name, _)| name == "Entry point")
            .unwrap();
        for entry in entry.split('`').skip(1).step_by(2) {
            let (file, function) = entry.split_once("::").unwrap();
            let code = text(&format!("crates/solid-engine/{file}"));
            assert!(code.contains(&format!("fn {function}")), "{title}: {entry}");
        }
    }
    // What the check has to refuse.
    let spoiled = [
        document
            .replacen("- Confirmation: ", "- Confirmation:", 1)
            .replacen("none was copyleft code", "", 1),
        document.replacen("`src/relief.rs`", "`src/gone.rs`", 1),
        document.replacen("- Sources consulted: ", "- Consulted: ", 1),
    ];
    for spoiled in spoiled {
        assert_ne!(spoiled, document);
        assert!(!record_faults(&spoiled, &sources).is_empty());
    }
    let mut more = sources.clone();
    more.insert("src/new.rs".to_owned());
    assert!(!record_faults(&document, &more).is_empty());
}

/// A digest that counts its calls.
struct Counting(Cell<usize>);

impl Digest for Counting {
    fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
        self.0.set(self.0.get() + 1);
        Sha256.digest(bytes)
    }
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    finish(Sha256.digest(bytes)).unwrap().unwrap()
}

/// The digest of a payload as `A-059` defines it.
fn defined(bytes: &[u8], chunk: usize) -> [u8; 32] {
    if bytes.len() <= chunk {
        return hash(bytes);
    }
    let digests: Vec<u8> = bytes.chunks(chunk).flat_map(hash).collect();
    hash(&digests)
}

/// The chunk size that the thresholds give.
fn chunk_max() -> usize {
    let all: serde_json::Value = serde_json::from_str(&text("configs/limits.json")).unwrap();
    all["store_chunk_max"]["value"].as_u64().unwrap() as usize
}

#[test]
fn export_digest() {
    for chunk in [chunk_max(), 1 << 14] {
        for format in PRINTABLE {
            let mut sizes = [false; 2];
            for times in [1, if chunk == 1 << 14 { 4 } else { 7 }] {
                let digest = Rc::new(Counting(Cell::new(0)));
                let memory =
                    Memory::with_digest(MemoryTier::Full, QualityTier::Full, chunk, digest.clone());
                let mesh = refined(&cuboid([0.0; 3], [9.0, 7.0, 5.0]), times);
                let solid = Solid::round(&mesh, &Counter::new()).unwrap();
                let (export, sidecar, file) = exported(&memory, &solid, format);
                assert_eq!(sidecar.file, export.file);
                assert_eq!(sidecar.file.digest(), &defined(&file, chunk), "{format}");
                assert_eq!(sidecar.chunk_size, chunk as u64);
                assert_eq!(sidecar.size, file.len() as u64);
                assert_eq!(sidecar.format, format);
                assert!(digest.0.get() >= file.len().div_ceil(chunk));
                sizes[usize::from(file.len() > chunk)] = true;
                if file.len() > chunk {
                    assert_ne!(sidecar.file.digest(), &hash(&file));
                }
            }
            assert_eq!(sizes, [true; 2], "{format}: both sizes are needed");
        }
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[test]
fn export_buffer() {
    let limits = settings();
    let bound = limits.export_buffer_max as usize;
    let limit = |size: usize| match size {
        size if size < bound / 4 => "smaller",
        size if (bound / 2..2 * bound).contains(&size) => "near",
        size if size > 3 * bound => "larger",
        _ => "between",
    };
    let mut seen = BTreeSet::new();
    for (times, parts) in [(3, 1_u32), (8, 1), (8, 6)] {
        {
            let block = refined(&cuboid([0.0; 3], [9.0, 7.0, 5.0]), times);
            let mesh = (1..parts).fold(block.clone(), |all, at| {
                both(&all, &moved(&block, [f64::from(at) * 10.0, 0.0, 0.0]))
            });
            let solid = Solid::round(&mesh, &Counter::new()).unwrap();
            for format in PRINTABLE {
                let mut files = Vec::new();
                for seekable in [false, true] {
                    let memory =
                        Memory::new(MemoryTier::Minimum, QualityTier::Balanced, chunk_max());
                    let name = finish(write_solid(&memory, &solid)).unwrap().unwrap();
                    let tags = ProvenanceTags {
                        solid: name.address(),
                        regions: sidecar::regions(0, solid.triangles().len() as u64),
                    };
                    let tags = memory.store(&tags).unwrap();
                    let exporter = FileExporter { limits };
                    let verdict = ArtefactRef::new(name.address());
                    // The largest file is well below this, and the room is the destination's own.
                    let room = 80 * (solid.triangles().len() + solid.positions().len()) + (1 << 16);
                    memory.sink.replace(if seekable {
                        Sink::Room(vec![0; room], 0)
                    } else {
                        Sink::Gone
                    });
                    memory.most_held();
                    let (export, own) = most(|| {
                        use core_contracts::component::Exporter as _;
                        finish(exporter.export(&memory, format, name, verdict, tags))
                            .unwrap()
                            .unwrap()
                    });
                    let host = memory.most_held();
                    memory.sink.replace(Sink::Store);
                    let export = memory.load(export).unwrap();
                    let sidecar = memory
                        .load(ArtefactRef::<ExportSidecar>::new(export.sidecar))
                        .unwrap();
                    let size = sidecar.size as usize;
                    assert!(
                        own + host <= bound,
                        "{format} of {size} bytes: {own} and {host} bytes at once"
                    );
                    seen.insert((format, limit(size)));
                    files.push(export.file);
                }
                assert_eq!(files[0], files[1], "{format}");
            }
        }
    }
    for format in PRINTABLE {
        for size in ["smaller", "near", "larger"] {
            assert!(
                seen.contains(&(format, size)),
                "no {format} file is {size}: {seen:?}"
            );
        }
    }
}

// ---- Relief

/// The number of pixels along each side of the rendered normal maps.
const PIXELS: usize = 320;

/// A height towards the camera with its slopes to the right and down, at a pixel, and the side of the depth steps that it lies on.
type Scene = fn(f64, f64) -> (f64, [f64; 2], usize);

/// A dome with a raised plateau inside.
fn plateau(x: f64, y: f64) -> (f64, [f64; 2], usize) {
    let (u, v) = (x - 160.0, y - 160.0);
    let dome = 40.0 - (u * u + v * v) / 1000.0;
    let slopes = [-u / 500.0, -v / 500.0];
    if (90.0..190.0).contains(&x) && (110.0..230.0).contains(&y) {
        (dome + 30.0, slopes, 1)
    } else {
        (dome, slopes, 0)
    }
}

/// A sheet that is torn along a line from the middle down, so that one of its lower parts rises.
fn tear(x: f64, y: f64) -> (f64, [f64; 2], usize) {
    let wave = 10.0 * (x / 40.0).sin();
    let slope = (x / 40.0).cos() / 4.0;
    let down = (y - 160.0).max(0.0);
    if x >= 160.0 {
        (
            wave + 0.3 * down,
            [slope, if down > 0.0 { 0.3 } else { 0.0 }],
            1,
        )
    } else {
        (wave, [slope, 0.0], 0)
    }
}

fn render(scene: Scene) -> Normals {
    let pixel = |at: usize| (at % PIXELS, at / PIXELS);
    let normals = (0..PIXELS * PIXELS).map(|at| {
        let (x, y) = pixel(at);
        let (_, [right, down], _) = scene(x as f64, y as f64);
        let size = (right * right + down * down + 1.0).sqrt();
        [-right / size, -down / size, -1.0 / size].map(|part| part as f32)
    });
    Normals {
        size: [PIXELS; 2],
        values: normals.collect(),
        measured: vec![true; PIXELS * PIXELS],
    }
}

/// Where a height of a relief lies in its normal map.
fn pixel_of(relief: &Relief, at: usize) -> [f64; 2] {
    let place = |at: usize| (at * relief.pitch + relief.pitch / 2) as f64;
    [place(at % relief.size[0]), place(at / relief.size[0])]
}

/// The largest error of the heights after one offset for each side, and those offsets.
fn height_error(relief: &Relief, scene: Scene) -> f64 {
    let mut ranges = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for (at, height) in relief.heights.iter().enumerate() {
        let [x, y] = pixel_of(relief, at);
        let (wanted, _, side) = scene(x, y);
        let off = height.unwrap() - wanted;
        ranges[side] = [ranges[side][0].min(off), ranges[side][1].max(off)];
    }
    // The best offset lies in the middle of the errors.
    ranges
        .map(|[low, high]| (high - low) / 2.0)
        .into_iter()
        .fold(0.0, f64::max)
}

#[test]
fn relief_from_normals() {
    let limits = settings();
    for (name, scene) in [("a plateau", plateau as Scene), ("a tear", tear)] {
        let normals = render(scene);
        for tier in QualityTier::ALL {
            let relief = relief(&normals, *tier, &Counter::new()).unwrap();
            let mesh = extract(&relief.field, &Counter::new()).unwrap();
            let name = format!("{name} at {}", tier.name());
            sound(&name, &mesh);
            let error = height_error(&relief, scene);
            assert!(
                error <= limits.relief_error_max * mesh.diagonal(),
                "{name}: heights are off by {error}"
            );

            // The front keeps to the heights within one cell, and everything else is inferred.
            let cell = relief.field.spacing * 3.0_f64.sqrt();
            let step = relief.field.spacing;
            let front: Vec<Vector> = (0..relief.heights.len())
                .map(|at| {
                    let row = relief.size[1] - 1 - at / relief.size[0];
                    [
                        (at % relief.size[0]) as f64 * step,
                        row as f64 * step,
                        relief.heights[at].unwrap(),
                    ]
                })
                .collect();
            let tree = solid_engine::spatial::Tree::over(
                (0..mesh.triangles.len()).map(|face| mesh.corners(face)),
            )
            .unwrap();
            let far = front.iter().filter_map(|point| {
                tree.nearest(|face| mesh.corners(face as usize), *point, f64::INFINITY)
            });
            let far = far.map(|near| near.squared.sqrt()).fold(0.0, f64::max);
            assert!(
                far <= cell,
                "{name}: the front lies {far} from a height, where a cell is {cell}"
            );
            let back = mesh.bounds().unwrap()[0][2];
            let heights: std::collections::BTreeMap<[i64; 2], f64> = front
                .iter()
                .map(|[x, y, z]| ([x, y].map(|part| (part / step).round() as i64), *z))
                .collect();
            let (mut measured, mut walls) = (0, 0);
            for face in 0..mesh.triangles.len() {
                let corners = mesh.corners(face);
                // A corner belongs to the front if a height beside it lies within a cell of it.
                let on_front = corners.iter().all(|[x, y, z]| {
                    let [i, j] = [x, y].map(|part| (part / step).round() as i64);
                    let around = (-1..=1).flat_map(|a| (-1..=1).map(move |b| [i + a, j + b]));
                    let mut beside = around.filter_map(|place| heights.get(&place));
                    beside.any(|height| (height - z).abs() <= cell)
                });
                let deep = corners.iter().any(|corner| corner[2] < back + step);
                if mesh.measured[face] {
                    assert!(on_front && !deep, "{name}: {corners:?} is measured");
                    measured += 1;
                }
                walls += usize::from(!on_front || deep);
            }
            assert!(
                measured > relief.heights.len() && walls > 0,
                "{name}: {measured} measured and {walls} walls"
            );
        }
    }

    // Through the stage, with the notice.
    let memory = roomy();
    let normals = render(plateau);
    let side = PIXELS as u64;
    let values: Vec<f32> = normals.values.iter().flatten().copied().collect();
    let map = NormalMap {
        image: memory.put(b"photograph").unwrap(),
        normals: array(
            &memory,
            ElementType::F32,
            &[side, side, 3],
            &floats(&values),
        ),
    };
    let shape = ReconstructedShape::Relief(memory.store(&map).unwrap());
    let regions = sidecar::regions(side * side, side * side);
    let output = run_stage(&memory, &input(&memory, shape, regions, None)).unwrap();
    let verdict = memory.load(output.verdict).unwrap();
    assert!(verdict.passed(), "{:?}", verdict.defects);
    let report = memory.load(output.report).unwrap();
    assert_eq!(report.notices, [Notice::ReliefOnly]);
    for word in ["undercuts", "side walls", "back", "far away"] {
        assert!(Notice::ReliefOnly.name().contains(word));
    }
    let tags = memory.load(output.provenance).unwrap();
    assert_eq!(tags.solid, output.solid.address());
    let [measured, inferred] = tags.regions.as_slice() else {
        panic!("{:?}", tags.regions);
    };
    assert!(measured.tag == ProvenanceTag::Measured && inferred.tag == ProvenanceTag::Inferred);
}

#[test]
fn provenance_sidecar() {
    let mut mesh = placed(&both(&finned(0.7), &moved(&ball(6.0, 2), [40.0, 6.0, 6.0])));
    // Tags in no order that a file could have by chance.
    mesh.measured = (0..mesh.triangles.len())
        .map(|face| face * 7 % 3 == 1)
        .collect();
    let solid = Solid::round(&mesh, &Counter::new()).unwrap();
    let memory = roomy();
    for format in PRINTABLE {
        let (export, sidecar, file) = exported(&memory, &solid, format);
        let digest = (
            ContentAddress::from_digest(defined(&file, CHUNK)),
            file.len() as u64,
        );
        assert_eq!(digest.0, export.file);
        let facets = parse(format, &file);
        assert_eq!(sidecar.facets, facets.len() as u64);
        let mut found = [0; 2];
        for (facet, corners) in facets.iter().enumerate() {
            let same = |face: &usize| {
                mesh.corners(*face)
                    .map(|corner| corner.map(|part| part as f32))
                    == *corners
            };
            let face = (0..mesh.triangles.len()).find(same).unwrap();
            let tag = sidecar::tag(&sidecar, digest, facet as u64).unwrap();
            assert_eq!(
                tag == ProvenanceTag::Measured,
                mesh.measured[face],
                "{format}: facet {facet}"
            );
            found[usize::from(mesh.measured[face])] += 1;
        }
        assert!(found.iter().all(|count| *count > 0));
        assert!(sidecar::tag(&sidecar, digest, facets.len() as u64).is_err());

        let mut changed = file.clone();
        let last = changed.len() - 60;
        changed[last] ^= 1;
        let other = (
            ContentAddress::from_digest(defined(&changed, CHUNK)),
            digest.1,
        );
        assert!(sidecar::tag(&sidecar, other, 0).is_err(), "{format}");
        assert!(
            sidecar::tag(&sidecar, (digest.0, digest.1 + 1), 0).is_err(),
            "{format}"
        );
    }
}

// ---- Work units and components

#[test]
fn work_units() {
    let limits = settings();
    let count = |work: &dyn Fn(&Counter)| {
        let counter = Counter::new();
        work(&counter);
        counter.units.get()
    };
    // Extraction: one for each layer of cells, the border included.
    for layers in [5, 9] {
        let field = sampled(FieldKind::Occupancy, [0.0; 3], 1.0, [4, 4, layers], |_| 1.0);
        assert_eq!(
            count(&|work| drop(extract(&field, work).unwrap())),
            layers as u64 + 1
        );
    }
    // Rounding: one for each full batch of vertices, and one for the rest.
    let vertices = |count: usize| {
        let positions: Vec<Vector> = (0..count).map(|at| [at as f64, 0.0, 1.0]).collect();
        let faces = (0..count as u32 / 3).map(|face| [0, 1, 2].map(|at| face * 3 + at));
        Mesh::inferred(positions, faces.collect())
    };
    for (size, units) in [(3, 1), (ROUNDING_BATCH + 2 - (ROUNDING_BATCH + 2) % 3, 2)] {
        let mesh = vertices(size);
        assert_eq!(
            count(&|work| drop(Solid::round(&mesh, work).unwrap())),
            units,
            "{size} vertices"
        );
    }
    // The gate: edges, sizes, volume, each batch of pairs, and the nesting of shells.
    let solid = Solid::round(&placed(&ball(5.0, 4)), &Counter::new()).unwrap();
    let pairs = judge(&solid, &limits.gate, 1 << 20, &Counter::new())
        .unwrap()
        .tested_pairs;
    for batch in [100, 1000, 1 << 20] {
        let units = count(&|work| drop(judge(&solid, &limits.gate, batch, work).unwrap()));
        assert_eq!(
            units,
            4 + pairs.div_ceil(batch as u64),
            "batches of {batch}"
        );
    }
    // The analysis: overhang, stability, each full batch of samples, and the rest.
    let memory = constrained();
    let name = finish(write_solid(&memory, &solid)).unwrap().unwrap();
    let measured = |batch: usize, work: &Counter| {
        analyse(name, &solid, true, &limits.printer, &limits, batch, work).unwrap()
    };
    let samples = measured(64, &Counter::new()).wall_sampling.unwrap().samples;
    for batch in [64, 1000] {
        assert_eq!(
            count(&|work| drop(measured(batch, work))),
            3 + samples / batch as u64,
            "batches of {batch}"
        );
    }
    // Integration and repair work until they are done, so more work gives more units, and stopping after any unit ends them there.
    let small = Normals {
        size: [32; 2],
        values: vec![[0.0, 0.0, -1.0]; 32 * 32],
        measured: Vec::new(),
    };
    let rod = cuboid([0.0; 3], [1.0, 1.0, 24.0]);
    type Step<'a> = &'a dyn Fn(&Counter) -> Result<(), EngineError>;
    let steps: [Step; 3] = [
        &|work| relief(&render(plateau), QualityTier::Minimum, work).map(drop),
        &|work| repair(&rod, &limits, work).map(drop),
        &|work| thicken(&rod, &limits, None, work).map(drop),
    ];
    let flat = count(&|work| drop(relief(&small, QualityTier::Minimum, work).unwrap()));
    for (step, run) in steps.into_iter().enumerate() {
        let whole = Counter::new();
        run(&whole).unwrap();
        let whole = whole.units.get();
        assert!(whole > 3, "step {step} reports {whole} units");
        assert!(
            step > 0 || whole > flat,
            "{whole} units for a plateau and {flat} for a plane"
        );
        for stop in [1, whole / 2, whole - 1] {
            let stopped = Counter::stopping_after(stop);
            assert_eq!(
                run(&stopped),
                Err(EngineError::Stopped),
                "step {step} after {stop}"
            );
            assert_eq!(
                stopped.units.get(),
                stop,
                "step {step} goes on after {stop}"
            );
        }
    }

    // The stage reports the units of its steps and nothing else.
    let field = sampled(
        FieldKind::SignedDistance,
        [-6.0; 3],
        0.5,
        [25; 3],
        |point| length(point) - 5.0,
    );
    let memory = constrained();
    let shape = stored(&memory, &field);
    let output = run_stage(&memory, &input(&memory, shape, Vec::new(), Some(1.0))).unwrap();
    let batches = Batches::of(MemoryTier::Minimum);
    let expected = Counter::new();
    let mesh = placed(&extract(&field, &expected).unwrap());
    let solid = Solid::round(&mesh, &expected).unwrap();
    judge(&solid, &limits.gate, batches.pairs, &expected).unwrap();
    analyse(
        output.solid,
        &solid,
        true,
        &limits.printer,
        &limits,
        batches.samples,
        &expected,
    )
    .unwrap();
    assert_eq!(memory.units.get(), expected.units.get());
    assert_eq!(
        *memory.steps.borrow(),
        ["extraction", "rounding", "gate", "analysis"]
    );
}

#[test]
fn swap_components() {
    let limits = settings();
    let replaced = [
        ComponentKind::SolidKernel,
        ComponentKind::PrintabilityAnalyser,
        ComponentKind::Exporter,
    ];
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut catalogue = Catalogue::default();
    catalogue.solid_kernel(Rc::new(Manifold)).unwrap();
    catalogue
        .printability_analyser(Rc::new(RayCastAnalyser { limits }))
        .unwrap();
    catalogue
        .exporter(Rc::new(FileExporter { limits }))
        .unwrap();
    for kind in ComponentKind::ALL {
        let own = contract_version(*kind);
        let mock = |id, contract| {
            Rc::new(MockComponent {
                id,
                contract,
                log: Rc::clone(&log),
            })
        };
        offer(&mut catalogue, *kind, mock("replacement", own)).unwrap();
        let next = ContractVersion::new(own.major + 1, 0);
        let refused = offer(&mut catalogue, *kind, mock("future", next));
        assert!(matches!(refused, Err(ComponentError::Version(_))), "{kind}");
    }
    let block = cuboid([0.0; 3], [10.0, 8.0, 6.0]);
    for chosen in [None].into_iter().chain(replaced.map(Some)) {
        let selection: Selection = chosen
            .map(|kind| (kind, "replacement".to_owned()))
            .into_iter()
            .collect();
        let parts = catalogue.resolve(&selection).unwrap();
        log.borrow_mut().clear();
        let memory = roomy();
        let solid = Solid::round(&block, &Counter::new()).unwrap();
        let mesh = finish(write_solid(&memory, &solid)).unwrap().unwrap();
        let union = parts
            .solid_kernel
            .boolean(&memory, BooleanOperation::Union, mesh, mesh);
        let joined = finish(union).unwrap();
        let stage = SolidStage {
            limits,
            analyser: Rc::clone(&parts.printability_analyser),
        };
        let nothing = ReconstructedShape::SignedDistance(ArtefactRef::new(mesh.address()));
        let input = input(&memory, nothing, Vec::new(), Some(1.0));
        let solidified = finish(stage.solidify_mesh(&memory, &input, block.clone())).unwrap();
        let stage = FileStage {
            limits,
            exporter: Rc::clone(&parts.exporter),
        };
        let refused = |kind| chosen == Some(kind);
        assert_eq!(joined.is_err(), refused(ComponentKind::SolidKernel));
        assert_eq!(
            solidified.is_err(),
            refused(ComponentKind::PrintabilityAnalyser)
        );
        if let Ok(output) = solidified {
            let input = ExportInput {
                solid: output.solid,
                verdict: output.verdict,
                report: output.report,
                provenance: output.provenance,
                format: ExportFormat::Stl,
            };
            let ended = finish(stage.run(&memory, &input)).unwrap();
            // The mock writes no format, so the stage does not ask it for one.
            assert_eq!(ended.is_err(), refused(ComponentKind::Exporter));
            if refused(ComponentKind::Exporter) {
                assert!(parts.exporter.formats().is_empty());
                let file = parts.exporter.export(
                    &memory,
                    ExportFormat::Stl,
                    output.solid,
                    output.verdict,
                    output.provenance,
                );
                assert!(finish(file).unwrap().is_err());
            }
        }
        let called: Vec<String> = chosen
            .iter()
            .map(|kind| format!("replacement {kind}"))
            .collect();
        assert_eq!(*log.borrow(), called);
    }
    let future = Selection::from([(ComponentKind::SolidKernel, "future".to_owned())]);
    assert!(catalogue.resolve(&future).is_err());

    // No neighbour names the crates of the defaults, except to test with them.
    for neighbour in [
        "core-contracts",
        "artefact-store",
        "orchestrator",
        "stage-runtime",
    ] {
        let manifest = text(&format!("crates/{neighbour}/Cargo.toml"));
        let shipped = manifest
            .split("[dev-dependencies]")
            .next()
            .unwrap()
            .to_owned();
        let folder = root().join(format!("crates/{neighbour}/src"));
        let mut code = shipped;
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                code += &std::fs::read_to_string(path).unwrap();
            }
        }
        for name in ["solid-engine", "solid_engine", "manifold", "clipper"] {
            assert!(!code.contains(name), "{neighbour} names {name}");
        }
    }
}
