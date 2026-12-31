//! What the user can do about a job that has stopped, as every shell shows it (`A-008`, `A-042`, `A-048`, `A-064`).

use core_contracts::artefact::decode;
use core_contracts::choices::{Question, UserChoices};
use core_contracts::names::{ExportFormat, Route};
use orchestrator::recovery::Goal;
use orchestrator::supervisor::Offer;
use serde::Serialize;

use crate::session::{Session, Status};

/// One thing that the user can do. A shell shows the words, and hands the action back once they are chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Way {
    /// What [`Session::take`] takes.
    pub action: String,
    /// What the user reads.
    pub words: String,
}

/// The ways that an offer of the orchestrator opens. One that needs another choice of the user first opens none, since the job's diagnostic names that choice and the user submits the job again.
fn ways(offer: &Offer) -> Vec<Way> {
    let way = |action: &str, words: String| Way {
        action: action.to_owned(),
        words,
    };
    match offer {
        Offer::Rerun => vec![way("rerun", "Try again".to_owned())],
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
        Offer::Answer(Question::ExtrusionDepth)
        | Offer::LongerLimit(_)
        | Offer::Reclaim
        | Offer::Supply(_)
        | Offer::DiagnosticGeometry { .. }
        | Offer::Bundle
        | Offer::Restart => Vec::new(),
    }
}

impl Session {
    /// What the user can do about the job as it stands.
    pub(crate) async fn ways(&self) -> Result<Vec<Way>, String> {
        let offers = self.orchestrator.offers(&self.job).await;
        let offers = offers.map_err(|error| error.to_string())?;
        let mut ways: Vec<Way> = Vec::new();
        for way in offers.iter().flat_map(ways) {
            // The first words for an action name its reason best.
            if ways.iter().all(|own| own.action != way.action) {
                ways.push(way);
            }
        }
        Ok(ways)
    }

    /// What the user has said about the shape so far.
    async fn said_so_far(&self) -> Result<UserChoices, String> {
        let manifest = self.job.manifest();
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
        if self.ways().await?.iter().all(|way| way.action != action) {
            return Err(format!("the job does not offer {action}"));
        }
        let (orchestrator, job) = (&self.orchestrator, &self.job);
        let done = match action {
            "rerun" => orchestrator.resume(job, Goal::Export).await,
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
        assert!(ways(&Offer::Bundle).is_empty());
    }
}
