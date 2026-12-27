//! The small scene: a rendered object on a painted table, photographed by cameras without a lens error, as this project's camera model has it.

use std::cell::RefCell;
use std::collections::BTreeSet;

use measured_recon::camera::Camera;
use measured_recon::depth_maps::{Depths, Photo, depths, range, sources};
use measured_recon::fusion::{Agreement, Fused, filter, fuse};
use measured_recon::linear::Vector;
use measured_recon::registration::{Registration, View, register, verify};
use measured_recon::sift::{Features, detect};
use measured_recon::tracks::Matches;
use measured_recon::work::Work;
use orchestrator::compute::Note;
use orchestrator::dispatch::Dispatcher;
use orchestrator::stereo::PLANE_COST;
use solid_testkit::context::finish;

use crate::registering::{matched, with_run};
use crate::scene::{around, block, photograph};
use crate::{Checked, told};

/// The size of the photos. Their focal length is their width, which upstream assumes where metadata names none.
pub const SIZE: [usize; 2] = [600, 450];

/// The block on a table whose top is its lower side.
#[must_use]
pub fn solid(point: &Vector) -> f64 {
    let table = [
        point[0].abs() - 90.0,
        point[1].abs() - 90.0,
        (point[2] + 24.0).abs() - 6.0,
    ];
    let outside = measured_recon::linear::norm(&table.map(|part| part.max(0.0)));
    let within = table[0].max(table[1]).max(table[2]).min(0.0);
    block(point).min(outside + within)
}

/// The cameras, half around the object.
#[must_use]
pub fn cameras() -> Vec<Camera> {
    around(10, 14.0, 38.0, 190.0, SIZE[0] as f64, SIZE)
}

/// One photo as bytes.
#[must_use]
pub fn photo(camera: &Camera) -> Vec<u8> {
    photograph(solid, camera, SIZE)
        .iter()
        .map(|value| (value * 255.0).round() as u8)
        .collect()
}

/// How the small scene was reconstructed.
pub struct Built {
    /// The registered views.
    pub registration: Registration,
    /// The fused cloud.
    pub cloud: Vec<Fused>,
    /// The identifiers of the backends that computed the kernels, with the kernel of each.
    pub ran: BTreeSet<(String, String)>,
    /// The range of depths searched in each view.
    pub ranges: Vec<[f64; 2]>,
}

/// Calls `one` for every view, each on a thread of its own where the host has threads.
#[cfg(not(target_family = "wasm"))]
fn each_view<T: Send>(count: usize, one: &(dyn Fn(usize) -> Checked<T> + Sync)) -> Vec<Checked<T>> {
    std::thread::scope(|scope| {
        let running: Vec<_> = (0..count)
            .map(|view| scope.spawn(move || one(view)))
            .collect();
        running
            .into_iter()
            .map(|own| {
                own.join()
                    .unwrap_or_else(|_| Err("a view's thread ended".to_owned()))
            })
            .collect()
    })
}

/// Calls `one` for every view.
#[cfg(target_family = "wasm")]
fn each_view<T>(count: usize, one: &dyn Fn(usize) -> Checked<T>) -> Vec<Checked<T>> {
    (0..count).map(one).collect()
}

/// Runs the whole measured route on the photos of the small scene.
///
/// # Errors
/// Returns why a stage failed.
pub fn build(backends: &(dyn Fn() -> Dispatcher + Sync), work: &dyn Work) -> Checked<Built> {
    let cameras = cameras();
    let photos: Vec<Vec<u8>> = cameras.iter().map(photo).collect();
    let features = photos.iter().map(|photo| {
        let grey: Vec<f32> = photo.iter().map(|byte| f32::from(*byte) / 255.0).collect();
        detect(&grey, SIZE[0], SIZE[1], 10_000, work)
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
    let matches: Vec<Matches> = matched(&features, &backends())?
        .iter()
        .filter_map(|pair| verify(&views, pair))
        .collect();
    let registration =
        register(&views, &matches, None, &|| work.unit()).ok_or("no pair can start")?;
    let points: Vec<Vector> = registration
        .tracks
        .iter()
        .map(|(_, track)| track.point)
        .collect();
    let taken: Vec<Option<Photo>> = registration
        .cameras
        .iter()
        .zip(&photos)
        .map(|(camera, photo)| {
            camera.map(|camera| Photo {
                camera,
                width: SIZE[0],
                height: SIZE[1],
                grey: photo.clone(),
            })
        })
        .collect();
    let one = |view: usize| -> Checked<Option<(Depths, BTreeSet<String>)>> {
        let Some(own) = &taken[view] else {
            return Ok(None);
        };
        let others = sources(&registration.cameras, &registration.tracks, view);
        let others: Vec<Photo> = others
            .iter()
            .filter_map(|other| taken[*other].clone())
            .collect();
        let range = range(&own.camera, SIZE, &points).ok_or("a view shows no point")?;
        let ran = RefCell::new(BTreeSet::new());
        let note = |note| {
            if let Note::Computed(_, _, id) = note {
                ran.borrow_mut().insert(id);
            }
        };
        let found = with_run(&backends(), &note, |run| {
            finish(depths(run, own, &others, &points, range, view))
        })?;
        Ok(Some((
            found.map_err(|error| error.to_string())?,
            ran.into_inner(),
        )))
    };
    let (mut maps, mut ran, mut ranges) = (Vec::new(), BTreeSet::new(), Vec::new());
    for found in each_view(taken.len(), &one) {
        let found = found?;
        if let Some((depths, ids)) = &found {
            ranges.push(depths.range);
            ran.extend(ids.iter().map(|id| (id.clone(), PLANE_COST.to_owned())));
        }
        maps.push(found.map(|(depths, _)| depths));
    }
    told(filter(&mut maps, &Agreement::MEASURED, work))?;
    let greys: Vec<&[u8]> = photos.iter().map(Vec::as_slice).collect();
    let cloud = told(fuse(&maps, &greys, &Agreement::MEASURED, work))?;
    Ok(Built {
        registration,
        cloud,
        ran,
        ranges,
    })
}
