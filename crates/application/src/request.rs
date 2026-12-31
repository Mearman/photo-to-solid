//! What a user hands in, turned into the request that the orchestrator takes. Every shell builds its jobs through this, so that none of them does (`A-025`).

use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, encode};
use core_contracts::choices::{MarkedRegion, UserChoices};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{ElementType, ExportFormat, JobMode, Route};
use core_contracts::schema::{
    ArrayRef, BuildSettings, CalibrationSignal, CameraPose, Click, ClickPrompts, DepthPrior,
    ImagePoint, PrinterThresholds, RawInput,
};
use core_contracts::stage::JobRequest;
use ingestion_calibration::decode::{CHANNELS, decode_into};
use ingestion_calibration::header::{Probe, probe};
use ingestion_calibration::sensor_frames::{self, RawFrame};
use ingestion_calibration::targets;
use serde::Deserialize;

/// One photograph as the user picked it.
#[derive(Clone, Debug, PartialEq)]
pub struct Photo {
    /// The name that the platform gave the file.
    pub name: String,
    /// The bytes of the file, as they are.
    pub file: Vec<u8>,
    /// What a depth sensor gave with it, as the shell's bridge copied it (`A-038`).
    pub frame: Option<RawFrame>,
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
    /// Where the user clicked on the photographs.
    pub marks: Vec<Mark>,
    /// The regions that are to have exact faces in a hybrid (`A-033`).
    pub regions: Vec<Region>,
    /// The limits of the user's printer.
    pub printer: Printer,
    /// The component that makes a shape of one photograph, or `None` for the best that needs no download.
    pub component: Option<String>,
}

/// A click on a photograph that says whether the object is there (`A-001`).
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mark {
    /// The number of the photograph, from 0.
    pub photo: usize,
    /// The place as shares of the width and height, from the left and from the top of the image as it is stored.
    pub place: [f64; 2],
    /// Whether the object is there.
    pub foreground: bool,
}

/// A region of a photograph, by the corners that the user clicked round it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Region {
    /// The number of the photograph, from 0.
    pub photo: usize,
    /// The corners in order, as shares of the width and height.
    pub corners: Vec<[f64; 2]>,
}

impl Region {
    /// One byte for each pixel, 255 where its middle lies inside the corners.
    fn coverage(&self, [width, height]: [u32; 2]) -> Vec<u8> {
        let mut covered = Vec::with_capacity(width as usize * height as usize);
        let corners = self.corners.iter();
        let corners = corners.map(|[x, y]| [x * f64::from(width), y * f64::from(height)]);
        let corners: Vec<[f64; 2]> = corners.collect();
        let ends = corners.iter().skip(1).chain(corners.first());
        let edges: Vec<_> = corners.iter().zip(ends).collect();
        for row in 0..height {
            let y = f64::from(row) + 0.5;
            // Where the outline crosses the row.
            let mut crossings: Vec<f64> = edges
                .iter()
                .filter(|(from, to)| (from[1] <= y) != (to[1] <= y))
                .map(|(from, to)| from[0] + (y - from[1]) / (to[1] - from[1]) * (to[0] - from[0]))
                .collect();
            crossings.sort_unstable_by(f64::total_cmp);
            covered.extend((0..width).map(|column| {
                let x = f64::from(column) + 0.5;
                let left = crossings.partition_point(|crossing| *crossing <= x);
                if left % 2 == 1 { 255 } else { 0 }
            }));
        }
        covered
    }
}

/// The limits of the user's printer, each of which is the default where the user gave none (`A-013`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Printer {
    /// The smallest wall thickness in millimetres.
    pub wall_min: Option<f64>,
    /// The steepest unsupported overhang in degrees from vertical.
    pub overhang_max: Option<f64>,
    /// The largest number of separate bodies.
    pub bodies_max: Option<u32>,
    /// The smallest toppling angle in degrees.
    pub topple_min: Option<f64>,
    /// The largest extents in millimetres.
    pub build_volume: Option<[f64; 3]>,
}

