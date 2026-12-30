//! Fills each neural slot of a job from what the build ships (`A-030`, `A-122`).

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use core_contracts::artefact::ArtefactRef;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, Segmenter, SegmenterImage, contract_version,
};
use core_contracts::names::ComponentKind;
use core_contracts::schema::{Click, Mask};
use core_contracts::stage::{ComponentChoice, StageContext, StageError};
use serde::{Deserialize, Serialize};

use crate::governor::Precision;

/// The slots that a neural component can fill: those of the Phase 1 component table, and the two of the custom models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Slot {
    /// Masking without clicks.
    AutomaticMasking,
    /// Masking guided by clicks.
    ClickGuidedMasking,
    /// Generation from one photograph.
    SingleImage,
    /// A relief from a lighting stack.
    Relief,
    /// Generation from a small photo set (`A-031`).
    SparseView,
    /// Parametric parts (`A-068`).
    Parametric,
}

/// When a component is taken without the user naming it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    /// It fills the slot wherever it is shipped and fits.
    Default,
    /// It takes the default's place where that one is not shipped or does not fit.
    Alternative,
    /// Only the user selects it.
    Selected,
}

/// One converted form of a component's weights.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Form {
    /// The precision of its weights.
    pub precision: Precision,
    /// The exact identifiers of its files, in the order in which they load.
    pub weights: Vec<String>,
    /// The memory in bytes that a run with it peaks at with the smallest tiles. [`Bounds::left_for_weights`](crate::governor::Bounds::left_for_weights) makes a budget comparable with it.
    pub peak: u64,
}

/// A component that the build ships, with a quality on the slot's metric of the baseline report, where more is better.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shipped {
    /// The component's identifier.
    pub id: String,
    /// The slot that it fills.
    pub slot: Slot,
    /// When it is taken.
    pub role: Role,
    /// Its score in the baseline report.
    pub score: f64,
    /// The backends whose output of it left the parity tolerance on any target, so that no build runs it there (`A-066`).
    pub barred: BTreeSet<String>,
    /// Its forms.
    pub forms: Vec<Form>,
}

/// What the build ships for the neural slots. A slot without an entry is filled by its weight-free component.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SlotTable {
    /// The components. No uncleared or losing one is among them.
    pub shipped: Vec<Shipped>,
}

/// The component of a slot, and what the user is told about the choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filled {
    /// The choice for the job's request.
    pub choice: ComponentChoice,
    /// Why a component that the build ships, or that the user selected, does not run.
    pub notice: Option<String>,
}

impl Slot {
    /// The identifier of the slot's weight-free component.
    #[must_use]
    pub const fn weight_free(self) -> &'static str {
        match self {
            Self::AutomaticMasking | Self::ClickGuidedMasking => "graph-cut-segmenter",
            Self::SingleImage => "silhouette-inflation",
            Self::Relief => "photometric-stereo",
            Self::SparseView => "silhouette-carving",
            Self::Parametric => "contour-extrusion",
        }
    }
}

impl Shipped {
    /// The largest form at or below `precision` that the budget holds, or else the largest smaller one.
    fn form(&self, precision: Precision, budget: u64) -> Option<&Form> {
        let fits = |form: &&Form| form.peak <= budget;
        let own = self.forms.iter().filter(fits);
        own.clone()
            .filter(|form| form.precision <= precision)
            .max_by_key(|form| form.precision)
            .or_else(|| own.min_by_key(|form| form.precision))
    }
}

impl SlotTable {
    /// The backends that are barred from each weight, by its exact identifier, for [`GraphRuntime::barring`](crate::inference::GraphRuntime::barring).
    #[must_use]
    pub fn bars(&self) -> BTreeMap<String, BTreeSet<String>> {
        let barred = self.shipped.iter().filter(|own| !own.barred.is_empty());
        barred
            .flat_map(|own| {
                let weights = own.forms.iter().flat_map(|form| &form.weights);
                weights.map(|weight| (weight.clone(), own.barred.clone()))
            })
            .collect()
    }

    /// Fills a slot: with what the user selected, or else with the slot's default, or else with the best alternative, each only where the memory budget holds its pinned peak, and with the weight-free component where nothing else is left.
    #[must_use]
    pub fn fill(
        &self,
        slot: Slot,
        selected: Option<&str>,
        precision: Precision,
        budget: u64,
    ) -> Filled {
        let own = || self.shipped.iter().filter(move |entry| entry.slot == slot);
        let taken = |entry: &Shipped, notice: Option<String>| {
            let form = entry.form(precision, budget)?;
            Some(Filled {
                choice: ComponentChoice {
                    id: entry.id.clone(),
                    weights: form.weights.clone(),
                    without_weight: Some(slot.weight_free().to_owned()),
                },
                notice,
            })
        };
        let mut notice = None;
        if let Some(id) = selected.filter(|id| *id != slot.weight_free()) {
            let entry = own().find(|entry| entry.id == id);
            if let Some(filled) = entry.and_then(|entry| taken(entry, None)) {
                return filled;
            }
            notice = Some(match entry {
                Some(_) => format!("{id} needs more memory than this device has free."),
                None => format!("This build does not contain {id}."),
            });
        }
        if selected != Some(slot.weight_free()) {
            let mut order: Vec<&Shipped> =
                own().filter(|entry| entry.role != Role::Selected).collect();
            order.sort_by(|one, two| {
                let rank = |entry: &Shipped| entry.role != Role::Default;
                rank(one)
                    .cmp(&rank(two))
                    .then(two.score.total_cmp(&one.score))
            });
            for entry in &order {
                if let Some(filled) = taken(entry, notice.clone()) {
                    return filled;
                }
            }
            if let (Some(first), None) = (order.first(), &notice) {
                notice = Some(format!(
                    "{} needs more memory than this device has free, so {} runs without a neural weight.",
                    first.id,
                    slot.weight_free()
                ));
            }
        }
        Filled {
            choice: ComponentChoice {
                id: slot.weight_free().to_owned(),
                weights: Vec::new(),
                without_weight: None,
            },
            notice,
        }
    }
}

/// Whether an engine may run the larger tier of a custom model: every desktop and native host does, and no mobile browser (`A-070`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// The larger checkpoint where it is shipped, and otherwise the mobile one.
    Larger,
    /// The mobile checkpoint alone.
    Mobile,
}

impl SlotTable {
    /// What of a build a host may run. The larger tier of a custom model fills its slot as the default and the mobile one takes its place, so a host that may not run the larger one sees only the other.
    #[must_use]
    pub fn on(&self, tier: Tier) -> Self {
        let custom = |slot| matches!(slot, Slot::SparseView | Slot::Parametric);
        let kept = self.shipped.iter().filter(|entry| {
            tier == Tier::Larger || !custom(entry.slot) || entry.role != Role::Default
        });
        Self {
            shipped: kept.cloned().collect(),
        }
    }
}

/// The segmenters of a build. Each attempt runs the one that its job names, or else the first.
#[derive(Clone)]
pub struct Segmenters(pub Vec<Rc<dyn Segmenter>>);

impl Component for Segmenters {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "segmenter-slot".to_owned(),
            contract: contract_version(ComponentKind::Segmenter),
        }
    }
}

impl Segmenter for Segmenters {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        let named = context.component();
        let named = named.and_then(|id| self.0.iter().find(|own| own.info().id == id));
        match named.or_else(|| self.0.first()) {
            Some(own) => own.segment(context, image, clicks),
            None => Box::pin(async {
                Err(StageError::Artefact(
                    "this build has no segmenter".to_owned(),
                ))
            }),
        }
    }
}
