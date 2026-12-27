//! The suite `ingest` of T-005.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use calibration_testkit::fixtures::{
    Fixture, Judged, Manifest, Origin, SENSOR, image, load, load_grey, reference, sensors,
};
use calibration_testkit::render::{Sheet, Shot, looking, photograph, tones};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, encode};
use core_contracts::component::{
    CalibrationEvidence, CalibrationSolver, Component, ComponentFuture, ComponentInfo, Segmenter,
    SegmenterImage, contract_version,
};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::names::{
    CalibrationStatus, ComponentKind, ElementType, ExportFormat, JobState, Route, StageKind,
};
use core_contracts::schema::{
    ArrayRef, CalibrationResult, CalibrationSignal, Click, ClickPrompts, ImagePoint, Mask,
    MeasurementEndpoints, Mesh, PickView, RawInput, SignalDecision, SignalReading, SignalVerdict,
};
use core_contracts::stage::{
    CalibrationInput, CalibrationOutput, CalibrationStage, JobRequest, PeakEstimate, Progress,
    STAGE_CONTRACT, StageContext, StageDeclaration, StageError, StageOutput, read_all,
    read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use fiducial::{Family, detect};
use ingestion_calibration::calibration::Calibration;
use ingestion_calibration::conditions::{AcceptedConditions, Condition, JudgedType, Seen};
use ingestion_calibration::focal::{self, Corners, Unfit};
use ingestion_calibration::geometry::{Camera, Shape, rotation, turn};
use ingestion_calibration::ingestion::Ingestion;
use ingestion_calibration::masking::working_size;
use ingestion_calibration::priors::depth;
use ingestion_calibration::settings::Settings;
use ingestion_calibration::signals::{Rules, Scene, TargetView, measurement, target};
use ingestion_calibration::solver::{DefaultSolver, disagree, settle};
use ingestion_calibration::support::{QualifiedSensors, SupportMatrix};
use orchestrator::components::{Catalogue, ComponentError, Selection};
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};
use runtime_testkit::ingestion_cases::GAP;
use runtime_testkit::memory_host::{MockHost, World};
use runtime_testkit::photos::{WholeImage, conditions, seen_square, settings, told, workshop};
use runtime_testkit::scenario::PhotoBounds;

const BOUNDS: PhotoBounds = PhotoBounds {
    bytes: 1 << 20,
    pixels: 100_000_000,
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &str) -> String {
    fs::read_to_string(root().join(path)).unwrap()
}

fn file(name: &str) -> Vec<u8> {
    fs::read(root().join("tests/fixtures/images").join(name)).unwrap()
}

fn limit(key: &str, unit: &str) -> f64 {
    Limits::parse(&text("configs/limits.json"))
        .unwrap()
        .scalar(key, unit)
        .unwrap()
}

fn calibration() -> PathBuf {
    root().join("tests/fixtures/calibration")
}

fn manifest() -> Manifest {
    serde_json::from_str(&text("tests/fixtures/calibration/manifest.json")).unwrap()
}

// ---- Whole jobs on the in-memory host

/// One job on the in-memory host, whose first two stages are the application's.
struct Bench {
    host: Rc<MockHost>,
    orchestrator: Orchestrator,
    job: Box<OwnedJob>,
}

/// What a job is given.
#[derive(Default)]
struct Given {
    files: Vec<(&'static str, Vec<u8>)>,
    /// The signals, which name an image by its number.
    signals: Vec<CalibrationSignal>,
    /// The clicks: the number of the image, the place, and whether it is on the object.
    clicks: Vec<(u8, [f64; 2], bool)>,
    format: Option<ExportFormat>,
}

fn photos_world() -> World {
    let world = World::new();
    world
        .workshop
        .replace(Rc::new(|edge| workshop(Some(BOUNDS), edge)));
    world
}

impl Bench {
    fn start(world: &World) -> Self {
        let (host, orchestrator) = pollster::block_on(world.start(Vec::new())).unwrap();
        let opened =
            pollster::block_on(orchestrator.open_job("bench".parse().unwrap(), false)).unwrap();
        let Opened::Owned(job) = opened else {
            panic!("the job is owned elsewhere");
        };
        Self {
            host,
            orchestrator,
            job,
        }
    }

    async fn add<T: Schema>(&self, value: &T) -> ArtefactRef<T> {
        ArtefactRef::new(
            self.orchestrator
                .add_input(&self.job, &encode(value).unwrap())
                .await
                .unwrap(),
        )
    }

    fn submit(&self, given: &Given) {
        pollster::block_on(async {
            let (mut addresses, mut images) = (Vec::new(), Vec::new());
            for (name, bytes) in &given.files {
                let image = self.orchestrator.add_input(&self.job, bytes).await.unwrap();
                addresses.push(image);
                let raw = RawInput {
                    image,
                    display_name: (*name).to_owned(),
                    width: 1,
                    height: 1,
                    focal_length_px: None,
                    subject_distance_m: None,
                };
                images.push(self.add(&raw).await);
            }
            let own = |number: ContentAddress| addresses[usize::from(number.digest()[0])];
            let mut signals = Vec::new();
            for signal in &given.signals {
                let mut signal = signal.clone();
                match &mut signal.reading {
                    SignalReading::Target { corners, .. } => corners
                        .iter_mut()
                        .for_each(|corner| corner.image = own(corner.image)),
                    SignalReading::Measurement {
                        endpoints: MeasurementEndpoints::PosedViews(ends),
                        ..
                    } => {
                        ends.iter_mut()
                            .flatten()
                            .for_each(|end| end.image = own(end.image));
                    }
                    _ => {}
                }
                signals.push(self.add(&signal).await);
            }
            let clicks = given
                .clicks
                .iter()
                .map(|(number, position, foreground)| Click {
                    point: ImagePoint {
                        image: addresses[usize::from(*number)],
                        position: *position,
                    },
                    foreground: *foreground,
                });
            let clicks = ClickPrompts {
                clicks: clicks.collect(),
            };
            let clicks = if clicks.clicks.is_empty() {
                None
            } else {
                Some(self.add(&clicks).await)
            };
            let request = JobRequest {
                images,
                clicks,
                signals,
                priors: Vec::new(),
                object_signals: Vec::new(),
                route: Some(Route::SingleImage),
                mode: None,
                handed_over: false,
                choices: None,
                format: given.format.unwrap_or(ExportFormat::ThreeMf),
                configuration: Configuration {
                    memory_tier: MemoryTier::Balanced,
                    quality_tier: QualityTier::Balanced,
                    backend: "cpu".to_owned(),
                },
                components: BTreeMap::new(),
                settings: None,
                thicken: false,
            };
            self.orchestrator.start(&self.job, request).await.unwrap();
        });
    }

    fn run(&self) -> JobState {
        self.host
            .drive(self.orchestrator.run(&self.job))
            .unwrap()
            .unwrap()
    }

    fn view(&self, stage: StageKind) -> JobState {
        self.host
            .drive(self.orchestrator.view(&self.job, stage))
            .unwrap()
            .unwrap()
    }

    /// What the stage gave.
    fn output(&self, stage: StageKind) -> StageOutput {
        self.job.manifest().stages[&stage].output.clone()
    }

    fn read<T: Schema>(&self, reference: ArtefactRef<T>) -> T {
        core_contracts::artefact::decode(&self.bytes(reference.address())).unwrap()
    }

    fn bytes(&self, address: ContentAddress) -> Vec<u8> {
        let record = &self.job.manifest().artefacts[&address];
        pollster::block_on(self.orchestrator.store().read(record)).unwrap()
    }

    fn calibration(&self) -> CalibrationResult {
        let StageOutput::Calibration(output) = self.output(StageKind::Calibration) else {
            panic!("no calibration");
        };
        self.read(output.calibration)
    }

    /// Whether an export in `format` is made.
    fn exports(&self, format: ExportFormat) -> bool {
        let state = self
            .host
            .drive(self.orchestrator.export(&self.job, format))
            .unwrap()
            .unwrap();
        let made = matches!(self.job.manifest().stages.get(&StageKind::Export), Some(record) if matches!(&record.input, core_contracts::stage::StageInput::Export(input) if input.format() == format));
        assert_eq!(made, state == JobState::Completed, "{format}: {state}");
        if !made {
            let reason = self.job.last_failure().unwrap().reason;
            assert!(reason.contains("scale"), "{reason}");
        }
        made
    }

