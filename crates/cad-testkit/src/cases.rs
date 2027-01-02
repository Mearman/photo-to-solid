//! What an exact export does in a whole application: the tests of both exact kernels that need a boundary which can end, a watchdog, and a user who chooses.

use artefact_store::manifest::{JobManifest, TimeLimit};
use artefact_store::storage::Key;
use cad_ir::exact::EXACT_MEMORY;
use core_contracts::artefact::{ContentAddress, decode};
use core_contracts::names::{ExportFormat, JobState, ProvenanceTag, StageKind};
use core_contracts::schema::{
    BooleanOperation, ExactKernelRecord, Export, ExportSidecar, FeatureOperation,
    ParametricRepresentation,
};
use core_contracts::stage::StageOutput;
use orchestrator::host::Isolation;
use runtime_testkit::fixture::Order;
use runtime_testkit::rig::{Rig, complete, find, finish, outcomes};
use runtime_testkit::scenario::{Scenario, Step, reported};
use serde::{Deserialize, Serialize};

use crate::checks::memory;
use crate::exact::filleted;
use crate::kernel::BLOCK;
use crate::parts::{block, circle, extrusion, feature, level, part, rectangle, turned, upright};
use crate::struck::{Act, Own, Supply};
use crate::{Checked, ensure};

/// A shortened `brep_timeout` in milliseconds. A kernel that starts on a busy machine stays below it, and only what hangs or is made to wait does not.
const SHORT: u64 = 20_000;
/// A `brep_timeout` that lets an export through which waits longer than [`SHORT`].
const LONG: u64 = 600_000;
/// A wait in milliseconds that outlasts [`SHORT`] on every host. The watchdog counts no more than one tick for each time it wakes up, and a host with a coarse timer wakes it up late, so its count runs behind the clock: a quarter or more on Windows, whose timer has steps of about 16 ms, with the tick of 50 ms that these tests have.
const SLOW: u64 = 2 * SHORT;
/// The memory that one stage may use. The stages here are the real ones, which need more than the mock stages that the host plans for.
const BUDGET: u64 = 4 << 30;
/// What the user is told of an export that hit its limit.
const LATE: &str = "it did not finish in time";

// ---- Jobs

/// A job that wants a STEP file of a part, and then does these steps.
///
/// # Errors
/// Returns why the part cannot be written down.
pub fn job(
    part: &ParametricRepresentation,
    kernel: Supply,
    acts: &[(&str, Act)],
    steps: Vec<Step>,
) -> Checked<Scenario> {
    own(wanting_step(steps), part, kernel, acts)
}

/// A job that wants a STEP file, whose stages nobody has given yet.
fn wanting_step(steps: Vec<Step>) -> Scenario {
    let mut order = Order::new();
    order.photos.clear();
    order.format = ExportFormat::Step;
    order.route = None;
    Scenario::job(order, steps)
}

/// The job again in a new application.
fn again(
    part: &ParametricRepresentation,
    kernel: Supply,
    acts: &[(&str, Act)],
    steps: Vec<Step>,
) -> Checked<Scenario> {
    own(Scenario::relaunch(steps), part, kernel, acts)
}

/// Gives a scenario the stages of these tests.
///
/// # Errors
/// Returns why the part cannot be written down.
pub fn own(
    scenario: Scenario,
    part: &ParametricRepresentation,
    kernel: Supply,
    acts: &[(&str, Act)],
) -> Checked<Scenario> {
    let acts = acts.iter();
    let own = Own {
        part: part.clone(),
        measured: Vec::new(),
        kernel,
        acts: acts
            .map(|(place, act)| ((*place).to_owned(), act.clone()))
            .collect(),
    };
    given(scenario, &own)
}

fn given(mut scenario: Scenario, own: &Own) -> Checked<Scenario> {
    let text = serde_json::to_string(own).map_err(|error| error.to_string())?;
    scenario.own = Some(text);
    scenario.budget = BUDGET;
    Ok(scenario)
}

/// The same with the shortened limit.
fn hurried(mut scenario: Scenario) -> Scenario {
    scenario.limits[2] = SHORT;
    scenario.limits[3] = 100;
    scenario
}

