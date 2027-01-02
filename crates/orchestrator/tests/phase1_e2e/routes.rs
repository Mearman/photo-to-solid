//! What holds on every route and in every mode, and how a route is chosen.

use std::cell::RefCell;
use std::rc::Rc;

use cad_testkit::kernel::{MockKernel, Script};
use core_contracts::artefact::ContentAddress;
use core_contracts::choices::{Question, RouteReport};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ReconstructionModel, ReconstructionViews,
};
use core_contracts::names::{
    CalibrationStatus, ExportFormat, JobMode, JobState, ProvenanceTag, Route, StageKind, Verdict,
    ViewStatus,
};
use core_contracts::schema::{BooleanOperation, BuildSettings, CalibrationResult, ProvenanceTags};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionOutput, StageContext, read_all, read_artefact, write_artefact,
};
use measured_recon::components::GraphCutSegmenter;
use orchestrator::routing::{Coverage, Decision, RouteLimits, Shipped, TARGETS, Withholding};
use orchestrator::supervisor::Offer;

use crate::bench::*;
use crate::jobs::*;

/// Finishes every job, each on a thread of its own, and checks it.
fn each(check: impl Fn(&Job, &Bench) + Sync) {
    each_with(|_| {}, check);
}

/// Changes the build of every job, finishes each on a thread of its own, and checks it.
fn each_with(change: impl Fn(&mut Setup) + Sync, check: impl Fn(&Job, &Bench) + Sync) {
    let (change, check) = (&change, &check);
    std::thread::scope(|scope| {
        for at in 0..all().len() {
            scope.spawn(move || {
                let mut job = all().remove(at);
                change(&mut job.setup);
                let bench = job.finished();
                println!("{} finished", job.name);
                check(&job, &bench);
            });
        }
    });
}

const SHIPPED: Shipped = Shipped {
    dense: true,
    registration: true,
};

pub fn route_selection() {
    for changes in [
        vec![],
        vec![
            ("dense_views_min", 12.0),
            ("dense_spread_min", 50.0),
            ("dense_overlap_min", 0.8),
        ],
    ] {
        let limits = RouteLimits::read(&limits(&changes)).unwrap();
        let first = |photos| limits.first(photos, None, SHIPPED);
        assert_eq!(first(1), Decision::Run(Route::SingleImage));
        assert_eq!(first(2), Decision::Run(Route::SparseView));
        assert_eq!(
            first(limits.dense_views - 1),
            Decision::Run(Route::SparseView)
        );
        assert_eq!(first(limits.dense_views), Decision::Register);
        let good = Coverage {
            views: limits.dense_views,
            spread: limits.dense_spread,
            overlap: limits.dense_overlap,
        };
        let after = |coverage: Coverage| limits.after_registration(Some(&coverage), false);
        assert!(after(good).is_ok());
        let short = [
            Coverage {
                views: good.views - 1,
                ..good
            },
            Coverage {
                spread: good.spread - 0.5,
                ..good
            },
            Coverage {
                overlap: good.overlap - 0.01,
                ..good
            },
        ];
        for coverage in short {
            assert!(after(coverage).is_err(), "{coverage:?}");
        }
        assert!(limits.after_registration(None, false).is_err());
    }
    // Three views are the least that any setting may ask for.
    let least = limits(&[("dense_views_min", 3.0)]);
    assert_eq!(RouteLimits::read(&least).unwrap().dense_views, 3);
    assert!(RouteLimits::read(&limits(&[("dense_views_min", 2.0)])).is_err());

    // A model that several views condition takes a small set where the build has one.
    let seen = Rc::new(RefCell::new(Vec::new()));
    let own = Rc::clone(&seen);
    let setup = Setup::with(&[("hull_spread_min", 40.0)]).reroute(move |routes| {
        routes.sparse = Some(Rc::new(Recorded {
            id: "mock-sparse",
            routes: vec![Route::SparseView],
            inner: Rc::clone(&routes.carving),
            seen: Rc::clone(&own),
        }));
    });
    let bench = Bench::new(&setup);
    bench.submit(&Given::organic(&round(&painted(), &ring(5))));
    bench.view(StageKind::Reconstruction);
    assert_eq!(
        bench.route_report().components,
        ["mock-sparse"],
        "{}",
        bench.failure()
    );
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(seen.borrow()[0].len(), 5);
}

/// Photographs that share nothing, since each shows another object.
pub fn strangers(count: usize) -> Vec<Photo> {
    let cameras = ring(count);
    let solids = [
        ball([0.0; 3], 25.0),
        cuboid([400.0, 0.0, 0.0], [40.0, 60.0, 30.0]),
        cuboid([0.0, 700.0, 0.0], [70.0, 20.0, 30.0]),
        ball([0.0, 0.0, 900.0], 30.0),
    ];
    let shots = cameras.into_iter().enumerate();
    shots
        .map(|(at, mut camera)| {
            // The camera moves with its own object, so that each photograph shows one.
            let shift = [
                [0.0; 3],
                [400.0, 0.0, 0.0],
                [0.0, 700.0, 0.0],
                [0.0, 0.0, 900.0],
            ][at % 4];
            let moved = measured_recon::linear::apply(&camera.rotation, &shift);
            for axis in 0..3 {
                camera.translation[axis] -= moved[axis];
            }
            photograph(
                &format!("stranger {at}"),
                &solids[at % 4],
                camera,
                SMALL,
                Some(FILM),
            )
        })
        .collect()
}