    fn lines(&self, start: &str) -> Vec<String> {
        self.host.lines(start)
    }
}

/// Runs ingestion on these files, and returns the bench.
fn ingested(files: &[&'static str]) -> Bench {
    let bench = Bench::start(&photos_world());
    let files = files.iter().map(|name| (*name, file(name))).collect();
    bench.submit(&Given {
        files,
        ..Given::default()
    });
    bench.view(StageKind::Ingestion);
    bench
}

fn target_signal(number: u8, identifier: u32, side: f64, corners: Corners) -> CalibrationSignal {
    CalibrationSignal {
        reading: SignalReading::Target {
            family: Family::Tag36h11.name().to_owned(),
            identifier,
            side_millimetres: side,
            corners: corners.map(|position| ImagePoint {
                image: image(number),
                position,
            }),
            contrast: 0.8,
            bow_px: 0.0,
        },
    }
}

/// Two photographs from either side of a target of 40 mm, and of a second one beside it whose declared side is wrong by the share `wrong`.
fn two_targets(wrong: f64) -> Vec<CalibrationSignal> {
    let mut signals = Vec::new();
    for (number, degrees) in [(0, 20.0), (1, -20.0)] {
        signals.push(target_signal(
            number,
            1,
            40.0,
            seen_square(degrees, 40.0, [0.0; 2]),
        ));
        signals.push(target_signal(
            number,
            2,
            40.0 * (1.0 + wrong),
            seen_square(degrees, 40.0, [0.0, 45.0]),
        ));
    }
    signals
}

// ---- Ingestion

#[test]
fn pre_decode_rejection() {
    let cases = [
        ("unreadable.jpg", "cannot be read"),
        ("height-later.jpg", "states no size"),
        ("two-sizes.webp", "differ in size"),
        ("unsupported.gif", "not supported"),
        ("unsupported.heic", "convert the file to JPEG, PNG, or WebP"),
        ("unsupported.avif", "convert the file to JPEG, PNG, or WebP"),
        ("too-many-pixels.png", "pixels"),
    ];
    let bench = Bench::start(&photos_world());
    let mut files: Vec<_> = cases.iter().map(|(name, _)| (*name, file(name))).collect();
    files.push(("large", vec![0xFF; BOUNDS.bytes as usize + 1]));
    files.push(("gap.jpg", GAP.to_vec()));
    files.push(("valid.png", file("valid.png")));
    bench.submit(&Given {
        files,
        ..Given::default()
    });
    bench.view(StageKind::Ingestion);
    for (name, reason) in cases
        .into_iter()
        .chain([("large", "bytes"), ("gap.jpg", "cannot be read")])
    {
        let lines = bench.lines(&format!("rejected {name}: "));
        assert!(
            matches!(&lines[..], [line] if line.contains(reason)),
            "{name}: {lines:?}"
        );
    }
    assert_eq!(bench.lines("accepted ").len(), 1);
    assert_eq!(
        bench.lines("decode ").len(),
        1,
        "only the valid image reaches a decoder"
    );
    let log = bench.host.log();
    let first = log
        .iter()
        .position(|line| line.starts_with("decode "))
        .unwrap();
    assert!(
        !log[..first]
            .iter()
            .any(|line| line.starts_with("allocate ")),
        "memory was allocated before the first decoder"
    );

    // The bounds decide, at another value too.
    for (pixels, accepted) in [(48 * 32 - 1, 0), (48 * 32, 1)] {
        let world = World::new();
        world.workshop.replace(Rc::new(move |edge| {
            workshop(Some(PhotoBounds { pixels, ..BOUNDS }), edge)
        }));
        let bench = Bench::start(&world);
        bench.submit(&Given {
            files: vec![("valid.png", file("valid.png"))],
            ..Given::default()
        });
        bench.view(StageKind::Ingestion);
        assert_eq!(bench.lines("accepted ").len(), accepted, "{pixels} pixels");
    }
    let size = file("valid.png").len() as u64;
    for (bytes, accepted) in [(size - 1, 0), (size, 1)] {
        let world = World::new();
        world.workshop.replace(Rc::new(move |edge| {
            workshop(Some(PhotoBounds { bytes, ..BOUNDS }), edge)
        }));
        let bench = Bench::start(&world);
        bench.submit(&Given {
            files: vec![("valid.png", file("valid.png"))],
            ..Given::default()
        });
        bench.view(StageKind::Ingestion);
        assert_eq!(bench.lines("accepted ").len(), accepted, "{bytes} bytes");
    }
}

#[test]
fn corrupt_while_decoding() {
    for name in ["corrupt.jpg", "corrupt.png", "corrupt.webp"] {
        let bench = ingested(&[name, "valid.png"]);
        let rejected = bench.lines(&format!("rejected {name}: "));
        assert!(
            matches!(&rejected[..], [line] if line.contains("the image is corrupt")),
            "{name}: {rejected:?}"
        );
        assert_eq!(bench.lines("accepted valid.png").len(), 1);
        let log = bench.host.log();
        let decodes: Vec<_> = (0..log.len())
            .filter(|index| log[*index].starts_with("decode "))
            .collect();
        let own = &log[decodes[0]..decodes[1]];
        let count = |start: &str| own.iter().filter(|line| line.starts_with(start)).count();
        assert!(count("allocate heap") > 0, "{name} had no buffer");
        assert_eq!(
            count("allocate heap"),
            count("release heap"),
            "{name} kept a buffer"
        );
    }
}

#[derive(serde::Deserialize)]
struct Images {
    valid: Vec<Valid>,
    reference: String,
}

#[derive(serde::Deserialize)]
struct Valid {
    file: String,
    width: u32,
    height: u32,
    sha256: String,
    origin: String,
}

fn images() -> Images {
    serde_json::from_str(&text("tests/fixtures/images/manifest.json")).unwrap()
}

#[test]
fn required_encodings() {
    let images = images();
    let bench = Bench::start(&photos_world());
    let names = ["valid.jpg", "progressive.jpg", "valid.png", "valid.webp"];
    assert!(
        images
            .valid
            .iter()
            .map(|valid| valid.file.as_str())
            .eq(names)
    );
    bench.submit(&Given {
        files: names.map(|name| (name, file(name))).to_vec(),
        ..Given::default()
    });
    bench.view(StageKind::Ingestion);
    let digests = bench.lines("pixels ");
    assert_eq!(digests.len(), images.valid.len());
    for (valid, digest) in images.valid.iter().zip(digests) {
        assert_eq!(digest, format!("pixels {}", valid.sha256), "{}", valid.file);
        assert_eq!(
            bench
                .lines(&format!(
                    "accepted {} {}x{} ",
                    valid.file, valid.width, valid.height
                ))
                .len(),
            1
        );
    }
}

fn sha256(bytes: &[u8]) -> String {
    ContentAddress::from_digest(pollster::block_on(Sha256.digest(bytes)).unwrap()).to_string()
}

#[test]
fn digest_origin() {
    let images = images();
    // The raster of make.py, computed here a second time.
    let mut raster = Vec::new();
    for y in 0..32_u32 {
        for x in 0..48_u32 {
            raster.extend([x * 5, y * 7, (x * 3 + y * 11) % 256].map(|value| value as u8));
        }
    }
    // What libjpeg-turbo decoded the JPEG file to, read by the decoder of another encoding.
    let turbo = load_rgb(&images.reference);
    let mut origins = BTreeSet::new();
    for valid in &images.valid {
        let pixels = if valid.origin == "raster" {
            &raster
        } else {
            &turbo
        };
        assert!(
            valid.origin == "raster"
                || valid.origin.contains("libjpeg-turbo") && valid.origin.contains("ver "),
            "{}",
            valid.origin
        );
        assert_eq!(
            valid.origin == "raster",
            !valid.file.ends_with(".jpg"),
            "{}",
            valid.file
        );
        assert_eq!(valid.sha256, sha256(pixels), "{}", valid.file);
        origins.insert(valid.origin == "raster");
    }
    assert_eq!(origins.len(), 2);
}

/// Decodes a PNG file with the `png` crate itself.
fn load_rgb(name: &str) -> Vec<u8> {
    let bytes = file(name);
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    pixels
}

/// A PNG file of noise, too large for one chunk of the store, with an Exif block behind its pixels.
fn late_png(exif: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut state = 1_u32;
    let noise = (0..3 * 200 * 200).map(|_| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) as u8
    });
    let noise: Vec<_> = noise.collect();
    let mut encoder = png::Encoder::new(&mut bytes, 200, 200);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&noise).unwrap();
    writer
        .write_chunk(png::chunk::ChunkType(*b"eXIf"), exif)
        .unwrap();
    writer.finish().unwrap();
    assert!(bytes.len() > runtime_testkit::memory_host::CHUNK);
    bytes
}

/// The WebP fixture as an extended file, with a chunk that nobody knows and an Exif block behind its pixels.
fn late_webp(exif: &[u8]) -> Vec<u8> {
    let plain = file("valid.webp");
    let chunk = |kind: &[u8; 4], body: &[u8]| {
        let mut chunk = [kind, (body.len() as u32).to_le_bytes().as_slice(), body].concat();
        chunk.resize(chunk.len().next_multiple_of(2), 0);
        chunk
    };
    // The flag for an Exif block, and the size less one.
    let canvas = [8, 0, 0, 0, 47, 0, 0, 31, 0, 0];
    let body = [
        b"WEBP".to_vec(),
        chunk(b"VP8X", &canvas),
        plain[12..].to_vec(),
        chunk(b"junk", &vec![0; runtime_testkit::memory_host::CHUNK]),
        chunk(b"EXIF", exif),
    ]
    .concat();
    chunk(b"RIFF", &body)
}

#[test]
fn missing_metadata() {
    let bench = ingested(&[
        "valid.jpg",
        "lens-only.jpg",
        "scale-only.jpg",
        "both-metadata.jpg",
    ]);
    let StageOutput::Ingestion(output) = bench.output(StageKind::Ingestion) else {
        panic!("no ingestion");
    };
    let raw: Vec<_> = output
        .accepted
        .iter()
        .map(|image| bench.read(*image))
        .collect();
    let marks: Vec<_> = raw.iter().map(RawInput::mark).collect();
    let not = CalibrationStatus::Uncalibrated;
    assert_eq!(marks, [not, not, not, CalibrationStatus::Calibrated]);
    let focal = 50.0 * 48.0_f64.hypot(32.0) / 36.0_f64.hypot(24.0);
    // Metadata that stands behind the pixels, and behind the first chunk of the store.
    let block = file("both-metadata.jpg");
    let start = block
        .windows(6)
        .position(|window| window == b"Exif\0\0")
        .unwrap();
    let length = usize::from(u16::from_be_bytes([block[start - 2], block[start - 1]])) - 2;
    let exif = &block[start + 6..start + length];
    let late = Bench::start(&photos_world());
    late.submit(&Given {
        files: vec![("late.png", late_png(exif)), ("late.webp", late_webp(exif))],
        ..Given::default()
    });
    late.view(StageKind::Ingestion);
    for name in ["late.png", "late.webp"] {
        let lines = late.lines(&format!("accepted {name} "));
        assert!(
            matches!(&lines[..], [line] if line.ends_with(" calibrated")),
            "{name}: {lines:?}"
        );
    }
    for (raw, (lens, scale)) in
        raw.iter()
            .zip([(false, false), (true, false), (false, true), (true, true)])
    {
        assert_eq!(
            raw.subject_distance_m,
            scale.then_some(0.35),
            "{}",
            raw.display_name
        );
        assert_eq!(raw.focal_length_px.is_some(), lens, "{}", raw.display_name);
        assert!(
            raw.focal_length_px
                .is_none_or(|own| (own / focal - 1.0).abs() < 1e-12)
        );
    }
}

