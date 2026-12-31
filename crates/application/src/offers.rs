//! What the user can do about a job that has stopped, as every shell shows it (`A-008`, `A-042`, `A-048`, `A-064`).

use artefact_store::inventory::Inventory;
use artefact_store::store::StoreError;
use core_contracts::artefact::decode;
use core_contracts::choices::{Question, UserChoices};
use core_contracts::names::{ExportFormat, JobState, Route};
use orchestrator::bundle::{BundleError, Sink, Source};
use orchestrator::recovery::Goal;
use orchestrator::supervisor::{Deletion, Offer};
use serde::Serialize;

use crate::session::{NO_JOB, Session, Status};

/// One thing that the user can do. A shell shows the words, and hands the action back once they are chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Way {
    /// What [`Session::take`] takes.
    pub action: String,
    /// What the user reads.
    pub words: String,
    /// The name of the file that it gives, which a shell saves with [`Session::save`]. Without one the shell calls [`Session::take`].
    pub file: Option<&'static str>,
}

const LONGER: &str = "longer-limit";
const DIAGNOSTIC: &str = "diagnostic";
const BUNDLE: &str = "bundle";
/// Shows what the user can delete, which every shell offers at any time (`A-100`).
const STORAGE: &str = "storage";
const UNUSED: &str = "delete-unused";
const WEIGHT: &str = "delete-weight-";
const JOB: &str = "delete-job-";
const SURE: &str = "sure-";