pub fn registration_failure() {
    let low = [
        ("dense_views_min", 4.0),
        ("dense_spread_min", 30.0),
        ("dense_overlap_min", 0.3),
        ("hull_spread_min", 30.0),
    ];
    let narrow = [
        ("dense_views_min", 4.0),
        ("dense_spread_min", 80.0),
        ("dense_overlap_min", 0.3),
        ("hull_spread_min", 30.0),
    ];
    let cases = [
        (low, strangers(4), "too little of the same places"),
        (narrow, round(&painted(), &ring(4)), "degrees apart"),
    ];
    for (changes, photos, reason) in cases {
        let bench = Bench::new(&Setup::with(&changes));
        bench.submit(&Given::organic(&photos));
        assert_eq!(bench.run(), JobState::AwaitingChoice);
        assert!(bench.failure().contains(reason), "{}", bench.failure());
        assert_eq!(bench.offers(), [Offer::Answer(Question::SparseViewRoute)]);
        assert!(!bench.has(StageKind::Reconstruction));
        // Nothing starts until the user accepts, a further run included.
        assert_eq!(bench.run(), JobState::AwaitingChoice);
        assert!(!bench.has(StageKind::Reconstruction));
        let mut choices = bench.choices();
        choices.sparse_view_accepted = true;
        bench.choose(&choices);
        assert_eq!(bench.route_report().route, Some(Route::SparseView));
    }
}

pub fn mode_routing() {
    each(|job, bench| {
        let output = bench.reconstructed();
        let report = bench.route_report();
        assert_eq!(report.route, job.route, "{}", job.name);
        assert_eq!(
            is_organic(output.shape),
            job.mode != JobMode::Parametric,
            "{}",
            job.name
        );
        assert_eq!(
            output.part.is_some(),
            job.mode == JobMode::Hybrid,
            "{}",
            job.name
        );
    });
    // Other regions make another part.
    let mut other = hybrid(1);
    let part_of = |job: &Job| {
        let bench = Bench::new(&job.setup);
        bench.submit(&job.given);
        bench.view(StageKind::Reconstruction);
        bench.read(bench.reconstructed().part.unwrap())
    };
    let first = part_of(&other);
    let photo = &other.given.photos[0];
    let narrower = depths(
        &cuboid([0.0; 3], [40.0, 40.0, 20.0]),
        &photo.camera,
        photo.size,
    );
    let marked = other.given.regions[0].1.iter().zip(&narrower);
    let marked = marked.map(|(old, far)| if far.is_finite() { *old } else { 0 });
    other.given.regions[0].1 = Rc::new(marked.collect());
    assert_ne!(first, part_of(&other));
    // Without a region nothing is dispatched.
    let mut none = hybrid(1);
    none.given.regions.clear();
    let bench = Bench::new(&none.setup);
    bench.submit(&none.given);
    assert_eq!(bench.run(), JobState::Failed);
    assert!(
        bench.failure().contains("Mark the regions"),
        "{}",
        bench.failure()
    );
    let starts = bench.host.lines("launch");
    assert!(starts.is_empty(), "{starts:?}");
    assert!(!bench.has(StageKind::Reconstruction));
}

/// Every artefact that leads to `from`, itself included, by what its stage read.
fn lineage(bench: &Bench) -> Vec<ContentAddress> {
    use core_contracts::stage::Exchange;
    let manifest = bench.job.manifest();
    let export = &manifest.stages[&StageKind::Export];
    let mut found: Vec<_> = export
        .input
        .artefacts()
        .iter()
        .map(|own| own.address)
        .collect();
    for stage in [StageKind::Solidification, StageKind::Reconstruction] {
        let Some(record) = manifest.stages.get(&stage) else {
            continue;
        };
        let given = record.output.artefacts();
        if given.iter().any(|own| found.contains(&own.address)) {
            found.extend(record.input.artefacts().iter().map(|own| own.address));
        }
    }
    found
}

pub fn field_lineage() {
    each(|job, bench| {
        if job.mode == JobMode::Parametric {
            return;
        }
        let shape = match bench.reconstructed().shape {
            ReconstructedShape::SignedDistance(field) => field.address(),
            ReconstructedShape::Occupancy(field) => field.address(),
            // A relief's field is made from its normals in the fourth stage.
            ReconstructedShape::Relief(map) => map.address(),
            ReconstructedShape::Parametric(_) => panic!("{} is a part", job.name),
        };
        assert!(lineage(bench).contains(&shape), "{}", job.name);
        assert!(!bench.bytes(shape).is_empty());
    });
}