#[test]
fn empty_batch() {
    let bench = ingested(&["unreadable.jpg", "unsupported.heic", "corrupt.png"]);
    let manifest = bench.job.manifest();
    assert_eq!(manifest.state, JobState::Failed);
    let reason = manifest.diagnostic.unwrap().reason;
    let lines: Vec<_> = reason.lines().collect();
    for (line, (name, own)) in lines.iter().zip([
        ("unreadable.jpg", "cannot be read"),
        ("unsupported.heic", "HEIC"),
        ("corrupt.png", "corrupt"),
    ]) {
        assert!(
            line.starts_with(&format!("{name}: ")) && line.contains(own),
            "{line}"
        );
    }
    assert_eq!(lines.len(), 3);
}

// ---- Masking

/// Marks a disc round each foreground click, and takes one round each background click away. It keeps the clicks that it gets.
struct Discs {
    seen: Rc<RefCell<Vec<Vec<Click>>>>,
    sizes: Rc<RefCell<Vec<Vec<u64>>>>,
}

impl Component for Discs {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "discs".to_owned(),
            contract: contract_version(ComponentKind::Segmenter),
        }
    }
}

impl Segmenter for Discs {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async move {
            self.seen.borrow_mut().push(clicks.to_vec());
            self.sizes.borrow_mut().push(image.pixels.shape.clone());
            let raw = read_artefact(context, image.image).await?;
            let pixels = read_all(context, image.pixels.address).await?;
            let [height, width] = [image.pixels.shape[0], image.pixels.shape[1]];
            assert_eq!(pixels.len() as u64, 3 * height * width);
            let mut coverage = Vec::new();
            for row in 0..height {
                for column in 0..width {
                    let near = |click: &&Click| {
                        (click.point.position[0] - column as f64 - 0.5)
                            .hypot(click.point.position[1] - row as f64 - 0.5)
                            < 20.0
                    };
                    let last = clicks.iter().rfind(near);
                    coverage.push(if last.is_some_and(|click| click.foreground) {
                        255
                    } else {
                        0
                    });
                }
            }
            let mut writer = context.create().await?;
            writer.append(&coverage).await?;
            let coverage = ArrayRef {
                address: writer.finish().await?,
                element: ElementType::U8,
                shape: vec![height, width],
            };
            write_artefact(
                context,
                &Mask {
                    image: raw.image,
                    coverage,
                },
            )
            .await
        })
    }
}

/// A PNG file of one colour.
fn plain(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&vec![128; (3 * width * height) as usize])
        .unwrap();
    writer.finish().unwrap();
    bytes
}

#[test]
fn masking_harness() {
    const SIZE: (u32, u32) = (2048, 1536);
    assert_eq!(
        working_size(SIZE.0, SIZE.1),
        (1024, 768),
        "the image is scaled"
    );
    let seen: Rc<RefCell<Vec<Vec<Click>>>> = Rc::default();
    let sizes: Rc<RefCell<Vec<Vec<u64>>>> = Rc::default();
    let masked = |clicks: &[(u8, [f64; 2], bool)]| {
        let (seen, sizes) = (Rc::clone(&seen), Rc::clone(&sizes));
        let world = World::new();
        world.workshop.replace(Rc::new(move |edge| {
            let mut workshop = workshop(Some(BOUNDS), edge);
            let segmenter = Rc::new(Discs {
                seen: Rc::clone(&seen),
                sizes: Rc::clone(&sizes),
            });
            workshop.stages.ingestion = Rc::new(Ingestion {
                settings: settings(),
                segmenter,
            });
            workshop
        }));
        let bench = Bench::start(&world);
        let files = vec![("large", plain(SIZE.0, SIZE.1)), ("small", plain(100, 80))];
        bench.submit(&Given {
            files,
            clicks: clicks.to_vec(),
            ..Given::default()
        });
        bench.view(StageKind::Ingestion);
        let StageOutput::Ingestion(output) = bench.output(StageKind::Ingestion) else {
            panic!("no ingestion");
        };
        let masks: Vec<Mask> = output.masks.iter().map(|mask| bench.read(*mask)).collect();
        assert_eq!(
            masks[0].coverage.shape,
            [1536, 2048],
            "the mask has the size of the image"
        );
        masks
            .iter()
            .map(|mask| bench.bytes(mask.coverage.address))
            .collect::<Vec<_>>()
    };
    let clicks = [
        (0, [400.0, 300.0], true),
        (1, [50.0, 40.0], true),
        (0, [1601.0, 901.0], true),
        (0, [1621.0, 901.0], false),
    ];
    let masks = masked(&clicks);
    assert_eq!(sizes.borrow()[0], [768, 1024, 3]);
    let given = |index: usize| {
        seen.borrow()[index]
            .iter()
            .map(|click| (click.point.position, click.foreground))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        given(0),
        [
            ([200.0, 150.0], true),
            ([800.5, 450.5], true),
            ([810.5, 450.5], false)
        ]
    );
    assert_eq!(
        given(1),
        [([50.0, 40.0], true)],
        "an image that is not scaled"
    );
    let at = |mask: &[u8], x: usize, y: usize| mask[y * 2048 + x];
    assert_eq!(
        [
            at(&masks[0], 400, 300),
            at(&masks[0], 1570, 901),
            at(&masks[0], 1630, 901),
            at(&masks[0], 1000, 700)
        ],
        [255, 255, 0, 0]
    );

    let without = masked(&[]);
    assert_eq!([given(2).len(), given(3).len()], [0, 0]);
    assert!(without[0].iter().all(|value| *value == 0));

    let mut changed = clicks;
    changed[0].1 = [500.0, 300.0];
    let moved = masked(&changed);
    assert_ne!(moved[0], masks[0]);
    assert_eq!(moved[1], masks[1]);
    changed[0].2 = false;
    assert_ne!(masked(&changed)[0], moved[0], "the kind of a click counts");
}

// ---- Components

/// Gives a fixed scale.
struct FixedSolver(ContractVersion);

impl Component for FixedSolver {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "fixed".to_owned(),
            contract: self.0,
        }
    }
}

impl CalibrationSolver for FixedSolver {
    fn solve<'a>(
        &'a self,
        context: &'a dyn StageContext,
        signals: &'a [ArtefactRef<CalibrationSignal>],
        _: &'a CalibrationEvidence,
    ) -> ComponentFuture<'a, ArtefactRef<CalibrationResult>> {
        Box::pin(async move {
            let result = CalibrationResult::Calibrated {
                millimetres_per_unit: 12.5,
                signals: signals.to_vec(),
                verdicts: Vec::new(),
            };
            write_artefact(context, &result).await
        })
    }
}

struct OldDiscs(Discs);

impl Component for OldDiscs {
    fn info(&self) -> ComponentInfo {
        let own = contract_version(ComponentKind::Segmenter);
        ComponentInfo {
            id: "old".to_owned(),
            contract: ContractVersion::new(own.major + 1, 0),
        }
    }
}

impl Segmenter for OldDiscs {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        self.0.segment(context, image, clicks)
    }
}

fn default_solver() -> DefaultSolver {
    DefaultSolver {
        settings: settings(),
        conditions: conditions(),
        sensors: QualifiedSensors::default(),
    }
}

#[test]
fn swap_components() {
    let discs = || Discs {
        seen: Rc::default(),
        sizes: Rc::default(),
    };
    let catalogue = move || {
        let mut catalogue = Catalogue::default();
        catalogue.segmenter(Rc::new(WholeImage)).unwrap();
        catalogue.segmenter(Rc::new(discs())).unwrap();
        catalogue
            .calibration_solver(Rc::new(default_solver()))
            .unwrap();
        catalogue
            .calibration_solver(Rc::new(FixedSolver(contract_version(
                ComponentKind::CalibrationSolver,
            ))))
            .unwrap();
        catalogue
    };
    let run = |selection: Selection| {
        let world = World::new();
        world.workshop.replace(Rc::new(move |edge| {
            let chosen = catalogue().choices(&selection);
            let mut workshop = workshop(Some(BOUNDS), edge);
            workshop.stages.ingestion = Rc::new(Ingestion {
                settings: settings(),
                segmenter: chosen.segmenter.unwrap(),
            });
            workshop.stages.calibration = Rc::new(Calibration {
                settings: settings(),
                conditions: conditions(),
                solver: chosen.calibration_solver.unwrap(),
            });
            workshop
        }));
        let bench = Bench::start(&world);
        let signals = vec![target_signal(0, 1, 40.0, seen_square(20.0, 40.0, [0.0; 2]))];
        bench.submit(&Given {
            files: vec![("lens-only.jpg", file("lens-only.jpg"))],
            signals,
            ..Given::default()
        });
        assert_eq!(bench.run(), JobState::Completed);
        let StageOutput::Ingestion(output) = bench.output(StageKind::Ingestion) else {
            panic!("no ingestion");
        };
        let mask = bench.read(output.masks[0]);
        let CalibrationResult::Calibrated {
            millimetres_per_unit,
            ..
        } = bench.calibration()
        else {
            panic!("no scale");
        };
        (bench.bytes(mask.coverage.address)[0], millimetres_per_unit)
    };
    assert_eq!(run(Selection::new()), (255, 1.0), "the defaults");
    let segmenter = || (ComponentKind::Segmenter, "discs".to_owned());
    let solver = || (ComponentKind::CalibrationSolver, "fixed".to_owned());
    assert_eq!(
        run(Selection::from([segmenter()])),
        (0, 1.0),
        "another segmenter"
    );
    assert_eq!(
        run(Selection::from([solver()])),
        (255, 12.5),
        "another solver"
    );
    assert_eq!(
        run(Selection::from([segmenter(), solver()])),
        (0, 12.5),
        "both"
    );

    let mut other = catalogue();
    let major = ContractVersion::new(
        contract_version(ComponentKind::CalibrationSolver).major + 1,
        0,
    );
    assert!(matches!(
        other.calibration_solver(Rc::new(FixedSolver(major))),
        Err(ComponentError::Version(_))
    ));
    assert!(matches!(
        other.segmenter(Rc::new(OldDiscs(discs()))),
        Err(ComponentError::Version(_))
    ));

    // No crate that a replacement leaves alone builds on the crate of the default. A test may, as those of the whole pipeline do.
    for neighbour in [
        "core-contracts",
        "artefact-store",
        "orchestrator",
        "stage-runtime",
        "store-native",
        "store-web",
    ] {
        let own = text(&format!("crates/{neighbour}/Cargo.toml"));
        let built = own.split("[dev-dependencies]").next().unwrap();
        assert!(!built.contains("ingestion-calibration"), "{neighbour}");
    }
}

