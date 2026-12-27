//! The small scene: a rendered object on a painted table, photographed by cameras without a lens error, as this project's camera model has it.

use std::cell::RefCell;
use std::collections::BTreeSet;

use measured_recon::camera::Camera;
use measured_recon::depth_maps::{Depths, Photo, depths, range, sources};
use measured_recon::fusion::{Agreement, Fused, filter, fuse};
use measured_recon::linear::{Vector, add, scale, subtract};
use measured_recon::matching::match_views;
use measured_recon::registration::{Registration, View, register, verify};
use measured_recon::sift::{Features, detect};
use measured_recon::tracks::Matches;
use measured_recon::work::Work;
use orchestrator::compute::{Note, Run};
use orchestrator::dispatch::Dispatcher;
use orchestrator::stereo::{NEAREST, PLANE_COST};

use crate::reference::Outcome;
#[cfg(not(target_family = "wasm"))]
use crate::registering::on_cpu;
use crate::registering::{TILE_BYTES, matched, with_run};
use crate::scene::{around, block, hit, percentile, photograph};
use crate::{Checked, Counter, ensure, told};
#[cfg(not(target_family = "wasm"))]
use solid_testkit::context::finish;

/// The size of the photos. Their focal length is their width, which upstream assumes where metadata names none.
pub const SIZE: [usize; 2] = [520, 390];

/// The most features of one photo.
const FEATURES: usize = 4000;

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

/// The cameras, from low and high places by turns around the object. On a plain arc the poses could turn about its chord with little error in the photos.
#[must_use]
pub fn cameras() -> Vec<Camera> {
    let from = |height| around(7, 14.0, height, 190.0, SIZE[0] as f64, SIZE);
    let (low, high) = (from(30.0), from(46.0));
    let by_turns = low.into_iter().zip(high).enumerate();
    by_turns
        .map(|(at, (low, high))| if at % 2 == 0 { low } else { high })
        .collect()
}

/// One photo as bytes.
#[must_use]
pub fn photo(camera: &Camera) -> Vec<u8> {
    photograph(solid, camera, SIZE)
        .iter()
        .map(|value| (value * 255.0).round() as u8)
        .collect()
}

/// The photos of the small scene as they are stored.
///
/// # Errors
/// Returns why a file is no photo of the scene.
pub fn decode(files: &[Vec<u8>]) -> Checked<Vec<Vec<u8>>> {
    let one = |file: &Vec<u8>| {
        let decoder = png::Decoder::new(std::io::Cursor::new(file.as_slice()));
        let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
        let info = reader.info();
        let own = [info.width as usize, info.height as usize] == SIZE
            && info.color_type == png::ColorType::Grayscale
            && info.bit_depth == png::BitDepth::Eight;
        ensure(own, || "a photo has another form".to_owned())?;
        let mut pixels = vec![0; SIZE[0] * SIZE[1]];
        reader
            .next_frame(&mut pixels)
            .map_err(|error| error.to_string())?;
        Ok(pixels)
    };
    ensure(files.len() == cameras().len(), || {
        "photos are missing".to_owned()
    })?;
    files.iter().map(one).collect()
}

/// Each kernel with the identifiers of the backends that computed it.
pub type Ran = BTreeSet<(String, String)>;

/// How the small scene was reconstructed.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    /// The registered views.
    pub registration: Registration,
    /// The fused cloud.
    pub cloud: Vec<Fused>,
    /// What computed the kernels.
    pub ran: Ran,
}

impl Built {
    /// The result for a comparison with upstream's.
    #[must_use]
    pub fn outcome(&self) -> Outcome {
        Outcome {
            cameras: self.registration.cameras.clone(),
            points: self.cloud.iter().map(|fused| fused.point).collect(),
        }
    }
}

/// Collects which backends computed a kernel.
#[derive(Default)]
pub struct Computed(RefCell<BTreeSet<String>>);

impl Computed {
    /// Takes a note of the runner.
    pub fn note(&self, note: Note) {
        if let Note::Computed(_, _, id) = note {
            self.0.borrow_mut().insert(id);
        }
    }

    /// The backends beside the kernel that they computed.
    #[must_use]
    pub fn of(self, kernel: &str) -> Ran {
        let ids = self.0.into_inner().into_iter();
        ids.map(|id| (kernel.to_owned(), id)).collect()
    }
}

/// The scene after registration, before its views' depths are computed one by one.
pub struct Placed {
    registration: Registration,
    points: Vec<Vector>,
    taken: Vec<Option<Photo>>,
    ran: Ran,
}