pub fn parametric_lineage() {
    let with_kernel = |setup: &mut Setup| setup.kernel = Some(exact_kernel());
    each_with(with_kernel, |job, bench| {
        let output = bench.reconstructed();
        let part = match output.shape {
            ReconstructedShape::Parametric(part) => Some(part),
            _ => output.part,
        };
        let state = Bench::export(bench, ExportFormat::Step);
        let Some(part) = part else {
            // An organic solid has no exact surfaces, and no kernel is asked for it.
            let omitted = bench.job.manifest().omitted;
            let reason = omitted.map_or_else(|| bench.failure(), |omitted| omitted.reason);
            assert!(reason.contains("exact"), "{}: {state}: {reason}", job.name);
            assert!(bench.host.lines("launch export exact").is_empty());
            return;
        };
        let compiled = bench.solidified().compilation.unwrap();
        let compiled = bench.read(compiled);
        assert_eq!(
            compiled.attempts.last().unwrap().representation,
            part,
            "{}",
            job.name
        );
        // The part goes to the kernel by itself, without what a hybrid joins it to.
        assert_eq!(
            state,
            JobState::Completed,
            "{}: {}",
            job.name,
            bench.failure()
        );
        let (export, _) = bench.exported().unwrap();
        assert_eq!(export.format, ExportFormat::Step);
        let file = String::from_utf8(bench.bytes(export.file)).unwrap();
        assert!(file.starts_with("ISO-10303-21;"), "{}", job.name);
        assert_eq!(file.matches("MANIFOLD_SOLID_BREP(").count(), 1);
        // Every part that these jobs make is a block, whose longest side is the one that was measured.
        let corners = corners(&file);
        assert_eq!(corners.len(), 8, "{}", job.name);
        let side = |axis: usize| {
            let along = corners.iter().map(|corner| corner[axis]);
            let ends = along.fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], at| {
                [low.min(at), high.max(at)]
            });
            ends[1] - ends[0]
        };
        let longest = [0, 1, 2].map(side).into_iter().fold(0.0, f64::max);
        let expected = bench.bounds().into_iter().fold(0.0, f64::max);
        assert!(
            longest <= expected * 1.001 && longest > expected * 0.4,
            "{}: {longest} of {expected}",
            job.name
        );
    });
}

/// The corners of the solid that a STEP file holds.
fn corners(file: &str) -> Vec<[f64; 3]> {
    let entities: std::collections::BTreeMap<&str, &str> = file
        .split(';')
        .filter_map(|line| line.trim().split_once('='))
        .map(|(name, entity)| (name.trim(), entity.trim()))
        .collect();
    let place = |entity: &&str| -> Option<[f64; 3]> {
        let named = entity.strip_prefix("VERTEX_POINT(")?.split_once(',')?.1;
        let point = entities.get(named.trim_end_matches(')').trim())?;
        let list = point.split_once(",(")?.1.split_once(')')?.0;
        let list = list.split(',').map(|part| part.trim().parse().ok());
        list.collect::<Option<Vec<f64>>>()?.try_into().ok()
    };
    entities.values().filter_map(place).collect()
}

pub fn gate_every_route() {
    each(|job, bench| {
        let verdict = bench.verdict();
        assert!(verdict.passed(), "{}: {:?}", job.name, verdict.defects);
        assert_eq!(verdict.solid, bench.solidified().solid);
        assert!(bench.volume() > 0.0, "{}", job.name);
    });
    // A solid that repair cannot save has no export, and is offered a rebuild that the user has to confirm.
    let job = &all()[0];
    let setup = Setup::with(&[("fold_angle_max", 10.0)]).reroute(|routes| {
        routes.single = vec![Rc::new(Coarse)];
    });
    let bench = Bench::new(&setup);
    bench.submit(&job.given);
    bench.run();
    assert!(!bench.verdict().passed());
    let (ends, length) = job.measure(&bench);
    bench.pick(&[picked(ends, length)]);
    for format in [ExportFormat::Stl, ExportFormat::ThreeMf] {
        bench.export(format);
        assert!(bench.exported().is_none());
    }
    let offers = bench.offers();
    assert!(
        offers
            .iter()
            .any(|offer| matches!(offer, Offer::ThickenedRebuild { .. })),
        "{offers:?}"
    );
    // A build orientation turns the file's coordinates, and only the fourth stage runs again.
    let job = &all()[5];
    let bench = job.finished();
    let flat = bench.sides();
    let before = bench.host.log().len();
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let settings = BuildSettings {
        rotation: [half, half, 0.0, 0.0],
        thresholds: core_contracts::schema::PrinterThresholds {
            wall_min: 0.8,
            overhang_max: 45.0,
            components_max: 1,
            topple_min: 10.0,
            build_volume: [220.0, 220.0, 250.0],
        },
    };
    pollster::block_on(bench.orchestrator.set_build(&bench.job, Some(&settings))).unwrap();
    assert_eq!(bench.export(ExportFormat::Stl), JobState::Completed);
    let turned = bench.sides();
    assert!(
        near(turned[1], flat[2], 1e-4) && near(turned[2], flat[1], 1e-4),
        "{turned:?}"
    );
    let log = bench.host.log()[before..].to_vec();
    let launched: Vec<_> = log
        .iter()
        .filter(|line| line.starts_with("launch"))
        .collect();
    assert_eq!(launched.len(), 2, "{launched:?}");
    assert!(launched[0].contains("solidifying") && launched[1].contains("export"));
}

pub fn report_every_route() {
    each(|job, bench| {
        let report = bench.printability();
        assert_eq!(report.solid, bench.solidified().solid, "{}", job.name);
        assert_ne!(report.wall_thickness.verdict, Verdict::BlockedUncalibrated);
        assert!(report.wall_thickness.value.is_some(), "{}", job.name);
        assert!(
            report.bodies.value.is_some_and(|bodies| bodies >= 1.0),
            "{}",
            job.name
        );
        assert!(report.stability.value.is_some() && report.overhang.value.is_some());
    });
}