/// Every report that an application logged, in order, of which there have to be this many.
fn reports<const COUNT: usize>(log: &[String]) -> Checked<[JobManifest; COUNT]> {
    let lines = log.iter().filter(|line| line.starts_with("report "));
    let reports = lines
        .map(|line| reported(line))
        .collect::<Checked<Vec<_>>>()?;
    let found = reports.len();
    let reports = reports.try_into();
    reports.map_err(|_| format!("{found} reports where {COUNT} are right"))
}

/// The bytes of a payload that a manifest names.
async fn payload(
    rig: &dyn Rig,
    manifest: &JobManifest,
    address: ContentAddress,
) -> Checked<Vec<u8>> {
    let record = manifest.artefacts.get(&address);
    let record = record.ok_or("the manifest does not name the payload")?;
    let mut bytes = Vec::new();
    for chunk in &record.chunks {
        let read = rig.read(&Key::blob(*chunk)).await?;
        bytes.extend(read.ok_or("a chunk is gone")?);
    }
    Ok(bytes)
}

/// The export of a job that has one, with its sidecar and its file.
async fn exported(
    rig: &dyn Rig,
    manifest: &JobManifest,
) -> Checked<(Export, ExportSidecar, Vec<u8>)> {
    let record = manifest.stages.get(&StageKind::Export);
    let Some(StageOutput::Export(output)) = record.map(|record| &record.output) else {
        return Err("the job has no export".to_owned());
    };
    let export = payload(rig, manifest, output.export.address()).await?;
    let export: Export = decode(&export).map_err(|error| error.to_string())?;
    let file = payload(rig, manifest, export.file).await?;
    let sidecar = payload(rig, manifest, export.sidecar).await;
    let sidecar = sidecar.map_err(|error| format!("the sidecar: {error}"))?;
    let sidecar: ExportSidecar = decode(&sidecar).map_err(|error| error.to_string())?;
    ensure(sidecar.file == export.file, || {
        "the sidecar belongs to another file".to_owned()
    })?;
    Ok((export, sidecar, file))
}

/// The STEP file of a finished job, and the kernel that made it.
///
/// # Errors
/// Returns what the job has instead.
pub async fn stepped(
    rig: &dyn Rig,
    manifest: &JobManifest,
) -> Checked<(ExactKernelRecord, Vec<u8>)> {
    let done = manifest.state == JobState::Completed && manifest.omitted.is_none();
    ensure(done, || {
        format!(
            "{}: {:?}, {:?}",
            manifest.state, manifest.diagnostic, manifest.omitted
        )
    })?;
    let (export, _, file) = exported(rig, manifest).await?;
    let exact = export.format == ExportFormat::Step && file.starts_with(b"ISO-10303-21;");
    ensure(exact, || {
        format!("the export is a {:?} file", export.format)
    })?;
    let kernel = export.kernel.ok_or("the export names no kernel")?;
    Ok((kernel, file))
}

/// Checks that a job ended in a mesh file in which no exact kernel had a part. The gate has passed it, since the printable export takes no other.
///
/// # Errors
/// Returns what the job has instead.
pub async fn meshed(rig: &dyn Rig, manifest: &JobManifest) -> Checked {
    ensure(manifest.state == JobState::Completed, || {
        format!("{}: {:?}", manifest.state, manifest.diagnostic)
    })?;
    let (export, _, file) = exported(rig, manifest).await?;
    let mesh = export.format == ExportFormat::ThreeMf && file.starts_with(b"PK");
    ensure(mesh && export.kernel.is_none(), || {
        format!("a {:?} file by {:?}", export.format, export.kernel)
    })?;
    let judged = manifest.stages.contains_key(&StageKind::Solidification);
    ensure(judged, || {
        "the mesh never went through the fourth stage".to_owned()
    })
}

/// Checks that an exact export has ended without a file and that the job waits for the user, with the failure named by `subject` and `words`.
fn awaits(manifest: &JobManifest, subject: &str, words: &str) -> Checked {
    ensure(manifest.state == JobState::AwaitingChoice, || {
        format!("the job is {}: {:?}", manifest.state, manifest.diagnostic)
    })?;
    let over = manifest.active.is_none() && manifest.marker.is_none();
    ensure(over, || "the attempt is not over".to_owned())?;
    let nothing = !manifest.stages.contains_key(&StageKind::Export);
    ensure(nothing, || "something was exported".to_owned())?;
    let told = manifest.diagnostic.as_ref();
    let told = told.ok_or("the job gives no reason")?;
    let named = told.subject.as_deref() == Some(subject) && told.reason.contains(words);
    ensure(named, || {
        format!("{told:?} where {subject} and {words:?} are right")
    })
}

