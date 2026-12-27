//! Keeps each optional accelerator off until a measurement on this very host has shown that it is fast enough and gives the right results (`A-080`, `A-037`).
//!
//! Memory mapping has its own gate in `crates/store-native`, since it registers no kernel.

use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::limits::{LimitError, Limits};
use core_contracts::names::StageKind;
use serde::{Deserialize, Serialize};

use crate::dispatch::Permission;
use crate::recovery::CPU;

/// What a stored measurement holds for. Any other value makes a new one due.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostKey {
    /// The build of the application.
    pub build: String,
    /// The operating system with its version.
    pub operating_system: String,
    /// The device.
    pub device: String,
    /// The version of the driver, or of the runtime or execution provider that comes from outside the build. `None` if it cannot be read.
    pub version: Option<String>,
}

/// What is measured.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Subject {
    /// A native backend, by its identifier. It must keep the speed bar and the tolerances.
    Native(String),
    /// The portable GPU backend. It has no speed bar and must keep the tolerances (`A-077`).
    Portable(String),
    /// Four CPU workers against one.
    Multicore,
}

impl Subject {
    /// The name under which a journal keeps the measurement.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::Native(id) => format!("native-{id}"),
            Self::Portable(id) => format!("portable-{id}"),
            Self::Multicore => "multicore".to_owned(),
        }
    }
}

/// How far the output of one kernel is from the references, each as a share of the tolerance for its precision.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    /// Against the CPU backend.
    pub cpu: f64,
    /// Against the portable GPU backend, where the host has an adapter and the subject is another backend.
    pub portable: Option<f64>,
}

impl Comparison {
    /// Keeps two shares. One that is no finite number, which the stored text could not hold, becomes the largest one.
    #[must_use]
    pub fn new(cpu: f64, portable: Option<f64>) -> Self {
        let kept = |share: f64| if share.is_finite() { share } else { f64::MAX };
        Self {
            cpu: kept(cpu),
            portable: portable.map(kept),
        }
    }

    /// Whether the kernel keeps its tolerance against both references.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.cpu <= 1.0 && self.portable.is_none_or(|share| share <= 1.0)
    }
}

/// What a finished measurement found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    /// For a native backend, its time as a share of the baseline's. For [`Subject::Multicore`], the throughput of four workers as a multiple of one's. `None` for the portable backend.
    pub ratio: Option<f64>,
    /// Every kernel that was compared. One without comparison inputs is absent and stays unused.
    pub kernels: BTreeMap<String, Comparison>,
    /// The throughput of each quantised kernel as a share of its FP16 form's (`A-057`).
    pub quantised: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stored {
    /// It has begun. If it never finishes, it is not repeated until the key changes.
    Begun(HostKey),
    /// It has finished.
    Done(HostKey, Measured),
}

impl Stored {
    const fn key(&self) -> &HostKey {
        match self {
            Self::Begun(key) | Self::Done(key, _) => key,
        }
    }
}

/// Keeps short texts durably on the host.
pub trait Journal {
    /// The text under `name`, or `None` if there is none.
    fn load<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Option<String>>;

    /// Stores a text. It is durable when this returns.
    fn store<'a>(&'a self, name: &'a str, text: &'a str) -> LocalFuture<'a, Result<(), String>>;
}

/// Runs a measurement in the boundary that a heavy stage would have, under a watchdog of `heartbeat_timeout`.
pub trait Measurer {
    /// Measures `subject`. The error says why the measurement did not finish.
    fn measure<'a>(&'a self, subject: &'a Subject) -> LocalFuture<'a, Result<Measured, String>>;
}

/// Whether a subject may be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// With these kernels. The set is empty for [`Subject::Multicore`].
    On(Permission),
    /// Not on this host, for the reason given.
    Off(String),
}

/// The gate with its bars.
pub struct Gate<'a> {
    journal: &'a dyn Journal,
    override_ratio_max: f64,
    multicore_ratio_min: f64,
}

impl<'a> Gate<'a> {
    /// Reads the bars from the project's thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one of them is missing.
    pub fn new(journal: &'a dyn Journal, limits: &Limits) -> Result<Self, LimitError> {
        Ok(Self {
            journal,
            override_ratio_max: limits.scalar("override_ratio_max", "number")?,
            multicore_ratio_min: limits.scalar("multicore_ratio_min", "number")?,
        })
    }

    async fn load(&self, subject: &Subject, key: &HostKey) -> Option<Stored> {
        let text = self.journal.load(&subject.name()).await?;
        // A record that cannot be read proves nothing, so the measurement is due again.
        let stored: Stored = serde_json::from_str(&text).ok()?;
        (stored.key() == key).then_some(stored)
    }

    async fn save(&self, subject: &Subject, stored: &Stored) -> Result<(), String> {
        let text = serde_json::to_string(stored).map_err(|error| error.to_string())?;
        self.journal.store(&subject.name(), &text).await
    }

    /// Judges `subject` from what is stored, without measuring.
    pub async fn judge(&self, subject: &Subject, key: &HostKey) -> Verdict {
        if key.version.is_none() {
            return Verdict::Off("its version cannot be read".to_owned());
        }
        match self.load(subject, key).await {
            None => Verdict::Off("it has not been measured on this host".to_owned()),
            Some(Stored::Begun(_)) => {
                Verdict::Off("an earlier measurement did not finish".to_owned())
            }
            Some(Stored::Done(_, measured)) => self.weigh(subject, &measured),
        }
    }