pub fn tags_per_route() {
    each(|job, bench| {
        let tags = bench.read(bench.solidified().provenance);
        let measured = |tag| tag == ProvenanceTag::Measured;
        let held: u64 = tags
            .regions
            .iter()
            .filter(|region| measured(region.tag))
            .map(|region| region.faces)
            .sum();
        // Only the route that measures has surface that three photos fix. All that is generated, extruded, or invented is not.
        match job.name {
            "measured" => assert!(held > 0, "nothing is measured"),
            "carved" => {}
            name => assert_eq!(held, 0, "{name}"),
        }
    });
}

/// Exports a job in a format, and holds the sidecar of the file against the tags of the solid.
fn with_sidecar(job: &Job, bench: &Bench, format: ExportFormat) {
    assert_eq!(
        bench.export(format),
        JobState::Completed,
        "{} in {format}: {}",
        job.name,
        bench.failure()
    );
    let (export, sidecar) = bench.exported().unwrap();
    assert_eq!((export.format, sidecar.format), (format, format));
    assert_eq!(sidecar.file, export.file, "{}", job.name);
    assert_eq!(sidecar.size, bench.bytes(export.file).len() as u64);
    assert!(sidecar.facets > 0);
    let tagged = |face: u64| {
        let own = sidecar
            .regions
            .iter()
            .find(|region| face >= region.first_face && face < region.first_face + region.faces);
        own.map_or(ProvenanceTag::Inferred, |region| region.tag)
    };
    if format == ExportFormat::Step {
        // An exact file has faces of its own, none of which any photograph measured.
        assert!((0..sidecar.facets).all(|face| tagged(face) != ProvenanceTag::Measured));
        return;
    }
    let tags = bench.read(bench.solidified().provenance);
    for face in [0, sidecar.facets / 2, sidecar.facets - 1] {
        assert_eq!(tagged(face), tags.tag(face), "{}", job.name);
    }
}

pub fn sidecar_every_export() {
    let is_parametric = |bench: &Bench| {
        let output = bench.reconstructed();
        output.part.is_some() || matches!(output.shape, ReconstructedShape::Parametric(_))
    };
    let with_kernel = |setup: &mut Setup| setup.kernel = Some(exact_kernel());
    each_with(with_kernel, |job, bench| {
        with_sidecar(job, bench, ExportFormat::Stl);
        with_sidecar(job, bench, ExportFormat::ThreeMf);
        if is_parametric(bench) {
            with_sidecar(job, bench, ExportFormat::Step);
        }
    });
    // A kernel that fails leaves the choice of a mesh in place of the exact file, which has a sidecar too.
    let failing = |setup: &mut Setup| {
        let script = Script::new();
        *script.refuses.borrow_mut() = Some((0, "a sweep fails".to_owned()));
        setup.kernel = Some(Rc::new(MockKernel(script)));
    };
    each_with(failing, |job, bench| {
        if !is_parametric(bench) {
            return;
        }
        assert_eq!(bench.export(ExportFormat::Step), JobState::AwaitingChoice);
        let offers = bench.offers();
        let faceted = |offer: &Offer| matches!(offer, Offer::Faceted { .. });
        assert!(offers.iter().any(faceted), "{}: {offers:?}", job.name);
        with_sidecar(job, bench, ExportFormat::ThreeMf);
    });
}

pub fn view_usage() {
    each(|job, bench| {
        let report = bench.route_report();
        let images = bench.images.borrow().clone();
        let own: Vec<_> = report.views.iter().map(|used| used.image).collect();
        assert_eq!(own, images, "{}: every view once and in order", job.name);
        let statuses: Vec<_> = report.views.iter().map(|used| used.status).collect();
        use ViewStatus::{Checked, Conditioned};
        let expected = match job.name {
            "generated" => {
                assert_eq!(
                    statuses.iter().filter(|own| **own == Conditioned).count(),
                    1
                );
                assert_eq!(statuses.iter().filter(|own| **own == Checked).count(), 2);
                return;
            }
            "part of four photos" => vec![Conditioned, Conditioned, Conditioned, Checked],
            "hybrid of four photos" => vec![Conditioned, Conditioned, Conditioned, Checked],
            _ => vec![Conditioned; images.len()],
        };
        assert_eq!(statuses, expected, "{}", job.name);
        for used in &report.views {
            assert!(used.status != ViewStatus::Unused || used.diagnostic.is_some());
        }
    });
    // A changed view that was built from changes the shape, one that was compared contradicts it, and one that was not used does neither.
    let cube = |side: f64| cuboid([0.0; 3], [60.0, 40.0, side]);
    let run = |photos: Vec<Photo>, axes| {
        let mut given = Given::parametric(&photos, Some(20.0));
        given.choices.axes = axes;
        let bench = Bench::new(&Setup::new());
        bench.submit(&given);
        bench.view(StageKind::Reconstruction);
        let ReconstructedShape::Parametric(part) = bench.reconstructed().shape else {
            panic!("no part");
        };
        (bench.read(part), bench.route_report())
    };
    let (photos, axes) = sided(&cube(20.0), 4);
    let (other, _) = sided(&cuboid([0.0; 3], [60.0, 30.0, 20.0]), 4);
    let (same, _) = run(photos.clone(), axes.clone());
    let mut changed = photos.clone();
    changed[1] = other[1].clone();
    changed[2] = other[2].clone();
    assert_ne!(same, run(changed, axes.clone()).0);
    // The back alone beside the front fixes no part, and is compared.
    let (taller, _) = sided(&cube(30.0), 4);
    let pair = |back: &Photo| {
        let mut own = vec![axes[0], axes[3]];
        own[1].image = photo(1);
        run(vec![photos[0].clone(), back.clone()], own)
    };
    let (fitting, wrong) = (pair(&photos[3]), pair(&taller[3]));
    assert!(
        fitting.1.views.iter().all(|used| used.diagnostic.is_none()),
        "{:?}",
        fitting.1
    );
    assert!(
        wrong.1.views.iter().any(|used| {
            used.status == COMPARED
                && used
                    .diagnostic
                    .as_ref()
                    .is_some_and(|text| text.contains("contradicts"))
        }),
        "{:?}",
        wrong.1
    );
    let lone = |second: &Photo| run(vec![photos[0].clone(), second.clone()], vec![axes[0]]);
    let (one, two) = (lone(&photos[1]), lone(&other[1]));
    assert_eq!(one.0, two.0);
    assert_eq!(one.1.views[1].status, ViewStatus::Unused);
    assert_eq!(two.1.views[1].status, ViewStatus::Unused);
}

