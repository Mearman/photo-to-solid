//! What a user hands in, turned into the request that the orchestrator takes. Every shell builds its jobs through this, so that none of them does (`A-025`).

use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, encode};
use core_contracts::choices::UserChoices;
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{ExportFormat, JobMode, Route};
use core_contracts::schema::{CalibrationSignal, RawInput};
use core_contracts::stage::JobRequest;
use ingestion_calibration::decode::{CHANNELS, decode_into};
use ingestion_calibration::header::{Probe, probe};
use ingestion_calibration::targets;

/// One photograph as the user picked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photo {
    /// The name that the platform gave the file.
    pub name: String,
    /// The bytes of the file, as they are.
    pub file: Vec<u8>,
}

/// What the user chose for a job.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// What to make, or `None` for what the route gives.
    pub mode: Option<JobMode>,
    /// The route that the user insists on.
    pub route: Option<Route>,
    /// The format to export.
    pub format: ExportFormat,
    /// The part's extent along its depth axis in millimetres (`A-095`).
    pub extrusion_depth: Option<f64>,
    /// The side of the printed markers in the photographs in millimetres, which sets the scale (`A-011`).
    pub marker_side: Option<f64>,
    /// That the user says the markers lie level with the face of the part that a lone photograph shows (`A-065`).
    pub marker_level: bool,
}

impl Options {
    /// Reads the choices from the names that a page or a mobile shell gives them. `depth` and `marker_side` count only where the user gave one.
    ///
    /// # Errors
    /// Returns the name that is no mode or format.
    pub fn named(
        mode: &str,
        format: &str,
        depth: Option<f64>,
        marker_side: Option<f64>,
        marker_level: bool,
    ) -> Result<Self, String> {
        let unknown = |name: &str| format!("{name} is not known");
        let mode_of = JobMode::ALL.iter().find(|value| value.name() == mode);
        let format_of = ExportFormat::ALL
            .iter()
            .find(|value| value.name() == format);
        Ok(Self {
            mode: Some(*mode_of.ok_or_else(|| unknown(mode))?),
            route: None,
            format: *format_of.ok_or_else(|| unknown(format))?,
            extrusion_depth: depth,
            marker_side,
            marker_level,
        })
    }
}

/// Where a request's inputs are stored.
pub trait Store {
    /// Stores these bytes and gives their address.
    fn put<'a>(
        &'a self,
        bytes: &'a [u8],
    ) -> core_contracts::LocalFuture<'a, Result<ContentAddress, String>>;
}

/// The signals of the printed markers that a photograph shows. A file that cannot be read gives none, and the first stage says why.
fn marked(
    image: ContentAddress,
    file: &[u8],
    side: f64,
    pixels_max: u64,
) -> Vec<CalibrationSignal> {
    let Ok(Probe::Header(header)) = probe(file, true) else {
        return Vec::new();
    };
    if header.pixels() > pixels_max {
        return Vec::new();
    }
    let Ok(length) = usize::try_from(header.pixels() * CHANNELS as u64) else {
        return Vec::new();
    };
    let mut pixels = vec![0; length];
    if decode_into(file, &header, &mut pixels).is_err() {
        return Vec::new();
    }
    let found = targets::detect(&pixels, header.width, header.height).unwrap_or_default();
    found
        .iter()
        .map(|detection| CalibrationSignal {
            reading: targets::reading(image, detection, side),
        })
        .collect()
}

async fn stored<T: Schema>(store: &dyn Store, value: &T) -> Result<ArtefactRef<T>, String> {
    let bytes = encode(value).map_err(|error| error.to_string())?;
    Ok(ArtefactRef::new(store.put(&bytes).await?))
}

/// Stores the photographs and the choices, and gives the request that names them. Photographs of more than `pixels_max` pixels are not searched for markers.
///
/// # Errors
/// Returns why an input could not be stored, or that a marker side was given and no photograph shows a marker.
pub async fn request(
    store: &dyn Store,
    photos: &[Photo],
    options: &Options,
    pixels_max: u64,
) -> Result<JobRequest, String> {
    let mut images = Vec::with_capacity(photos.len());
    let mut signals = Vec::new();
    for photo in photos {
        let image = store.put(&photo.file).await?;
        // The first stage reads the size from the file itself.
        let input = RawInput {
            image,
            display_name: photo.name.clone(),
            width: 1,
            height: 1,
            focal_length_px: None,
            subject_distance_m: None,
        };
        images.push(stored(store, &input).await?);
        if let Some(side) = options.marker_side {
            for signal in marked(image, &photo.file, side, pixels_max) {
                signals.push(stored(store, &signal).await?);
            }
        }
    }
    if options.marker_side.is_some() && signals.is_empty() {
        return Err("no photograph shows a printed marker".to_owned());
    }
    let choices = UserChoices {
        extrusion_depth: options.extrusion_depth,
        target_is_level: options.marker_level,
        ..UserChoices::default()
    };
    Ok(JobRequest {
        images,
        clicks: None,
        signals,
        priors: Vec::new(),
        object_signals: Vec::new(),
        route: options.route,
        mode: options.mode,
        handed_over: None,
        choices: Some(stored(store, &choices).await?),
        format: options.format,
        configuration: Configuration {
            memory_tier: MemoryTier::Balanced,
            quality_tier: QualityTier::Balanced,
            backend: "cpu".to_owned(),
        },
        components: std::collections::BTreeMap::new(),
        settings: None,
        thicken: false,
    })
}