#[test]
fn work_units() {
    let bench = ingested(&["valid.png", "corrupt.png", "unreadable.jpg", "valid.jpg"]);
    // Each image is decoded or refused, and each accepted one is segmented.
    assert_eq!(bench.job.job().work_units(), 4 + 2);
    for count in [0, 1, 4] {
        let bench = Bench::start(&photos_world());
        let files = vec![
            ("a", file("lens-only.jpg")),
            ("b", told(&file("lens-only.jpg"), "salt:b")),
        ];
        bench.submit(&Given {
            files,
            signals: two_targets(0.0)[..count].to_vec(),
            ..Given::default()
        });
        bench.view(StageKind::Calibration);
        assert_eq!(
            bench.job.job().work_units(),
            count as u64,
            "one for each signal"
        );
    }
}

// ---- Scale

/// A box that is turned, so that its own sides lie along no axis of the frame.
fn turned_box(sides: [f64; 3]) -> (Shape, [[f64; 3]; 3]) {
    let matrix = rotation([0.4, 0.5, 0.6]);
    let shape = reference(1.0);
    let extent = |axis: usize| {
        let mut along = [0.0; 3];
        along[axis] = 1.0;
        shape.extent(along).unwrap()
    };
    let scale = [0, 1, 2].map(|axis| sides[axis] / extent(axis));
    let vertices = shape
        .vertices
        .iter()
        .map(|vertex| turn(&matrix, [0, 1, 2].map(|axis| vertex[axis] * scale[axis])));
    let axes = [0, 1, 2].map(|axis: usize| [matrix[0][axis], matrix[1][axis], matrix[2][axis]]);
    (
        Shape {
            vertices: vertices.collect(),
            triangles: shape.triangles,
        },
        axes,
    )
}

/// A picked measurement from the middle outwards along `direction`, seen squarely and large.
fn picked(direction: [f64; 3], units: f64) -> MeasurementEndpoints {
    let points = [-0.5, 0.5].map(|end| direction.map(|value| value * units * end));
    // The rows of a rotation whose third one is at right angles to the line.
    let x = direction;
    let helper = if x[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let z =
        ingestion_calibration::geometry::unit(ingestion_calibration::geometry::cross(x, helper))
            .unwrap();
    let y = ingestion_calibration::geometry::cross(z, x);
    let away = 5.0 * units.abs().max(1e-3);
    MeasurementEndpoints::Object {
        points,
        view: PickView {
            rotation: [x, y, z],
            translation: [0.0, 0.0, away],
            focal_length_px: 5000.0,
        },
    }
}

struct Judge {
    settings: Settings,
    conditions: AcceptedConditions,
    sensors: QualifiedSensors,
}

impl Judge {
    fn new() -> Self {
        Self {
            settings: settings(),
            conditions: conditions(),
            sensors: QualifiedSensors::default(),
        }
    }

    fn rules(&self) -> Rules<'_> {
        Rules {
            settings: &self.settings,
            conditions: &self.conditions,
            sensors: &self.sensors,
        }
    }
}

fn reason(decision: &SignalDecision) -> &str {
    match decision {
        SignalDecision::Refused { reason } => reason,
        other => panic!("not refused: {other:?}"),
    }
}

fn factor(decision: &SignalDecision) -> f64 {
    match decision {
        SignalDecision::Accepted {
            millimetres_per_unit,
        } => *millimetres_per_unit,
        other => panic!("not accepted: {other:?}"),
    }
}

/// The first accepted fixture of a type.
fn accepted_fixture(manifest: &Manifest, signal: JudgedType) -> &Fixture {
    manifest
        .fixtures
        .iter()
        .find(|fixture| fixture.signal == signal && fixture.origin == Origin::Rendered)
        .unwrap()
}

fn judge(fixture: &Fixture, conditions: &AcceptedConditions) -> Judged {
    let settings = settings();
    let sensors = sensors(fixture, 300.0, 3000.0);
    let rules = Rules {
        settings: &settings,
        conditions,
        sensors: &sensors,
    };
    fixture
        .judge(
            rules,
            &load(&calibration(), fixture).unwrap(),
            limit("mark_error_max", "pixels"),
        )
        .unwrap()
}

#[test]
fn scale_sources() {
    // Full metadata, a monocular depth, a pose, and a target without a size set no scale.
    let bench = Bench::start(&photos_world());
    let files = vec![("both-metadata.jpg", file("both-metadata.jpg"))];
    bench.submit(&Given {
        files: files.clone(),
        ..Given::default()
    });
    bench.view(StageKind::Calibration);
    assert_eq!(
        bench.calibration(),
        CalibrationResult::Uncalibrated,
        "metric metadata"
    );
    let bench = Bench::start(&photos_world());
    let unsized_target = target_signal(0, 1, 0.0, seen_square(20.0, 40.0, [0.0; 2]));
    bench.submit(&Given {
        files,
        signals: vec![unsized_target],
        ..Given::default()
    });
    bench.view(StageKind::Calibration);
    assert_eq!(
        bench.calibration().status(),
        CalibrationStatus::Uncalibrated,
        "a target known in pixels alone"
    );

    let manifest = manifest();
    let depth_fixture = accepted_fixture(&manifest, JudgedType::DepthPrior);
    let (mut view, camera) = depth_fixture.depth_view();
    let object = reference(depth_fixture.object_size_mm);
    view.prior.pose = Some(core_contracts::schema::CameraPose {
        image: view.prior.image,
        rotation: camera.rotation,
        translation: camera.translation,
        focal_length_px: camera.focal,
        principal_point: camera.centre,
        reprojection_error_px: None,
    });
    let own = sensors(depth_fixture, 300.0, 3000.0);
    factor(&depth(
        &settings(),
        &own,
        &view,
        Some(&camera),
        Some(&object),
    ));
    for model in ["", "monocular-depth-network"] {
        view.prior.sensor_model = model.to_owned();
        reason(&depth(
            &settings(),
            &own,
            &view,
            Some(&camera),
            Some(&object),
        ));
    }
    // Poses that a sensor gives leave every measurement-free job without a signal.
    assert_eq!(settle(Vec::new(), 0.02), CalibrationResult::Uncalibrated);

    // Each listed signal does.
    for signal in [
        JudgedType::MarkedMeasurement,
        JudgedType::PickedMeasurement,
        JudgedType::PrintedTarget,
        JudgedType::DepthPrior,
    ] {
        factor(&judge(accepted_fixture(&manifest, signal), &conditions()).decision);
    }
}