/// The status of a view that was compared.
const COMPARED: ViewStatus = ViewStatus::Checked;

pub fn relief_selection() {
    let photos = stack();
    let bench = Bench::new(&Setup::new());
    bench.submit(&Given::organic(&photos).by(Route::Relief));
    assert_eq!(bench.run(), JobState::AwaitingChoice);
    assert!(matches!(
        bench.offers()[..],
        [Offer::Answer(Question::ReliefShape { shapes: 2.. })]
    ));
    let mut choices = bench.choices();
    choices.relief_shape = Some(0);
    bench.choose(&choices);
    assert_eq!(bench.route_report().components, ["photometric-stereo"]);
    assert_eq!(bench.route_report().route, Some(Route::Relief));
    for (changes, given, needed) in [
        (vec![], 3, "at least 4"),
        (vec![("relief_images_min", 3.0)], 2, "at least 3"),
    ] {
        let bench = Bench::new(&Setup::with(&changes));
        bench.submit(&Given::organic(&photos[..given]).by(Route::Relief));
        assert_eq!(bench.run(), JobState::Failed);
        assert!(bench.failure().contains(needed), "{}", bench.failure());
        assert!(!bench.has(StageKind::Reconstruction));
    }
}

/// A model that states the size of what another one makes, `scale` times too large.
struct Sized {
    inner: Rc<dyn ReconstructionModel>,
    scale: f64,
}

impl Component for Sized {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl ReconstructionModel for Sized {
    fn routes(&self) -> &[Route] {
        self.inner.routes()
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let output = self.inner.reconstruct(context, views, seed).await?;
            let ReconstructedShape::SignedDistance(field) = output.shape else {
                panic!("no field");
            };
            let mut field = read_artefact(context, field).await?;
            let bytes = read_all(context, field.distances.address).await?;
            let numbers = bytes.as_chunks::<4>().0.iter();
            let numbers = numbers.map(|own| f32::from_le_bytes(*own) * self.scale as f32);
            let mut writer = context.create().await?;
            writer
                .append(&numbers.flat_map(f32::to_le_bytes).collect::<Vec<u8>>())
                .await?;
            field.distances.address = writer.finish().await?;
            field.grid.origin = field.grid.origin.map(|part| part * self.scale);
            field.grid.spacing *= self.scale;
            let field = write_artefact(context, &field).await?;
            let tags = ProvenanceTags {
                solid: field.address(),
                ..read_artefact(context, output.provenance).await?
            };
            Ok(ReconstructionOutput {
                shape: ReconstructedShape::SignedDistance(field),
                provenance: write_artefact(context, &tags).await?,
                ..output
            })
        })
    }
}

pub fn scale_from_signal() {
    // The model says in turn that its unit is a millimetre and an inch, and only the measurement counts.
    let exported = [1.0, 25.4].map(|scale| {
        let mut job = all().remove(0);
        job.setup = Setup::new().reroute(move |routes| {
            let inner = Rc::clone(&routes.single[0]);
            routes.single = vec![Rc::new(Sized { inner, scale })];
        });
        let bench = job.finished();
        let field = match bench.reconstructed().shape {
            ReconstructedShape::SignedDistance(field) => bench.read(field),
            other => panic!("{other:?}"),
        };
        (field.grid.spacing, bench.sides())
    });
    let [(own, sides), (inches, others)] = exported;
    assert!(near(inches, own * 25.4, 1e-9), "the model stated no size");
    let longest = sides.iter().copied().fold(0.0, f64::max);
    assert!(near(longest, 60.0, 1e-3), "{sides:?}");
    for (one, other) in sides.iter().zip(others) {
        assert!(near(*one, other, 1e-3), "{sides:?} {others:?}");
    }
}

