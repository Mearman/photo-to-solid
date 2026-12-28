//! What ingestion does with real image files on every host that can run a stage: the tests `web::` and `native::` of T-005.

use artefact_store::manifest::ImageFault;
use artefact_store::probe::Refusal;
use core_contracts::ladder::MemoryTier;
use core_contracts::names::JobState;
use core_contracts::names::StageKind::Calibration;
use core_contracts::schema::{CalibrationResult, SignalDecision};
use core_contracts::stage::StageOutput;
use orchestrator::host::Isolation;
use serde::Deserialize;

use crate::fixture::{Order, SensorMock};
use crate::host_cases::Outcome;
use crate::photos::{seen_square, told};
use crate::rig::{Rig, complete, find, outcomes, stored_manifest};
use crate::scenario::{Action, PhotoBounds, Rule, Scenario, Step, reported};

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err(format!($($message)+));
        }
    };
}

macro_rules! files {
    ($($name:literal,)+) => {
        /// The bytes of a file of `tests/fixtures/images/`.
        fn file(name: &str) -> Result<&'static [u8], String> {
            match name {
                $($name => Ok(include_bytes!(concat!("../../../tests/fixtures/images/", $name))),)+
                name => Err(format!("no fixture {name}")),
            }
        }
    };
}

files! {
    "both-metadata.jpg",
    "corrupt.jpg",
    "corrupt.png",
    "corrupt.webp",
    "height-later.jpg",
    "large.png",
    "lens-only.jpg",
    "progressive.jpg",
    "too-many-pixels.png",
    "two-sizes.webp",
    "unreadable.jpg",
    "unsupported.avif",
    "unsupported.gif",
    "unsupported.heic",
    "valid.jpg",
    "valid.png",
    "valid.webp",
}

/// The tests of every host.
pub const NAMES: &[&str] = &[
    "pre_decode_rejection",
    "corrupt_while_decoding",
    "required_encodings",
    "mixed_batch",
];
/// The tests of native hosts alone.
pub const NATIVE: &[&str] = &["sensor_priors", "decoder_death"];

/// Runs one test.
///
/// # Errors
/// Returns what was not as it should be.
pub async fn run(name: &str, rig: &dyn Rig) -> Outcome {
    match name {
        "pre_decode_rejection" => pre_decode_rejection(rig).await,
        "corrupt_while_decoding" => corrupt_while_decoding(rig).await,
        "required_encodings" => required_encodings(rig).await,
        "mixed_batch" => mixed_batch(rig).await,
        "sensor_priors" => sensor_priors(rig).await,
        "decoder_death" => decoder_death(rig).await,
        name => Err(format!("no test {name}")),
    }
}

/// The bounds of these tests. The files are small, so the stage's own estimate leaves room beneath a small budget.
const BOUNDS: PhotoBounds = PhotoBounds {
    bytes: 1 << 20,
    pixels: 100_000_000,
};
/// A time limit in milliseconds that only a hanging or slow decoder meets.
const SHORT: u64 = 6000;

fn order(files: &[(&str, Vec<u8>)]) -> Order {
    let mut order = Order::new();
    order.photos.clear();
    order.calibrated = false;
    order.files = files
        .iter()
        .map(|(name, bytes)| ((*name).to_owned(), bytes.clone()))
        .collect();
    order
}

fn with_bounds(mut scenario: Scenario) -> Scenario {
    scenario.photos = Some(BOUNDS);
    scenario
}

/// Runs ingestion and the stages after it, up to where the missing scale stops the export.
fn job(files: &[(&str, Vec<u8>)]) -> Scenario {
    with_bounds(Scenario::job(order(files), vec![Step::Run, Step::Report]))
}

/// The lines about one image.
fn fate<'a>(log: &'a [String], name: &str) -> Vec<&'a str> {
    let [accepted, rejected] = [format!("accepted {name} "), format!("rejected {name}: ")];
    let lines = log.iter().map(String::as_str);
    lines
        .filter(|line| line.starts_with(&accepted) || line.starts_with(&rejected))
        .collect()
}

fn ensure_rejected(log: &[String], name: &str, reason: &str) -> Outcome {
    let fate = fate(log, name);
    ensure!(
        matches!(fate[..], [line] if line.starts_with("rejected ") && line.contains(reason)),
        "{name} was not rejected for {reason:?}: {fate:?}"
    );
    Ok(())
}

fn ensure_accepted(log: &[String], name: &str) -> Outcome {
    let fate = fate(log, name);
    ensure!(
        matches!(fate[..], [line] if line.starts_with("accepted ")),
        "{name} was not accepted: {fate:?}"
    );
    Ok(())
}