#[test]
fn invalid_signals() {
    let judge = Judge::new();
    let (object, axes) = turned_box([10.0, 6.0, 4.0]);
    let scene = Scene {
        object: Some(object.clone()),
        ..Scene::default()
    };
    let measured = |millimetres: f64, endpoints: &MeasurementEndpoints| {
        measurement(judge.rules(), &scene, millimetres, endpoints)
    };
    let whole = picked(axes[0], 10.0);
    assert_eq!(factor(&measured(50.0, &whole)), 5.0);
    let mut seen = BTreeSet::new();
    let mut refused = |name: &str, decision: &SignalDecision, part: &str| {
        let own = reason(decision).to_owned();
        assert!(own.contains(part), "{name}: {own}");
        seen.insert(own);
    };
    refused("not a number", &measured(f64::NAN, &whole), "no number");
    refused("infinite", &measured(f64::INFINITY, &whole), "no number");
    refused("zero", &measured(0.0, &whole), "not above zero");
    refused("negative", &measured(-3.0, &whole), "not above zero");
    refused(
        "one point",
        &measured(50.0, &picked(axes[0], 0.0)),
        "same point",
    );
    // Both endpoints marked at one place in each of two photos.
    let cameras = [20.0, 60.0].map(|degrees| looking(degrees, 45.0, FOCAL, [SIDE / 2.0; 2]));
    let marks = [0, 1].map(|index| ImagePoint {
        image: image(index),
        position: cameras[usize::from(index)].project([1.0, 2.0, 0.0]),
    });
    let posed = Scene {
        cameras: [0, 1]
            .map(|index| (image(index), cameras[usize::from(index)]))
            .into(),
        ..scene.clone()
    };
    let ends = MeasurementEndpoints::PosedViews([marks.clone(), marks]);
    refused(
        "one marked point",
        &measurement(judge.rules(), &posed, 50.0, &ends),
        "same point: mark two",
    );
    // Each axis of the box, which are no axes of the frame, on both sides of the least span.
    let least = limit("measurement_span_min", "ratio");
    for (axis, side) in axes.into_iter().zip([10.0, 6.0, 4.0]) {
        refused(
            "a short span",
            &measured(50.0, &picked(axis, side * (least - 0.01))),
            "spans",
        );
        factor(&measured(50.0, &picked(axis, side * (least + 0.01))));
    }
    // Longer than the whole third side, but far from the whole of the box in its own direction.
    let oblique = ingestion_calibration::geometry::unit(
        [0, 1, 2].map(|index| axes[0][index] + axes[1][index]),
    )
    .unwrap();
    let extent = object.extent(oblique).unwrap();
    refused(
        "an oblique one",
        &measured(50.0, &picked(oblique, 0.7 * extent)),
        "spans",
    );
    assert!(0.7 * extent > 4.0 / least);
    // A threshold at another value.
    let mut strict = Judge::new();
    strict.settings.measurement_span_min = 0.95;
    reason(&measurement(
        strict.rules(),
        &scene,
        50.0,
        &picked(axes[0], 9.0),
    ));
    factor(&measured(50.0, &picked(axes[0], 9.0)));

    // Every diameter of a cylinder is a whole span.
    let ring = |z: f64| {
        (0..360).map(move |degree| {
            [
                f64::from(degree).to_radians().cos(),
                f64::from(degree).to_radians().sin(),
                z,
            ]
        })
    };
    let cylinder = Shape {
        vertices: ring(-0.5).chain(ring(0.5)).collect(),
        triangles: Vec::new(),
    };
    let round = Scene {
        object: Some(cylinder),
        ..Scene::default()
    };
    for degree in (0..180).step_by(15) {
        let direction = [
            f64::from(degree).to_radians().cos(),
            f64::from(degree).to_radians().sin(),
            0.0,
        ];
        assert!(
            (factor(&measurement(
                judge.rules(),
                &round,
                30.0,
                &picked(direction, 2.0)
            )) - 15.0)
                .abs()
                < 1e-9
        );
    }

    // Targets.
    let corners = seen_square(20.0, 40.0, [0.0; 2]);
    let shown = |side: f64, corners: Corners| {
        target(
            judge.rules(),
            &scene,
            "tag36h11",
            side,
            &[TargetView {
                image: image(0),
                corners,
                contrast: 0.8,
            }],
        )
    };
    refused("no size", &shown(0.0, corners), "no declared size");
    refused(
        "a size that is no number",
        &shown(f64::NAN, corners),
        "size of the target",
    );
    refused(
        "a negative size",
        &shown(-40.0, corners),
        "size of the target",
    );
    refused(
        "corners on a line",
        &shown(40.0, [[0.0, 0.0], [100.0, 0.0], [200.0, 0.0], [300.0, 0.0]]),
        "no square",
    );
    refused(
        "one corner twice",
        &shown(40.0, [corners[0], corners[0], corners[2], corners[3]]),
        "no square",
    );

    // Depth.
    let manifest = manifest();
    let fixture = accepted_fixture(&manifest, JudgedType::DepthPrior);
    let own = sensors(fixture, 300.0, 3000.0);
    let object = reference(fixture.object_size_mm);
    let judged = |view: &ingestion_calibration::priors::DepthView, camera: &Camera| {
        depth(&judge.settings, &own, view, Some(camera), Some(&object))
    };
    let (view, camera) = fixture.depth_view();
    let mut nameless = view.clone();
    nameless.prior.sensor_model.clear();
    refused(
        "no sensor model",
        &judged(&nameless, &camera),
        "names no sensor model",
    );
    for focal in [0.0, f64::NAN] {
        let mut blind = view.clone();
        blind.prior.focal_length_px = focal;
        refused(
            "no focal length",
            &judged(&blind, &camera),
            "no focal length",
        );
    }
    for value in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let mut empty = view.clone();
        empty.readings.fill(value);
        refused(
            "no reading",
            &judged(&empty, &camera),
            "no reading on the object",
        );
    }
    // Some unmeasured readings do no harm, and readings along the mask's edge alone do not count.
    let mut partly = view.clone();
    for (index, reading) in partly.readings.iter_mut().enumerate() {
        match index % 5 {
            0 => *reading = 0.0,
            1 => *reading = f32::NAN,
            _ => {}
        }
    }
    let near = factor(&judged(&partly, &camera)) / factor(&judged(&view, &camera));
    assert!((near - 1.0).abs() < 1e-3);
    let mut edge = view.clone();
    let (width, mask) = (edge.mask.width, edge.mask.inside.clone());
    for (index, reading) in edge.readings.iter_mut().enumerate() {
        let inner = [-1, 0, 1].iter().all(|row: &isize| {
            [-1, 0, 1].iter().all(|column: &isize| {
                let other = index as isize + row * width as isize + column;
                usize::try_from(other)
                    .ok()
                    .and_then(|other| mask.get(other))
                    .copied()
                    .unwrap_or(false)
            })
        });
        if inner {
            *reading = 0.0;
        }
    }
    assert!(
        edge.readings
            .iter()
            .zip(&mask)
            .any(|(reading, inside)| *inside && *reading > 0.0)
    );
    refused(
        "the edge alone",
        &judged(&edge, &camera),
        "away from its edge",
    );
    // Each kind has a diagnostic of its own: ten kinds, of which three name the length of a target.
    assert!(seen.len() >= 10, "{seen:#?}");

    // Before there is an object, the measurement is provisional and nothing can be exported.
    let early = measurement(judge.rules(), &Scene::default(), 50.0, &whole);
    assert_eq!(
        early,
        SignalDecision::Provisional {
            millimetres_per_unit: Some(5.0)
        }
    );
    let bench = Bench::start(&photos_world());
    let signal = CalibrationSignal {
        reading: SignalReading::Measurement {
            millimetres: 50.0,
            endpoints: whole,
        },
    };
    bench.submit(&Given {
        files: vec![("valid.png", file("valid.png"))],
        signals: vec![signal],
        ..Given::default()
    });
    bench.run();
    assert!(!bench.exports(ExportFormat::ThreeMf) && !bench.exports(ExportFormat::Step));
}

fn verdict(number: u8, decision: SignalDecision) -> SignalVerdict {
    SignalVerdict {
        signal: ArtefactRef::new(image(number)),
        decision,
    }
}

#[test]
fn conflicting_signals() {
    let most = limit("scale_conflict_max", "ratio");
    let error = limit("scale_error_max", "ratio");
    // The disagreement at which the share of the mean is the threshold.
    let edge = most / (1.0 - most / 2.0);
    // Two signals within the bar on either side never block each other.
    assert!(!disagree(1.0 - 0.999 * error, 1.0 + 0.999 * error, most));

    let judge = Judge::new();
    let (object, axes) = turned_box([10.0, 6.0, 4.0]);
    let manifest = manifest();
    let depth_fixture = accepted_fixture(&manifest, JudgedType::DepthPrior);
    let target_fixture = accepted_fixture(&manifest, JudgedType::PrintedTarget);
    for before in [true, false] {
        let scene = Scene {
            object: (!before).then(|| object.clone()),
            ..Scene::default()
        };
        let measured = |scale: f64, axis: usize| {
            let units = [10.0, 6.0, 4.0][axis];
            measurement(
                judge.rules(),
                &scene,
                5.0 * scale * units,
                &picked(axes[axis], units),
            )
        };
        // Decisions of the other types, moved to the same scale.
        let other = |fixture: &Fixture, scale: f64| {
            // The fixture's own scale stands for five millimetres to a unit.
            let own = factor(&judge_scale(fixture));
            SignalDecision::Accepted {
                millimetres_per_unit: own * (5.0 / own) * scale,
            }
        };
        for (off, conflicting) in [
            (edge * 1.02, true),
            (edge * 0.98, false),
            (-edge * 1.02, true),
            (-edge * 0.95, false),
        ] {
            let pairs = [
                ("two measurements", measured(1.0, 0), measured(1.0 + off, 1)),
                (
                    "a measurement and a target",
                    measured(1.0, 0),
                    other(target_fixture, 1.0 + off),
                ),
                (
                    "a target and a depth prior",
                    other(target_fixture, 1.0),
                    other(depth_fixture, 1.0 + off),
                ),
                (
                    "a measurement and a depth prior",
                    measured(1.0, 2),
                    other(depth_fixture, 1.0 + off),
                ),
            ];
            for (name, a, b) in pairs {
                let result = settle(vec![verdict(0, a), verdict(1, b)], most);
                assert_eq!(
                    matches!(result, CalibrationResult::Conflicting { .. }),
                    conflicting,
                    "{name}, {off}, before an object: {before}"
                );
                assert!(!(conflicting && result.is_settled()), "{name}");
            }
        }
        // Another threshold decides otherwise.
        let pair = || {
            vec![
                verdict(0, measured(1.0, 0)),
                verdict(1, measured(1.0 + edge * 1.02, 1)),
            ]
        };
        assert!(!matches!(
            settle(pair(), 2.0 * most),
            CalibrationResult::Conflicting { .. }
        ));
    }
    // One pair among three, whichever it is.
    let accepted = |millimetres_per_unit: f64| SignalDecision::Accepted {
        millimetres_per_unit,
    };
    for (values, pair) in [
        ([1.0, 1.021, 1.01], [0, 1]),
        ([1.0, 1.01, 1.021], [0, 2]),
        ([1.01, 1.0, 1.021], [1, 2]),
    ] {
        let verdicts = values
            .iter()
            .enumerate()
            .map(|(index, value)| verdict(index as u8, accepted(*value)));
        let CalibrationResult::Conflicting { pairs, .. } = settle(verdicts.collect(), most) else {
            panic!("{values:?} agree");
        };
        assert_eq!(pairs, [pair], "{values:?}");
    }

    // Whole jobs whose measurements are judged on the object, which allows, refuses, or blocks each export.
    let whole = picked(axes[0], 10.0);
    let (result, exported) = measured_job(&object, &[(50.0, whole.clone())]);
    assert!(
        matches!(&result, CalibrationResult::Calibrated { millimetres_per_unit, .. } if (millimetres_per_unit - 5.0).abs() < 1e-9),
        "{result:?}"
    );
    assert!(exported);
    let (result, exported) = measured_job(&object, &[(40.0, picked(axes[0], 7.0))]);
    assert!(
        matches!(result, CalibrationResult::Unsettled { .. }),
        "a short span: {result:?}"
    );
    assert!(!exported);
    for (off, conflicting) in [(edge * 1.02, true), (edge * 0.98, false)] {
        let second = (30.0 * (1.0 + off), picked(axes[1], 6.0));
        let (result, exported) = measured_job(&object, &[(50.0, whole.clone()), second]);
        assert_eq!(
            matches!(result, CalibrationResult::Conflicting { .. }),
            conflicting,
            "{result:?}"
        );
        assert_eq!(exported, !conflicting);
    }

    // A whole job before that: the conflict blocks each export until the user takes one signal back.
    let files = || {
        vec![
            ("a", file("lens-only.jpg")),
            ("b", told(&file("lens-only.jpg"), "salt:b")),
        ]
    };
    for (off, conflicting) in [(edge * 1.02, true), (edge * 0.98, false)] {
        let bench = Bench::start(&photos_world());
        bench.submit(&Given {
            files: files(),
            signals: two_targets(off),
            ..Given::default()
        });
        bench.run();
        assert_eq!(
            matches!(bench.calibration(), CalibrationResult::Conflicting { .. }),
            conflicting,
            "{:?}",
            bench.calibration()
        );
        assert_eq!(bench.calibration().status(), CalibrationStatus::Calibrated);
        for format in ExportFormat::ALL {
            assert_eq!(bench.exports(*format), !conflicting, "{format}");
        }
        if conflicting {
            let kept = two_targets(off).into_iter().step_by(2).collect();
            bench.submit(&Given {
                files: files(),
                signals: kept,
                ..Given::default()
            });
            assert_eq!(
                bench.run(),
                JobState::Completed,
                "after the conflict is resolved"
            );
        }
    }
}

