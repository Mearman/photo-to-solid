//! What a client of the weight registry must do, on any host (`A-024`, `A-118`, `A-192`). The registry of `tests/browser/registry.mjs` answers in the way that the first part of an address names.

use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use artefact_store::storage::Key;
use artefact_store::store::WeightAnchor;
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use orchestrator::governor::Precision;
use orchestrator::host::Host as _;
use orchestrator::registry::{DownloadError, DownloadLimits, Queue, Registry};
use orchestrator::slots::{Form, Role, Shipped, Slot, SlotTable};
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};

use crate::memory_host::{MockHost, World};

/// The outcome of a check: the reason if it failed.
pub type Checked<T = ()> = Result<T, String>;

/// The names of the checks.
pub const NAMES: &[&str] = &[
    "rejected_downloads",
    "media_types",
    "slow_link",
    "selected_form",
    "manual_retry_only",
    "queue_survives",
];

/// The size of the store's chunks in these checks, by which the registry paces its answers.
pub const CHUNK: usize = 1 << 16;
/// The time limits in these checks, in milliseconds.
pub const LIMITS: DownloadLimits = DownloadLimits {
    chunk: 1500,
    stall: 700,
    chunk_bytes: CHUNK,
};
/// The size of every weight: four chunks and a part of a fifth.
const SIZE: usize = 4 * CHUNK + 1000;
const WEIGHT: &str = "kept@int8";

/// What a host gives the checks.
pub trait Site {
    /// The host's client for the registry below `behaviour`, which may name another server.
    fn registry(&self, behaviour: &str) -> Box<dyn Registry>;

    /// The addresses that the registry was asked for since the last call.
    fn asked(&self) -> LocalFuture<'_, Checked<Vec<String>>>;

    /// Fails if a byte of an answer to this address stayed outside the store. A browser asks again in a way that prefers any copy. A client without a cache is searched for in the application's folders.
    fn kept_nothing<'a>(&'a self, behaviour: &'a str, weight: &'a str) -> LocalFuture<'a, Checked>;

    /// Whether the host can tell an answer without permission for other origins.
    fn has_origins(&self) -> bool;
}