fn refusal(error: BundleError) -> String {
    match error {
        BundleError::Stream(reason) | BundleError::Refused(reason) => reason,
        BundleError::UnknownWeight(weight) => {
            format!("the job needs the model file {weight}, which this application does not know")
        }
        BundleError::Job(error) => error.to_string(),
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// Everything that the user can delete, with its size (`A-100`, `A-164`). `own` is the job that the application shows.
fn reclaimable(held: &Inventory, own: &str) -> Vec<Way> {
    let way = |action: String, words| Way {
        action,
        words,
        file: None,
    };
    let mut open = Vec::new();
    for job in &held.jobs {
        let which = if job.job.to_string() == own {
            "this job"
        } else {
            "an earlier job"
        };
        open.push(way(
            format!("{JOB}{}", job.job),
            format!(
                "Delete {which} with its photographs and files: {}, of which nothing else needs {}",
                megabytes(job.size),
                megabytes(job.freed)
            ),
        ));
    }
    for weight in &held.weights {
        open.push(way(
            format!("{WEIGHT}{}", weight.identifier),
            format!(
                "Delete the model file {}, which can be downloaded again: {}",
                weight.identifier,
                megabytes(weight.size)
            ),
        ));
    }
    if !held.unreferenced.is_empty() {
        let size = held.unreferenced.iter().map(|(_, size)| size).sum();
        let warning = if held.uncertain() {
            ", though a job whose record is damaged may need them"
        } else {
            ""
        };
        open.push(way(
            UNUSED.to_owned(),
            format!(
                "Delete the files that no job uses{warning}: {}",
                megabytes(size)
            ),
        ));
    }
    open
}

/// The ways that an offer of the orchestrator opens. One that needs another choice of the user first opens none, since the job's diagnostic names that choice and the user submits the job again.
fn ways(offer: &Offer) -> Vec<Way> {
    let way = |action: &str, words: String| Way {
        action: action.to_owned(),
        words,
        file: None,
    };
    let saved = |action: &str, words: &str, file| Way {
        file: Some(file),
        ..way(action, words.to_owned())
    };
    match offer {
        Offer::LongerLimit(_) => vec![way(
            LONGER,
            "Try again, and allow twice as much time".to_owned(),
        )],
        Offer::Reclaim => vec![
            way(STORAGE, "Free storage".to_owned()),
            way("rerun", "Try again".to_owned()),
        ],
        Offer::DiagnosticGeometry { unitless } => {
            let units = if *unitless { " without units" } else { "" };
            let words = format!("Save the shape as diagnostic data{units}, which is not printable");
            vec![saved(DIAGNOSTIC, &words, "shape.p2s-diagnostic")]
        }
        Offer::Bundle => vec![saved(
            BUNDLE,
            "Save the job, to go on with it on a device that has more memory",
            "job.p2s-job",
        )],
        Offer::Supply(_) | Offer::Rerun => vec![way("rerun", "Try again".to_owned())],
        Offer::PrintableExport => vec![way("export-stl", "Save it as an STL file".to_owned())],
        Offer::Faceted { lost } => {
            let of = if lost.is_empty() {
                String::new()
            } else {
                format!(", which only approximates: {}", lost.join(", "))
            };
            vec![way(
                "export-stl",
                format!("Save a mesh in place of the exact file{of}"),
            )]
        }
        Offer::OrganicHandoff => vec![way(
            "organic",
            "Make an organic solid of these photographs instead".to_owned(),
        )],
        Offer::ThickenedRebuild { warning } => vec![way(
            "thicken",
            format!("Rebuild it as a thickened shell. {warning}"),
        )],
        Offer::Answer(Question::SparseViewRoute) => vec![way(
            "accept-sparse-view",
            "Make it from a few photographs, and let the application invent what they do not show"
                .to_owned(),
        )],
        Offer::Answer(Question::ReliefShape { shapes }) => (0..*shapes)
            .map(|shape| {
                way(
                    &format!("relief-{shape}"),
                    format!("Take relief shape {}", shape + 1),
                )
            })
            .collect(),
        // The first waits for a number that the user enters, and the second for the end of the application.
        Offer::Answer(Question::ExtrusionDepth) | Offer::Restart => Vec::new(),
    }
}

impl Session {
    /// What the user can do about the job as it stands.
    pub(crate) async fn ways(&self) -> Result<Vec<Way>, String> {
        let offers = self.orchestrator.offers(&self.job()).await;
        let offers = offers.map_err(|error| error.to_string())?;
        let mut open: Vec<Way> = Vec::new();
        for way in offers.iter().flat_map(ways) {
            // The first words for an action name its reason best.
            if open.iter().all(|own| own.action != way.action) {
                open.push(way);
            }
        }
        let job = self.job();
        let manifest = job.manifest();
        // An earlier run of the application ended while no stage was running.
        let waits = manifest.request.is_some()
            && manifest.state == JobState::Running
            && job.last_failure().is_none()
            && !self.is_measurable().await?;
        // Storage refused the photographs themselves, so the user hands them in again.
        if manifest.request.is_none() {
            open.retain(|way| way.action != "rerun");
        }
        if open.is_empty() && waits {
            open.push(Way {
                action: "rerun".to_owned(),
                words: "Go on with the job".to_owned(),
                file: None,
            });
        }
        Ok(open)
    }

    async fn held(&self) -> Result<Inventory, String> {
        let held = self.orchestrator.reclaim_list().await;
        held.map_err(|error| error.to_string())
    }

    /// Shows or deletes what the user can reclaim. A job takes its photographs with it, so it is deleted only once the user has confirmed. `None` says that `action` is about something else.
    async fn reclaim(&self, action: &str) -> Result<Option<Status>, String> {
        let is_own = action == STORAGE || action == UNUSED;
        let named = action.strip_prefix(SURE).unwrap_or(action);
        if !is_own && !named.starts_with(WEIGHT) && !named.starts_with(JOB) {
            return Ok(None);
        }
        let held = self.held().await?;
        let own = self.job().manifest().job.to_string();
        let open = reclaimable(&held, &own);
        if action != STORAGE && open.iter().all(|way| way.action != named) {
            return Err(format!("the store does not hold {named}"));
        }
        let refused = |error: StoreError| error.to_string();
        let mut question = None;
        if action == UNUSED {
            for (key, _) in &held.unreferenced {
                let done = self.orchestrator.delete_blob(key, true).await;
                done.map_err(refused)?;
            }
        } else if let Some(identifier) = named.strip_prefix(WEIGHT) {
            let mut weights = held.weights.iter();
            let weight = weights.find(|weight| weight.identifier == identifier);
            if let Some(weight) = weight {
                let done = self.orchestrator.delete_weight(weight, true).await;
                done.map_err(refused)?;
            }
        } else if let Some(name) = named.strip_prefix(JOB) {
            if action == named {
                question = Some(Way {
                    action: format!("{SURE}{named}"),
                    words: "Delete it for good".to_owned(),
                    file: None,
                });
            } else {
                if name == own {
                    // The lock of the job ends with the job itself.
                    drop(self.change_job(async |_| Ok(())).await?);
                }
                let id = name.parse().map_err(|_| format!("{name} names no job"))?;
                let done = self.orchestrator.delete_job(&id, true).await;
                if done.map_err(refused)? == Deletion::OwnedElsewhere {
                    return Err("another window has that job open".to_owned());
                }
            }
        }
        let mut status = self.told().await?;
        if self.job().manifest().request.is_none() {
            status.state = NO_JOB;
        }
        let own = self.job().manifest().job.to_string();
        let mut shown = match question {
            Some(question) => vec![question],
            None => reclaimable(&self.held().await?, &own),
        };
        // What the job itself offers stays within reach.
        shown.append(&mut status.ways);
        status.ways = shown;
        Ok(Some(status))
    }

    /// Writes the file that a way of the job gives.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it could not be written.
    pub async fn save(&self, action: &str, sink: &mut dyn Sink) -> Result<(), String> {
        let open = self.ways().await?;
        if open
            .iter()
            .all(|way| way.action != action || way.file.is_none())
        {
            return Err(format!("the job does not offer {action}"));
        }
        let job = self.job();
        let written = if action == BUNDLE {
            self.orchestrator.export_bundle(&job, sink).await
        } else {
            self.orchestrator.export_diagnostic(&job, sink).await
        };
        written.map_err(refusal)
    }

    /// Takes a job that another device saved, and shows how it stands. The job that the application had stays in the store until the user deletes it.
    ///
    /// # Errors
    /// Returns why the file is refused, in which case the application keeps its job.
    pub async fn bring(&self, source: &mut dyn Source) -> Result<Status, String> {
        self.change_job(async |name| {
            let id = name.parse().map_err(|_| format!("{name} names no job"))?;
            let brought = self.orchestrator.import_bundle(id, source).await;
            brought.map_err(refusal)
        })
        .await?;
        self.told().await
    }

    /// What the user has said about the shape so far.
    async fn said_so_far(&self) -> Result<UserChoices, String> {
        let manifest = self.job().manifest();
        let choices = manifest.request.and_then(|request| request.choices);
        let Some(choices) = choices else {
            return Ok(UserChoices::default());
        };
        let bytes = self.read(choices.address()).await?;
        decode(&bytes).map_err(|error| error.to_string())
    }

    /// Does what the user chose, and runs the job as far as it then goes.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it failed.
    pub async fn take(&self, action: &str) -> Result<Status, String> {
        if let Some(status) = self.reclaim(action).await? {
            return Ok(status);
        }
        if self.ways().await?.iter().all(|way| way.action != action) {
            return Err(format!("the job does not offer {action}"));
        }
        let own = self.job();
        let (orchestrator, job) = (&self.orchestrator, &*own);
        let done = match action {
            "rerun" => orchestrator.resume(job, Goal::Export).await,
            LONGER => {
                if let Some(limit) = job.manifest().exceeded {
                    let twice = orchestrator.limits().get(limit).saturating_mul(2);
                    orchestrator.set_limit(limit, twice);
                }
                orchestrator.resume(job, Goal::Export).await
            }
            "export-stl" => orchestrator.export(job, ExportFormat::Stl).await,
            "thicken" => orchestrator.rebuild_thickened(job).await,
            "organic" => {
                let request = job.manifest().request;
                let views = request.map_or(0, |request| request.images.len());
                let route = if views == 1 {
                    Route::SingleImage
                } else {
                    Route::SparseView
                };
                orchestrator.hand_over(job, route).await
            }
            answer => {
                let mut choices = self.said_so_far().await?;
                match answer.strip_prefix("relief-").map(str::parse) {
                    Some(Ok(shape)) => choices.relief_shape = Some(shape),
                    _ => choices.sparse_view_accepted = true,
                }
                orchestrator.choose(job, &choices).await
            }
        };
        done.map_err(|error| error.to_string())?;
        self.told().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offer_says_what_it_does() {
        let lost = vec!["fillet 1".to_owned()];
        let faceted = &ways(&Offer::Faceted { lost })[0];
        assert_eq!(faceted.action, "export-stl");
        assert!(faceted.words.ends_with("fillet 1"));
        let warning = "It may close.";
        let thicker = &ways(&Offer::ThickenedRebuild { warning })[0];
        assert!(thicker.words.contains(warning));
        let shapes = ways(&Offer::Answer(Question::ReliefShape { shapes: 2 }));
        let actions: Vec<&str> = shapes.iter().map(|way| way.action.as_str()).collect();
        assert_eq!(actions, ["relief-0", "relief-1"]);
        assert!(ways(&Offer::Restart).is_empty());
        assert_eq!(ways(&Offer::Bundle)[0].file, Some("job.p2s-job"));
    }
}