/// Checks that the user is offered a mesh, with the features whose surfaces it only approximates.
fn offers_mesh(log: &[String], lost: &[&str]) -> Checked {
    let outcomes = outcomes(log);
    let offers = outcomes.iter().find(|outcome| outcome.starts_with("Ok(["));
    let offers = offers.ok_or("no offers")?;
    let mesh = format!("Faceted {{ lost: {lost:?} }}");
    ensure(offers.contains(&mesh) && offers.contains("Rerun"), || {
        format!("{offers} where {mesh} is right")
    })
}

/// The number of the boundary that logged the line at an index, and what it is: `thread`, `worker`, or `process` with a number.
///
/// # Errors
/// Returns that none was started before.
pub fn boundary_of(log: &[String], at: usize) -> Checked<(String, String)> {
    let started = log[..at].iter().rev().find_map(|line| {
        let (number, kind) = line.strip_prefix("boundary ")?.split_once(" started ")?;
        Some((number.to_owned(), kind.to_owned()))
    });
    started.ok_or_else(|| "no boundary was started".to_owned())
}

/// Checks that a line was logged in a boundary that the host can end, and that this boundary, its handles, and its scratch files were gone before the attempt was marked.
fn ended_boundary(rig: &dyn Rig, log: &[String], at: usize) -> Checked {
    let (number, kind) = boundary_of(log, at)?;
    ensure(kind != "thread", || {
        "the export ran in a thread of the application".to_owned()
    })?;
    let ended = find(log, &format!("boundary {number} ended"), at)?;
    let released = find(log, &format!("boundary {number} handles released"), at)?;
    let scratch = find(log, "deleted", at)?;
    let marked = find(
        log,
        &format!("call {} jobs/", rig.traits().publish),
        scratch,
    )?;
    // The marker of the last step is written before the kernel hears of it, so nothing may be marked in between.
    let early = log[at..scratch].iter();
    let early = early
        .filter(|line| line.contains(&format!("call {} jobs/", rig.traits().publish)))
        .count();
    let ordered = ended < released && released < scratch && scratch < marked;
    ensure(ordered && early == 0, || {
        format!(
            "ended {ended}, released {released}, deleted {scratch}, marked {marked} after {early} others"
        )
    })
}

async fn nothing_left(rig: &dyn Rig) -> Checked {
    let left = rig.stored().await?;
    let scratch = left.iter().any(|(name, _)| name.contains("scratch"));
    ensure(!scratch, || format!("a scratch file is left: {left:?}"))
}

/// A block with two bores, so that a failure can strike the feature in the middle.
#[must_use]
pub fn bored() -> ParametricRepresentation {
    let hole = |name: &str, x: f64| {
        let sketch = level(-1.0, circle([x, 15.0], 4.0), Vec::new());
        feature(name, extrusion(sketch, 12.0, BooleanOperation::Difference))
    };
    part([block("base", BLOCK), hole("bore", 10.0), hole("last", 30.0)])
}

// ---- The tests

/// What the tests `export_timeout` and `export_rerun` both assert: a hung export ends at its limit and the user chooses, a slow one completes under a longer limit (`A-111`), and a cancelled one ends alone, after which the job exports again (`A-021`).
///
/// # Errors
/// Returns the first difference.
pub async fn export_ends(rig: &dyn Rig) -> Checked {
    hung(rig).await?;
    slow(rig).await?;
    cancelled(rig).await?;
    if rig.traits().browser {
        // A browser has no thread, so every kernel there is ended from outside.
        return Ok(());
    }
    cancelled_thread(rig).await
}

