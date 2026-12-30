//! What a user hands in, turned into the request that the orchestrator takes. Every shell builds its jobs through this, so that none of them does (`A-025`).

use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, encode};
use core_contracts::choices::UserChoices;
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{ExportFormat, JobMode, Route};
use core_contracts::schema::RawInput;
use core_contracts::stage::JobRequest;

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
}

impl Options {
    /// Reads the choices from the names that a page or a mobile shell gives them. `depth` counts only where the user gave one.
    ///
    /// # Errors
    /// Returns the name that is no mode or format.
    pub fn named(mode: &str, format: &str, depth: Option<f64>) -> Result<Self, String> {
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

async fn stored<T: Schema>(store: &dyn Store, value: &T) -> Result<ArtefactRef<T>, String> {
    let bytes = encode(value).map_err(|error| error.to_string())?;
    Ok(ArtefactRef::new(store.put(&bytes).await?))
}

/// Stores the photographs and the choices, and gives the request that names them.
///
/// # Errors
/// Returns why an input could not be stored.
pub async fn request(
    store: &dyn Store,
    photos: &[Photo],
    options: &Options,
) -> Result<JobRequest, String> {
    let mut images = Vec::with_capacity(photos.len());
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
    }
    let choices = UserChoices {
        extrusion_depth: options.extrusion_depth,
        ..UserChoices::default()
    };
    Ok(JobRequest {
        images,
        clicks: None,
        signals: Vec::new(),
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