    fn weigh(&self, subject: &Subject, measured: &Measured) -> Verdict {
        let kernels = measured.kernels.iter();
        let kernels = kernels.filter(|(_, comparison)| comparison.holds());
        let kernels = Permission::Only(kernels.map(|(kernel, _)| kernel.clone()).collect());
        let met = match (subject, measured.ratio) {
            (Subject::Portable(_), _) => true,
            (Subject::Native(_), Some(ratio)) => ratio <= self.override_ratio_max,
            (Subject::Multicore, Some(ratio)) => ratio >= self.multicore_ratio_min,
            (_, None) => return Verdict::Off("no ratio was measured".to_owned()),
        };
        if met {
            Verdict::On(kernels)
        } else {
            let ratio = measured.ratio.unwrap_or_default();
            Verdict::Off(format!("its ratio of {ratio:.3} misses the bar"))
        }
    }

    /// Whether the subject has to be measured before the next job that could use it.
    pub async fn is_due(&self, subject: &Subject, key: &HostKey) -> bool {
        key.version.is_some() && self.load(subject, key).await.is_none()
    }

    /// Measures `subject` if that is due, and judges it. That the measurement has begun is stored first, so that one which kills or hangs its host is never repeated.
    pub async fn admit(
        &self,
        subject: &Subject,
        key: &HostKey,
        measurer: &dyn Measurer,
    ) -> Verdict {
        if self.is_due(subject, key).await {
            if let Err(reason) = self.save(subject, &Stored::Begun(key.clone())).await {
                return Verdict::Off(format!("the measurement cannot be noted: {reason}"));
            }
            match measurer.measure(subject).await {
                Err(reason) => return Verdict::Off(reason),
                Ok(measured) => {
                    let done = Stored::Done(key.clone(), measured);
                    if let Err(reason) = self.save(subject, &done).await {
                        return Verdict::Off(format!("the measurement cannot be kept: {reason}"));
                    }
                }
            }
        }
        self.judge(subject, key).await
    }

    /// The finished measurement of `subject`, if there is one for `key`.
    pub async fn measured(&self, subject: &Subject, key: &HostKey) -> Option<Measured> {
        match self.load(subject, key).await {
            Some(Stored::Done(_, measured)) => Some(measured),
            _ => None,
        }
    }
}

/// One way in which a heavy stage uses a backend. A weight's identifier names its precision, so another precision is another use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageUse {
    /// The backend.
    pub backend: String,
    /// The stage.
    pub stage: StageKind,
    /// The component that the stage runs, or `None` for its own one.
    pub component: Option<String>,
    /// The weights that the component reads.
    pub weights: Vec<String>,
}

impl StageUse {
    /// The name under which a journal keeps the comparison.
    ///
    /// # Errors
    /// Returns why the use cannot be written as text.
    async fn name(&self) -> Result<String, String> {
        let text = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        let digest = Sha256.digest(&text).await?;
        Ok(format!("stage-{}", ContentAddress::from_digest(digest)))
    }
}

/// Runs a stage on the small input that the application ships for it, in the boundary that a heavy stage has, under a watchdog of `heartbeat_timeout`.
pub trait StageComparer {
    /// Compares the stage's output with those of the reference backends, or returns `None` for a stage that dispatches no kernel. The error says why the comparison did not finish, a missing input included.
    fn compare<'a>(
        &'a self,
        compared: &'a StageUse,
    ) -> LocalFuture<'a, Result<Option<Comparison>, String>>;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum StoredStage {
    /// It has begun. If it never finishes, it is not repeated until the key changes, and the stage does not use the backend.
    Begun(HostKey),
    /// It has finished.
    Done(HostKey, Option<Comparison>),
}

/// Keeps a backend out of each heavy stage whose output it has not been shown to leave within tolerance (`A-037`).
pub struct StageGate {
    /// Where finished comparisons are kept.
    pub journal: Rc<dyn Journal>,
    /// What compares.
    pub comparer: Rc<dyn StageComparer>,
    /// The backends of the host in the order in which a stage tries them, each with what a comparison on it holds for. The CPU backend is the reference and comes after all of them.
    pub backends: Vec<(String, HostKey)>,
}

impl StageGate {
    /// The backend that a stage runs on: the first one that keeps the tolerance, from `wanted` on, or else the CPU backend.
    pub async fn choose(
        &self,
        wanted: &str,
        stage: StageKind,
        component: Option<&str>,
        weights: &[String],
    ) -> String {
        let from = self.backends.iter().skip_while(|(own, _)| own != wanted);
        for (backend, key) in from {
            let own = StageUse {
                backend: backend.clone(),
                stage,
                component: component.map(str::to_owned),
                weights: weights.to_vec(),
            };
            if self.admits(&own, key).await {
                return backend.clone();
            }
        }
        CPU.to_owned()
    }

    /// Whether a stage may use a backend in this way. It is compared first where nothing is stored, and that the comparison has begun is stored before that.
    async fn admits(&self, own: &StageUse, key: &HostKey) -> bool {
        let Ok(name) = own.name().await else {
            return false;
        };
        if key.version.is_none() {
            return false;
        }
        let stored = self.journal.load(&name).await;
        let stored = stored.and_then(|text| serde_json::from_str(&text).ok());
        match stored {
            Some(StoredStage::Done(found, compared)) if found == *key => {
                return compared.is_none_or(|compared| compared.holds());
            }
            Some(StoredStage::Begun(found)) if found == *key => return false,
            _ => {}
        }
        if !self.save(&name, &StoredStage::Begun(key.clone())).await {
            return false;
        }
        let Ok(compared) = self.comparer.compare(own).await else {
            return false;
        };
        let holds = compared.is_none_or(|compared| compared.holds());
        self.save(&name, &StoredStage::Done(key.clone(), compared))
            .await
            && holds
    }

    async fn save(&self, name: &str, stored: &StoredStage) -> bool {
        match serde_json::to_string(stored) {
            Ok(text) => self.journal.store(name, &text).await.is_ok(),
            Err(_) => false,
        }
    }
}