async fn hung(rig: &dyn Rig) -> Checked {
    rig.fresh().await?;
    let hung = [("feature 1", Act::Hangs)];
    let steps = vec![Step::Run, Step::Report, Step::Offers];
    let scenario = hurried(job(&bored(), Supply::Shipped, &hung, steps)?);
    let log = complete(rig, &scenario).await?;
    let [report] = reports(&log)?;
    awaits(&report, "bore", LATE)?;
    ensure(report.exceeded == Some(TimeLimit::ExactExport), || {
        format!("{:?} was exceeded", report.exceeded)
    })?;
    let kept = report.stages.contains_key(&StageKind::Reconstruction);
    ensure(kept, || "a committed stage is gone".to_owned())?;
    offers_mesh(&log, &["bore", "last"])?;
    let longer = |outcome: &String| outcome.contains("LongerLimit(ExactExport)");
    ensure(outcomes(&log).iter().any(longer), || {
        "no longer limit is offered".to_owned()
    })?;
    if rig.traits().isolates {
        ended_boundary(rig, &log, find(&log, "hang exact", 0)?)?;
    }
    nothing_left(rig).await
}

async fn slow(rig: &dyn Rig) -> Checked {
    rig.fresh().await?;
    let slow = [("feature 1", Act::Waits(SLOW))];
    let steps = vec![
        Step::Run,
        Step::Report,
        Step::SetLimit(TimeLimit::ExactExport, LONG),
        Step::Export(ExportFormat::Step),
        Step::Report,
    ];
    let scenario = hurried(job(&bored(), Supply::Shipped, &slow, steps)?);
    let log = complete(rig, &scenario).await?;
    let [first, second] = reports(&log)?;
    awaits(&first, "bore", LATE)?;
    ensure(first.exceeded == Some(TimeLimit::ExactExport), || {
        format!("{:?} was exceeded", first.exceeded)
    })?;
    stepped(rig, &second).await?;
    ensure(second.exceeded.is_none(), || {
        "the limit still counts as exceeded".to_owned()
    })
}

async fn cancelled(rig: &dyn Rig) -> Checked {
    rig.fresh().await?;
    let isolates = rig.traits().isolates;
    // Where nothing can end the kernel from outside, it is asked between two features.
    let act = if isolates {
        Act::Hangs
    } else {
        Act::Waits(500)
    };
    let steps = vec![
        Step::Run,
        Step::Report,
        Step::Heal,
        Step::Export(ExportFormat::Step),
        Step::Report,
    ];
    let acts = [("feature 1", act)];
    let scenario = job(&bored(), Supply::Shipped, &acts, steps)?;
    let app = rig.start(&scenario).await?;
    let reached = rig.wait(app, "exact feature 1", 0).await?;
    if isolates {
        rig.wait(app, "hang exact", reached).await?;
    }
    rig.cancel(app).await?;
    let log = finish(rig, app, 0).await?;
    if isolates {
        ended_boundary(rig, &log, reached)?;
    }
    let [ended, exported] = reports(&log)?;
    let stands = ended.active.is_none()
        && ended.marker.is_none()
        && ended.state == JobState::Running
        && ended.stages.contains_key(&StageKind::Reconstruction)
        && !ended.stages.contains_key(&StageKind::Export);
    ensure(stands, || {
        format!("the job is {} with {:?}", ended.state, ended.stages.keys())
    })?;
    stepped(rig, &exported).await?;
    nothing_left(rig).await
}

/// In a thread of the application the kernel's stage sees the wish itself, before the next feature.
async fn cancelled_thread(rig: &dyn Rig) -> Checked {
    rig.fresh().await?;
    let acts = [("feature 1", Act::Waits(500))];
    let steps = vec![Step::Run, Step::Report];
    let mut scenario = job(&bored(), Supply::Shipped, &acts, steps)?;
    scenario.isolation = Some(Isolation::Thread);
    let app = rig.start(&scenario).await?;
    let reached = rig.wait(app, "exact feature 1", 0).await?;
    rig.cancel(app).await?;
    let log = finish(rig, app, 0).await?;
    let released = find(&log, "exact solid released", reached)?;
    let ended = find(&log, " ended thread", reached)?;
    ensure(released < ended, || {
        "the thread ended before the kernel's solid was released".to_owned()
    })?;
    for late in ["exact feature 2", " retired"] {
        let went_on = log.iter().any(|line| line.contains(late));
        ensure(!went_on, || format!("the cancelled thread went on: {late}"))?;
    }
    let [report] = reports(&log)?;
    ensure(report.state == JobState::Running, || {
        format!("the job is {}", report.state)
    })?;
    nothing_left(rig).await
}

