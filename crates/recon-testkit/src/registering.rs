//! Checks of registration on rendered photographs.

use compute_backend::cpu::CpuBackend;
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::StageKind;
use measured_recon::camera::Camera;
use measured_recon::linear::{
    Vector, add, apply, dot, multiply, nearest_rotation, scale, subtract, transpose,
};
use measured_recon::matching::match_views;
use measured_recon::registration::{Registration, View, register, verify};
use measured_recon::sift::{Features, detect};
use measured_recon::silhouette::Outline;
use measured_recon::small_set::{Carved, PoseSource, SmallSet};
use measured_recon::tracks::Matches;
use measured_recon::work::Work;
use orchestrator::compute::{Clock, Note, Run, Surroundings};
use orchestrator::dispatch::{Dispatcher, Permission};
use solid_testkit::context::{Memory, finish};
use std::rc::Rc;

use crate::scene::{self, Solid, around, photograph};
use crate::{Checked, Counter, ensure, told};

/// The size of the rendered photos.
pub const SIZE: [usize; 2] = [640, 480];

/// A clock that stands still, since nothing here is timed.
pub struct Still;

impl Clock for Still {
    fn milliseconds(&self) -> f64 {
        0.0
    }
}

/// The most bytes of a tile of the checks that do not ask for others.
pub const TILE_BYTES: u64 = 1 << 24;

/// Calls `work` with a run of kernels on the backends of `dispatcher`, whose notes go to `note`.
pub async fn with_run<T>(
    dispatcher: &Dispatcher,
    note: &dyn Fn(Note),
    tile_bytes: u64,
    work: impl AsyncFnOnce(&Run<'_>) -> T,
) -> T {
    let backend = if dispatcher.has_device() {
        "gpu"
    } else {
        "cpu"
    };
    let context = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, 1 << 22).on(backend);
    let around = Surroundings {
        stage: StageKind::Reconstruction,
        dispatcher,
        clock: &Still,
        report: &|_| {},
        note,
        throughput: 1e9,
        tile_bytes: &|_| tile_bytes,
        chunk_max: None,
    };
    work(&Run::new(&context, around)).await
}

/// Matches every pair of views on the backends of `dispatcher`.
///
/// # Errors
/// Returns what the runner of kernels does.
pub async fn matched(
    features: &[Features],
    dispatcher: &Dispatcher,
    note: &dyn Fn(Note),
) -> Checked<Vec<Matches>> {
    let work = async |run: &Run<'_>| {
        let mut all = Vec::new();
        for one in 0..features.len() {
            for two in one + 1..features.len() {
                let own = [&features[one], &features[two]];
                let found = match_views(run, [one, two], own).await;
                all.push(found.map_err(|error| error.to_string())?);
            }
        }
        Ok(all)
    };
    with_run(dispatcher, note, TILE_BYTES, work).await
}

/// The CPU backend alone.
#[must_use]
pub fn on_cpu() -> Dispatcher {
    let dispatcher = Dispatcher::default();
    dispatcher.add(Rc::new(CpuBackend::new()), &Permission::All);
    dispatcher
}

/// What was found for a rendered set.
pub struct Found {
    /// The rendered cameras.
    pub cameras: Vec<Camera>,
    /// The views as registration took them.
    pub views: Vec<View>,
    /// The verified matches.
    pub matches: Vec<Matches>,
    /// The result.
    pub registration: Registration,
}

/// Renders a small set of a solid and registers it without any pose. The focal length is known, as metadata gives it.
///
/// # Errors
/// Returns that nothing could be registered.
pub fn rendered(solid: Solid, work: &dyn Work) -> Checked<Found> {
    let cameras = around(9, 13.0, 25.0, 260.0, 900.0, SIZE);
    let features = cameras.iter().map(|camera| {
        let outline = Outline::new(&scene::mask(solid, camera, SIZE), work)?;
        let photo = photograph(solid, camera, SIZE);
        Ok(detect(&photo, SIZE[0], SIZE[1], 3000, work)?.on(&outline))
    });
    let features: Vec<Features> = told(features.collect())?;
    let views: Vec<View> = cameras
        .iter()
        .zip(&features)
        .map(|(camera, features)| View {
            size: SIZE.map(|side| side as u32),
            focal: camera.focal,
            centre: camera.centre,
            features: features.places.clone(),
        })
        .collect();
    let matches: Vec<Matches> = finish(matched(&features, &on_cpu(), &|_| {}))??
        .iter()
        .filter_map(|pair| verify(&views, pair))
        .collect();
    let registration = told(register(&views, &matches, None, work))?.ok_or("no pair can start")?;
    Ok(Found {
        cameras,
        views,
        matches,
        registration,
    })
}

