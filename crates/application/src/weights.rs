//! The neural components that a build ships, and the download of their weights when the user asks for it (`A-024`, `A-030`, `A-122`).

use std::collections::BTreeMap;

use artefact_store::store::WeightAnchor;
use core_contracts::artefact::ContentAddress;
use core_contracts::names::StageKind;
use core_contracts::stage::ComponentChoice;
use orchestrator::governor::Precision;
use orchestrator::registry::Registry;
use orchestrator::slots::{Slot, SlotTable};
use serde::{Deserialize, Serialize};

use crate::session::Session;

/// The address of the registry of weights that every build carries (`configs/registry.json`).
const REGISTRY: &str = include_str!("../../../configs/registry.json");

#[derive(Deserialize)]
struct Place {
    address: Option<String>,
}

/// The address of the registry of weights, or `None` while none is published.
///
/// # Errors
/// Returns what is wrong with the file that the build carries.
pub fn registry() -> Result<Option<String>, String> {
    let place: Place = serde_json::from_str(REGISTRY).map_err(|error| error.to_string())?;
    Ok(place.address)
}

#[derive(Deserialize)]
struct Anchors {
    weights: BTreeMap<String, Vec<ContentAddress>>,
}

/// What the build ships for the neural slots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalogue {
    table: SlotTable,
    anchors: Vec<WeightAnchor>,
}

impl Catalogue {
    /// Reads the two files that `scripts/build_dist.py` writes into every bundle: the components with their forms, and the digests by which a weight is trusted (`A-105`).
    ///
    /// # Errors
    /// Returns what is wrong with a file, or a form whose weight has no digests.
    pub fn read(slots: &str, anchor: &str) -> Result<Self, String> {
        let table: SlotTable = serde_json::from_str(slots).map_err(|error| error.to_string())?;
        let anchors: Anchors = serde_json::from_str(anchor).map_err(|error| error.to_string())?;
        let forms = table.shipped.iter().flat_map(|entry| &entry.forms);
        for weight in forms.flat_map(|form| &form.weights) {
            if !anchors.weights.contains_key(weight) {
                return Err(format!("the build has no digests for {weight}"));
            }
        }
        let anchors = anchors.weights.into_iter();
        let anchors = anchors.map(|(identifier, chunks)| WeightAnchor { identifier, chunks });
        Ok(Self {
            table,
            anchors: anchors.collect(),
        })
    }

    /// The digests that an orchestrator checks weights against.
    #[must_use]
    pub fn anchors(&self) -> Vec<WeightAnchor> {
        self.anchors.clone()
    }
}

/// A neural component that the user can choose for one photograph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Offered {
    /// Its identifier.
    pub id: String,
    /// Whether its weights are stored, so that it runs without a download.
    pub stored: bool,
    /// The identifiers of its weights whose download failed, each of which the user can ask for again (`A-118`).
    pub failed: Vec<String>,
}

/// The form of a component that this device can hold, as a job names it.
fn chosen(catalogue: &Catalogue, id: &str, budget: u64) -> Result<ComponentChoice, String> {
    let filled = catalogue
        .table
        .fill(Slot::SingleImage, Some(id), Precision::Int8, budget);
    if filled.choice.id == id {
        Ok(filled.choice)
    } else {
        Err(filled
            .notice
            .unwrap_or_else(|| format!("{id} does not run here.")))
    }
}