/// A kernel that crashes takes nothing with it but its own boundary, wherever it has one (`A-083`).
///
/// # Errors
/// Returns the first difference.
pub async fn isolated_worker(rig: &dyn Rig) -> Checked {
    rig.fresh().await?;
    let crash = [("feature 1", Act::Dies)];
    let steps = vec![
        Step::Run,
        Step::Report,
        Step::Export(ExportFormat::ThreeMf),
        Step::Report,
    ];
    let scenario = job(&bored(), Supply::Shipped, &crash, steps)?;
    if !rig.traits().isolates {
        // Row 13: the application dies with the kernel, and says so once it is started again.
        let app = rig.start(&scenario).await?;
        rig.wait(app, "exact feature 1", 0).await?;
        rig.ended(app).await?;
        let steps = vec![Step::Report, Step::Offers];
        let relaunched = again(&bored(), Supply::Shipped, &[], steps)?;
        let log = complete(rig, &relaunched).await?;
        let [report] = reports(&log)?;
        awaits(&report, "bore", "the process died")?;
        return offers_mesh(&log, &["bore", "last"]);
    }
    // One application does all of it: it outlives the crash, hears of it, and exports what the user asks for next.
    let log = complete(rig, &scenario).await?;
    let [crashed, exported] = reports(&log)?;
    awaits(&crashed, "bore", "the worker died")?;
    meshed(rig, &exported).await?;
    ended_boundary(rig, &log, find(&log, "exact feature 1", 0)?)
}