impl Placed {
    /// Finds and matches the features of the photos and registers their views.
    ///
    /// # Errors
    /// Returns why a stage failed.
    pub async fn new(
        photos: &[Vec<u8>],
        dispatcher: &Dispatcher,
        work: &dyn Work,
    ) -> Checked<Self> {
        let features = features(photos, work)?;
        let views: Vec<View> = cameras()
            .iter()
            .zip(&features)
            .map(|(camera, features)| View {
                size: SIZE.map(|side| side as u32),
                focal: camera.focal,
                centre: camera.centre,
                features: features.places.clone(),
            })
            .collect();
        let computed = Computed::default();
        let found = matched(&features, dispatcher, &|note| computed.note(note)).await?;
        let matches: Vec<Matches> = found
            .iter()
            .filter_map(|pair| verify(&views, pair))
            .collect();
        let registration =
            register(&views, &matches, None, &|| work.unit()).ok_or("no pair can start")?;
        let tracks = registration.tracks.iter();
        let points = tracks.map(|(_, track)| track.point).collect();
        let placed = registration.cameras.iter().zip(photos);
        let taken = placed.map(|(camera, photo)| camera.map(|camera| taken(camera, photo)));
        Ok(Self {
            taken: taken.collect(),
            points,
            registration,
            ran: computed.of(NEAREST),
        })
    }

    /// The depths of one view, or `None` for one that was not placed.
    ///
    /// # Errors
    /// Returns why a kernel failed.
    pub async fn view(
        &self,
        view: usize,
        dispatcher: &Dispatcher,
    ) -> Checked<Option<(Depths, Ran)>> {
        let Some(own) = &self.taken[view] else {
            return Ok(None);
        };
        let others = sources(&self.registration.cameras, &self.registration.tracks, view);
        let others = others.iter().filter_map(|other| self.taken[*other].clone());
        let others: Vec<Photo> = others.collect();
        let range = range(&own.camera, SIZE, &self.points).ok_or("a view shows no point")?;
        let computed = Computed::default();
        let work = async |run: &Run<'_>| depths(run, own, &others, &self.points, range, view).await;
        let found = with_run(dispatcher, &|note| computed.note(note), TILE_BYTES, work).await;
        let found = found.map_err(|error| error.to_string())?;
        Ok(Some((found, computed.of(PLANE_COST))))
    }

    /// Filters and fuses the depths of all views.
    fn fused(
        self,
        found: Vec<Option<(Depths, Ran)>>,
        photos: &[Vec<u8>],
        work: &dyn Work,
    ) -> Checked<Built> {
        let mut ran = self.ran;
        let mut maps = Vec::new();
        for own in found {
            maps.push(own.map(|(depths, own)| {
                ran.extend(own);
                depths
            }));
        }
        told(filter(&mut maps, &Agreement::MEASURED, work))?;
        let greys: Vec<&[u8]> = photos.iter().map(Vec::as_slice).collect();
        Ok(Built {
            cloud: told(fuse(&maps, &greys, &Agreement::MEASURED, work))?,
            registration: self.registration,
            ran,
        })
    }
}

/// A photo of the scene with its camera.
fn taken(camera: Camera, photo: &[u8]) -> Photo {
    Photo {
        camera,
        width: SIZE[0],
        height: SIZE[1],
        grey: photo.to_vec(),
    }
}

/// The features of the photos.
fn features(photos: &[Vec<u8>], work: &dyn Work) -> Checked<Vec<Features>> {
    let one = |photo: &Vec<u8>| {
        let grey: Vec<f32> = photo.iter().map(|byte| f32::from(*byte) / 255.0).collect();
        detect(&grey, SIZE[0], SIZE[1], FEATURES, work)
    };
    told(photos.iter().map(one).collect())
}

/// Runs the whole measured route on the photos of the small scene.
///
/// # Errors
/// Returns why a stage failed.
pub async fn build(photos: &[Vec<u8>], dispatcher: &Dispatcher, work: &dyn Work) -> Checked<Built> {
    let placed = Placed::new(photos, dispatcher, work).await?;
    let mut found = Vec::new();
    for view in 0..photos.len() {
        found.push(placed.view(view, dispatcher).await?);
    }
    placed.fused(found, photos, work)
}

