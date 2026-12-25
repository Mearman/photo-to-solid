//! What the store holds, what of it nothing needs any more, and how either is removed (`A-100`, `A-164`, `A-165`).

use std::collections::{BTreeMap, BTreeSet};

use crate::lock::{LockGuard, LockProvider};
use crate::manifest::{JobId, JobManifest};
use crate::storage::{AreaId, BLOBS, JOBS, Key, StorageError, WEIGHTS};
use crate::store::{ArtefactStore, StoreError, WeightAnchor};

/// One stored job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredJob {
    /// The job.
    pub job: JobId,
    /// The size of every blob that its manifest names, and of the manifest itself.
    pub size: u64,
    /// The part of `size` that no other job names, which deleting the job would free.
    pub freed: u64,
    /// Whether a manifest generation of the job is damaged. It is kept until the job is deleted (`A-103`).
    pub rejected: bool,
}

/// One cached weight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredWeight {
    /// The exact identifier, or the address of a chunk that the trust anchor no longer names.
    pub identifier: String,
    /// The size of its stored chunks.
    pub size: u64,
    /// The keys of its stored chunks.
    pub chunks: Vec<Key>,
}

/// Everything that the user can reclaim.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    /// The stored jobs.
    pub jobs: Vec<StoredJob>,
    /// The cached weights.
    pub weights: Vec<StoredWeight>,
    /// The blobs that nothing references, with their sizes.
    pub unreferenced: Vec<(Key, u64)>,
}

impl Inventory {
    /// Whether a rejected manifest generation is kept, so that a blob which looks unreferenced may be a photograph that only it names.
    #[must_use]
    pub fn uncertain(&self) -> bool {
        self.jobs.iter().any(|job| job.rejected)
    }
}

/// What a collection did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Collection {
    /// These blobs were removed.
    Removed(Vec<Key>),
    /// Nothing was removed, because these jobs keep a rejected manifest generation.
    Suspended(Vec<JobId>),
}

/// The manifests of every job, and what they name.
#[derive(Default)]
struct Named {
    jobs: BTreeMap<JobId, NamedByJob>,
}

#[derive(Default)]
struct NamedByJob {
    /// Every blob that an intact generation names.
    blobs: BTreeSet<Key>,
    /// The newest intact generation.
    newest: Option<JobManifest>,
    rejected: bool,
    manifests: u64,
}

/// The areas whose writer has ended, each under its own lock, and the blobs that the others claim.
struct Areas {
    dead: Vec<(AreaId, Box<dyn LockGuard>)>,
    claimed: BTreeSet<Key>,
}

fn on(item: &impl ToString, error: StorageError) -> StoreError {
    StoreError::Storage {
        item: item.to_string(),
        error,
    }
}