/// Judges the signals as a job does once its object is reconstructed, with the object in the store.
struct OnObject {
    object: Shape,
    solver: DefaultSolver,
}

impl CalibrationStage for OnObject {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, _: &CalibrationInput, _: &Configuration) -> StageDeclaration {
        StageDeclaration {
            peak: PeakEstimate {
                bytes: 1 << 20,
                derivation: "a small object".to_owned(),
            },
            work: 1,
            progress: Progress::WorkUnits { expected: 1 },
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a CalibrationInput,
    ) -> LocalFuture<'a, Result<CalibrationOutput, StageError>> {
        Box::pin(async move {
            let numbers = self.object.vertices.iter().flatten();
            let positions: Vec<u8> = numbers.flat_map(|value| value.to_le_bytes()).collect();
            let indices = self.object.triangles.iter().flatten();
            let triangles: Vec<u8> = indices.flat_map(|value| value.to_le_bytes()).collect();
            let mut arrays = Vec::new();
            for (bytes, element, count) in [
                (positions, ElementType::F64, self.object.vertices.len()),
                (triangles, ElementType::U32, self.object.triangles.len()),
            ] {
                let mut writer = context.create().await?;
                writer.append(&bytes).await?;
                let address = writer.finish().await?;
                let shape = vec![count as u64, 3];
                arrays.push(ArrayRef {
                    address,
                    element,
                    shape,
                });
            }
            let mesh = Mesh {
                triangles: arrays.remove(1),
                positions: arrays.remove(0),
            };
            let evidence = CalibrationEvidence {
                images: input.images.clone(),
                masks: input.masks.clone(),
                poses: None,
                object: Some(write_artefact(context, &mesh).await?),
            };
            let calibration = self
                .solver
                .solve(context, &input.signals, &evidence)
                .await?;
            Ok(CalibrationOutput {
                poses: None,
                calibration,
            })
        })
    }
}

/// Runs a job with these measurements, judged on the object, and returns the calibration and whether every export is made.
fn measured_job(
    object: &Shape,
    measurements: &[(f64, MeasurementEndpoints)],
) -> (CalibrationResult, bool) {
    let world = World::new();
    let object = object.clone();
    world.workshop.replace(Rc::new(move |edge| {
        let mut workshop = workshop(Some(BOUNDS), edge);
        workshop.stages.calibration = Rc::new(OnObject {
            object: object.clone(),
            solver: default_solver(),
        });
        workshop
    }));
    let bench = Bench::start(&world);
    let signals = measurements
        .iter()
        .map(|(millimetres, endpoints)| CalibrationSignal {
            reading: SignalReading::Measurement {
                millimetres: *millimetres,
                endpoints: endpoints.clone(),
            },
        });
    bench.submit(&Given {
        files: vec![("valid.png", file("valid.png"))],
        signals: signals.collect(),
        ..Given::default()
    });
    bench.run();
    let made: Vec<_> = ExportFormat::ALL
        .iter()
        .map(|format| bench.exports(*format))
        .collect();
    assert!(made.iter().all(|own| *own == made[0]), "{made:?}");
    (bench.calibration(), made[0])
}

fn judge_scale(fixture: &Fixture) -> SignalDecision {
    judge(fixture, &conditions()).decision
}

#[test]
fn job_calibration_status() {
    // No metadata but a signal: the target itself gives the focal length.
    let shot = filling(45.0);
    let photo = photograph(&[Sheet::flat(Family::Tag36h11, 7, 40.0)], &shot);
    let found = detect(&photo).remove(0);
    let reading = ingestion_calibration::targets::reading(image(0), &found, 40.0);
    let mut grey = Vec::new();
    let mut encoder = png::Encoder::new(&mut grey, photo.width() as u32, photo.height() as u32);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(photo.pixels()).unwrap();
    writer.finish().unwrap();
    let bench = Bench::start(&photos_world());
    bench.submit(&Given {
        files: vec![("photo.png", grey)],
        signals: vec![CalibrationSignal { reading }],
        ..Given::default()
    });
    assert_eq!(
        bench.run(),
        JobState::Completed,
        "{:?} {:?}",
        bench.calibration(),
        bench.job.last_failure()
    );
    assert!(
        bench.lines("accepted photo.png")[0].ends_with(" uncalibrated"),
        "the image has no metadata"
    );
    assert_eq!(bench.calibration().status(), CalibrationStatus::Calibrated);

    // Every kind of metadata but no signal, and one that is refused.
    let refused = target_signal(0, 1, -1.0, seen_square(20.0, 40.0, [0.0; 2]));
    for signals in [Vec::new(), vec![refused]] {
        let bench = Bench::start(&photos_world());
        bench.submit(&Given {
            files: vec![("both-metadata.jpg", file("both-metadata.jpg"))],
            signals,
            ..Given::default()
        });
        bench.run();
        assert!(bench.lines("accepted both-metadata.jpg")[0].ends_with(" calibrated"));
        assert_eq!(
            bench.calibration().status(),
            CalibrationStatus::Uncalibrated
        );
    }
}

#[test]
fn uncalibrated_blocks_export() {
    let signal = || vec![target_signal(0, 1, 40.0, seen_square(20.0, 40.0, [0.0; 2]))];
    // The first job's metadata gives no distance, and the second one's gives everything.
    for (name, signals, allowed) in [
        ("lens-only.jpg", signal(), true),
        ("both-metadata.jpg", Vec::new(), false),
    ] {
        for format in ExportFormat::ALL {
            let bench = Bench::start(&photos_world());
            bench.submit(&Given {
                files: vec![(name, file(name))],
                signals: signals.clone(),
                format: Some(*format),
                ..Given::default()
            });
            bench.run();
            assert_eq!(bench.exports(*format), allowed, "{name} as {format}");
            let offers = format!(
                "{:?}",
                bench
                    .host
                    .drive(bench.orchestrator.offers(&bench.job))
                    .unwrap()
                    .unwrap()
            );
            assert_eq!(offers.contains("PrintableExport"), allowed, "{offers}");
        }
    }
}

// ---- Accuracy

fn everything() -> AcceptedConditions {
    AcceptedConditions { ranges: Vec::new() }
}

#[test]
fn signal_accuracy() {
    let bar = limit("scale_error_max", "ratio");
    let accepted = AcceptedConditions::parse(&text("configs/calibration_conditions.json")).unwrap();
    let manifest = manifest();
    // Each type and family with its object sizes, the conditions that it accepts, and whether a photograph is among them.
    let mut covered: BTreeMap<(JudgedType, Option<String>), Vec<&Fixture>> = BTreeMap::new();
    for fixture in &manifest.fixtures {
        let judged = judge(fixture, &accepted);
        match judged.error {
            Some(error) => {
                assert!(error < bar, "{}: {error}", fixture.name);
                covered
                    .entry((fixture.signal, fixture.family.clone()))
                    .or_default()
                    .push(fixture);
            }
            None => {
                // It is refused in its condition, with guidance, and misses the bar without the check.
                let reason = reason(&judged.decision);
                assert!(
                    reason.contains("measure") || reason.contains("measurement"),
                    "{}: {reason}",
                    fixture.name
                );
                if fixture.signal != JudgedType::DepthPrior {
                    let error = judge(fixture, &everything()).error.unwrap();
                    assert!(
                        error >= bar,
                        "{} is refused with an error of {error}: {reason}",
                        fixture.name
                    );
                }
            }
        }
    }
    assert_eq!(covered.len(), 5, "{:?}", covered.keys());
    for ((signal, family), fixtures) in &covered {
        assert_eq!(
            *signal == JudgedType::PrintedTarget,
            fixtures
                .iter()
                .any(|fixture| fixture.origin == Origin::Photograph),
            "{signal:?} {family:?}"
        );
        let rendered: Vec<_> = fixtures
            .iter()
            .filter(|fixture| fixture.origin == Origin::Rendered)
            .collect();
        let sizes: BTreeSet<_> = rendered
            .iter()
            .map(|fixture| fixture.object_size_mm.to_bits())
            .collect();
        assert!(sizes.len() >= 3);
        if *signal == JudgedType::DepthPrior {
            let ranges: BTreeSet<_> = rendered
                .iter()
                .map(|fixture| fixture.range_mm.unwrap().to_bits())
                .collect();
            assert!(
                ranges.len() >= 3,
                "both ends of the record and one range between them"
            );
            for fixture in rendered {
                let error = fixture.depth_error.unwrap();
                assert!((error / bar - 0.9).abs() < 1e-9, "{}", fixture.name);
            }
            continue;
        }
        // Every combination of the limits, and one condition inside all of them, at every size.
        let own: Vec<_> = accepted
            .ranges
            .iter()
            .filter(|range| range.signal == *signal)
            .collect();
        let mut combinations = vec![BTreeMap::new()];
        for range in &own {
            let ends: Vec<_> = [&range.least, &range.greatest]
                .into_iter()
                .flatten()
                .map(|bound| bound.value)
                .collect();
            assert!(!ends.is_empty());
            combinations = combinations
                .iter()
                .flat_map(|begun| {
                    ends.iter().map(|end| {
                        let mut next: BTreeMap<Condition, f64> = begun.clone();
                        next.insert(range.condition, *end);
                        next
                    })
                })
                .collect();
        }
        for size in sizes {
            let of_size: Vec<_> = rendered
                .iter()
                .filter(|fixture| fixture.object_size_mm.to_bits() == size)
                .collect();
            for combination in &combinations {
                assert!(
                    of_size
                        .iter()
                        .any(|fixture| fixture.conditions == *combination),
                    "{signal:?} {family:?}: {combination:?}"
                );
            }
            let inside = of_size.iter().any(|fixture| {
                own.iter().all(|range| {
                    let value = fixture.conditions[&range.condition];
                    range.least.as_ref().is_none_or(|bound| value > bound.value)
                        && range
                            .greatest
                            .as_ref()
                            .is_none_or(|bound| value < bound.value)
                })
            });
            assert!(inside, "{signal:?} {family:?}: nothing inside the ranges");
        }
    }

    // What A-089 lets nobody refuse lies in the ranges.
    let floors = [
        (Condition::SpanPx, limit("capture_span_floor", "pixels")),
        (
            Condition::Contrast,
            limit("capture_contrast_floor", "ratio"),
        ),
    ];
    let angle = limit("capture_angle_floor", "degrees");
    for signal in [
        JudgedType::MarkedMeasurement,
        JudgedType::PickedMeasurement,
        JudgedType::PrintedTarget,
    ] {
        for value in floors.into_iter().chain([
            (Condition::SpanPx, 1e6),
            (Condition::Contrast, 1.0),
            (Condition::TiltDegrees, 0.0),
            (Condition::TiltDegrees, angle),
            (Condition::ViewAngleDegrees, angle),
            (Condition::ViewAngleDegrees, 90.0),
        ]) {
            assert_eq!(
                accepted.check(signal, &[Seen::exact(value.0, value.1)]),
                Ok(()),
                "{signal:?} {value:?}"
            );
        }
    }

    // The error in the depth fixtures decides: a tenth beyond the bar misses it, and its sensor is refused.
    let wrong: Vec<_> = manifest
        .fixtures
        .iter()
        .filter(|fixture| fixture.depth_error.is_some_and(|error| error > bar))
        .collect();
    assert!(!wrong.is_empty());
    for fixture in wrong {
        assert_eq!(judge(fixture, &accepted).error, None, "{}", fixture.name);
        let (view, camera) = fixture.depth_view();
        // A record that claims a better accuracy than the sensor has lets the error through.
        let mut claimed = fixture.accuracy(300.0, 3000.0);
        claimed.ranges[0].bound = 0.0;
        let decision = depth(
            &settings(),
            &QualifiedSensors::of(vec![claimed]),
            &view,
            Some(&camera),
            Some(&reference(fixture.object_size_mm)),
        );
        let error = factor(&decision) / calibration_testkit::fixtures::TRUE_SCALE - 1.0;
        assert!((error - 1.1 * bar).abs() < 1e-4, "{error}");
    }
}