/// One way in which an exact export fails.
struct Failure {
    name: &'static str,
    part: ParametricRepresentation,
    acts: Vec<(&'static str, Act)>,
    subject: &'static str,
    words: &'static str,
    /// The features of whose surfaces a mesh loses the exact form.
    lost: Vec<&'static str>,
    /// Whether the mesh compiler fails too.
    mesh_fails: bool,
}

/// A failure that the scenario brings about at a place of the export of a sound part.
fn struck(
    name: &'static str,
    (place, act): (&'static str, Act),
    subject: &'static str,
    words: &'static str,
) -> Failure {
    Failure {
        name,
        part: bored(),
        acts: vec![(place, act)],
        subject,
        words,
        lost: vec!["bore", "last"],
        mesh_fails: false,
    }
}

/// A failure of the kernel itself at the second of three features, which no mesh can have either.
fn refused(name: &'static str, second: FeatureOperation, lost: &[&'static str]) -> Failure {
    let sketch = level(-1.0, circle([20.0, 15.0], 6.0), Vec::new());
    let bore = extrusion(sketch, 12.0, BooleanOperation::Difference);
    Failure {
        name,
        part: part([
            block("base", BLOCK),
            feature("second", second),
            feature("bore", bore),
        ]),
        acts: Vec::new(),
        subject: "second",
        words: name,
        lost: lost.to_vec(),
        mesh_fails: true,
    }
}

fn failures() -> Vec<Failure> {
    let at = "feature 1";
    let fails = |words: &str| Act::Fails(words.to_owned());
    let edges = || vec![[20.0, 0.0, 10.0]];
    // Neither a ball nor a flat of this size fits between the faces.
    let fillet = FeatureOperation::Fillet {
        edges: edges(),
        radius: 40.0,
    };
    let chamfer = FeatureOperation::Chamfer {
        edges: edges(),
        distance: 40.0,
    };
    // A cut that meets nothing.
    let away = level(50.0, rectangle([10.0, 10.0], [6.0, 6.0]), Vec::new());
    let away = extrusion(away, 5.0, BooleanOperation::Difference);
    let beside = level(0.0, rectangle([40.0, 30.0], [40.0, 30.0]), Vec::new());
    let beside = extrusion(beside, 10.0, BooleanOperation::Union);
    let ring = upright(rectangle([5.0, 8.0], [5.0, 5.0]));
    let ring = turned(ring, 360.0, BooleanOperation::Union);
    vec![
        struck("crash", (at, Act::Dies), "bore", "the worker died"),
        struck("timeout", (at, Act::Hangs), "bore", LATE),
        // The library's own allocator finds no memory, or the host refuses it.
        struck(
            "refused allocation",
            (at, fails("std::bad_alloc")),
            "bore",
            "std::bad_alloc",
        ),
        struck(
            "refused memory",
            ("step bore", Act::NoMemory),
            "bore",
            "refused an allocation",
        ),
        struck("extrusion", (at, fails("no prism")), "bore", "no prism"),
        Failure {
            part: part([block("base", BLOCK), feature("ring", ring)]),
            lost: vec!["ring"],
            ..struck("revolution", (at, fails("no turn")), "ring", "no turn")
        },
        struck(
            "STEP write",
            ("write", fails("no STEP file")),
            "writing",
            "no STEP file",
        ),
        struck(
            "STEP read",
            ("read", fails("no way back")),
            "reading back",
            "no way back",
        ),
        refused("fillet", fillet, &["second", "bore"]),
        refused("chamfer", chamfer, &["second", "bore"]),
        Failure {
            words: "extrusion",
            ..refused("Boolean", away, &["bore"])
        },
        // Two blocks that touch in one edge.
        Failure {
            name: "gate",
            part: part([block("base", BLOCK), feature("beside", beside)]),
            acts: Vec::new(),
            subject: "gate",
            words: "failed the gate's test",
            lost: Vec::new(),
            mesh_fails: true,
        },
    ]
}

/// Every way in which an exact export fails is named, with what a mesh would lose, and nothing is exported until the user has chosen (`A-064`, `A-188`).
///
/// # Errors
/// Returns the first failure that is not told or not waited on.
pub async fn runtime_failure_prompt(rig: &dyn Rig) -> Checked {
    for failure in failures() {
        let dies = failure.acts.iter().any(|(_, act)| *act == Act::Dies);
        if dies && !rig.traits().isolates {
            // `isolated_worker` has this case where the crash ends the application.
            continue;
        }
        let told = |error| format!("{}: {error}", failure.name);
        declined(rig, &failure).await.map_err(told)?;
        confirmed(rig, &failure).await.map_err(told)?;
    }
    Ok(())
}

fn failing(failure: &Failure, steps: Vec<Step>) -> Checked<Scenario> {
    let scenario = job(&failure.part, Supply::Shipped, &failure.acts, steps)?;
    let hangs = failure.acts.iter().any(|(_, act)| *act == Act::Hangs);
    Ok(if hangs { hurried(scenario) } else { scenario })
}

/// The user declines by doing nothing, also when the application is started again. The job stays open.
async fn declined(rig: &dyn Rig, failure: &Failure) -> Checked {
    let Failure {
        part,
        acts,
        subject,
        words,
        lost,
        ..
    } = failure;
    rig.fresh().await?;
    let steps = vec![Step::Run, Step::Report, Step::Offers];
    let log = complete(rig, &failing(failure, steps)?).await?;
    let [report] = reports(&log)?;
    awaits(&report, subject, words)?;
    offers_mesh(&log, lost)?;

    let mut steps = vec![Step::Report, Step::Offers];
    if !acts.is_empty() {
        // Once the cause has gone, the same job exports its STEP file.
        steps.extend([Step::Heal, Step::Export(ExportFormat::Step), Step::Report]);
    }
    let log = complete(rig, &again(part, Supply::Shipped, acts, steps)?).await?;
    offers_mesh(&log, lost)?;
    if acts.is_empty() {
        let [report] = reports(&log)?;
        return awaits(&report, subject, words);
    }
    let [report, exported] = reports(&log)?;
    awaits(&report, subject, words)?;
    stepped(rig, &exported).await.map(drop)
}

/// The user confirms: there is a mesh and no STEP file, or the reason why the mesh fails too.
async fn confirmed(rig: &dyn Rig, failure: &Failure) -> Checked {
    rig.fresh().await?;
    let steps = vec![
        Step::Run,
        Step::Report,
        Step::Export(ExportFormat::ThreeMf),
        Step::Report,
    ];
    let log = complete(rig, &failing(failure, steps)?).await?;
    let [asked, confirmed] = reports(&log)?;
    awaits(&asked, failure.subject, failure.words)?;
    if !failure.mesh_fails {
        return meshed(rig, &confirmed).await;
    }
    let told = confirmed.diagnostic.as_ref();
    let nothing = !confirmed.stages.contains_key(&StageKind::Export);
    let failed = confirmed.state == JobState::Failed && nothing;
    // The gate judges the whole solid, and any other failure belongs to the feature.
    let named = told.is_some_and(|told| {
        failure.subject == "gate" || told.subject.as_deref() == Some(failure.subject)
    });
    ensure(failed && named, || {
        format!("the mesh is {}: {told:?}", confirmed.state)
    })
}

/// A kernel that cannot be had costs the STEP file, and the user is told and not asked (`A-147`, `A-189`).
///
/// # Errors
/// Returns the first difference.
pub async fn worker_unavailable(rig: &dyn Rig) -> Checked {
    let browser = rig.traits().browser;
    let mut missing = vec![(Supply::Disabled, "turned off")];
    if browser {
        missing.extend([
            (Supply::Offline, "neither cached nor can it be fetched"),
            (Supply::Refusing, "the server answered 503"),
        ]);
    } else {
        let nowhere = Supply::Folder("/no/such/folder".to_owned());
        missing.push((nowhere, "does not load"));
    }
    for (supply, words) in missing {
        let told = |error: String| format!("{supply:?}: {error}");
        rig.fresh().await?;
        let steps = vec![Step::Run, Step::Report];
        let scenario = job(&filleted(), supply.clone(), &[], steps)?;
        let log = complete(rig, &scenario).await?;
        let [report] = reports(&log)?;
        meshed(rig, &report).await.map_err(told)?;
        let omitted = report.omitted.as_ref().map(|told| told.reason.as_str());
        let omitted = omitted.unwrap_or_default();
        let named = omitted.contains("the STEP file is left out") && omitted.contains(words);
        ensure(named, || told(format!("the notice is {omitted:?}")))?;
        // One run did it, so nobody was asked on the way.
        let ran = outcomes(&log);
        let unasked = ran.get(2).is_some_and(|outcome| outcome == "completed");
        ensure(unasked, || told(format!("{ran:?}")))?;
    }
    if browser {
        // A kernel that is cached needs no server.
        rig.fresh().await?;
        for supply in [Supply::Shipped, Supply::Offline] {
            let steps = vec![Step::Run, Step::Report];
            let scenario = job(&filleted(), supply, &[], steps)?;
            let log = complete(rig, &scenario).await?;
            let [report] = reports(&log)?;
            stepped(rig, &report).await?;
        }
    }
    Ok(())
}

/// The STEP file of a job has its sidecar in the same manifest, bound to that very file, with the tags that reconstruction gave the part (`A-141`).
///
/// # Errors
/// Returns the first difference.
pub async fn step_export_sidecar(rig: &dyn Rig) -> Checked {
    rig.fresh().await?;
    let own = Own {
        part: filleted(),
        // The front of the block, of which the fillet leaves one face.
        measured: vec![1],
        kernel: Supply::Shipped,
        acts: Vec::new(),
    };
    let scenario = given(wanting_step(vec![Step::Run, Step::Report]), &own)?;
    let log = complete(rig, &scenario).await?;
    let [report] = reports(&log)?;
    stepped(rig, &report).await?;
    let (_, sidecar, file) = exported(rig, &report).await?;
    ensure(sidecar.format == ExportFormat::Step, || {
        format!("the sidecar is one of a {:?} file", sidecar.format)
    })?;
    let bound = memory().put(&file)? == sidecar.file && sidecar.size == file.len() as u64;
    ensure(bound, || {
        "the sidecar has not the digest and the size of the file".to_owned()
    })?;
    // Each face of a solid is one such entity of the file.
    let faces = String::from_utf8_lossy(&file)
        .matches("ADVANCED_FACE(")
        .count() as u64;
    let mut tagged = 0;
    for region in &sidecar.regions {
        ensure(region.first_face == tagged, || {
            format!("{region:?} does not begin at face {tagged}")
        })?;
        tagged += region.faces;
    }
    ensure(faces > 0 && [sidecar.facets, tagged] == [faces; 2], || {
        format!(
            "{tagged} of {} faces have a tag where the file has {faces}",
            sidecar.facets
        )
    })?;
    let measured = sidecar.regions.iter();
    let measured = measured.filter(|region| region.tag == ProvenanceTag::Measured);
    let measured: u64 = measured.map(|region| region.faces).sum();
    ensure(measured == 1, || {
        format!("{measured} faces are measured where reconstruction measured one")
    })
}

/// What an exact export measures of its kernel.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Measured {
    /// What the kernel states of itself.
    pub kernel: ExactKernelRecord,
    /// The time from the first wish for the kernel until it could start a solid, in milliseconds.
    pub cold_start_ms: f64,
    /// The most memory that the kernel's process or module held during the export.
    pub peak_bytes: u64,
}