impl ArtefactStore {
    /// The jobs that the store knows, readable or not.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn jobs(&self) -> Result<Vec<JobId>, StoreError> {
        let keys = self.storage().list(JOBS).await;
        let keys = keys.map_err(|error| on(&JOBS, error))?;
        let jobs: BTreeSet<_> = keys.iter().filter_map(Key::job).collect();
        Ok(jobs.into_iter().collect())
    }

    async fn size_of(&self, key: &Key) -> Result<u64, StoreError> {
        let size = self.storage().size(key).await;
        // An item that is gone takes no space.
        Ok(size.map_err(|error| on(key, error))?.unwrap_or(0))
    }

    async fn named(&self) -> Result<Named, StoreError> {
        let mut named = Named::default();
        for job in self.jobs().await? {
            let entry = named.jobs.entry(job.clone()).or_default();
            for (_, key) in self.generations(&job).await? {
                entry.manifests += self.size_of(&key).await?;
                let Some(manifest) = self.generation(&key).await? else {
                    entry.rejected = true;
                    continue;
                };
                let records = manifest.artefacts.values();
                let chunks = records.flat_map(|record| &record.chunks);
                entry.blobs.extend(chunks.map(|chunk| Key::blob(*chunk)));
                if entry.newest.is_none() {
                    entry.newest = Some(manifest);
                }
            }
        }
        Ok(named)
    }

    /// Sorts the areas into those whose writer still runs and those whose writer has ended. Without `locks` no writer can be shown to have ended.
    async fn sort_areas(&self, locks: Option<&dyn LockProvider>) -> Result<Areas, StoreError> {
        let mut areas = Areas {
            dead: Vec::new(),
            claimed: BTreeSet::new(),
        };
        let listed = self.storage().areas().await;
        for area in listed.map_err(|error| on(&"the store's areas", error))? {
            let guard = match locks {
                Some(locks) => locks.try_acquire(&area.lock()).await,
                None => Ok(None),
            };
            let guard = guard.map_err(|error| on(&area, StorageError::Failed(error)))?;
            match guard {
                Some(guard) if !self.is_unfinished(&area).await? => areas.dead.push((area, guard)),
                _ => {
                    let claims = self.storage().claims(&area).await;
                    areas
                        .claimed
                        .extend(claims.map_err(|error| on(&area, error))?);
                }
            }
        }
        Ok(areas)
    }

    /// Whether an area belongs to an attempt whose marker is unfinished, although no process runs it.
    async fn is_unfinished(&self, area: &AreaId) -> Result<bool, StoreError> {
        let Some((job, token)) = area.as_attempt() else {
            return Ok(false);
        };
        match self.load_manifest(&job).await {
            Ok(loaded) => Ok(loaded
                .and_then(|loaded| loaded.manifest.marker)
                .is_some_and(|marker| marker.token == token)),
            // The marker cannot be read, so the attempt cannot be shown to be over.
            Err(StoreError::Unreadable(_)) => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// Lists what the user can reclaim, each item with its size.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn inventory(
        &self,
        locks: Option<&dyn LockProvider>,
        anchors: &[WeightAnchor],
    ) -> Result<Inventory, StoreError> {
        let blobs = self.storage().list(BLOBS).await;
        let blobs = blobs.map_err(|error| on(&BLOBS, error))?;
        let claimed = self.sort_areas(locks).await?.claimed;
        let named = self.named().await?;
        let mut inventory = Inventory::default();
        for (job, entry) in &named.jobs {
            let mut stored = StoredJob {
                job: job.clone(),
                size: entry.manifests,
                freed: entry.manifests,
                rejected: entry.rejected,
            };
            for key in &entry.blobs {
                let size = self.size_of(key).await?;
                stored.size += size;
                let mut others = named.jobs.iter().filter(|(other, _)| *other != job);
                if !others.any(|(_, other)| other.blobs.contains(key)) {
                    stored.freed += size;
                }
            }
            inventory.jobs.push(stored);
        }
        for key in blobs {
            let is_named = named.jobs.values().any(|job| job.blobs.contains(&key));
            if !is_named && !claimed.contains(&key) {
                let size = self.size_of(&key).await?;
                inventory.unreferenced.push((key, size));
            }
        }
        inventory.weights = self.stored_weights(anchors).await?;
        Ok(inventory)
    }

    async fn stored_weights(
        &self,
        anchors: &[WeightAnchor],
    ) -> Result<Vec<StoredWeight>, StoreError> {
        let stored = self.storage().list(WEIGHTS).await;
        let mut weights = BTreeMap::<String, StoredWeight>::new();
        for key in stored.map_err(|error| on(&WEIGHTS, error))? {
            let size = self.size_of(&key).await?;
            let owner = anchors.iter().find(|anchor| {
                key.chunk()
                    .is_some_and(|chunk| anchor.chunks.contains(&chunk))
            });
            let identifier =
                owner.map_or_else(|| key.to_string(), |anchor| anchor.identifier.clone());
            let entry = weights.entry(identifier.clone());
            let weight = entry.or_insert_with(|| StoredWeight {
                identifier,
                size: 0,
                chunks: Vec::new(),
            });
            weight.size += size;
            weight.chunks.push(key);
        }
        Ok(weights.into_values().collect())
    }

    /// Removes every blob and all staged data that nothing references (`A-165`).
    ///
    /// The blobs are listed before the claims and the claims before the manifests, since a writer claims a blob before it stores it and gives the claim up only after a manifest names it.
    ///
    /// # Errors
    /// Returns the host's refusal. What was removed until then stays removed.
    pub async fn collect(
        &self,
        locks: Option<&dyn LockProvider>,
    ) -> Result<Collection, StoreError> {
        let blobs = self.storage().list(BLOBS).await;
        let blobs = blobs.map_err(|error| on(&BLOBS, error))?;
        let areas = self.sort_areas(locks).await?;
        let named = self.named().await?;
        let rejected = named.jobs.iter().filter(|(_, entry)| entry.rejected);
        let rejected: Vec<_> = rejected.map(|(job, _)| job.clone()).collect();
        if !rejected.is_empty() {
            return Ok(Collection::Suspended(rejected));
        }
        for (area, _guard) in &areas.dead {
            let cleared = self.storage().clear(area, true).await;
            cleared.map_err(|error| on(area, error))?;
        }
        // A writer that started since may rely on a blob that was unreferenced when the scan began.
        let later = self.sort_areas(locks).await?.claimed;
        let mut removed = Vec::new();
        for key in blobs {
            let is_named = named.jobs.values().any(|job| job.blobs.contains(&key));
            if is_named || areas.claimed.contains(&key) || later.contains(&key) {
                continue;
            }
            let gone = self.storage().remove(&key).await;
            gone.map_err(|error| on(&key, error))?;
            removed.push(key);
        }
        Ok(Collection::Removed(removed))
    }

    /// Removes every manifest generation of a job, the newest last, so that a deletion that is interrupted leaves the job as it was. Only the job's owner may call this.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn delete_job(&self, job: &JobId) -> Result<(), StoreError> {
        for (_, key) in self.generations(job).await?.into_iter().rev() {
            let gone = self.storage().remove(&key).await;
            gone.map_err(|error| on(&key, error))?;
        }
        Ok(())
    }

    /// Removes a cached weight.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn delete_weight(&self, weight: &StoredWeight) -> Result<(), StoreError> {
        for key in &weight.chunks {
            let gone = self.storage().remove(key).await;
            gone.map_err(|error| on(&weight.identifier, error))?;
        }
        Ok(())
    }

    /// The jobs whose newest intact manifest makes `uses` hold.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn jobs_where(
        &self,
        uses: impl Fn(&JobManifest) -> bool,
    ) -> Result<Vec<JobId>, StoreError> {
        let named = self.named().await?;
        let using = named.jobs.into_iter().filter(|(_, entry)| {
            let newest = entry.newest.as_ref();
            newest.is_some_and(&uses)
        });
        Ok(using.map(|(job, _)| job).collect())
    }
}