pub fn calibration_status() {
    for signal in [false, true] {
        let job = &all()[5];
        let bench = Bench::new(&job.setup);
        // The photograph states its lens, which makes no scale.
        bench.submit(&job.given);
        bench.run();
        if signal {
            let (ends, length) = job.measure(&bench);
            bench.pick(&[picked(ends, length)]);
        }
        let result = bench.solidified().calibration.map(|own| bench.read(own));
        let status = result.map_or(CalibrationStatus::Uncalibrated, |own: CalibrationResult| {
            own.status()
        });
        assert_eq!(status == CalibrationStatus::Calibrated, signal);
        assert_eq!(bench.exported().is_some(), signal);
    }
}

pub fn uncalibrated_blocks_export() {
    each(|job, _| {
        let bench = Bench::new(&job.setup);
        bench.submit(&job.given);
        if bench.run() == JobState::AwaitingChoice {
            let mut choices = bench.choices();
            choices.relief_shape = Some(0);
            bench.choose(&choices);
        }
        for format in [ExportFormat::Stl, ExportFormat::ThreeMf] {
            bench.export(format);
            assert!(bench.exported().is_none(), "{} in {format}", job.name);
            assert!(
                !bench.offers().contains(&Offer::PrintableExport),
                "{}",
                job.name
            );
        }
    });
}

pub fn uncalibrated_report() {
    let job = &all()[5];
    let bench = Bench::new(&job.setup);
    bench.submit(&job.given);
    bench.run();
    let before = bench.printability();
    assert_eq!(before.wall_thickness.verdict, Verdict::BlockedUncalibrated);
    assert_eq!(before.build_volume.verdict, Verdict::BlockedUncalibrated);
    assert!(before.wall_sampling.is_none());
    // The part's depth is drawn to scale only once there is one, so the report of the same solid is compared at a scale of one.
    let (ends, _) = job.measure(&bench);
    let apart = (ends[1][0] - ends[0][0]).abs();
    bench.pick(&[picked(ends, apart)]);
    let after = bench.printability();
    assert_ne!(after.wall_thickness.verdict, Verdict::BlockedUncalibrated);
    assert_ne!(after.build_volume.verdict, Verdict::BlockedUncalibrated);
    assert_eq!(before.overhang.verdict, after.overhang.verdict);
    assert_eq!(before.bodies, after.bodies);
    assert_eq!(before.enclosed_voids, after.enclosed_voids);
    assert_eq!(before.stability.verdict, after.stability.verdict);
    let (one, two) = (
        before.stability.value.unwrap(),
        after.stability.value.unwrap(),
    );
    assert!(near(one, two, 0.01), "{one} {two}");
}

pub fn conflict_blocks_export() {
    let job = &all()[0];
    let bench = Bench::new(&job.setup);
    bench.submit(&job.given);
    bench.run();
    let (ends, length) = job.measure(&bench);
    // Two measurements of one length that differ by more than the threshold.
    for (factor, agrees) in [(1.03, false), (1.01, true)] {
        let state = bench.pick(&[picked(ends, length), picked(ends, length * factor)]);
        let result = bench.solidified().calibration.map(|own| bench.read(own));
        assert_eq!(
            state == JobState::Completed,
            agrees,
            "{state} {} {result:?}",
            bench.failure()
        );
        let result = bench.read(bench.solidified().calibration.unwrap());
        assert_eq!(
            matches!(result, CalibrationResult::Conflicting { .. }),
            !agrees,
            "{result:?} {ends:?}"
        );
        if !agrees {
            assert!(!bench.offers().contains(&Offer::PrintableExport));
        }
    }
}

pub fn swap_components() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let own = Rc::clone(&seen);
    let mut setup = Setup::new().reroute(move |routes| {
        let inner = Rc::clone(&routes.single[0]);
        routes.single.push(Rc::new(Recorded {
            id: "another-model",
            routes: vec![Route::SingleImage],
            inner,
            seen: Rc::clone(&own),
        }));
    });
    setup.segmenter = Rc::new(GraphCutSegmenter);
    let mut given = Given::organic(&lone());
    given
        .components
        .insert(StageKind::Reconstruction, component("another-model"));
    let bench = Bench::new(&setup);
    bench.submit(&given);
    bench.view(StageKind::Reconstruction);
    assert_eq!(
        bench.route_report().components,
        ["another-model"],
        "{}",
        bench.failure()
    );
    assert_eq!(seen.borrow().len(), 1);
    crate::networks::swap_runtime();
}

