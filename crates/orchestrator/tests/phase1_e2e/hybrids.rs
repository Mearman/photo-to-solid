//! Hybrid jobs whose parts meet, miss each other, or hide each other.

use std::rc::Rc;

use core_contracts::names::{JobState, StageKind};
use orchestrator::supervisor::Offer;

use crate::bench::*;
use crate::jobs::*;

/// A hybrid job of an organic and a parametric solid, seen along the first axes.
fn of(organic: &Solid, part: &Solid, count: usize, marked: &[usize]) -> Job {
    let mut job = hybrid(count);
    let (photos, axes) = sided(&both(Rc::clone(organic), Rc::clone(part)), count);
    job.given.regions = marked
        .iter()
        .map(|at| (*at, region(&photos[*at], part, organic)))
        .collect();
    job.given.photos = photos;
    job.given.choices.axes = axes;
    job
}

fn ended(job: &Job) -> Bench {
    let bench = Bench::new(&job.setup);
    bench.submit(&job.given);
    bench.run();
    bench
}

fn blocked(bench: &Bench, reason: &str) {
    assert_eq!(bench.job.manifest().state, JobState::Failed);
    assert!(bench.failure().contains(reason), "{}", bench.failure());
    assert!(bench.exported().is_none() && !bench.has(StageKind::Solidification));
    let offers = bench.offers();
    assert!(offers.contains(&Offer::OrganicHandoff), "{offers:?}");
    assert!(!offers.contains(&Offer::PrintableExport));
}

pub fn composition_failures() {
    let (organic, part) = halves();
    // The ball floats above the plate, so the result is two bodies.
    let apart = of(&ball([0.0, 0.0, 22.0], 10.0), &part, 4, &[0, 1, 2, 3]);
    blocked(&ended(&apart), "separate bodies");
    // The primary view of the organic part has no axis, so it has no place in the frame of the assigned ones.
    let mut unassigned = of(&organic, &part, 4, &[0, 1, 2, 3]);
    unassigned.given.choices.axes.truncate(2);
    unassigned.given.regions = unassigned.given.regions.split_off(2);
    let bench = ended(&unassigned);
    assert_eq!(bench.job.manifest().state, JobState::Failed);
    assert!(bench.exported().is_none(), "{}", bench.failure());
    // An intersection that fails, and then a primary view whose extrusion fails too.
    let (photos, axes) = sided(&cuboid([0.0; 3], [60.0, 40.0, 20.0]), 2);
    let mut parts = Given::parametric(&photos, Some(1e-9));
    parts.choices.axes = vec![axes[0]];
    let bench = Bench::new(&Setup::new());
    bench.submit(&parts);
    bench.run();
    blocked(&bench, "");
}

/// The largest height at which the exported solid holds a facet within `reach` of a line along the third axis.
fn top(bench: &Bench, at: [f64; 2], reach: f64) -> f64 {
    let facets = bench.facets();
    let near = facets
        .iter()
        .flatten()
        .filter(|corner| (corner[0] - at[0]).hypot(corner[1] - at[1]) <= reach);
    near.map(|corner| corner[2])
        .fold(f64::NEG_INFINITY, f64::max)
}

pub fn hybrid_composition() {
    let (organic, _) = halves();
    std::thread::scope(|scope| {
        let organic = || ball([0.0, 0.0, 22.0], 16.0);
        // A hole drilled through the plate beside the ball stays free of organic material.
        scope.spawn(move || {
            let hole = rod(2, [22.0, 0.0, 0.0], 5.0);
            let drilled = without(cuboid([0.0; 3], [60.0, 40.0, 20.0]), hole);
            let job = of(&organic(), &drilled, 4, &[0, 1, 2, 3]);
            let bench = job.finished();
            let plain = hybrid(4).finished();
            let volume = plain.volume() - bench.volume();
            let expected = std::f64::consts::PI * 25.0 * 20.0;
            assert!(near(volume, expected, 0.05), "{volume} {expected}");
            assert!(top(&bench, [30.0, 20.0], 8.0) > 30.0);
        });
        // A ball that hides a part of the plate, and is hidden by it from the front, is no failure.
        scope.spawn(move || {
            let (_, plate) = halves();
            let job = of(&organic(), &plate, 4, &[0, 1, 2, 3]);
            let bench = job.finished();
            assert!(bench.verdict().passed());
        });
    });
    drop(organic);
}