/// Exports with a kernel that nothing has started yet, and gives what the export recorded of it. The caller, who has the built files, compares the digest and the size with them.
///
/// # Errors
/// Returns what was not measured or is out of bounds.
pub async fn measurements_recorded(rig: &dyn Rig) -> Checked<Measured> {
    rig.fresh().await?;
    let steps = vec![Step::Run, Step::Report];
    let log = complete(rig, &job(&filleted(), Supply::Shipped, &[], steps)?).await?;
    let [report] = reports(&log)?;
    let (record, _) = stepped(rig, &report).await?;
    let line = log.iter().find_map(|line| line.strip_prefix("measured "));
    let measured: Measured = serde_json::from_str(line.ok_or("nothing was measured")?)
        .map_err(|error| error.to_string())?;
    ensure(measured.kernel == record, || {
        format!("{:?} was measured and {record:?} exported", measured.kernel)
    })?;
    let took = measured.cold_start_ms;
    ensure(took > 0.0 && took.is_finite(), || {
        format!("a cold start of {took} ms")
    })?;
    // A kernel holds at least its own code, and the stage plans for no more than it declares.
    let peak = measured.peak_bytes;
    ensure((1 << 20..=EXACT_MEMORY).contains(&peak), || {
        format!("a peak of {peak} bytes where the stage plans for {EXACT_MEMORY}")
    })?;
    Ok(measured)
}

