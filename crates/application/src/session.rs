//! One job as a user runs it, on whatever host a shell has opened. Every shell calls this and only shows what it gives (`A-025`).

use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, Schema, decode};
use core_contracts::choices::RouteReport;
use core_contracts::limits::Limits;
use core_contracts::names::{JobState, StageKind};
use core_contracts::schema::{
    CalibrationResult, Export, Metric, PrintabilityReport, RawInput, SignalDecision,
};
use core_contracts::stage::StageOutput;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};
use solid_engine::settings::SolidLimits;

use crate::LIMITS;
use crate::offers::Way;
use crate::request::{Options, Photo, Store, request};
use crate::weights::Catalogue;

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
}

/// An application that owns one job.
pub struct Session {
    /// The orchestrator, which a shell's host drives.
    pub orchestrator: Orchestrator,
    /// The job.
    pub job: Box<OwnedJob>,
    /// What the build ships for the neural slots.
    pub(crate) catalogue: Catalogue,
    /// The memory in bytes that a heavy stage may hold.
    pub(crate) budget: u64,
}

impl Store for Session {
    fn put<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<ContentAddress, String>> {
        Box::pin(async move {
            let added = self.orchestrator.add_input(&self.job, bytes).await;
            added.map_err(|error| error.to_string())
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

impl Session {
    /// Opens the job of this name, and creates it where the store does not know it. `budget` is that of the orchestrator, which was opened with the digests of `catalogue`.
    ///
    /// # Errors
    /// Returns why the job could not be opened, or that another instance owns it.
    pub async fn open(
        orchestrator: Orchestrator,
        name: &str,
        catalogue: Catalogue,
        budget: u64,
    ) -> Result<Self, String> {
        let id = name.parse().map_err(|_| format!("{name} names no job"))?;
        let opened = orchestrator.open_job(id, false).await;
        let Opened::Owned(job) = opened.map_err(|error| error.to_string())? else {
            return Err("another instance owns the job".to_owned());
        };
        Ok(Self {
            orchestrator,
            job,
            catalogue,
            budget,
        })
    }

    /// Stores the photographs, starts the job, and runs it as far as it goes.
    ///
    /// # Errors
    /// Returns why an input could not be stored or the job not be started or run.
    pub async fn submit(&self, photos: &[Photo], options: &Options) -> Result<Status, String> {
        let limits = Limits::parse(LIMITS).map_err(|error| error.to_string())?;
        let pixels_max = limits.scalar("image_pixels_max", "pixels");
        let pixels_max = pixels_max.map_err(|error| error.to_string())?;
        let solid = SolidLimits::read(&limits).map_err(|error| error.to_string())?;
        let mut request = request(self, photos, options, pixels_max as u64, solid.printer).await?;
        request.components = self.fill(options.component.as_deref()).await?;
        let started = self.orchestrator.start(&self.job, request).await;
        started.map_err(|error| error.to_string())?;
        let ran = self.orchestrator.run(&self.job).await;
        ran.map_err(|error| error.to_string())?;
        self.told().await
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
        if self.job.manifest().state != JobState::ArtefactEvicted {
            status.said = self.said().await?;
        }
        status.ways = self.ways().await?;
        status.measurable = self.is_measurable().await?;
        Ok(status)
    }

    /// What the stages that have ended tell the user about the shape (`A-013`, `A-094`).
    async fn said(&self) -> Result<Vec<String>, String> {
        let manifest = self.job.manifest();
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
        }
        Ok(said)
    }

    /// Whether the job has a solid whose scale nothing has settled yet.
    async fn is_measurable(&self) -> Result<bool, String> {
        let manifest = self.job.manifest();
        let output = |stage| manifest.stages.get(&stage).map(|record| &record.output);
        let Some(StageOutput::Solidification(solid)) = output(StageKind::Solidification) else {
            return Ok(false);
        };
        let settled = match (solid.calibration, output(StageKind::Calibration)) {
            (Some(own), _) => Some(own),
            (None, Some(StageOutput::Calibration(output))) => Some(output.calibration),
            (None, _) => None,
        };
        let Some(settled) = settled else {
            return Ok(false);
        };
        let result: CalibrationResult = self.artefact(settled.address()).await?;
        Ok(result.scale().is_none())
    }

    pub(crate) async fn artefact<T: Schema>(&self, address: ContentAddress) -> Result<T, String> {
        let bytes = self.read(address).await?;
        decode(&bytes).map_err(|error| error.to_string())
    }

    /// Why calibration took no scale from the signals that it was given, where it says.
    async fn refusals(&self) -> Vec<String> {
        let manifest = self.job.manifest();
        let record = manifest.stages.get(&StageKind::Calibration);
        let Some(StageOutput::Calibration(output)) = record.map(|record| &record.output) else {
            return Vec::new();
        };
        let Ok(bytes) = self.read(output.calibration.address()).await else {
            return Vec::new();
        };
        let Ok(
            CalibrationResult::Unsettled { verdicts }
            | CalibrationResult::Conflicting { verdicts, .. },
        ) = decode::<CalibrationResult>(&bytes)
        else {
            return Vec::new();
        };
        verdicts
            .into_iter()
            .filter_map(|verdict| match verdict.decision {
                SignalDecision::Refused { reason } => Some(reason),
                SignalDecision::Provisional { .. } => {
                    Some("the scale is provisional until the object is built".to_owned())
                }
                SignalDecision::Accepted { .. } => None,
            })
            .collect()
    }

    /// How the job stands.
    #[must_use]
    pub fn status(&self) -> Status {
        let manifest = self.job.manifest();
        Status {
            state: manifest.state.name(),
            ended: manifest.stages.keys().map(|stage| stage.name()).collect(),
            diagnostic: manifest
                .diagnostic
                .or_else(|| self.job.last_failure())
                .map(|diagnostic| diagnostic.reason),
            said: Vec::new(),
            ways: Vec::new(),
            measurable: false,
        }
    }

    /// Whether the job has finished and holds its export.
    #[must_use]
    pub fn completed(&self) -> bool {
        self.job.manifest().state == JobState::Completed
    }

    /// The record of the finished export.
    ///
    /// # Errors
    /// Returns that there is none or why it cannot be read.
    pub async fn export_record(&self) -> Result<Export, String> {
        let manifest = self.job.manifest();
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
        let manifest = self.job.manifest();
        let listed = manifest.artefacts.get(&address);
        let listed = listed.ok_or("the job does not hold that file")?;
        let bytes = self.orchestrator.store().read(listed).await;
        bytes.map_err(|error| error.to_string())
    }
}