fn count(log: &[String], start: &str) -> usize {
    log.iter().filter(|line| line.starts_with(start)).count()
}

/// A JPEG file whose first segment is whole, but is followed by no marker.
pub const GAP: [u8; 14] = [
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

async fn pre_decode_rejection(rig: &dyn Rig) -> Outcome {
    let large = vec![0xFF; BOUNDS.bytes as usize + 1];
    let cases = [
        ("unreadable.jpg", "cannot be read"),
        ("height-later.jpg", "states no size"),
        ("two-sizes.webp", "differ in size"),
        ("unsupported.gif", "GIF images are not supported"),
        ("unsupported.heic", "convert the file to JPEG, PNG, or WebP"),
        ("unsupported.avif", "convert the file to JPEG, PNG, or WebP"),
        ("too-many-pixels.png", "pixels"),
    ];
    let mut files = vec![("large", large), ("gap.jpg", GAP.to_vec())];
    for (name, _) in cases {
        files.push((name, file(name)?.to_vec()));
    }
    // One valid image, without which the job would end before it says anything of the others.
    files.push(("valid.png", file("valid.png")?.to_vec()));
    rig.fresh().await?;
    let log = complete(rig, &job(&files)).await?;
    ensure_rejected(&log, "large", "bytes")?;
    ensure_rejected(&log, "gap.jpg", "cannot be read")?;
    for (name, reason) in cases {
        ensure_rejected(&log, name, reason)?;
    }
    ensure_accepted(&log, "valid.png")?;
    // Pixels are allocated by a decoder alone, and none was started for a rejected image.
    let from = find(&log, "ingest ", 0)?;
    let first = find(&log, "decode ", from)?;
    ensure!(
        count(&log, "decode ") == 1,
        "{} images were decoded",
        count(&log, "decode ")
    );
    ensure!(
        count(&log[from..first], "allocate ") == 0,
        "memory was allocated for a rejected image"
    );
    Ok(())
}

async fn corrupt_while_decoding(rig: &dyn Rig) -> Outcome {
    for name in ["corrupt.jpg", "corrupt.png", "corrupt.webp"] {
        rig.fresh().await?;
        let files = [
            (name, file(name)?.to_vec()),
            ("valid.png", file("valid.png")?.to_vec()),
        ];
        let log = complete(rig, &job(&files)).await?;
        ensure_rejected(&log, name, "the image is corrupt")?;
        ensure_accepted(&log, "valid.png")?;
        // The decoder of the corrupt image had its buffer, and gave it back before the next one began.
        let from = find(&log, "decode ", 0)?;
        let until = find(&log, "decode ", from + 1)?;
        let own = &log[from..until];
        let (taken, given) = (count(own, "allocate heap"), count(own, "release heap"));
        ensure!(
            taken > 0 && taken == given,
            "{name}: {taken} buffers were taken and {given} released"
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct Manifest {
    valid: Vec<Valid>,
}

#[derive(Deserialize)]
struct Valid {
    file: String,
    width: u32,
    height: u32,
    sha256: String,
}

async fn required_encodings(rig: &dyn Rig) -> Outcome {
    let manifest = include_str!("../../../tests/fixtures/images/manifest.json");
    let manifest: Manifest = serde_json::from_str(manifest).map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    for valid in &manifest.valid {
        files.push((valid.file.as_str(), file(&valid.file)?.to_vec()));
    }
    for ending in ["jpg", "png", "webp"] {
        ensure!(
            files.iter().any(|(name, _)| name.ends_with(ending)),
            "no {ending} file"
        );
    }
    rig.fresh().await?;
    let log = complete(rig, &job(&files)).await?;
    let digests: Vec<_> = log
        .iter()
        .filter_map(|line| line.strip_prefix("pixels "))
        .collect();
    let stored: Vec<_> = manifest
        .valid
        .iter()
        .map(|valid| valid.sha256.as_str())
        .collect();
    ensure!(
        digests == stored,
        "decoded to {digests:?} and not {stored:?}"
    );
    for valid in &manifest.valid {
        ensure_accepted(&log, &valid.file)?;
        find(
            &log,
            &format!("accepted {} {}x{} ", valid.file, valid.width, valid.height),
            0,
        )?;
    }
    Ok(())
}

/// Where a host can decode images. A decoder in a thread behaves alike on every host, so hosts with processes are tested with both.
fn places(rig: &dyn Rig) -> Vec<Isolation> {
    let traits = rig.traits();
    match (traits.isolates, traits.browser) {
        (false, _) => vec![Isolation::Thread],
        (true, true) => vec![Isolation::Boundary],
        (true, false) => vec![Isolation::Thread, Isolation::Boundary],
    }
}

async fn mixed_batch(rig: &dyn Rig) -> Outcome {
    for place in places(rig) {
        faults_stay_apart(rig, place)
            .await
            .map_err(|error| format!("{place:?}: {error}"))?;
        memory_comes_back(rig, place)
            .await
            .map_err(|error| format!("{place:?}: {error}"))?;
        submitted_again(rig, place)
            .await
            .map_err(|error| format!("{place:?}: {error}"))?;
    }
    Ok(())
}

async fn faults_stay_apart(rig: &dyn Rig, place: Isolation) -> Outcome {
    let valid = file("valid.png")?;
    let mut files = vec![
        ("first.png", valid.to_vec()),
        ("corrupt.jpg", file("corrupt.jpg")?.to_vec()),
        ("unreadable.jpg", file("unreadable.jpg")?.to_vec()),
        ("unsupported.heic", file("unsupported.heic")?.to_vec()),
        ("over-byte", vec![0xFF; BOUNDS.bytes as usize + 1]),
        ("over-pixel.png", file("too-many-pixels.png")?.to_vec()),
        ("exhausting.png", told(valid, "oom")),
        ("second.jpg", file("valid.jpg")?.to_vec()),
        ("hanging.png", told(valid, "hang")),
        ("no-metadata.webp", file("valid.webp")?.to_vec()),
    ];
    if place == Isolation::Boundary {
        files.push(("trapping.png", told(valid, "trap")));
    }
    // The last image is a valid one, which every fault comes before.
    files.push(("both-metadata.jpg", file("both-metadata.jpg")?.to_vec()));
    let mut scenario = job(&files);
    scenario.decoder = Some(place);
    scenario.limits[0] = SHORT;
    scenario.limits[3] = 100;
    rig.fresh().await?;
    let log = complete(rig, &scenario).await?;
    for (name, _) in &files {
        match *name {
            "first.png" | "second.jpg" | "no-metadata.webp" | "both-metadata.jpg" => {
                ensure_accepted(&log, name)?
            }
            name => ensure_rejected(&log, name, "")?,
        }
    }
    ensure!(
        fate(&log, "no-metadata.webp")[0].ends_with(" uncalibrated"),
        "an image without metadata was not marked"
    );
    let report = last_report(&log)?;
    ensure!(report.configuration.is_none(), "the tier changed");
    let first = find(&log, "ingest ", 0)?;
    let tier = log[first].split(' ').nth(1).unwrap_or_default().to_owned();
    ensure!(count(&log, "ingest ") == 1, "ingestion ran again");
    ensure!(
        count(&log, "decode ") == count(&log, &format!("decode {tier} ")),
        "an image was decoded at another tier than {tier}"
    );
    Ok(())
}

/// The memory that a decoder asks for at first for an image of the fixtures' size, whose pixels fit any chunk, with this many encoded bytes.
fn estimated(encoded: usize) -> u64 {
    let header = ingestion_calibration::header::Header {
        encoding: ingestion_calibration::header::Encoding::Png,
        width: 48,
        height: 32,
        holds_whole: false,
    };
    ingestion_calibration::decode::estimate(&header, encoded as u64, u64::MAX)
}

async fn memory_comes_back(rig: &dyn Rig, place: Isolation) -> Outcome {
    const BUDGET: u64 = 48 << 20;
    let valid = file("valid.png")?;
    let hanging = match place {
        // The thread that hangs keeps all but half a megabyte, which is less than any image needs.
        Isolation::Thread => told(valid, &format!("hoard:{}", BUDGET - (1 << 19))),
        Isolation::Boundary => told(valid, "hang"),
    };
    let waiting = told(valid, "salt:waits for memory");
    let files = [
        ("first.png", valid.to_vec()),
        ("hanging.png", hanging),
        ("waiting.png", waiting.clone()),
    ];
    let mut scenario = job(&files);
    scenario.decoder = Some(place);
    scenario.budget = BUDGET;
    scenario.limits[0] = SHORT;
    scenario.limits[3] = 100;
    scenario.steps.push(Step::Offers);
    if place == Isolation::Boundary {
        // No other image has this many bytes.
        let item = format!("heap {}", estimated(waiting.len()));
        scenario =
            scenario.with(Rule::new("memory", &item, Action::Refuse(Refusal::Full)).in_boundary());
    }
    rig.fresh().await?;
    let log = complete(rig, &scenario).await?;
    let report = last_report(&log)?;
    ensure!(
        report.state == JobState::AwaitingChoice,
        "the job is {}",
        report.state
    );
    let kept = report
        .images
        .values()
        .filter(|fault| **fault == ImageFault::Kept)
        .count();
    ensure!(kept == 1 && report.images.len() == 2, "{:?}", report.images);
    let asked = report
        .diagnostic
        .map(|diagnostic| diagnostic.reason)
        .unwrap_or_default();
    ensure!(
        asked.contains("restart the application"),
        "the user is asked {asked:?}"
    );
    ensure!(
        outcomes(&log)
            .last()
            .is_some_and(|offers| offers.contains("Restart")),
        "no restart is offered"
    );
    ensure!(report.configuration.is_none(), "the tier changed");

    let mut again = with_bounds(Scenario::relaunch(vec![Step::Resume, Step::Report]));
    again.decoder = Some(place);
    again.budget = BUDGET;
    let log = complete(rig, &again).await?;
    ensure_accepted(&log, "first.png")?;
    ensure_accepted(&log, "waiting.png")?;
    ensure_rejected(&log, "hanging.png", "")?;
    ensure!(
        count(&log, "decode ") == 2,
        "the image that hung was decoded again"
    );
    let report = last_report(&log)?;
    ensure!(
        report.configuration.is_none() && report.images.len() == 1,
        "{:?}",
        report.images
    );
    Ok(())
}

async fn submitted_again(rig: &dyn Rig, place: Isolation) -> Outcome {
    // The slow image takes longer than the limit, and the large one more than the budget.
    const BUDGET: u64 = 40 << 20;
    let files = [
        ("first.png", file("valid.png")?.to_vec()),
        ("slow.png", told(file("valid.png")?, "wait:12000")),
        ("large.png", file("large.png")?.to_vec()),
    ];
    let mut scenario = job(&files);
    scenario.decoder = Some(place);
    scenario.budget = BUDGET;
    scenario.limits[0] = SHORT;
    // A gap between ticks counts for no more than this, and a busy machine leaves long ones.
    scenario.limits[3] = 1000;
    rig.fresh().await?;
    let log = complete(rig, &scenario).await?;
    ensure_accepted(&log, "first.png")?;
    ensure_rejected(&log, "slow.png", "in time")?;
    ensure_rejected(&log, "large.png", "refused an allocation")?;

    let mut again = with_bounds(Scenario::relaunch(vec![
        Step::Submit(order(&files)),
        Step::Run,
        Step::Report,
    ]));
    again.decoder = Some(place);
    let log = complete(rig, &again).await?;
    for (name, _) in &files {
        ensure_accepted(&log, name)?;
    }
    ensure!(last_report(&log)?.images.is_empty(), "a rejection was kept");
    Ok(())
}

fn last_report(log: &[String]) -> Result<artefact_store::manifest::JobManifest, String> {
    let line = log.iter().rfind(|line| line.starts_with("report "));
    reported(line.ok_or("no report")?)
}

async fn sensor_priors(rig: &dyn Rig) -> Outcome {
    for (sensor, depths, poses) in [
        (SensorMock::Valid, 1, 1),
        (SensorMock::Absent, 0, 0),
        (SensorMock::Failed, 0, 0),
        (SensorMock::InvalidDepth, 0, 0),
        (SensorMock::InvalidPose, 1, 0),
    ] {
        let mut order = order(&[("lens-only.jpg", file("lens-only.jpg")?.to_vec())]);
        order.sensor = Some(sensor);
        order.target = Some((40.0, seen_square(20.0, 40.0, [0.0; 2])));
        rig.fresh().await?;
        let log = complete(
            rig,
            &with_bounds(Scenario::job(order, vec![Step::Run, Step::Report])),
        )
        .await?;
        // The user's target calibrates the job whatever becomes of the sensor, whose own scale no record vouches for.
        ensure!(
            outcomes(&log).last().map(String::as_str) == Some("completed"),
            "{sensor:?}: {:?}",
            outcomes(&log)
        );
        find(
            &log,
            &format!("reconstruct with {depths} priors and given poses"),
            0,
        )?;
        let manifest = stored_manifest(rig).await?;
        let Some(StageOutput::Calibration(output)) = manifest
            .stages
            .get(&Calibration)
            .map(|record| &record.output)
        else {
            return Err("calibration gave nothing".to_owned());
        };
        let result: CalibrationResult = read(rig, &manifest, output.calibration.address()).await?;
        let CalibrationResult::Calibrated {
            signals, verdicts, ..
        } = result
        else {
            return Err(format!("{sensor:?}: {result:?}"));
        };
        ensure!(
            signals.len() == 1 && verdicts.len() == 1 + depths,
            "{sensor:?}: {verdicts:?}"
        );
        let refused = verdicts
            .iter()
            .filter(|verdict| matches!(verdict.decision, SignalDecision::Refused { .. }))
            .count();
        ensure!(refused == depths, "{sensor:?}: {verdicts:?}");
        let request = manifest.request.as_ref().ok_or("no request")?;
        let mut posed = 0;
        for prior in &request.priors {
            let prior: core_contracts::schema::DepthPrior =
                read(rig, &manifest, prior.address()).await?;
            posed += usize::from(prior.pose.is_some());
        }
        ensure!(
            request.priors.len() == depths && posed == poses,
            "{sensor:?}: {posed} poses"
        );
    }
    Ok(())
}

async fn read<T: core_contracts::artefact::Schema>(
    rig: &dyn Rig,
    manifest: &artefact_store::manifest::JobManifest,
    address: core_contracts::artefact::ContentAddress,
) -> Result<T, String> {
    let record = manifest
        .artefacts
        .get(&address)
        .ok_or("not in the manifest")?;
    let mut bytes = Vec::new();
    for chunk in &record.chunks {
        bytes.extend(
            rig.read(&artefact_store::storage::Key::blob(*chunk))
                .await?
                .ok_or("a chunk is gone")?,
        );
    }
    core_contracts::artefact::decode(&bytes).map_err(|error| error.to_string())
}

async fn decoder_death(rig: &dyn Rig) -> Outcome {
    let valid = file("valid.png")?;
    let relaunch = || {
        let mut again = with_bounds(Scenario::relaunch(vec![
            Step::Report,
            Step::Run,
            Step::Report,
        ]));
        again.decoder = Some(Isolation::Thread);
        again
    };
    let threaded = |files: &[(&str, Vec<u8>)]| {
        let mut scenario = job(files);
        scenario.decoder = Some(Isolation::Thread);
        scenario
    };

    // An image that ends the process each time.
    let files = [
        ("first.png", valid.to_vec()),
        ("deadly.png", told(valid, "trap")),
        ("last.jpg", file("valid.jpg")?.to_vec()),
    ];
    rig.fresh().await?;
    let app = rig.start(&threaded(&files)).await?;
    ensure!(
        rig.ended(app).await.is_ok() && find(&rig.log().await?, "done", 0).is_err(),
        "the image ended no process"
    );
    let from = rig.log().await?.len();
    let app = rig.start(&relaunch()).await?;
    rig.ended(app).await?;
    let log = rig.log().await?.split_off(from);
    let report = last_report(&log)?;
    ensure!(
        report.images.values().eq([&ImageFault::RetryAtMinimum]),
        "after one death: {:?}",
        report.images
    );
    let own: Vec<_> = log
        .iter()
        .filter(|line| line.starts_with("decode "))
        .collect();
    let minimum = MemoryTier::Minimum.name();
    ensure!(
        own.iter()
            .filter(|line| line.starts_with(&format!("decode {minimum} ")))
            .count()
            == 1,
        "not the image alone was retried at the lowest tier: {own:?}"
    );
    ensure!(
        own.last()
            .is_some_and(|line| line.contains("trap") && line.contains(minimum)),
        "{own:?}"
    );
    let log = complete(rig, &relaunch()).await?;
    ensure_rejected(&log, "deadly.png", "twice")?;
    ensure_accepted(&log, "first.png")?;
    ensure_accepted(&log, "last.jpg")?;
    ensure!(
        last_report(&log)?.configuration.is_none(),
        "the tier changed"
    );

    // A death while an innocent image is decoded, which nothing ties to the image.
    let files = [
        ("first.png", valid.to_vec()),
        ("innocent.png", told(valid, "hang@balanced")),
        ("innocent.png", told(valid, "hang@reduced")),
        ("last.jpg", file("valid.jpg")?.to_vec()),
    ];
    rig.fresh().await?;
    let app = rig.start(&threaded(&files)).await?;
    rig.wait(app, "hang ", 0).await?;
    rig.kill(app).await?;
    let log = complete(rig, &relaunch()).await;
    let log = log?;
    ensure!(
        count(&log, "rejected ") == 0,
        "an unrelated death rejected an image"
    );
    ensure!(
        count(&log, "accepted ") == 4,
        "{} images were accepted",
        count(&log, "accepted ")
    );
    ensure!(
        last_report(&log)?.configuration.is_none(),
        "the tier changed"
    );
    Ok(())
}