/// The turn, factor, and shift that best take some points to others.
#[must_use]
fn similarity(from: &[Vector], to: &[Vector]) -> (measured_recon::linear::Matrix, f64, Vector) {
    let middle = |points: &[Vector]| {
        scale(
            &points.iter().fold([0.0; 3], |sum, point| add(&sum, point)),
            1.0 / points.len() as f64,
        )
    };
    let (a, b) = (middle(from), middle(to));
    let mut product = [[0.0; 3]; 3];
    let mut size = 0.0;
    for (from, to) in from.iter().zip(to) {
        let (one, two) = (subtract(from, &a), subtract(to, &b));
        size += dot(&one, &one);
        for row in 0..3 {
            for column in 0..3 {
                product[row][column] += two[row] * one[column];
            }
        }
    }
    let turn = nearest_rotation(&product);
    let along: f64 = (0..3).map(|k| dot(&product[k], &turn[k])).sum();
    let factor = along / size;
    (
        turn,
        factor,
        subtract(&b, &scale(&apply(&turn, &a), factor)),
    )
}

/// The cameras of a registration in the frame of the rendered ones: after the similarity that best takes the registered points to the places of the solid that their features show. The places of the cameras would fix it badly, since those of a small set lie on a short arc.
///
/// # Errors
/// Returns that a view was not placed.
pub fn aligned(solid: Solid, found: &Found) -> Checked<Vec<Camera>> {
    let own: Option<Vec<Camera>> = found.registration.cameras.iter().copied().collect();
    let own =
        own.ok_or_else(|| format!("only {} views were placed", found.registration.placed()))?;
    let seen: Vec<_> = found
        .cameras
        .iter()
        .map(|camera| scene::depths(solid, camera, SIZE))
        .collect();
    let (mut from, mut to) = (Vec::new(), Vec::new());
    for (_, track) in found.registration.tracks.iter() {
        for (view, feature) in &track.seen {
            let place = found.views[*view].features[*feature as usize];
            if let Some(depth) = seen[*view].at(place, 1.0) {
                from.push(track.point);
                to.push(found.cameras[*view].unproject(&place, depth));
            }
        }
    }
    let (turn, factor, shift) = similarity(&from, &to);
    let moved = own.iter().map(|camera| {
        let rotation = multiply(&camera.rotation, &transpose(&turn));
        let position = add(&scale(&apply(&turn, &camera.position()), factor), &shift);
        let translation = apply(&rotation, &position).map(|part| -part);
        Camera {
            rotation,
            translation,
            ..*camera
        }
    });
    Ok(moved.collect())
}

/// The mean distance in pixels, for each view, between where a registered and the rendered camera show points of the solid that the view sees.
///
/// # Errors
/// As for [`aligned`].
pub fn shown_errors(solid: Solid, found: &Found) -> Checked<Vec<f64>> {
    let own = aligned(solid, found)?;
    let errors = own.iter().zip(&found.cameras).map(|(own, rendered)| {
        let seen = scene::depths(solid, rendered, SIZE);
        let (mut sum, mut count) = (0.0, 0.0);
        for (at, depth) in seen
            .depths
            .iter()
            .enumerate()
            .filter(|(at, depth)| at % 97 == 0 && **depth > 0.0)
        {
            let pixel = [(at % SIZE[0]) as f64 + 0.5, (at / SIZE[0]) as f64 + 0.5];
            sum += own
                .error(&rendered.unproject(&pixel, f64::from(*depth)), &pixel)
                .min(1e6);
            count += 1.0;
        }
        sum / count
    });
    Ok(errors.collect())
}

/// Carves a rendered set from its photos' features and masks alone. The route takes no backend for kernels, so no dense stage can run in it.
///
/// # Errors
/// Returns why the set is not carved, or that its poses did not come from registration.
pub fn carved(solid: Solid, found: &Found, bounds: &crate::posing::Bounds) -> Checked<Carved> {
    let masks: Vec<_> = found
        .cameras
        .iter()
        .map(|camera| scene::mask(solid, camera, SIZE))
        .collect();
    let set = SmallSet {
        views: &found.views,
        matches: &found.matches,
        masks: &masks,
        focal_error: None,
        poses: None,
        depths: &[],
        accepted_scale: None,
        eligibility: bounds.eligibility,
        support: bounds.support,
        steps: 40,
    };
    let carved = told(set.reconstruct(&Counter::new()))?;
    ensure(carved.posing.source == PoseSource::Registration, || {
        format!("the poses came from {:?}", carved.posing.source)
    })?;
    Ok(carved)
}
