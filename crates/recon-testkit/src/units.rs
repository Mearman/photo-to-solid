//! What each step reports of its progress, and that it ends where it is told to.

use std::cell::Cell;

use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::StageKind;
use measured_recon::camera::Camera;
use measured_recon::components::InflationModel;
use measured_recon::depth_maps::{Depths, depths, range};
use measured_recon::fusion::{Agreement, filter, fuse};
use measured_recon::hull::{Carving, Sight, bounds, carve};
use measured_recon::inflate::inflate;
use measured_recon::linear::Vector;
use measured_recon::matching::match_views;
use measured_recon::photometric::{ReliefLimits, offer};
use measured_recon::registration::register;
use measured_recon::segment::{Picture, segment};
use measured_recon::sift::{Features, detect};
use measured_recon::silhouette::{Mask, Outline};
use measured_recon::support::{Evidence, SupportLimits, Surface};
use measured_recon::tracks::Tracks;
use measured_recon::work::{ReconError, Work};
use orchestrator::compute::{Note, Run, Surroundings};
use orchestrator::stereo::DESCRIPTOR_BYTES;
use solid_testkit::context::{Memory, finish};

use crate::models::Stored;
use crate::registering::{Still, on_cpu, rendered};
use crate::scene::{around, block, mask, photograph};
use crate::weight_free::{Form, apart, stack, still_life};
use crate::{Checked, Counter, ensure, told};

type Step<'a> = &'a dyn Fn(&dyn Work) -> Result<(), ReconError>;

/// A step reports `units`, or some that no formula gives, and stopping it after any of them ends it there.
fn check(name: &str, units: Option<u64>, step: Step<'_>) -> Checked<u64> {
    let whole = Counter::new();
    told(step(&whole))?;
    let whole = whole.units.get();
    ensure(
        whole > 0 && units.is_none_or(|units| units == whole),
        || format!("{name}: {whole} units instead of {units:?}"),
    )?;
    for stop in [0, whole / 2, whole - 1] {
        let stopped = Counter::stopping_after(stop);
        let ended = step(&stopped);
        ensure(
            ended == Err(ReconError::Stopped) && stopped.units.get() == stop,
            || {
                format!(
                    "{name}: told to stop after {stop} units it gives {ended:?} after {}",
                    stopped.units.get()
                )
            },
        )?;
    }
    println!("{name}: {whole} units");
    Ok(whole)
}

/// Runs kernels in tiles of at most `tile_bytes`, and gives the units that the stage reported and the tiles that were computed.
fn counted<T>(tile_bytes: u64, work: impl AsyncFnOnce(&Run<'_>) -> T) -> Checked<(T, u64, u64)> {
    let memory = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, 1 << 20);
    let dispatcher = on_cpu();
    let tiles = Cell::new(0);
    let around = Surroundings {
        stage: StageKind::Reconstruction,
        dispatcher: &dispatcher,
        clock: &Still,
        report: &|_| {},
        note: &|note| tiles.set(tiles.get() + u64::from(matches!(note, Note::Computed(..)))),
        throughput: 1e9,
        tile_bytes: &|_| tile_bytes,
        chunk_max: None,
    };
    let found = finish(work(&Run::new(&memory, around)))?;
    Ok((found, memory.units.get(), tiles.get()))
}

/// The features and photos of some small views.
const SIZE: [usize; 2] = [128, 96];