#[test]
fn accepted_ranges() {
    let accepted = AcceptedConditions::parse(&text("configs/calibration_conditions.json")).unwrap();
    let tolerances: serde_json::Value =
        serde_json::from_str(&text("configs/parity_tolerances.json")).unwrap();
    let tolerance = tolerances["calibration_scale"]["values"]["relative_error_max"]["value"]
        .as_f64()
        .unwrap();
    let manifest = manifest();
    let mut bounds = 0;
    for range in &accepted.ranges {
        for bound in [&range.least, &range.greatest].into_iter().flatten() {
            bounds += 1;
            assert!(!bound.measured.is_empty(), "{range:?}");
            for measured in &bound.measured {
                let fixture = manifest
                    .fixtures
                    .iter()
                    .find(|fixture| fixture.name == measured.fixture)
                    .unwrap();
                assert_eq!(fixture.signal, range.signal);
                assert_eq!(
                    fixture.conditions[&range.condition], bound.value,
                    "{}",
                    fixture.name
                );
                let again = judge(fixture, &accepted).error.unwrap();
                assert!(
                    (again - measured.error).abs() <= tolerance,
                    "{}: {again} and not {}",
                    fixture.name,
                    measured.error
                );
            }
        }
    }
    assert!(bounds >= 9);
}

#[test]
fn fixture_manifest() {
    // The parser refuses an unknown or missing field, and the rest is checked here.
    let manifest = manifest();
    let bar = limit("scale_error_max", "ratio");
    let mut groups: BTreeMap<(JudgedType, Option<String>), Vec<&Fixture>> = BTreeMap::new();
    let mut names = BTreeSet::new();
    for fixture in &manifest.fixtures {
        assert!(names.insert(&fixture.name), "{} twice", fixture.name);
        assert!(
            fixture.object_size_mm > 0.0 && fixture.sample_count > 0,
            "{}",
            fixture.name
        );
        let own: Vec<_> = fixture.conditions.keys().copied().collect();
        let expected: &[Condition] = match (fixture.signal, fixture.origin) {
            (JudgedType::MarkedMeasurement, _) => &[Condition::SpanPx, Condition::ViewAngleDegrees],
            (JudgedType::PickedMeasurement, _) => &[Condition::SpanPx, Condition::TiltDegrees],
            (JudgedType::PrintedTarget, Origin::Rendered) => &[
                Condition::SpanPx,
                Condition::TiltDegrees,
                Condition::Contrast,
                Condition::ViewAngleDegrees,
            ],
            // One photograph has no second view.
            (JudgedType::PrintedTarget, Origin::Photograph) => &[
                Condition::SpanPx,
                Condition::TiltDegrees,
                Condition::Contrast,
            ],
            (JudgedType::DepthPrior, _) => &[],
        };
        assert_eq!(own, expected, "{}", fixture.name);
        let is_depth = fixture.signal == JudgedType::DepthPrior;
        assert_eq!(
            [fixture.range_mm.is_some(), fixture.depth_error.is_some()],
            [is_depth; 2],
            "{}",
            fixture.name
        );
        assert_eq!(
            fixture.family.is_some(),
            fixture.signal == JudgedType::PrintedTarget,
            "{}",
            fixture.name
        );
        groups
            .entry((fixture.signal, fixture.family.clone()))
            .or_default()
            .push(fixture);
    }
    assert_eq!(groups.len(), 5);
    for ((signal, family), fixtures) in &groups {
        let mut sizes: Vec<_> = fixtures
            .iter()
            .filter(|fixture| fixture.origin == Origin::Rendered)
            .map(|fixture| fixture.object_size_mm)
            .collect();
        sizes.sort_by(f64::total_cmp);
        sizes.dedup();
        assert!(
            sizes.len() >= 3 && sizes.windows(2).all(|pair| pair[1] >= 3.0 * pair[0]),
            "{signal:?} {family:?}: {sizes:?}"
        );
        let conditions: BTreeSet<_> = fixtures
            .iter()
            .map(|fixture| {
                format!(
                    "{:?} {:?} {:?}",
                    fixture.conditions, fixture.range_mm, fixture.depth_error
                )
            })
            .collect();
        assert!(conditions.len() >= 3, "{signal:?} {family:?}");
        let misses = fixtures.iter().any(|fixture| match fixture.signal {
            JudgedType::DepthPrior => fixture.depth_error.unwrap() >= bar,
            _ => judge(fixture, &everything())
                .error
                .is_none_or(|error| error >= bar),
        });
        assert!(misses, "{signal:?} {family:?} misses the bar nowhere");
        let photographed = fixtures
            .iter()
            .any(|fixture| fixture.origin == Origin::Photograph);
        assert_eq!(
            photographed,
            *signal == JudgedType::PrintedTarget,
            "{signal:?} {family:?}"
        );
    }
    // Every photograph is listed with its source, licence, and digest.
    let photos: serde_json::Value =
        serde_json::from_str(&text("tests/fixtures/PHOTOS.json")).unwrap();
    let listed: BTreeMap<_, _> = photos["photographs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|photo| (photo["file"].as_str().unwrap(), photo))
        .collect();
    for fixture in manifest
        .fixtures
        .iter()
        .filter(|fixture| fixture.origin == Origin::Photograph)
    {
        for name in &fixture.images {
            let photo = listed[format!("calibration/images/{name}").as_str()];
            assert!(
                ["source", "licence", "author", "title"]
                    .iter()
                    .all(|field| photo[field].as_str().is_some_and(|value| !value.is_empty())),
                "{name}"
            );
            let bytes = fs::read(calibration().join("images").join(name)).unwrap();
            assert_eq!(photo["sha256"], sha256(&bytes), "{name}");
            load_grey(&calibration().join("images").join(name)).unwrap();
        }
    }
}

// ---- Depth sensors

/// The digest of the build in the synthetic records.
fn build() -> ContentAddress {
    image(77)
}

fn digest(bytes: &[u8]) -> ContentAddress {
    ContentAddress::from_digest(pollster::block_on(Sha256.digest(bytes)).unwrap())
}

/// A synthetic record that qualifies the fixture's sensor.
fn record(fixture: &Fixture) -> serde_json::Value {
    serde_json::json!({
        "class": format!("depth-sensor {SENSOR}"),
        "build_digest": build(),
        "host": "a synthetic device",
        "date": "2026-01-01",
        "passing_checks": ["A-089"],
        "emulated": false,
        "sensor": fixture.accuracy(300.0, 3000.0),
    })
}

fn qualified_by(record: &serde_json::Value, approved: bool) -> QualifiedSensors {
    let matrix =
        SupportMatrix::parse(&serde_json::json!({ "records": [record] }).to_string()).unwrap();
    let listed = matrix
        .records
        .iter()
        .filter(|_| approved)
        .map(|record| digest(&record.canonical().unwrap()));
    matrix.qualified(&listed.collect(), build(), digest)
}

#[test]
fn depth_qualification() {
    let manifest = manifest();
    let fixture = accepted_fixture(&manifest, JudgedType::DepthPrior);
    let (view, camera) = fixture.depth_view();
    let object = reference(fixture.object_size_mm);
    let settings = settings();
    let judged = |record: &serde_json::Value,
                  approved: bool,
                  view: &ingestion_calibration::priors::DepthView| {
        depth(
            &settings,
            &qualified_by(record, approved),
            view,
            Some(&camera),
            Some(&object),
        )
    };
    let good = record(fixture);
    factor(&judged(&good, true, &view));

    // The background, which the fixture has at three times the object's range, is wider than the object and out of the record. Its readings also stand just inside the mask's edge, as those of a blurred sensor do.
    let mut bled = view.clone();
    let width = bled.mask.width;
    let wall = bled.readings[0];
    assert!(f64::from(wall) * 1000.0 > 2.5 * fixture.range_mm.unwrap() && !bled.mask.inside[0]);
    for (index, reading) in bled.readings.iter_mut().enumerate() {
        let edge = bled.mask.inside[index]
            && [index - 1, index + 1, index - width, index + width]
                .iter()
                .any(|other| !bled.mask.inside[*other]);
        if edge {
            *reading = 100.0;
        }
    }
    assert_eq!(judged(&good, true, &bled), judged(&good, true, &view));

    let changed = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut other = good.clone();
        change(&mut other);
        other
    };
    reason(&judged(
        &changed(&|record| record["sensor"]["sensor_model"] = "another".into()),
        true,
        &view,
    ));
    reason(&judged(&good, false, &view));
    reason(&judged(
        &changed(&|record| record["emulated"] = true.into()),
        true,
        &view,
    ));
    reason(&judged(
        &changed(&|record| record["build_digest"] = image(78).to_string().into()),
        true,
        &view,
    ));
    reason(&judged(
        &changed(&|record| record["passing_checks"] = serde_json::json!([])),
        true,
        &view,
    ));
    reason(&judged(
        &changed(&|record| record["passing_checks"] = serde_json::json!(["another"])),
        true,
        &view,
    ));
    reason(&judged(
        &changed(&|record| record["sensor"]["surfaces"] = serde_json::json!(["matt", "glossy"])),
        true,
        &view,
    ));
    reason(&judged(
        &changed(&|record| record["sensor"]["ranges"] = serde_json::json!([])),
        true,
        &view,
    ));
    // A record that changed after its approval.
    let approved =
        SupportMatrix::parse(&serde_json::json!({ "records": [good] }).to_string()).unwrap();
    let list = approved
        .records
        .iter()
        .map(|record| digest(&record.canonical().unwrap()))
        .collect();
    for later in [
        changed(&|record| record["sensor"]["ranges"][0]["bound"] = 0.0.into()),
        changed(&|record| record["note"] = "added".into()),
    ] {
        let matrix =
            SupportMatrix::parse(&serde_json::json!({ "records": [later] }).to_string()).unwrap();
        assert!(matrix.qualified(&list, build(), digest).is_empty());
    }

    // One reading that counts decides.
    let middle = view.readings.len() / 2 + width / 2;
    assert!(view.mask.inside[middle]);
    let mut stray = view.clone();
    stray.readings[middle] = 3.5;
    assert!(reason(&judged(&good, true, &stray)).contains("not known at 3500 mm"));
    // The bound against the limit for the object's size, on both sides and at the limit itself.
    let size = 1.0_f64.hypot(0.6) * fixture.object_size_mm;
    let bound =
        |value: f64| changed(&|record| record["sensor"]["ranges"][0]["bound"] = value.into());
    let allowed = settings.scale_error_max * size;
    factor(&judged(&bound(0.95 * allowed), true, &view));
    assert!(reason(&judged(&bound(1.1 * allowed), true, &view)).contains("not accurate enough"));
    // One reading in a second interval whose bound is too large.
    let two = changed(&|record| {
        let mut worse = record["sensor"]["ranges"][0].clone();
        record["sensor"]["ranges"][0]["to"] = 1000.0.into();
        worse["from"] = 1000.0.into();
        worse["bound"] = (1.1 * allowed).into();
        record["sensor"]["ranges"]
            .as_array_mut()
            .unwrap()
            .push(worse);
    });
    factor(&judged(&two, true, &view));
    let mut stray = view.clone();
    stray.readings[middle] = 1.5;
    assert!(reason(&judged(&two, true, &stray)).contains("not accurate enough"));
    // A bound that holds for smaller dimensions alone.
    let small =
        changed(&|record| record["sensor"]["ranges"][0]["dimension_max"] = (0.5 * size).into());
    assert!(reason(&judged(&small, true, &view)).contains("larger than any"));
    // Sound metadata without accuracy.
    let mut unknown = view.clone();
    unknown.prior.sensor_model = "well-described-sensor".to_owned();
    assert!(reason(&judged(&good, true, &unknown)).contains("not qualified"));
}