/// The gate on the tessellation runs in the export's own boundary, and one that hangs or dies on a sound solid blocks the file (`A-012`).
///
/// # Errors
/// Returns the first difference.
pub async fn exact_gate_ends(rig: &dyn Rig) -> Checked {
    let isolates = rig.traits().isolates;
    for (act, words) in [(Act::Dies, "the worker died"), (Act::Hangs, LATE)] {
        if act == Act::Dies && !isolates {
            continue;
        }
        let told = |error: String| format!("a gate that ends badly ({act:?}): {error}");
        rig.fresh().await?;
        let steps = vec![
            Step::Run,
            Step::Report,
            Step::Heal,
            Step::Export(ExportFormat::Step),
            Step::Report,
        ];
        let acts = [("gate", act.clone())];
        let scenario = hurried(job(&bored(), Supply::Shipped, &acts, steps)?);
        let log = complete(rig, &scenario).await.map_err(told)?;
        let [blocked, passed] = reports(&log)?;
        awaits(&blocked, "gate", words).map_err(told)?;
        if isolates {
            let at = find(&log, "exact gate", 0)?;
            ended_boundary(rig, &log, at).map_err(told)?;
        }
        // The solid itself is sound, so it passes once the gate comes to its end.
        stepped(rig, &passed).await.map_err(told)?;
    }
    // Row 13: the whole application dies while the gate judges.
    rig.fresh().await?;
    let acts = [("gate", Act::Hangs)];
    let scenario = job(&bored(), Supply::Shipped, &acts, vec![Step::Run])?;
    let app = rig.start(&scenario).await?;
    rig.wait(app, "hang exact", 0).await?;
    let from = rig.log().await?.len();
    rig.kill(app).await?;
    let relaunched = again(&bored(), Supply::Shipped, &[], vec![Step::Report])?;
    let app = rig.start(&relaunched).await?;
    let log = finish(rig, app, from).await?;
    let [report] = reports(&log)?;
    awaits(&report, "gate", "the process died")
}