impl Session {
    async fn is_stored(&self, choice: &ComponentChoice) -> Result<bool, String> {
        for weight in &choice.weights {
            let anchors = self.orchestrator.anchors().iter();
            let anchor = anchors.clone().find(|anchor| anchor.identifier == *weight);
            let anchor = anchor.ok_or_else(|| format!("the build has no digests for {weight}"))?;
            let stored = self.orchestrator.store().has_weight(anchor).await;
            if !stored.map_err(|error| error.to_string())? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The neural components for one photograph that this device can hold.
    ///
    /// # Errors
    /// Returns the store's refusal to look.
    pub async fn components(&self) -> Result<Vec<Offered>, String> {
        let queue = self.orchestrator.queue().await;
        let queued = queue.map_err(|error| error.to_string())?.weights();
        let budget = self.budget();
        let mut offered = Vec::new();
        for entry in &self.catalogue.table.shipped {
            if entry.slot != Slot::SingleImage {
                continue;
            }
            if let Ok(choice) = chosen(&self.catalogue, &entry.id, budget) {
                let failed = choice
                    .weights
                    .iter()
                    .filter(|weight| queued.contains(*weight));
                offered.push(Offered {
                    id: entry.id.clone(),
                    failed: failed.cloned().collect(),
                    stored: self.is_stored(&choice).await?,
                });
            }
        }
        Ok(offered)
    }

    /// The component that a job runs where the user named `id`, or the best one whose weights are stored where they named none. An empty map leaves the slot to the component without weights.
    pub(crate) async fn fill(
        &self,
        id: Option<&str>,
    ) -> Result<BTreeMap<StageKind, ComponentChoice>, String> {
        let choice = match id {
            Some(id) if id == Slot::SingleImage.weight_free() => None,
            Some(id) => Some(chosen(&self.catalogue, id, self.budget())?),
            None => {
                let filled = self.catalogue.table.fill(
                    Slot::SingleImage,
                    None,
                    Precision::Int8,
                    self.budget(),
                );
                let stored = self.is_stored(&filled.choice).await?;
                (stored && !filled.choice.weights.is_empty()).then_some(filled.choice)
            }
        };
        Ok(choice
            .map(|choice| (StageKind::Reconstruction, choice))
            .into_iter()
            .collect())
    }

    /// Fetches each weight of a component that is not stored, once, because the user asked for it.
    ///
    /// # Errors
    /// Returns that this device cannot hold the component, or, by its identifier, each weight that was not stored and why.
    pub async fn download(&self, registry: &dyn Registry, id: &str) -> Result<(), String> {
        let choice = chosen(&self.catalogue, id, self.budget())?;
        let mut missing = Vec::new();
        for weight in &choice.weights {
            let anchors = self.orchestrator.anchors().iter();
            let anchor = anchors.clone().find(|anchor| anchor.identifier == *weight);
            let anchor = anchor.ok_or_else(|| format!("the build has no digests for {weight}"))?;
            let stored = self.orchestrator.store().has_weight(anchor).await;
            if !stored.map_err(|error| error.to_string())? {
                missing.push(weight);
            }
        }
        let mut failures = Vec::new();
        for weight in missing {
            if let Err(failure) = self.retry(registry, weight).await {
                failures.push(failure);
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    /// Fetches one weight, once, because the user asked for it. A failure keeps its identifier for another try.
    ///
    /// # Errors
    /// Returns, by its identifier, why the weight was not stored.
    pub async fn retry(&self, registry: &dyn Registry, weight: &str) -> Result<(), String> {
        let queue = self.orchestrator.queue().await;
        let queue = queue.map_err(|error| error.to_string())?;
        let job = self.job();
        let fetched = self
            .orchestrator
            .download(registry, &queue, &job, weight)
            .await;
        fetched.map_err(|error| format!("{weight}: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOTS: &str = r#"{"shipped": [{"id": "triposr", "slot": "single-image", "role": "alternative", "score": 1.0, "barred": [], "forms": [{"precision": "int8", "weights": ["triposr/triplane@int8"], "peak": 100}]}]}"#;

    #[test]
    fn a_weight_without_digests_is_refused() {
        let digests = "ab".repeat(32);
        let anchor = format!(r#"{{"weights": {{"triposr/triplane@int8": ["{digests}"]}}}}"#);
        let catalogue = Catalogue::read(SLOTS, &anchor).unwrap();
        assert_eq!(catalogue.anchors().len(), 1);
        assert!(Catalogue::read(SLOTS, r#"{"weights": {}}"#).is_err());
        let choice = chosen(&catalogue, "triposr", 100).unwrap();
        assert_eq!(choice.weights, ["triposr/triplane@int8"]);
        assert_eq!(
            choice.without_weight.as_deref(),
            Some("silhouette-inflation")
        );
        // A device with less memory than the weight needs is told so.
        assert!(
            chosen(&catalogue, "triposr", 99)
                .unwrap_err()
                .contains("memory")
        );
    }

    /// A registry is named with its revision, so that nothing published there later changes what a build fetches.
    #[test]
    fn the_build_names_one_revision_of_a_secure_registry() {
        let place = registry().unwrap().unwrap();
        assert!(place.starts_with("https://"));
        let revision = place.rsplit('/').next().unwrap();
        assert!(revision.len() == 40 && revision.bytes().all(|digit| digit.is_ascii_hexdigit()));
    }
}