pub fn manual_override() {
    let set = round(&painted(), &ring(5));
    let low = [
        ("dense_views_min", 5.0),
        ("dense_spread_min", 40.0),
        ("dense_overlap_min", 0.3),
        ("hull_spread_min", 40.0),
    ];
    let relief = stack();
    // Each route in turn where the dispatcher would have chosen another.
    type Case<'a> = (Route, Vec<Photo>, Vec<(&'a str, f64)>);
    let cases: [Case; 4] = [
        (Route::Measured, set.clone(), vec![]),
        (Route::SparseView, set.clone(), low.to_vec()),
        (Route::SingleImage, set[..3].to_vec(), vec![]),
        (Route::Relief, relief.clone(), vec![]),
    ];
    std::thread::scope(|scope| {
        for (route, photos, changes) in &cases {
            scope.spawn(move || {
                let job = Job {
                    changes: Vec::new(),
                    name: route.name(),
                    given: Given::organic(photos).by(*route),
                    setup: Setup::with(changes),
                    route: Some(*route),
                    mode: JobMode::Organic,
                };
                let bench = job.finished();
                let report = bench.route_report();
                assert_eq!((report.route, report.manual), (Some(*route), true));
                assert!(bench.verdict().passed());
                assert_eq!(bench.printability().solid, bench.solidified().solid);
                assert!(bench.exported().is_some());
            });
        }
    });
    let refused = |photos: &[Photo], route: Route, setup: &Setup, reason: &str| {
        let bench = Bench::new(setup);
        bench.submit(&Given::organic(photos).by(route));
        assert_eq!(bench.run(), JobState::Failed, "{route}");
        assert!(
            bench.failure().contains(reason),
            "{route}: {}",
            bench.failure()
        );
    };
    refused(&set[..2], Route::Measured, &Setup::new(), "at least 3");
    refused(&set[..1], Route::SparseView, &Setup::new(), "at least 2");
    refused(&relief[..3], Route::Relief, &Setup::new(), "at least 4");
    // Enough photos are accepted, but too few of them find a place.
    let mut mixed = set[..2].to_vec();
    mixed.extend(strangers(2).split_off(1));
    refused(&mixed, Route::Measured, &Setup::new(), "measuring needs 3");
    let withheld = Setup::new().reroute(|routes| routes.measured = None);
    refused(&set, Route::Measured, &withheld, "does not contain");
    // The same rules hold in a hybrid job.
    let mut short = hybrid(1);
    short.given.route = Some(Route::SparseView);
    let bench = Bench::new(&short.setup);
    bench.submit(&short.given);
    assert_eq!(bench.run(), JobState::Failed);
    assert!(
        bench.failure().contains("at least 2"),
        "{}",
        bench.failure()
    );
}

pub fn dense_route_withheld() {
    let set = round(&painted(), &ring(5));
    let low = [
        ("dense_views_min", 5.0),
        ("dense_spread_min", 40.0),
        ("dense_overlap_min", 0.3),
        ("hull_spread_min", 40.0),
    ];
    // A record withholds a part from every target or from none.
    let record = |component: &str, targets: &[&str]| Withholding {
        component: component.to_owned(),
        targets: targets.iter().map(|target| (*target).to_owned()).collect(),
        reason: "its fixture fails".to_owned(),
    };
    let dense = Shipped::under(&[record("dense-route", &TARGETS)]).unwrap();
    assert_eq!((dense.dense, dense.registration), (false, true));
    let registration = Shipped::under(&[record("registration", &TARGETS)]).unwrap();
    assert_eq!(
        (registration.dense, registration.registration),
        (false, false)
    );
    assert_eq!(Shipped::under(&[]).unwrap(), SHIPPED);
    for component in ["dense-route", "registration"] {
        for left_out in TARGETS {
            let fewer: Vec<_> = TARGETS
                .into_iter()
                .filter(|target| *target != left_out)
                .collect();
            assert!(
                Shipped::under(&[record(component, &fewer)]).is_err(),
                "{left_out}"
            );
        }
    }
    let without_dense = Setup::with(&low).reroute(|routes| routes.measured = None);
    let bench = Bench::new(&without_dense);
    bench.submit(&Given::organic(&set));
    bench.view(StageKind::Reconstruction);
    assert_eq!(
        bench.route_report().components,
        ["silhouette-carving"],
        "{}",
        bench.failure()
    );
    let without_both = Setup::with(&low).reroute(|routes| {
        routes.measured = None;
        routes.registration = false;
    });
    let bench = Bench::new(&without_both);
    bench.submit(&Given::organic(&set));
    bench.view(StageKind::Reconstruction);
    let report = bench.route_report();
    assert_eq!(
        report.components,
        ["silhouette-inflation"],
        "{}",
        bench.failure()
    );
    let unused = |report: &RouteReport| {
        let views = report.views.iter();
        views
            .filter(|used| used.status == ViewStatus::Unused)
            .count()
    };
    assert_eq!(unused(&report), 4);
    assert!(
        bench
            .told
            .lines
            .borrow()
            .iter()
            .all(|line| !line.starts_with("registration"))
    );
    // The poses that a sensor states, once they agree with the photographs, let the same build carve.
    let mut posed = Given::organic(&set);
    let depth = |photo: &Photo| depths(&painted(), &photo.camera, photo.size);
    posed.posed = set.iter().map(depth).enumerate().collect();
    let bench = Bench::new(&without_both);
    bench.submit(&posed);
    bench.view(StageKind::Reconstruction);
    let report = bench.route_report();
    assert_eq!(
        report.components,
        ["silhouette-carving"],
        "{}",
        bench.failure()
    );
    assert_eq!(unused(&report), 0, "{report:?}");
}

/// The components that reconstruct a dense set in a build under these records of `configs/withheld/`.
fn dense_set_under(records: &[Withholding]) -> Vec<String> {
    let shipped = Shipped::under(records).unwrap();
    let limits = [
        ("dense_views_min", 5.0),
        ("dense_spread_min", 40.0),
        ("dense_overlap_min", 0.3),
        ("hull_spread_min", 40.0),
    ];
    let setup = Setup::with(&limits).reroute(move |routes| {
        routes.measured = routes.measured.take().filter(|_| shipped.dense);
        routes.registration = shipped.registration;
    });
    let bench = Bench::new(&setup);
    bench.submit(&Given::organic(&round(&painted(), &ring(5))));
    bench.view(StageKind::Reconstruction);
    assert!(bench.has(StageKind::Reconstruction), "{}", bench.failure());
    bench.route_report().components
}