/// The bytes of a weight, which the registry computes in the same way.
#[must_use]
pub fn content(name: &str) -> Vec<u8> {
    let seed = name.bytes().fold(7_u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    let byte = |at: usize| (seed.wrapping_add(at as u32).wrapping_mul(2_654_435_761) >> 24) as u8;
    (0..SIZE).map(byte).collect()
}

async fn anchor(name: &str) -> Checked<WeightAnchor> {
    let mut chunks = Vec::new();
    for chunk in content(name).chunks(CHUNK) {
        let digest = Sha256.digest(chunk).await;
        let digest = digest.map_err(|error| error.to_string())?;
        chunks.push(ContentAddress::from_digest(digest));
    }
    Ok(WeightAnchor {
        identifier: name.to_owned(),
        chunks,
    })
}

/// One running application.
struct App {
    host: Rc<MockHost>,
    orchestrator: Orchestrator,
    job: Box<OwnedJob>,
    queue: Queue,
}

fn text(error: impl ToString) -> String {
    error.to_string()
}

impl App {
    async fn start(world: &World) -> Checked<Self> {
        let mut anchors = Vec::new();
        for precision in ["int4", "int8", "fp16"] {
            anchors.push(anchor(&format!("kept@{precision}")).await?);
        }
        let (host, orchestrator) = world.start(anchors).await?;
        let id = "downloads".parse().map_err(|_| "no name for a job")?;
        let opened = orchestrator.open_job(id, false).await.map_err(text)?;
        let Opened::Owned(job) = opened else {
            return Err("the job is owned elsewhere".to_owned());
        };
        let queue = orchestrator.queue().await.map_err(text)?;
        Ok(Self {
            host,
            orchestrator,
            job,
            queue,
        })
    }

    /// The weights in the store, and the areas that hold anything staged or claimed.
    async fn stored(&self) -> Checked<(Vec<Key>, Vec<String>)> {
        let own = self.host.instance().clone();
        let storage = self.host.storage().open(&own).await.map_err(text)?;
        let weights = storage.list(artefact_store::storage::WEIGHTS).await;
        let areas = storage.areas().await.map_err(text)?;
        let areas = areas.into_iter().map(|area| format!("{area:?}"));
        Ok((
            weights.map_err(text)?.into_iter().collect(),
            areas.collect(),
        ))
    }

    async fn download(&self, registry: &dyn Registry, weight: &str) -> Result<(), DownloadError> {
        let ended = self
            .orchestrator
            .download(registry, &self.queue, &self.job, weight);
        ended.await
    }
}

fn world() -> World {
    let world = World::new();
    world.chunk.set(CHUNK);
    world.budget.set(1 << 30);
    world
}

fn ensure(holds: bool, reason: impl FnOnce() -> String) -> Checked {
    if holds { Ok(()) } else { Err(reason()) }
}

/// Runs one check by its name.
///
/// # Errors
/// Returns why it failed.
pub async fn run(name: &str, site: &dyn Site) -> Checked {
    match name {
        "rejected_downloads" => rejected_downloads(site).await,
        "media_types" => media_types(site).await,
        "slow_link" => slow_link(site).await,
        "selected_form" => selected_form(site).await,
        "manual_retry_only" => manual_retry_only(site).await,
        "queue_survives" => queue_survives(site).await,
        name => Err(format!("no check {name}")),
    }
}

/// Whether an error is the one that a behaviour of the registry must give.
fn expected(behaviour: &str, error: &DownloadError) -> bool {
    match behaviour {
        "missing" => *error == DownloadError::Status(404),
        "failing" => *error == DownloadError::Status(503),
        "stalled" | "silent" => *error == DownloadError::Stalled,
        "crawling" => *error == DownloadError::TimedOut,
        "portal" | "mistyped" => matches!(error, DownloadError::MediaType(Some(_))),
        "untyped" => matches!(error, DownloadError::MediaType(None)),
        "wrong-first" | "wrong-last" | "wrong-matching" | "short" => {
            *error == DownloadError::WrongBytes
        }
        // A browser gives no reason for any of these.
        "cut" | "refused" | "untrusted" | "foreign" => {
            matches!(error, DownloadError::Connection(_))
        }
        _ => false,
    }
}

async fn rejected_downloads(site: &dyn Site) -> Checked {
    let world = world();
    let app = App::start(&world).await?;
    let before = app.stored().await?;
    let mut behaviours = vec![
        "missing",
        "failing",
        "silent",
        "stalled",
        "crawling",
        "refused",
        "untrusted",
        "portal",
        "mistyped",
        "untyped",
        "cut",
        "short",
        "wrong-first",
        "wrong-last",
        "wrong-matching",
    ];
    if site.has_origins() {
        behaviours.push("foreign");
    }
    for behaviour in behaviours {
        let registry = site.registry(behaviour);
        let ended = app.download(registry.as_ref(), WEIGHT).await;
        let refused = ended.as_ref().err();
        ensure(
            refused.is_some_and(|error| expected(behaviour, error)),
            || format!("{behaviour} ended with {ended:?}"),
        )?;
        let after = app.stored().await?;
        ensure(after == before, || {
            format!("{behaviour} left {after:?} in the store, which held {before:?}")
        })?;
        site.kept_nothing(behaviour, WEIGHT)
            .await
            .map_err(|reason| format!("{behaviour}: {reason}"))?;
    }
    // A weight that the application does not know is never asked for.
    drop(site.asked().await?);
    let registry = site.registry("whole");
    let ended = app.download(registry.as_ref(), "stranger@int8").await;
    ensure(ended == Err(DownloadError::Untrusted), || {
        format!("a weight without an anchor ended with {ended:?}")
    })?;
    let asked = site.asked().await?;
    ensure(asked.is_empty(), || format!("the registry saw {asked:?}"))?;
    ensure(app.stored().await? == before, || {
        "a weight without an anchor left something".to_owned()
    })?;
    // What lies between the client and the registry may hold an old copy, for which each request must not settle.
    stores(&app, site, "copied").await
}

/// Downloads a weight whole and reads it from the store.
async fn stores(app: &App, site: &dyn Site, behaviour: &str) -> Checked {
    let registry = site.registry(behaviour);
    let ended = app.download(registry.as_ref(), WEIGHT).await;
    ended.map_err(|error| format!("{behaviour}: {error}"))?;
    let anchor = anchor(WEIGHT).await?;
    let mut held = Vec::new();
    for index in 0..anchor.chunks.len() {
        let store = app.orchestrator.store();
        let chunk = store.read_weight_chunk(&anchor, index).await;
        let chunk = chunk.map_err(text)?;
        held.extend_from_slice(&chunk.ok_or("a chunk is missing")?);
    }
    ensure(held == content(WEIGHT), || {
        format!("{behaviour}: other bytes were stored")
    })
}

async fn media_types(site: &dyn Site) -> Checked {
    for behaviour in [
        "typed-octet-stream",
        "typed-octet-stream-parameter",
        "typed-wasm",
        "typed-wasm-parameter",
    ] {
        let world = world();
        let app = App::start(&world).await?;
        stores(&app, site, behaviour).await?;
    }
    Ok(())
}

async fn slow_link(site: &dyn Site) -> Checked {
    let world = world();
    let app = App::start(&world).await?;
    stores(&app, site, "steady").await
}

async fn selected_form(site: &dyn Site) -> Checked {
    let precisions = [Precision::Int4, Precision::Int8, Precision::Fp16];
    let named = |precision: Precision| match precision {
        Precision::Int4 => "kept@int4",
        Precision::Int8 => "kept@int8",
        Precision::Fp16 | Precision::Fp32 => "kept@fp16",
    };
    let form = |precision: Precision| Form {
        precision,
        weights: vec![named(precision).to_owned()],
        peak: 1,
    };
    let table = SlotTable {
        shipped: vec![Shipped {
            id: "kept".to_owned(),
            slot: Slot::SingleImage,
            role: Role::Default,
            score: 1.0,
            barred: Default::default(),
            forms: precisions.map(form).to_vec(),
        }],
    };
    // Arithmetic in FP32 takes the weights in FP16.
    for precision in precisions.into_iter().chain([Precision::Fp32]) {
        let world = world();
        let app = App::start(&world).await?;
        drop(site.asked().await?);
        let filled = table.fill(Slot::SingleImage, None, precision, 1 << 30);
        let registry = site.registry("whole");
        for weight in &filled.choice.weights {
            let ended = app.download(registry.as_ref(), weight).await;
            ended.map_err(|error| format!("{precision:?}: {error}"))?;
        }
        let asked = site.asked().await?;
        let wanted = named(precision).replace('@', "%40");
        let own = |address: &String| address.ends_with(&wanted);
        ensure(!asked.is_empty() && asked.iter().all(own), || {
            format!("{precision:?} asked for {asked:?}")
        })?;
    }
    Ok(())
}

async fn manual_retry_only(site: &dyn Site) -> Checked {
    for behaviour in ["failing", "wrong-last"] {
        let world = world();
        let app = App::start(&world).await?;
        drop(site.asked().await?);
        let ended = app
            .download(site.registry(behaviour).as_ref(), WEIGHT)
            .await;
        ensure(ended.is_err(), || format!("{behaviour} was stored"))?;
        ensure(app.queue.weights() == [WEIGHT], || {
            format!("the queue holds {:?}", app.queue.weights())
        })?;
        // Nothing asks again by itself: not the download, not the job, not a relaunch.
        let asked = site.asked().await?;
        ensure(asked.len() == 1, || {
            format!("{behaviour}: one wish of the user made the requests {asked:?}")
        })?;
        drop(app);
        let app = App::start(&world).await?;
        let offers = app.orchestrator.offers(&app.job).await.map_err(text)?;
        let asked = site.asked().await?;
        ensure(asked.is_empty(), || {
            format!("{behaviour}: the registry saw {asked:?}, with {offers:?} offered")
        })?;
        // The registry has recovered, and the user asks.
        stores(&app, site, "whole").await?;
        ensure(app.queue.weights().is_empty(), || {
            format!("the queue still holds {:?}", app.queue.weights())
        })?;
        ensure(site.asked().await?.len() == 1, || {
            "the retry took more than one request".to_owned()
        })?;
    }
    Ok(())
}

async fn queue_survives(site: &dyn Site) -> Checked {
    let world = world();
    let app = App::start(&world).await?;
    let registry = site.registry("missing");
    for weight in ["kept@fp16", "kept@int4"] {
        let ended = app.download(registry.as_ref(), weight).await;
        ensure(ended.is_err(), || format!("{weight} was stored"))?;
    }
    let before = app.queue.weights();
    drop(app);
    let app = App::start(&world).await?;
    let after = app.queue.weights();
    ensure(after == before && after.len() == 2, || {
        format!("the queue held {before:?} and now {after:?}")
    })
}