#[test]
fn support_matrix() {
    let matrix = SupportMatrix::parse(&text("configs/support_matrix.json")).unwrap();
    let sensors = matrix.qualified(&BTreeSet::new(), build(), digest);
    assert!(
        sensors.is_empty(),
        "a sensor is qualified without an approved record"
    );
    // Whatever the file holds, a sensor without a record that counts is not qualified.
    let manifest = manifest();
    let own = record(accepted_fixture(&manifest, JudgedType::DepthPrior));
    assert!(!qualified_by(&own, true).is_empty() && qualified_by(&own, false).is_empty());
    for record in &matrix.records {
        assert!(!record.class.is_empty() && !record.host.is_empty() && !record.date.is_empty());
    }
    assert!(SupportMatrix::parse("{}").is_err());
}

// ---- Focal length

/// A shot of a target of 40 mm, turned by `degrees`, that fills the frame with its white margin.
fn filling(degrees: f64) -> Shot {
    let sheet = Sheet::flat(Family::Tag36h11, 7, 60.0);
    let fits = |camera: &Camera| {
        let mut shown = sheet
            .corners()
            .into_iter()
            .flat_map(|corner| camera.project(corner));
        shown.all(|place| (0.0..=SIDE).contains(&place))
    };
    let mut cameras =
        (45..).map(|distance| looking(degrees, f64::from(distance), FOCAL, [SIDE / 2.0; 2]));
    Shot {
        camera: cameras.find(fits).unwrap(),
        width: SIDE as usize,
        height: SIDE as usize,
        tones: tones(0.8),
        distortion: 0.0,
        noise: 2.0,
        seed: 9,
    }
}

/// The side of the photographs of a target, and the focal length, in pixels.
const SIDE: f64 = 1000.0;
const FOCAL: f64 = 1000.0;

/// The focal length for which a square fits the corners best, whatever its uncertainty.
fn best(corners: &Corners) -> Option<f64> {
    focal::focal_length(corners, 0.0, [SIDE / 2.0; 2], 1e-6, f64::INFINITY).ok()
}

/// The change of the result when each corner moves by `reach` along the direction in which it alone changes the result fastest.
fn largest_change(corners: &Corners, reach: f64) -> f64 {
    let moved = |corner: usize, by: [f64; 2]| {
        let mut moved = *corners;
        moved[corner] = [moved[corner][0] + by[0], moved[corner][1] + by[1]];
        best(&moved)
    };
    let along = |corner: usize| {
        let slope = [[0.01, 0.0], [0.0, 0.01]]
            .map(|[x, y]| Some(moved(corner, [x, y])? - moved(corner, [-x, -y])?));
        let [Some(x), Some(y)] = slope else {
            return None;
        };
        Some([x, y].map(|value| value / x.hypot(y)))
    };
    let Some(own) = best(corners) else {
        return f64::INFINITY;
    };
    let mut directions = [[0.0; 2]; 4];
    for (corner, direction) in directions.iter_mut().enumerate() {
        let Some(found) = along(corner) else {
            return f64::INFINITY;
        };
        *direction = found;
    }
    let changes = [reach, -reach].map(|reach| {
        let moved = std::array::from_fn(|corner| {
            [0, 1].map(|axis| corners[corner][axis] + reach * directions[corner][axis])
        });
        best(&moved).map_or(f64::INFINITY, |focal| (focal / own - 1.0).abs())
    });
    changes[0].max(changes[1])
}

#[test]
fn focal_length() {
    let [corner_error, focal_error] = [
        limit("corner_error_max", "pixels"),
        limit("focal_error_max", "ratio"),
    ];
    let recovered = |corners: &Corners, bow: f64| {
        focal::focal_length(corners, bow, [SIDE / 2.0; 2], corner_error, focal_error)
    };
    for family in Family::ALL {
        for fills in [true, false] {
            let mut steepest = 0;
            for degrees in (0..90).step_by(5) {
                let mut shot = filling(f64::from(degrees));
                if !fills {
                    shot.camera.translation[2] *= 5.0;
                }
                let found = detect(&photograph(&[Sheet::flat(family, 7, 40.0)], &shot));
                let Some(found) = found.first() else {
                    break;
                };
                steepest = degrees;
                let name = format!(
                    "{} at {degrees} degrees, filling the frame: {fills}",
                    family.name()
                );
                let result = recovered(&found.corners, found.bow);
                match result {
                    Ok(focal) => assert!(
                        (focal / FOCAL - 1.0).abs() <= focal_error,
                        "{name}: {focal}"
                    ),
                    Err(Unfit::Uncertain) => assert!(
                        largest_change(&found.corners, corner_error) > focal_error,
                        "{name} is refused although it is fit"
                    ),
                    Err(other) => panic!("{name}: {other}"),
                }
                if degrees == 0 {
                    assert_eq!(result, Err(Unfit::Uncertain), "{name}");
                }
                if fills && (30..=60).contains(&degrees) {
                    assert!(result.is_ok(), "{name}: {result:?}");
                }
            }
            assert!(
                steepest >= if fills { 60 } else { 45 },
                "{} is detected up to {steepest} degrees",
                family.name()
            );
        }
    }
    // The same view through a lens that bends straight edges.
    let shot = Shot {
        distortion: -0.25,
        ..filling(45.0)
    };
    let found = detect(&photograph(
        &[Sheet::flat(Family::Tag36h11, 7, 40.0)],
        &shot,
    ));
    assert_eq!(
        recovered(&found[0].corners, found[0].bow),
        Err(Unfit::Distorted),
        "bows by {}",
        found[0].bow
    );
    // The thresholds decide.
    let corners = detect(&photograph(
        &[Sheet::flat(Family::Tag36h11, 7, 40.0)],
        &filling(45.0),
    ))[0]
        .corners;
    assert_eq!(
        focal::focal_length(&corners, 0.0, [SIDE / 2.0; 2], corner_error, 1e-4),
        Err(Unfit::Uncertain)
    );
    let change = largest_change(&corners, corner_error);
    for (share, fit) in [(0.95, false), (1.05, true)] {
        let found =
            focal::focal_length(&corners, 0.0, [SIDE / 2.0; 2], corner_error, share * change);
        assert_eq!(found.is_ok(), fit, "{share} of {change}: {found:?}");
    }
}