impl Printer {
    /// The settings that a job needs for these limits, or `None` where the user gave none.
    fn settings(&self, default: PrinterThresholds) -> Option<BuildSettings> {
        (*self != Self::default()).then(|| BuildSettings {
            // As the solid lies.
            rotation: [1.0, 0.0, 0.0, 0.0],
            thresholds: PrinterThresholds {
                wall_min: self.wall_min.unwrap_or(default.wall_min),
                overhang_max: self.overhang_max.unwrap_or(default.overhang_max),
                components_max: self.bodies_max.unwrap_or(default.components_max),
                topple_min: self.topple_min.unwrap_or(default.topple_min),
                build_volume: self.build_volume.unwrap_or(default.build_volume),
            },
        })
    }
}

/// The choices as a page or a mobile shell sends them, whose names are those of the contracts. A length that is not above zero is none.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Choices {
    mode: JobMode,
    route: Option<Route>,
    format: ExportFormat,
    depth: Option<f64>,
    marker_side: Option<f64>,
    marker_level: bool,
    #[serde(default)]
    marks: Vec<Mark>,
    #[serde(default)]
    regions: Vec<Region>,
    #[serde(default)]
    printer: Printer,
    #[serde(default)]
    component: Option<String>,
}

impl From<Choices> for Options {
    fn from(choices: Choices) -> Self {
        let given = |length: Option<f64>| length.filter(|length| *length > 0.0);
        Self {
            mode: Some(choices.mode),
            route: choices.route,
            format: choices.format,
            extrusion_depth: given(choices.depth),
            marker_side: given(choices.marker_side),
            marker_level: choices.marker_level,
            marks: choices.marks,
            regions: choices.regions,
            printer: choices.printer,
            component: choices.component,
        }
    }
}