/// Every step reports each finished work unit once and nothing else, and ends where it is told to.
///
/// # Errors
/// Names the step that does not.
pub fn reported(relief: &ReliefLimits, support: SupportLimits) -> Checked {
    let cameras = around(3, 12.0, 30.0, 200.0, 220.0, SIZE);
    let photo = |camera: &Camera, size| photograph(block, camera, size);

    // One for each halving down to 16 pixels.
    for (side, halvings) in [(64, 3), (128, 4)] {
        let picture = vec![0.5; side * side];
        check("features", Some(halvings), &|work| {
            detect(&picture, side, side, 10, work).map(drop)
        })?;
    }
    // One for each tile of either direction.
    let features = |count: usize| Features {
        places: vec![[1.0; 2]; count],
        descriptors: vec![[7; 128]; count],
        scales: vec![1.0; count],
    };
    for (one, two, tiles) in [(8, 8, 2), (9, 8, 3), (24, 30, 7)] {
        let (one, two) = (features(one), features(two));
        let (found, units, computed) = counted(8 * DESCRIPTOR_BYTES as u64, async |run| {
            match_views(run, [0, 1], [&one, &two]).await
        })?;
        found.map_err(|error| error.to_string())?;
        ensure([units, computed] == [tiles; 2], || {
            format!("matching: {units} units for {computed} tiles")
        })?;
    }
    // Track building and registration work until they are done, so more views give more units.
    let found = rendered(block, &Counter::new())?;
    let mut before = 0;
    for views in [2, 4, found.views.len()] {
        let matches = found
            .matches
            .iter()
            .filter(|pair| pair.views.iter().all(|view| *view < views));
        let matches: Vec<_> = matches.cloned().collect();
        let units = check("registration", None, &|work| {
            register(&found.views[..views], &matches, None, work).map(drop)
        })?;
        ensure(units > before, || {
            format!("{units} units for {views} views and {before} for fewer")
        })?;
        before = units;
    }
    // One for each tile.
    let grey = |camera: &Camera| {
        photo(camera, SIZE)
            .iter()
            .map(|value| (value * 255.0).round() as u8)
            .collect::<Vec<u8>>()
    };
    let taken: Vec<_> = cameras
        .iter()
        .map(|camera| measured_recon::depth_maps::Photo {
            camera: *camera,
            width: SIZE[0],
            height: SIZE[1],
            grey: grey(camera),
        })
        .collect();
    let points: Vec<Vector> = vec![[0.0, 0.0, 30.0], [10.0, 0.0, -30.0]];
    let span = range(&cameras[0], SIZE, &points).ok_or("the view shows no point")?;
    let mut maps: Vec<Option<Depths>> = Vec::new();
    for tile_bytes in [1 << 16, 1 << 20] {
        let (own, units, computed) = counted(tile_bytes, async |run| {
            depths(run, &taken[0], &taken[1..], &points, span, 0).await
        })?;
        ensure(units == computed && units > 0, || {
            format!("depths: {units} units for {computed} tiles")
        })?;
        maps.push(Some(own.map_err(|error| error.to_string())?));
    }
    // One for each view.
    maps.push(None);
    let greys = vec![taken[0].grey.as_slice(); 3];
    check("filtering", Some(2), &|work| {
        filter(&mut maps.clone(), &Agreement::MEASURED, work)
    })?;
    check("fusion", Some(2), &|work| {
        fuse(&maps, &greys, &Agreement::MEASURED, work).map(drop)
    })?;

    // One for each outline, each of four grids, and each layer.
    let outlines: Vec<Mask> = cameras
        .iter()
        .map(|camera| mask(block, camera, SIZE))
        .collect();
    check("outline", Some(1), &|work| {
        Outline::new(&outlines[0], work).map(drop)
    })?;
    let sights = cameras
        .iter()
        .zip(&outlines)
        .map(|(camera, mask)| Sight::new(*camera, mask, &Counter::new()));
    let sights: Vec<Sight> = told(sights.collect())?;
    check("bounds", Some(4), &|work| bounds(&sights, work).map(drop))?;
    let carving = Carving {
        sights: &sights,
        depths: &[],
        bounds: told(bounds(&sights, &Counter::new()))?,
        steps: 20,
    };
    let field = told(carve(&carving, &Counter::new()))?;
    let layers = Some(field.size[2] as u64);
    check("carving", layers, &|work| carve(&carving, work).map(drop))?;
    // One for each layer of a field, or each run of 256 triangles.
    let placed: Vec<Option<Camera>> = cameras.iter().copied().map(Some).collect();
    let tracks = Tracks::default();
    let evidence = Evidence::new(&placed, &[], &tracks, &[], support);
    check("support of samples", layers, &|work| {
        evidence.samples(&field, work).map(drop)
    })?;
    let corners = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    for (count, runs) in [(256, 1), (257, 2)] {
        let triangles = vec![[0, 1, 2]; count];
        let surface = Surface::new(&corners, &triangles);
        check("support of triangles", Some(runs), &|work| {
            surface.measured(&evidence, work).map(drop)
        })?;
    }

    // The weight-free components.
    let (pixels, [of_block, _]) = still_life();
    let picture = Picture {
        width: of_block.width,
        height: of_block.height,
        pixels: &pixels,
    };
    check("segmentation", None, &|work| {
        segment(&picture, &[], work).map(drop)
    })?;
    let own = &outlines[0];
    let inflated = told(inflate(own, 40, &Counter::new()))?;
    // One for each row of the framed mask, and for each layer.
    let rows = (own.height + 2 + inflated.size[2]) as u64;
    check("inflation", Some(rows), &|work| {
        inflate(own, 40, work).map(drop)
    })?;
    let lit = stack(Form::Raised, &apart(relief.images_min));
    let units = check("relief", None, &|work| offer(&lit, relief, work).map(drop))?;
    // One for each photo, the factors, each of 45 starts, and the shapes, beside the walks along the ranges.
    ensure(units > relief.images_min as u64 + 47, || {
        format!("relief: {units} units")
    })?;

    // A component reports what its step does and nothing else.
    let plain = vec![128; own.inside.len() * 3];
    let set = Stored::new(SIZE, &[plain], std::slice::from_ref(own), None)?;
    set.reconstruct(&InflationModel)?
        .map_err(|error| error.to_string())?;
    let direct = Counter::new();
    told(inflate(own, measured_recon::components::STEPS, &direct))?;
    let [stage, direct] = [set.memory.units.get(), direct.units.get()];
    ensure(stage == direct, || {
        format!("the component reports {stage} units and its step {direct}")
    })
}