/// The same as [`build`] on the CPU, with a thread for each view.
///
/// # Errors
/// Returns why a stage failed.
#[cfg(not(target_family = "wasm"))]
pub fn build_with_threads(photos: &[Vec<u8>], work: &dyn Work) -> Checked<Built> {
    let placed = finish(Placed::new(photos, &on_cpu(), work))??;
    let found = std::thread::scope(|scope| {
        let one = |view| {
            let placed = &placed;
            scope.spawn(move || finish(placed.view(view, &on_cpu()))?)
        };
        let running: Vec<_> = (0..photos.len()).map(one).collect();
        let ended = running.into_iter().map(|own| {
            own.join()
                .unwrap_or_else(|_| Err("a view's thread ended".to_owned()))
        });
        ended.collect::<Checked<Vec<_>>>()
    })?;
    placed.fused(found, photos, work)
}

/// What both kernels give for a part of the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// The matches of the first two photos.
    pub matches: Matches,
    /// The depths of the first photo, searched beside the second.
    pub depths: Depths,
    /// What computed the kernels.
    pub ran: Ran,
}

/// Matches two photos and computes the depths of the first one from the rendered cameras, with tiles of at most `tile_bytes`.
///
/// # Errors
/// Returns why a kernel failed.
pub async fn sample(
    photos: &[Vec<u8>],
    dispatcher: &Dispatcher,
    tile_bytes: u64,
) -> Checked<Sample> {
    let features = features(&photos[..2], &Counter::new())?;
    let cameras = cameras();
    let from = cameras[0].position();
    // A coarse grid of what the first photo shows takes the place of the tracks.
    let seen = (0..SIZE[0] * SIZE[1] / 400).filter_map(|at| {
        let across = SIZE[0] / 20;
        let pixel = [(at % across) as f64 * 20.0, (at / across) as f64 * 20.0];
        let far = subtract(&cameras[0].unproject(&pixel, 1.0), &from);
        hit(solid, &from, &far).map(|depth| add(&from, &scale(&far, depth)))
    });
    let points: Vec<Vector> = seen.collect();
    let own = taken(cameras[0], &photos[0]);
    let others = [taken(cameras[1], &photos[1])];
    let range = range(&own.camera, SIZE, &points).ok_or("the photo shows no point")?;
    let (matching, searching) = (Computed::default(), Computed::default());
    let matches =
        async |run: &Run<'_>| match_views(run, [0, 1], [&features[0], &features[1]]).await;
    let matches = with_run(dispatcher, &|note| matching.note(note), tile_bytes, matches).await;
    let depths = async |run: &Run<'_>| depths(run, &own, &others, &points, range, 0).await;
    let depths = with_run(dispatcher, &|note| searching.note(note), tile_bytes, depths).await;
    let mut ran = matching.of(NEAREST);
    ran.extend(searching.of(PLANE_COST));
    Ok(Sample {
        matches: matches.map_err(|error| error.to_string())?,
        depths: depths.map_err(|error| error.to_string())?,
        ran,
    })
}

/// Fails unless each kernel ran on `backend` and on no other.
///
/// # Errors
/// Returns what ran.
pub fn ran_on(ran: &Ran, backend: &str) -> Checked {
    let expected = [NEAREST, PLANE_COST].map(|kernel| (kernel.to_owned(), backend.to_owned()));
    ensure(*ran == Ran::from(expected), || {
        format!("the kernels ran on {ran:?} instead of {backend}")
    })
}

/// Fails unless both samples have the same matches, and depths within `tolerance` as a share of the depth where both have one. The search takes the better of two costs that can differ in their last digits, so a few pixels may end elsewhere.
///
/// # Errors
/// Returns the difference.
pub fn alike(one: &Sample, two: &Sample, tolerance: f64) -> Checked {
    ensure(
        !one.matches.pairs.is_empty() && one.matches == two.matches,
        || "the matches differ".to_owned(),
    )?;
    let pairs = one.depths.map.depths.iter().zip(&two.depths.map.depths);
    let apart = pairs.filter(|(one, two)| **one > 0.0 && **two > 0.0);
    let apart: Vec<f64> = apart
        .map(|(one, two)| f64::from((one - two).abs() / one))
        .collect();
    let seen = one.depths.map.depths.iter().filter(|depth| **depth > 0.0);
    let (seen, both) = (seen.count(), apart.len());
    let far = percentile(apart);
    println!("{both} of {seen} depths in both, {far:.2e} apart");
    ensure(20 * both >= 19 * seen && seen > 0, || {
        format!("only {both} of {seen} depths are in both")
    })?;
    ensure(far <= tolerance, || format!("the depths are {far} apart"))
}