impl Options {
    /// Reads [`Choices`] from JSON.
    ///
    /// # Errors
    /// Returns what in the text is no choice.
    pub fn read(choices: &str) -> Result<Self, String> {
        let choices: Choices = serde_json::from_str(choices).map_err(|error| error.to_string())?;
        Ok(choices.into())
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

/// The clicks as the first stage reads them, in pixels of the images. A photograph that cannot be read has none, and the first stage says why.
fn prompts(
    photos: &[Photo],
    images: &[ContentAddress],
    marks: &[Mark],
) -> Result<Option<ClickPrompts>, String> {
    let mut clicks = Vec::with_capacity(marks.len());
    for mark in marks {
        let photo = photos.get(mark.photo).zip(images.get(mark.photo));
        let (photo, image) = photo.ok_or("a click names a photograph that is not there")?;
        if !mark.place.iter().all(|share| (0.0..=1.0).contains(share)) {
            return Err("a click lies outside its photograph".to_owned());
        }
        let Ok(Probe::Header(header)) = probe(&photo.file, true) else {
            continue;
        };
        clicks.push(Click {
            point: ImagePoint {
                image: *image,
                position: [
                    mark.place[0] * f64::from(header.width),
                    mark.place[1] * f64::from(header.height),
                ],
            },
            foreground: mark.foreground,
        });
    }
    Ok((!clicks.is_empty()).then_some(ClickPrompts { clicks }))
}

/// Stores what a sensor gave with a photograph as the prior that the stages read.
async fn prior(
    store: &dyn Store,
    image: ContentAddress,
    frame: &RawFrame,
) -> Result<ArtefactRef<DepthPrior>, String> {
    let view = sensor_frames::read(frame)?;
    let bytes: Vec<u8> = view
        .depth
        .iter()
        .flat_map(|reading| reading.to_le_bytes())
        .collect();
    let [width, height] = frame.depth_size;
    let prior = DepthPrior {
        image,
        sensor_model: view.sensor_model,
        depth: ArrayRef {
            address: store.put(&bytes).await?,
            element: ElementType::F32,
            shape: vec![height as u64, width as u64],
        },
        focal_length_px: view.depth_focal_px,
        pose: Some(CameraPose {
            image,
            rotation: view.rotation,
            translation: view.translation,
            focal_length_px: view.image_focal_px,
            principal_point: view.principal_point,
            reprojection_error_px: None,
        }),
    };
    stored(store, &prior).await
}

async fn stored<T: Schema>(store: &dyn Store, value: &T) -> Result<ArtefactRef<T>, String> {
    let bytes = encode(value).map_err(|error| error.to_string())?;
    Ok(ArtefactRef::new(store.put(&bytes).await?))
}

/// Stores the photographs and the choices, and gives the request that names them. `default` holds the limits of a printer of which the user said nothing. Photographs of more than `pixels_max` pixels are not searched for markers.
///
/// # Errors
/// Returns why an input could not be stored, or that a marker side was given and no photograph shows a marker, that a click lies on no photograph, or what is wrong with a sensor's frame.
pub async fn request(
    store: &dyn Store,
    photos: &[Photo],
    options: &Options,
    pixels_max: u64,
    default: PrinterThresholds,
) -> Result<JobRequest, String> {
    let mut images = Vec::with_capacity(photos.len());
    let mut files = Vec::with_capacity(photos.len());
    let mut signals = Vec::new();
    let mut priors = Vec::new();
    for photo in photos {
        let image = store.put(&photo.file).await?;
        files.push(image);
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
        if let Some(frame) = &photo.frame {
            priors.push(prior(store, image, frame).await?);
        }
        if let Some(side) = options.marker_side {
            for signal in marked(image, &photo.file, side, pixels_max) {
                signals.push(stored(store, &signal).await?);
            }
        }
    }
    if options.marker_side.is_some() && signals.is_empty() {
        return Err("no photograph shows a printed marker".to_owned());
    }
    let mut regions = Vec::with_capacity(options.regions.len());
    for region in &options.regions {
        let photo = photos.get(region.photo).zip(files.get(region.photo));
        let (photo, image) = photo.ok_or("a region names a photograph that is not there")?;
        if region.corners.len() < 3 {
            return Err("a region needs at least three corners".to_owned());
        }
        // The first stage says why a photograph cannot be read.
        let Ok(Probe::Header(header)) = probe(&photo.file, true) else {
            continue;
        };
        let covered = region.coverage([header.width, header.height]);
        regions.push(MarkedRegion {
            image: *image,
            coverage: ArrayRef {
                address: store.put(&covered).await?,
                element: ElementType::U8,
                shape: vec![u64::from(header.height), u64::from(header.width)],
            },
        });
    }
    let choices = UserChoices {
        regions,
        extrusion_depth: options.extrusion_depth,
        target_is_level: options.marker_level,
        ..UserChoices::default()
    };
    let clicks = match prompts(photos, &files, &options.marks)? {
        Some(clicks) => Some(stored(store, &clicks).await?),
        None => None,
    };
    let settings = match options.printer.settings(default) {
        Some(settings) => Some(stored(store, &settings).await?),
        None => None,
    };
    Ok(JobRequest {
        images,
        clicks,
        signals,
        priors,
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
        settings,
        thicken: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_read_by_the_names_of_the_contracts() {
        for route in Route::ALL {
            let text = format!(
                r#"{{"mode": "organic", "route": "{route}", "format": "stl", "depth": 0, "markerSide": 60, "markerLevel": true}}"#
            );
            let expected = Options {
                mode: Some(JobMode::Organic),
                route: Some(*route),
                format: ExportFormat::Stl,
                extrusion_depth: None,
                marker_side: Some(60.0),
                marker_level: true,
                marks: Vec::new(),
                regions: Vec::new(),
                printer: Printer::default(),
                component: None,
            };
            assert_eq!(Options::read(&text), Ok(expected));
        }
        let text = r#"{"mode": "parametric", "route": null, "format": "3mf", "depth": 5, "markerSide": null, "markerLevel": false}"#;
        let options = Options::read(text).unwrap();
        assert_eq!((options.route, options.extrusion_depth), (None, Some(5.0)));
        assert!(Options::read(&text.replace("null, \"format", "\"shortest\", \"format")).is_err());
        assert!(Options::read(&text.replace("depth", "deep")).is_err());
    }

    #[test]
    fn a_limit_of_the_printer_leaves_the_others_at_their_defaults() {
        let text = r#"{"mode": "organic", "route": null, "format": "stl", "depth": null, "markerSide": null, "markerLevel": false, "marks": [{"photo": 0, "place": [0.5, 0.25], "foreground": false}], "printer": {"wallMin": 2}}"#;
        let options = Options::read(text).unwrap();
        let mark = Mark {
            photo: 0,
            place: [0.5, 0.25],
            foreground: false,
        };
        assert_eq!(options.marks, [mark]);
        let default = PrinterThresholds {
            wall_min: 0.8,
            overhang_max: 45.0,
            components_max: 1,
            topple_min: 10.0,
            build_volume: [220.0; 3],
        };
        let settings = options.printer.settings(default).unwrap();
        let expected = PrinterThresholds {
            wall_min: 2.0,
            ..default
        };
        assert_eq!(settings.thresholds, expected);
        assert_eq!(Printer::default().settings(default), None);
    }

    #[test]
    fn a_click_is_turned_into_pixels_of_its_photograph() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/marker");
        let photo = Photo {
            name: "marker".to_owned(),
            file: std::fs::read(format!("{folder}/marker.png")).unwrap(),
            frame: None,
        };
        let Ok(Probe::Header(header)) = probe(&photo.file, true) else {
            panic!("the photograph has no header");
        };
        let image = ContentAddress::from_digest([7; 32]);
        let mark = Mark {
            photo: 0,
            place: [0.5, 0.25],
            foreground: true,
        };
        let at = |mark: Mark| prompts(std::slice::from_ref(&photo), &[image], &[mark]);
        let clicks = at(mark).unwrap().unwrap().clicks;
        let expected = [
            f64::from(header.width) / 2.0,
            f64::from(header.height) / 4.0,
        ];
        assert_eq!(clicks[0].point.position, expected);
        assert!(at(Mark { photo: 1, ..mark }).is_err());
        let outside = [1.5, 0.0];
        assert!(
            at(Mark {
                place: outside,
                ..mark
            })
            .is_err()
        );
    }

    #[test]
    fn a_region_covers_what_lies_inside_its_corners() {
        let region = Region {
            photo: 0,
            corners: vec![[0.25, 0.0], [0.75, 0.0], [0.75, 0.5], [0.25, 0.5]],
        };
        let covered = region.coverage([4, 2]);
        assert_eq!(covered, [0, 255, 255, 0, 0, 0, 0, 0]);
    }

    /// Keeps what is put in, under addresses that count up.
    #[derive(Default)]
    struct Kept(std::cell::RefCell<Vec<Vec<u8>>>);

    impl Store for Kept {
        fn put<'a>(
            &'a self,
            bytes: &'a [u8],
        ) -> core_contracts::LocalFuture<'a, Result<ContentAddress, String>> {
            let mut kept = self.0.borrow_mut();
            kept.push(bytes.to_vec());
            let address = ContentAddress::from_digest([kept.len() as u8; 32]);
            Box::pin(std::future::ready(Ok(address)))
        }
    }

    #[test]
    fn a_sensor_frame_reaches_the_job_with_its_readings_and_pose() {
        let frame = RawFrame {
            interface: sensor_frames::Interface::ArCore,
            sensor_model: "a phone".to_owned(),
            depth_size: [2, 1],
            image_size: [640, 480],
            intrinsics: [520.0, 520.0, 320.0, 240.0],
            depth: [1500_u16, 0]
                .iter()
                .flat_map(|mm| mm.to_le_bytes())
                .collect(),
            pose: vec![1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0],
        };
        let image = ContentAddress::from_digest([9; 32]);
        let store = Kept::default();
        let mut future = Box::pin(prior(&store, image, &frame));
        let waker = std::task::Waker::noop();
        let polled = future
            .as_mut()
            .poll(&mut std::task::Context::from_waker(waker));
        assert!(matches!(polled, std::task::Poll::Ready(Ok(_))));
        drop(future);
        let kept = store.0.into_inner();
        let depth: Vec<u8> = [1.5_f32, 0.0]
            .iter()
            .flat_map(|m| m.to_le_bytes())
            .collect();
        assert_eq!(kept[0], depth);
        let read: DepthPrior = core_contracts::artefact::decode(&kept[1]).unwrap();
        assert_eq!((read.sensor_model.as_str(), read.image), ("a phone", image));
        assert_eq!(read.depth.shape, [1, 2]);
        let pose = read.pose.unwrap();
        assert_eq!(pose.translation, [-1.0, 2.0, 3.0]);
        assert_eq!(pose.focal_length_px, 520.0);
    }
}
