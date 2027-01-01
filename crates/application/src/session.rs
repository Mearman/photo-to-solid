//! One job as a user runs it, on whatever host a shell has opened. Every shell calls this and only shows what it gives (`A-025`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use artefact_store::manifest::{HaltReport, ImageFault, JobManifest};
use artefact_store::storage::StorageError;
use artefact_store::store::StoreError;
use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, Schema, decode};
use core_contracts::choices::RouteReport;
use core_contracts::limits::Limits;
use core_contracts::names::{ExportFormat, JobState, StageKind};
use core_contracts::schema::{
    CalibrationResult, CompileReport, Diagnostic, Export, Metric, PrintabilityReport, RawInput,
    SignalDecision,
};
use core_contracts::stage::StageOutput;
use orchestrator::job::JobError;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};
use solid_engine::settings::SolidLimits;

use crate::LIMITS;
use crate::offers::Way;
use crate::request::{Options, Photo, Store, request};
use crate::weights::Catalogue;

/// The state of an application that holds no job.
pub(crate) const NO_JOB: &str = "no job yet";
/// What the user is told where no kept record of the last job can be read (`A-103`).
const DAMAGED: &str = "The record of your last job is damaged, so the job cannot be read. Choose its photographs again.";
/// What the user does about memory that only the end of the application frees (`A-114`).
const RESTART: &str = "Close the application and open it again, which frees the memory that a photograph still holds. The job then goes on.";

/// How a job stands.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Status {
    /// The state.
    pub state: &'static str,
    /// The stages that have ended.
    pub ended: Vec<&'static str>,
    /// Why the job went no further, where it says.
    pub diagnostic: Option<String>,
    /// What the user is told about the shape and whether it can be printed, one sentence each.
    pub said: Vec<String>,
    /// What the user can do about a job that has stopped.
    pub ways: Vec<Way>,
    /// Whether the job waits for a length that the user measures on the object.
    pub measurable: bool,
    /// The format that the job exports, which also ends the name of its file.
    pub format: &'static str,
}

/// Measures what one heavy stage may hold, in bytes, from what the host has free (`A-003`).
pub type Budget = Box<dyn Fn() -> u64>;

/// An application that owns one job.
pub struct Session {
    /// The orchestrator, which a shell's host drives.
    pub orchestrator: Orchestrator,
    /// The job, which gives way to another one when the user deletes it or brings one from another device.
    pub(crate) job: RefCell<Rc<OwnedJob>>,
    /// The name that the application gives its jobs.
    pub(crate) name: String,
    /// What the build ships for the neural slots.
    pub(crate) catalogue: Catalogue,
    /// Measures the memory in bytes that a heavy stage may hold.
    budget: Budget,
    /// Whether no kept record of the last job could be read when the application was opened.
    damaged: bool,
    /// The state that a write which storage refused calls for, of the job that is being submitted.
    write_refused: Cell<Option<JobState>>,
}

impl Store for Session {
    fn put<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<ContentAddress, String>> {
        Box::pin(async move {
            let added = self.orchestrator.add_input(&self.job(), bytes).await;
            added.map_err(|error| self.refused(&error))
        })
    }
}

/// The printability report as sentences: each figure with its verdict, and what else there is to say.
fn printability(report: &PrintabilityReport) -> Vec<String> {
    let line = |what: &str, metric: &Metric, unit: &str, scale: f64| {
        let figure = metric.value.map_or(String::new(), |value| {
            let digits = usize::from(!unit.is_empty());
            // Adding zero takes the sign off a zero.
            format!("{:.digits$}{unit}, ", value * scale + 0.0)
        });
        format!("{what}: {figure}{}.", metric.verdict)
    };
    let mut said = vec![
        line("Thinnest wall", &report.wall_thickness, " mm", 1.0),
        line(
            "Unsupported overhang",
            &report.overhang,
            "% of the surface",
            100.0,
        ),
        line("Separate bodies", &report.bodies, "", 1.0),
        line(
            "Angle at which it topples",
            &report.stability,
            " degrees",
            1.0,
        ),
        line(
            "Share of the build volume",
            &report.build_volume,
            "%",
            100.0,
        ),
    ];
    if report.enclosed_voids > 0 {
        said.push(format!("Enclosed voids: {}.", report.enclosed_voids));
    }
    said.extend(
        report
            .notices
            .iter()
            .map(|notice| format!("Note: {notice}.")),
    );
    said
}