pub fn dense_failure_on_one_target() {
    // The file that records a dense fixture's failure on one target.
    let record = |failed: &str, targets: &[&str]| -> Withholding {
        serde_json::from_value(serde_json::json!({
            "component": "dense-route",
            "targets": targets,
            "reason": format!("small_scene is beyond its tolerance on {failed}"),
        }))
        .unwrap()
    };
    assert_eq!(dense_set_under(&[]), ["measured-reconstruction"]);
    for failed in TARGETS {
        // Withheld where it failed alone, the other targets would still ship it.
        let alone = Shipped::under(&[record(failed, &[failed])]);
        assert!(alone.is_err(), "{failed}: {alone:?}");
        let withheld = Shipped::under(&[record(failed, &TARGETS)]).unwrap();
        assert!(!withheld.dense && withheld.registration, "{failed}");
    }
    let [failed, ..] = TARGETS;
    assert_eq!(
        dense_set_under(&[record(failed, &TARGETS)]),
        ["silhouette-carving"]
    );
}

pub fn no_silent_organic() {
    // A hole as deep as nothing: the part's depth is so small that its gate refuses it.
    let mut part = all().remove(5);
    part.given.choices.extrusion_depth = Some(1e-9);
    let mut mixed = hybrid(1);
    mixed.given.choices.extrusion_depth = Some(1e-9);
    for job in [part, mixed] {
        let bench = Bench::new(&job.setup);
        bench.submit(&job.given);
        bench.run();
        if bench.has(StageKind::Reconstruction) {
            let (ends, length) = job.measure(&bench);
            bench.pick(&[picked(ends, length)]);
        }
        assert_eq!(bench.job.manifest().state, JobState::Failed, "{}", job.name);
        assert!(bench.exported().is_none() && !bench.has(StageKind::Solidification));
        let offers = bench.offers();
        assert!(offers.contains(&Offer::OrganicHandoff), "{offers:?}");
        assert!(
            !offers
                .iter()
                .any(|offer| matches!(offer, Offer::ThickenedRebuild { .. }))
        );
        assert!(bench.host.log().iter().all(|line| !line.contains("repair")));
        // Only the user's own word makes it organic.
        bench.run();
        assert_eq!(bench.job.manifest().state, JobState::Failed);
    }
}

pub fn handoff() {
    let mut job = all().remove(5);
    job.given.choices.extrusion_depth = Some(1e-9);
    let bench = Bench::new(&job.setup);
    bench.submit(&job.given);
    bench.run();
    let (ends, length) = job.measure(&bench);
    bench.pick(&[picked(ends, length)]);
    assert!(bench.offers().contains(&Offer::OrganicHandoff));
    let before = bench.job.manifest();
    let handed = bench.orchestrator.hand_over(&bench.job, Route::SingleImage);
    bench.host.drive(handed).unwrap().unwrap();
    let after = bench.job.manifest();
    for stage in [StageKind::Ingestion, StageKind::Calibration] {
        assert_eq!(after.stages[&stage], before.stages[&stage], "{stage}");
    }
    let (old, new) = (before.request.unwrap(), after.request.clone().unwrap());
    assert_eq!(
        (old.images, old.signals, old.object_signals, old.choices),
        (new.images, new.signals, new.object_signals, new.choices)
    );
    assert_eq!(bench.route_report().components, ["silhouette-inflation"]);
    assert!(is_organic(bench.reconstructed().shape));

    // A measurement on the new shape is judged there, and repeats neither the calibration nor the shape.
    let [from, to] = ends;
    bench.pick(&[picked(ends, length), picked([to, from], length)]);
    let measured = bench.job.manifest();
    for stage in [StageKind::Calibration, StageKind::Reconstruction] {
        assert_eq!(measured.stages[&stage], after.stages[&stage], "{stage}");
    }
    let judged = |manifest: &artefact_store::manifest::JobManifest| {
        manifest.stages[&StageKind::Solidification].output.clone()
    };
    assert_ne!(judged(&measured), judged(&after));
}

pub fn hybrid_one_solid() {
    std::thread::scope(|scope| {
        for count in [1, 4] {
            scope.spawn(move || {
                let job = hybrid(count);
                let bench = job.finished();
                let sides = bench.sides();
                assert!(
                    near(sides[0], 60.0, 0.002)
                        && near(sides[1], if count == 1 { 44.6 } else { 40.0 }, 0.01),
                    "{sides:?}"
                );
                if count == 4 {
                    // The ball's top lies 28 above the plate's own.
                    assert!(near(sides[2], 48.0, 0.01), "{sides:?}");
                }
                let booleans = bench.booleans.borrow().clone();
                let last = &booleans[booleans.len() - 2..];
                let named = |operation: BooleanOperation| format!("manifold {operation:?}");
                assert_eq!(
                    last,
                    [
                        named(BooleanOperation::Difference),
                        named(BooleanOperation::Union)
                    ]
                );
                assert_eq!(bench.printability().bodies.value, Some(1.0));
                let told = bench.route_report().notices;
                let one = told
                    .iter()
                    .any(|notice| notice.contains("Only one photo carries a marking"));
                assert_eq!(one, count == 1, "{told:?}");
            });
        }
    });
}