/// Two solids that stand in the frame of two far cameras, one from above and one from the front, with their own regions marked.
struct Posed {
    memory: solid_testkit::context::Memory,
    input: core_contracts::stage::SolidificationInput,
    part: solid_engine::mesh::Mesh,
}

/// A plate of 60 by 40 by 20 with a round hole through its middle, which its profile holds as an inner loop.
fn drilled() -> core_contracts::schema::ParametricRepresentation {
    use core_contracts::schema::{
        BooleanOperation, Feature, FeatureOperation, Sketch, SketchCurve, SketchLoop,
    };
    let corners = [[30.0, -20.0], [30.0, 20.0], [-30.0, 20.0], [-30.0, -20.0]];
    core_contracts::schema::ParametricRepresentation {
        features: vec![Feature {
            name: "plate".to_owned(),
            operation: FeatureOperation::Extrusion {
                sketch: Sketch {
                    origin: [0.0, 0.0, -10.0],
                    x_axis: [1.0, 0.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    outer: SketchLoop::Path {
                        start: corners[3],
                        curves: corners.map(|to| SketchCurve::Line { to }).to_vec(),
                    },
                    inner: vec![SketchLoop::Circle {
                        centre: [0.0, 0.0],
                        radius: 6.0,
                    }],
                },
                depth: 20.0,
                boolean: BooleanOperation::Union,
            },
        }],
    }
}

/// A block as a mesh.
fn block_mesh(low: [f64; 3], high: [f64; 3]) -> solid_engine::mesh::Mesh {
    let corner = |at: usize| {
        [0, 1, 2].map(|axis| {
            if at >> axis & 1 == 1 {
                high[axis]
            } else {
                low[axis]
            }
        })
    };
    let faces = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    solid_engine::mesh::Mesh::inferred((0..8).map(corner).collect(), faces.to_vec())
}

impl Posed {
    /// The place of the organic block as it was photographed: it stands on the plate, over the hole.
    const BLOCK: [[f64; 3]; 2] = [[-15.0, -15.0, -10.0], [15.0, 15.0, 30.0]];

    fn new(setup: &Setup) -> Self {
        use core_contracts::artefact::ArtefactRef;
        use core_contracts::choices::{MarkedRegion, UserChoices};
        use core_contracts::ladder::{MemoryTier, QualityTier};
        use core_contracts::names::{ElementType, ExportFormat};
        use core_contracts::schema::{
            ArrayRef, CalibrationResult, CameraPose, CameraPoses, Mask, ProvenanceTags, RawInput,
        };
        use core_contracts::stage::{ReconstructedShape, SolidificationInput};
        let memory = solid_testkit::context::Memory::new(
            MemoryTier::Balanced,
            QualityTier::Balanced,
            1 << 20,
        );
        let plate = without(cuboid([0.0; 3], [60.0, 40.0, 20.0]), rod(2, [0.0; 3], 6.0));
        let organic = cuboid([0.0, 0.0, 10.0], [30.0, 30.0, 40.0]);
        let part = memory.store(&drilled()).unwrap();
        let tags = memory
            .store(&ProvenanceTags {
                solid: part.address(),
                regions: Vec::new(),
            })
            .unwrap();
        let mut input = SolidificationInput::of(
            ReconstructedShape::Parametric(part),
            tags,
            memory.store(&CalibrationResult::Uncalibrated).unwrap(),
            ExportFormat::Stl,
        );
        input.part = Some(part);
        input.part_provenance = Some(tags);
        let (mut poses, mut regions) = (Vec::new(), Vec::new());
        // The front view is the primary one.
        for (at, (towards, up)) in SIDES.iter().take(2).enumerate() {
            let camera = along(*towards, *up);
            let image = memory.put(format!("photo {at}").as_bytes()).unwrap();
            let taken = Photo {
                name: format!("side {at}"),
                file: Vec::new(),
                camera,
                size: SMALL,
            };
            let own = region(&taken, &plate, &organic);
            let whole = depths(
                &both(Rc::clone(&plate), Rc::clone(&organic)),
                &camera,
                SMALL,
            );
            let whole: Vec<u8> = whole
                .iter()
                .map(|far| u8::from(far.is_finite()) * 255)
                .collect();
            let array = |bytes: &[u8]| ArrayRef {
                address: memory.put(bytes).unwrap(),
                element: ElementType::U8,
                shape: vec![SMALL[1] as u64, SMALL[0] as u64],
            };
            input.images.push(
                memory
                    .store(&RawInput {
                        image,
                        display_name: taken.name.clone(),
                        width: SMALL[0] as u32,
                        height: SMALL[1] as u32,
                        focal_length_px: None,
                        subject_distance_m: None,
                    })
                    .unwrap(),
            );
            let coverage = array(&whole);
            input
                .masks
                .push(memory.store(&Mask { image, coverage }).unwrap());
            regions.push(MarkedRegion {
                image,
                coverage: array(&own),
            });
            poses.push(CameraPose {
                image,
                rotation: camera.rotation,
                translation: camera.translation,
                focal_length_px: camera.focal,
                principal_point: camera.centre,
                reprojection_error_px: None,
            });
        }
        let choices: ArtefactRef<UserChoices> = memory
            .store(&UserChoices {
                regions,
                ..UserChoices::default()
            })
            .unwrap();
        input.choices = Some(choices);
        input.poses = Some(
            memory
                .store(&CameraPoses {
                    views: poses,
                    unregistered: Vec::new(),
                })
                .unwrap(),
        );
        let compiler = setup.compiler();
        let compiled = {
            use core_contracts::component::ParametricCompiler;
            solid_testkit::context::finish(compiler.compile(&memory, part))
                .unwrap()
                .unwrap()
        };
        let solid = memory.load(compiled).unwrap().solid.unwrap();
        let part = solid_testkit::context::finish(solid_engine::stage::read_mesh(&memory, solid));
        Self {
            memory,
            input,
            part: part.unwrap().unwrap(),
        }
    }

    /// Joins the plate with the organic block after it was moved, and gives the volume of the result.
    fn joined(&self, setup: &Setup, shift: [f64; 3]) -> Result<f64, String> {
        use solid_engine::stage::Composer;
        let move_by = |corner: [f64; 3]| [0, 1, 2].map(|axis| corner[axis] + shift[axis]);
        let organic = block_mesh(move_by(Self::BLOCK[0]), move_by(Self::BLOCK[1]));
        let joiner = setup.joiner();
        let joined = joiner.compose(&self.memory, &self.input, organic, self.part.clone());
        let joined = solid_testkit::context::finish(joined).unwrap();
        joined
            .map(|mesh| mesh.volume())
            .map_err(|error| error.to_string())
    }
}

/// What the envelope removes, and which displacements the marked views notice.
pub fn envelope_and_views() {
    let setup = Setup::new();
    let posed = Posed::new(&setup);
    let volume = posed.joined(&setup, [0.0; 3]).unwrap();
    // The hole stays empty beneath the block, and all of the block above the plate stays.
    let hole = std::f64::consts::PI * 36.0 * 20.0;
    let expected = 60.0 * 40.0 * 20.0 - hole + 30.0 * 30.0 * 20.0;
    assert!(near(volume, expected, 2e-3), "{volume} {expected}");
    // The front view sees a shift to the side, and only the one from above a shift along the front's line of sight.
    for (shift, name) in [([9.0, 0.0, 0.0], "side 0"), ([0.0, 9.0, 0.0], "side 1")] {
        let failed = posed.joined(&setup, shift).unwrap_err();
        assert!(
            failed.contains(name) && failed.contains("covers its own region"),
            "{failed}"
        );
    }
    // A small shift is within what the threshold allows.
    assert!(posed.joined(&setup, [0.5, 0.5, 0.0]).is_ok());
}