/// What the user is told about a job that found too little memory (`A-108`).
fn halted(report: HaltReport) -> String {
    let HaltReport {
        stage,
        peak,
        backend,
        component,
    } = report;
    let component =
        component.map_or_else(String::new, |name| format!(" with the component {name}"));
    format!(
        "the stage {stage} needs about {} bytes of memory, which this device did not give it: {}. It last ran on {backend}{component}",
        peak.bytes, peak.derivation
    )
}

/// A failure in words, with the feature, input, or step that it belongs to (`A-185`).
fn worded(
    Diagnostic {
        reason, subject, ..
    }: Diagnostic,
) -> String {
    match subject {
        Some(subject) if !reason.contains(&subject) => format!("{reason} (at {subject})"),
        _ => reason,
    }
}

/// Why a job stands where it does, as its manifest records it: what storage refused or lost, what memory lacked, or what failed.
fn recorded(manifest: &JobManifest) -> Option<String> {
    let troubles = manifest.troubles.iter();
    let troubles: Vec<String> = troubles
        .map(|(item, error)| format!("{item}: {error}"))
        .collect();
    if !troubles.is_empty() {
        return Some(troubles.join("; "));
    }
    if manifest.state == JobState::Halted {
        return manifest.halt.clone().map(halted);
    }
    // The omission of an exact file stays with the finished job.
    let failure = manifest.diagnostic.clone();
    failure.or(manifest.omitted.clone()).map(worded)
}

/// What the user is told about two signals of which each gives another scale (`A-036`).
fn disagreement(one: f64, other: f64) -> String {
    let percent = (one.max(other) / one.min(other) - 1.0) * 100.0;
    format!(
        "two signals of the scale disagree by {percent:.0}%, so nothing can be exported: correct one of them, or measure a length on the object"
    )
}

/// The name of one of the application's jobs, of which the first has no number.
fn numbered(name: &str, number: u64) -> String {
    if number == 0 {
        name.to_owned()
    } else {
        format!("{name}-{number}")
    }
}

/// The numbers of the jobs of this name that the store holds.
async fn numbers(orchestrator: &Orchestrator, name: &str) -> Result<Vec<u64>, String> {
    let stored = orchestrator.store().jobs_where(|_| true).await;
    let stored = stored.map_err(|error| error.to_string())?;
    let number = |job: String| {
        let rest = job.strip_prefix(name)?;
        let number = rest.strip_prefix('-').map(str::parse);
        number.map_or_else(|| rest.is_empty().then_some(0), Result::ok)
    };
    Ok(stored
        .iter()
        .filter_map(|job| number(job.to_string()))
        .collect())
}

