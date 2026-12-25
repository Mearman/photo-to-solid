//! What a harness can do to an application from outside, and the log that it reads.

use artefact_store::manifest::JobManifest;
use artefact_store::storage::Key;
use core_contracts::LocalFuture;
use core_contracts::artefact::decode;

use crate::fixture::JOB;
use crate::scenario::Scenario;

/// The result of one call on a rig.
pub type RigFuture<'a, T> = LocalFuture<'a, Result<T, String>>;

/// One started application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppId(pub u32);

/// What sets one host apart from another in the tests.
#[derive(Clone, Copy, Debug)]
pub struct Traits {
    /// Whether the host is a browser.
    pub browser: bool,
    /// Whether a heavy stage has a boundary that the host can end.
    pub isolates: bool,
    /// Whether that boundary is a process with an identifier.
    pub processes: bool,
    /// The recorder's name of the call that hands an item to the device.
    pub flush: &'static str,
    /// The recorder's name of the call that makes an item visible.
    pub publish: &'static str,
    /// Whether the harness can put the application into the background.
    pub background: bool,
}

/// A harness for one host. The store of a rig outlives its applications.
pub trait Rig {
    /// What sets the host apart.
    fn traits(&self) -> Traits;

    /// Empties the store, the destination, and the log. No application may run.
    fn fresh(&self) -> RigFuture<'_, ()>;

    /// Starts an application on the store.
    fn start<'a>(&'a self, scenario: &'a Scenario) -> RigFuture<'a, AppId>;

    /// Every line of the log so far, of all applications and their boundaries.
    fn log(&self) -> RigFuture<'_, Vec<String>>;

    /// Waits until a line from index `from` on contains `text`, and returns its index. Fails once `app` has ended without one.
    fn wait<'a>(&'a self, app: AppId, text: &'a str, from: usize) -> RigFuture<'a, usize>;

    /// Ends the process or tab of an application as the operating system would, without a word to it. Helper processes are left to themselves.
    fn kill(&self, app: AppId) -> RigFuture<'_, ()>;

    /// Ends the newest boundary of an application in the same way.
    fn kill_boundary(&self, app: AppId) -> RigFuture<'_, ()>;

    /// Stops the application with all its boundaries for some milliseconds, as a suspended host does.
    fn freeze(&self, app: AppId, milliseconds: u64) -> RigFuture<'_, ()>;

    /// Puts another application, or another state of visibility, in front for some milliseconds.
    fn hide(&self, app: AppId, milliseconds: u64) -> RigFuture<'_, ()>;

    /// Asks an application to cancel the running attempt, as its shell would.
    fn cancel(&self, app: AppId) -> RigFuture<'_, ()>;

    /// Lets every held call and every waiting application go on.
    fn release(&self) -> RigFuture<'_, ()>;

    /// Waits until an application has ended by itself.
    fn ended(&self, app: AppId) -> RigFuture<'_, ()>;

    /// The name and size of everything in the store: published items by key, and the rest under `areas/`, `quarantine/`, or `reserves/`.
    fn stored(&self) -> RigFuture<'_, Vec<(String, u64)>>;

    /// Reads a published item beneath the store.
    fn read<'a>(&'a self, key: &'a Key) -> RigFuture<'a, Option<Vec<u8>>>;

    /// Changes one byte of a published item beneath the store.
    fn flip<'a>(&'a self, key: &'a Key) -> RigFuture<'a, ()>;

    /// Deletes a published item beneath the store.
    fn delete<'a>(&'a self, key: &'a Key) -> RigFuture<'a, ()>;

    /// Every file at the destination of deliveries, temporary ones included.
    fn delivered(&self) -> RigFuture<'_, Vec<(String, Vec<u8>)>>;

    /// Changes one byte of a file at the destination.
    fn flip_delivered<'a>(&'a self, name: &'a str) -> RigFuture<'a, ()>;

    /// Empties the destination.
    fn clear_delivered(&self) -> RigFuture<'_, ()>;
}

/// Runs an application to its end and returns the lines that it added.
///
/// # Errors
/// Returns what went wrong, with the end of the log.
pub async fn complete(rig: &dyn Rig, scenario: &Scenario) -> Result<Vec<String>, String> {
    let from = rig.log().await?.len();
    let app = rig.start(scenario).await?;
    finish(rig, app, from).await
}

/// Waits for the end of an application and returns the lines from index `from` on.
///
/// # Errors
/// As for [`complete`].
pub async fn finish(rig: &dyn Rig, app: AppId, from: usize) -> Result<Vec<String>, String> {
    rig.ended(app).await?;
    let log = rig.log().await?.split_off(from);
    if log.iter().any(|line| line == "done") {
        return Ok(log);
    }
    let tail = &log[log.len().saturating_sub(12)..];
    Err(format!("the application did not finish: {tail:#?}"))
}

/// The outcomes of the steps in a part of the log, in order.
#[must_use]
pub fn outcomes(log: &[String]) -> Vec<String> {
    let steps = log.iter().filter_map(|line| line.strip_prefix("step "));
    steps
        .filter_map(|step| step.split_once(' '))
        .map(|(_, outcome)| outcome.to_owned())
        .collect()
}

/// The stages that ran in a part of the log: each with its tiers, backend, and command.
#[must_use]
pub fn runs(log: &[String]) -> Vec<String> {
    log.iter()
        .filter_map(|line| line.strip_prefix("run "))
        .map(ToOwned::to_owned)
        .collect()
}

/// The first index at which a line contains `text`, from index `from` on.
///
/// # Errors
/// Names the text if no line does.
pub fn find(log: &[String], text: &str, from: usize) -> Result<usize, String> {
    let mut lines = log.iter().enumerate().skip(from);
    let found = lines.find(|(_, line)| line.contains(text));
    found
        .map(|(index, _)| index)
        .ok_or_else(|| format!("no line with {text:?} from {from} of {}", log.len()))
}

/// The newest manifest of the mock job as it is stored, its digest aside.
///
/// # Errors
/// Returns what is wrong with it.
pub async fn stored_manifest(rig: &dyn Rig) -> Result<JobManifest, String> {
    stored_manifest_of(rig, JOB)
        .await
        .map(|(manifest, _)| manifest)
}

/// The newest manifest of a job as it is stored, with its key.
///
/// # Errors
/// Returns what is wrong with it.
pub async fn stored_manifest_of(rig: &dyn Rig, job: &str) -> Result<(JobManifest, Key), String> {
    /// The digest in front of a stored manifest, as hexadecimal text.
    const DIGEST: usize = 64;
    let id = job.parse().map_err(|_| format!("{job} is no job"))?;
    let prefix = Key::manifests(&id);
    let stored = rig.stored().await?;
    let generations = stored
        .iter()
        .filter_map(|(name, _)| name.strip_prefix(&prefix));
    let newest = generations.filter_map(|number| number.parse().ok()).max();
    let newest = newest.ok_or_else(|| format!("{job} has no manifest in {stored:?}"))?;
    let key = Key::manifest(&id, artefact_store::manifest::Generation(newest));
    let bytes = rig.read(&key).await?.ok_or("the manifest is gone")?;
    let manifest = decode(&bytes[DIGEST..]).map_err(|error| error.to_string())?;
    Ok((manifest, key))
}