/// Opens a job of this name, and gives `None` where no kept record of it can be read.
async fn readable(orchestrator: &Orchestrator, name: &str) -> Result<Option<OwnedJob>, String> {
    let id = name.parse().map_err(|_| format!("{name} names no job"))?;
    match orchestrator.open_job(id, false).await {
        Ok(Opened::Owned(job)) => Ok(Some(*job)),
        Ok(Opened::ReadOnly(_)) => Err("another instance owns the job".to_owned()),
        Err(JobError::Store(StoreError::Unreadable(_))) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Opens a job, or creates it.
async fn owned(orchestrator: &Orchestrator, name: &str) -> Result<OwnedJob, String> {
    let job = readable(orchestrator, name).await?;
    job.ok_or_else(|| format!("no record of the job {name} can be read"))
}

impl Session {
    /// The job.
    #[must_use]
    pub fn job(&self) -> Rc<OwnedJob> {
        Rc::clone(&self.job.borrow())
    }

    /// Goes on with a job of its own, and gives the one that the application had. `fill` puts the new job into the store under the name that it is given, or leaves that to the opening.
    pub(crate) async fn change_job(
        &self,
        fill: impl AsyncFnOnce(&str) -> Result<(), String>,
    ) -> Result<Rc<OwnedJob>, String> {
        let used = numbers(&self.orchestrator, &self.name).await?;
        let next = numbered(
            &self.name,
            used.into_iter().max().map_or(0, |last| last + 1),
        );
        fill(&next).await?;
        let job = owned(&self.orchestrator, &next).await?;
        Ok(self.job.replace(Rc::new(job)))
    }

    /// Opens the newest job of this name, and creates it where the store does not know one. The orchestrator was opened with the digests of `catalogue`, and takes its `budget` anew before each run.
    ///
    /// # Errors
    /// Returns why the job could not be opened, or that another instance owns it.
    pub async fn open(
        orchestrator: Orchestrator,
        name: &str,
        catalogue: Catalogue,
        budget: Budget,
    ) -> Result<Self, String> {
        let number = numbers(&orchestrator, name).await?.into_iter().max();
        let number = number.unwrap_or(0);
        let last = readable(&orchestrator, &numbered(name, number)).await?;
        let damaged = last.is_none();
        let job = match last {
            Some(job) => job,
            // The damaged job stays in the store until the user deletes it.
            None => owned(&orchestrator, &numbered(name, number + 1)).await?,
        };
        Ok(Self {
            orchestrator,
            job: RefCell::new(Rc::new(job)),
            name: name.to_owned(),
            catalogue,
            budget,
            damaged,
            write_refused: Cell::new(None),
        })
    }

    /// The memory in bytes that a heavy stage may hold now, which the orchestrator keeps to from here on.
    pub(crate) fn budget(&self) -> u64 {
        let budget = (self.budget)();
        self.orchestrator.set_budget(budget);
        budget
    }

    /// Keeps what a write that storage refused makes of the job, and gives the error in words.
    fn refused(&self, error: &JobError) -> String {
        if let JobError::Store(StoreError::Storage { error, .. }) = error {
            let state = match error {
                StorageError::Exhausted => JobState::StorageExhausted,
                _ => JobState::StorageError,
            };
            self.write_refused.set(Some(state));
        }
        error.to_string()
    }

    /// Stores the photographs, starts the job, and runs it as far as it goes.
    ///
    /// # Errors
    /// Returns why an input could not be stored or the job not be started or run.
    pub async fn submit(&self, photos: &[Photo], options: &Options) -> Result<Status, String> {
        self.write_refused.set(None);
        let ran = self.ran(photos, options).await;
        match (ran, self.write_refused.get()) {
            // Storage that takes no write may not take the record of the job either, which then cannot say what became of it (`A-101`).
            (Err(error), Some(state)) => match self.told().await {
                Ok(status) if status.state == state.name() => Ok(status),
                _ => Ok(Status {
                    state: state.name(),
                    diagnostic: Some(error),
                    ..self.status()
                }),
            },
            (ran, _) => {
                ran?;
                self.told().await
            }
        }
    }

    async fn ran(&self, photos: &[Photo], options: &Options) -> Result<(), String> {
        let limits = Limits::parse(LIMITS).map_err(|error| error.to_string())?;
        let pixels_max = limits.scalar("image_pixels_max", "pixels");
        let pixels_max = pixels_max.map_err(|error| error.to_string())?;
        let solid = SolidLimits::read(&limits).map_err(|error| error.to_string())?;
        self.budget();
        for (limit, milliseconds) in options.time_limits.changed() {
            self.orchestrator.set_limit(limit, milliseconds);
        }
        let mut request = request(self, photos, options, pixels_max as u64, solid.printer).await?;
        request.components = self.fill(options.component.as_deref()).await?;
        let started = self.orchestrator.start(&self.job(), request).await;
        started.map_err(|error| self.refused(&error))?;
        let ran = self.orchestrator.run(&self.job()).await;
        ran.map_err(|error| self.refused(&error))?;
        Ok(())
    }

    /// How the job stands that an earlier run of the application left, or `None` where there is none.
    ///
    /// # Errors
    /// Returns why what it holds cannot be read.
    pub async fn standing(&self) -> Result<Option<Status>, String> {
        let manifest = self.job().manifest();
        if manifest.request.is_none() {
            return Ok(self.damaged.then(|| Status {
                state: NO_JOB,
                diagnostic: Some(DAMAGED.to_owned()),
                ..self.status()
            }));
        }
        if let Ok(status) = self.told().await {
            return Ok(Some(status));
        }
        // Something that the job holds cannot be read. Asking for it makes it again, or gives the job the state that names what is lost.
        for stage in manifest.stages.keys() {
            let viewed = self.orchestrator.view(&self.job(), *stage).await;
            viewed.map_err(|error| error.to_string())?;
        }
        self.told().await.map(Some)
    }

    /// How the job stands, with why it went no further, what there is to say of the shape, and what the user can do.
    pub(crate) async fn told(&self) -> Result<Status, String> {
        let mut status = self.status();
        if !self.completed() {
            let why = [status.diagnostic.take()]
                .into_iter()
                .flatten()
                .chain(self.refusals().await)
                .collect::<Vec<_>>();
            status.diagnostic = (!why.is_empty()).then(|| why.join("; "));
        }
        // What is lost cannot be read, and the diagnostic names it.
        let whole = self.job().manifest().state != JobState::ArtefactEvicted;
        if whole {
            status.said = self.said().await?;
        }
        if self
            .job()
            .manifest()
            .images
            .values()
            .any(|fault| *fault == ImageFault::Kept)
        {
            status.said.push(RESTART.to_owned());
        }
        status.ways = self.ways().await?;
        status.measurable = whole && self.is_measurable().await?;
        Ok(status)
    }

    /// What the stages that have ended tell the user about the shape (`A-013`, `A-094`).
    async fn said(&self) -> Result<Vec<String>, String> {
        let manifest = self.job().manifest();
        let output = |stage| manifest.stages.get(&stage).map(|record| &record.output);
        let mut said = Vec::new();
        if let Some(StageOutput::Reconstruction(shape)) = output(StageKind::Reconstruction)
            && let Some(report) = shape.report
        {
            let report: RouteReport = self.artefact(report.address()).await?;
            said.extend(report.route.map(|route| {
                let by = if report.manual { ", as you chose" } else { "" };
                format!("The shape was made by the route {route}{by}.")
            }));
            said.extend(report.notices);
            said.extend(manifest.gave_way.as_ref().map(|component| {
                format!("{component} needed more memory than this device has free, so its stage ran without a neural weight.")
            }));
            let exact = manifest
                .request
                .as_ref()
                .is_some_and(|request| request.format == ExportFormat::Step);
            if exact && shape.part.is_some() {
                said.push("A hybrid as a whole has no exact surfaces, so the STEP file holds only its parametric part. Save it as 3MF or STL to print the whole solid.".to_owned());
            }
            let images = manifest
                .request
                .map_or_else(Vec::new, |request| request.images);
            let mut photographs = Vec::with_capacity(images.len());
            for image in images {
                let raw: RawInput = self.artefact(image.address()).await?;
                photographs.push(raw.image);
            }
            for view in report.views {
                let number = photographs.iter().position(|image| *image == view.image);
                let name = number.map_or("A photograph".to_owned(), |number| {
                    format!("Photograph {}", number + 1)
                });
                said.push(format!(
                    "{name} with the digest {} was {}.",
                    view.image, view.status
                ));
                said.extend(view.diagnostic);
            }
        }
        if let Some(StageOutput::Solidification(solid)) = output(StageKind::Solidification) {
            let report: PrintabilityReport = self.artefact(solid.report.address()).await?;
            said.extend(printability(&report));
            if let Some(compiled) = solid.compilation {
                let compiled: CompileReport = self.artefact(compiled.address()).await?;
                let lost = compiled.faceted_features.join(", ");
                if !lost.is_empty() {
                    said.push(format!(
                        "A mesh of the part only approximates the curved surfaces of: {lost}."
                    ));
                }
            }
        }
        Ok(said)
    }

    /// What the job last judged of its scale: with the solid, which a length measured on the object needs, or before it.
    async fn calibration(&self) -> Result<Option<CalibrationResult>, String> {
        let manifest = self.job().manifest();
        let output = |stage| manifest.stages.get(&stage).map(|record| &record.output);
        let own = match output(StageKind::Solidification) {
            Some(StageOutput::Solidification(solid)) => solid.calibration,
            _ => None,
        };
        let first = match output(StageKind::Calibration) {
            Some(StageOutput::Calibration(output)) => Some(output.calibration),
            _ => None,
        };
        let Some(judged) = own.or(first) else {
            return Ok(None);
        };
        self.artefact(judged.address()).await.map(Some)
    }

    /// Whether the job has a solid whose scale nothing has settled yet.
    pub(crate) async fn is_measurable(&self) -> Result<bool, String> {
        let solid = StageKind::Solidification;
        if !self.job().manifest().stages.contains_key(&solid) {
            return Ok(false);
        }
        let judged = self.calibration().await?;
        Ok(judged.is_some_and(|result| result.scale().is_none()))
    }

    pub(crate) async fn artefact<T: Schema>(&self, address: ContentAddress) -> Result<T, String> {
        let bytes = self.read(address).await?;
        decode(&bytes).map_err(|error| error.to_string())
    }

    /// Why calibration took no scale from the signals that it was given, where it says.
    async fn refusals(&self) -> Vec<String> {
        let (verdicts, pairs) = match self.calibration().await {
            Ok(Some(CalibrationResult::Unsettled { verdicts })) => (verdicts, Vec::new()),
            Ok(Some(CalibrationResult::Conflicting { verdicts, pairs })) => (verdicts, pairs),
            _ => return Vec::new(),
        };
        let scale = |at: u32| match verdicts.get(at as usize)?.decision {
            SignalDecision::Accepted {
                millimetres_per_unit,
            } => Some(millimetres_per_unit),
            _ => None,
        };
        let conflicts: Vec<String> = pairs
            .iter()
            .filter_map(|[one, other]| Some(disagreement(scale(*one)?, scale(*other)?)))
            .collect();
        let refused = verdicts
            .into_iter()
            .filter_map(|verdict| match verdict.decision {
                SignalDecision::Refused { reason } => Some(reason),
                SignalDecision::Provisional { .. } => {
                    Some("the scale is provisional until the object is built".to_owned())
                }
                SignalDecision::Accepted { .. } => None,
            });
        conflicts.into_iter().chain(refused).collect()
    }

    /// How the job stands.
    #[must_use]
    pub fn status(&self) -> Status {
        let manifest = self.job().manifest();
        Status {
            state: manifest.state.name(),
            ended: manifest.stages.keys().map(|stage| stage.name()).collect(),
            diagnostic: recorded(&manifest).or_else(|| self.job().last_failure().map(worded)),
            said: Vec::new(),
            ways: Vec::new(),
            measurable: false,
            format: manifest
                .request
                .as_ref()
                .map_or(ExportFormat::ThreeMf, |request| request.format)
                .name(),
        }
    }

    /// Whether the job has finished and holds its export.
    #[must_use]
    pub fn completed(&self) -> bool {
        self.job().manifest().state == JobState::Completed
    }

    /// The record of the finished export.
    ///
    /// # Errors
    /// Returns that there is none or why it cannot be read.
    pub async fn export_record(&self) -> Result<Export, String> {
        let manifest = self.job().manifest();
        let record = manifest.stages.get(&StageKind::Export);
        let Some(StageOutput::Export(output)) = record.map(|record| &record.output) else {
            return Err("the job has no finished export".to_owned());
        };
        let bytes = self.read(output.export.address()).await?;
        decode(&bytes).map_err(|error| error.to_string())
    }

    /// The bytes of a file that the job holds.
    ///
    /// # Errors
    /// Returns why they cannot be read.
    pub async fn read(&self, address: ContentAddress) -> Result<Vec<u8>, String> {
        let manifest = self.job().manifest();
        let listed = manifest.artefacts.get(&address);
        let listed = listed.ok_or("the job does not hold that file")?;
        let bytes = self.orchestrator.store().read(listed).await;
        bytes.map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use artefact_store::manifest::Item;
    use core_contracts::stage::PeakEstimate;

    use super::*;

    #[test]
    fn a_stopped_job_says_what_it_lacks() {
        let job = "halted".parse().unwrap();
        let mut manifest = JobManifest::new(job);
        assert_eq!(recorded(&manifest), None);
        manifest.state = JobState::Halted;
        manifest.halt = Some(HaltReport {
            stage: StageKind::Reconstruction,
            peak: PeakEstimate {
                bytes: 1234,
                derivation: "two copies of 617 bytes".to_owned(),
            },
            backend: "cpu".to_owned(),
            component: Some("silhouette-carving".to_owned()),
        });
        let told = recorded(&manifest).unwrap();
        for part in ["1234 bytes", "two copies", "cpu", "silhouette-carving"] {
            assert!(told.contains(part), "{told}");
        }
        manifest.troubles = vec![
            (
                Item::Weight("depth".to_owned()),
                "the disk is full".to_owned(),
            ),
            (Item::Record, "no such device".to_owned()),
        ];
        assert_eq!(
            recorded(&manifest).unwrap(),
            "weight depth: the disk is full; the job's state record: no such device"
        );
    }

    #[test]
    fn a_failure_names_its_feature() {
        let failure = |subject: &str| Diagnostic {
            stage: StageKind::Reconstruction,
            reason: "the profile crosses itself".to_owned(),
            subject: Some(subject.to_owned()),
        };
        assert_eq!(
            worded(failure("pocket 2")),
            "the profile crosses itself (at pocket 2)"
        );
        assert_eq!(worded(failure("profile")), "the profile crosses itself");
        assert!(disagreement(1.0, 1.25).contains("by 25%"));
    }
}
