//! The store's items in a browser: bytes in files of the origin's private file system where this worker can have synchronous handles, otherwise in IndexedDB, and in both cases one IndexedDB transaction that makes them visible (`A-027`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use artefact_store::manifest::JobId;
use artefact_store::probe::{Probe, Refusal, Unwatched};
use artefact_store::storage::{
    AreaId, BLOBS, JOBS, Key, Publication, StagedId, Storage, StorageError, StorageFuture,
    StorageHost,
};
use core_contracts::stage::Chunk;
use js_sys::Uint8Array;
use wasm_bindgen::{JsCast as _, JsValue};

use crate::database::{AREAS, BYTES, Database, ITEMS, result};
use crate::files::{Files, Handle};
use crate::js::{Copied, exception, name, reason};

/// Where new items of a store go, which holds until the store closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Files with synchronous handles.
    Files,
    /// IndexedDB.
    Database,
}

/// Where the bytes of one item are, as IndexedDB records it: `file` or `bytes`, the size, and the name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    in_file: bool,
    size: u64,
    name: String,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.in_file { "file" } else { "bytes" };
        write!(f, "{kind} {} {}", self.size, self.name)
    }
}

impl Place {
    fn parse(value: &JsValue) -> Option<Self> {
        let text = value.as_string()?;
        let mut parts = text.splitn(3, ' ');
        let in_file = match parts.next()? {
            "file" => true,
            "bytes" => false,
            _ => return None,
        };
        Some(Self {
            in_file,
            size: parts.next()?.parse().ok()?,
            name: parts.next()?.to_owned(),
        })
    }
}

/// The storage of one application in its origin.
#[derive(Clone)]
pub struct WebStorage {
    database: Database,
    files: Option<Files>,
    choice: Choice,
    probe: Rc<dyn Probe>,
}

/// The storage as the writer of one area sees it.
pub struct AreaStorage {
    host: WebStorage,
    area: AreaId,
    next: Cell<u64>,
    staged: RefCell<BTreeMap<StagedId, Rc<StagedItem>>>,
}

struct StagedItem {
    key: Key,
    name: String,
    /// The open file, or the bytes themselves until they are flushed into IndexedDB.
    handle: Option<Handle>,
    pending: RefCell<Vec<u8>>,
    written: Cell<u64>,
}

/// Turns an error of the browser into the store's. Only lack of capacity has a name of its own.
fn refused(error: &JsValue) -> StorageError {
    match name(error).as_str() {
        "QuotaExceededError" => StorageError::Exhausted,
        "ConstraintError" => StorageError::Exists,
        _ => StorageError::Failed(reason(error)),
    }
}

fn injected(refusal: Refusal) -> JsValue {
    exception(match refusal {
        Refusal::Full => "QuotaExceededError",
        Refusal::Permission => "NotAllowedError",
        Refusal::Device => "UnknownError",
        Refusal::Unnamed => "OperationError",
        Refusal::Unsupported => "NotSupportedError",
    })
}

/// A name that no other worker or tab gives.
fn unique(area: &AreaId, number: u64) -> String {
    let random = (js_sys::Math::random() * 9e15) as u64;
    format!("{area}.{number}.{random:x}")
}

impl WebStorage {
    /// Opens the origin's store and finds out where new items go.
    ///
    /// # Errors
    /// Returns the browser's refusal of IndexedDB, without which there is no store.
    pub async fn open(probe: Option<Rc<dyn Probe>>) -> Result<Self, StorageError> {
        let probe = probe.unwrap_or_else(|| Rc::new(Unwatched));
        let database = Database::open().await.map_err(|error| refused(&error))?;
        let files = Files::open().await;
        let choice = match &files {
            Err(error) => {
                probe.note(&format!("no private file system: {}", reason(error)));
                Choice::Database
            }
            Ok(files) => {
                let tried = match probe.before("try handle", "trial").await {
                    Ok(()) => {
                        files
                            .try_handle(&format!("{:x}", (js_sys::Math::random() * 9e15) as u64))
                            .await
                    }
                    Err(refusal) => Err(injected(refusal)),
                };
                match tried {
                    Ok(()) => Choice::Files,
                    Err(error) => {
                        probe.note(&format!("no handles: {}", reason(&error)));
                        Choice::Database
                    }
                }
            }
        };
        let chosen = if choice == Choice::Files {
            "files"
        } else {
            "indexeddb"
        };
        probe.note(&format!("choice {chosen}"));
        Ok(Self {
            database,
            files: files.ok(),
            choice,
            probe,
        })
    }

    /// Where new items go.
    #[must_use]
    pub const fn choice(&self) -> Choice {
        self.choice
    }

    /// Whether the origin holds nothing of the store, as on a first launch or after the browser has cleared it (`A-045`).
    ///
    /// # Errors
    /// Returns the browser's refusal.
    pub async fn is_empty(&self) -> Result<bool, StorageError> {
        let keys = self.database.keys(ITEMS, "").await;
        keys.map(|keys| keys.is_empty())
            .map_err(|error| refused(&error))
    }

    async fn before(&self, call: &str, item: &impl ToString) -> Result<(), JsValue> {
        let refusal = self.probe.before(call, &item.to_string()).await;
        refusal.map_err(injected)
    }

    async fn place(&self, key: &Key) -> Result<Option<Place>, JsValue> {
        let found = self.database.get(ITEMS, key.as_str()).await?;
        Ok(Place::parse(&found))
    }

    /// Removes the bytes that a place names. A file that a reader still holds is kept from every reader in the quarantine's area until a collection can remove it.
    async fn free(&self, in_file: bool, name: &str) -> Result<(), JsValue> {
        if !in_file {
            return self.database.delete(BYTES, name).await;
        }
        let Some(files) = &self.files else {
            return Ok(());
        };
        let removed = match self.before("delete", &name).await {
            Ok(()) => files.remove(name).await,
            refused => refused,
        };
        if removed.is_ok() {
            self.probe.note(&format!("deleted {name}"));
            return Ok(());
        }
        let entry = format!("{QUARANTINE}/staged/{name}");
        self.database.put(AREAS, &entry, &"file".into()).await?;
        self.probe.note(&format!("quarantined {name}"));
        Ok(())
    }
}

const QUARANTINE: &str = "quarantine";

/// Whether another handle has a file's lock. The File System Standard names this `NoModificationAllowedError`, and WebKit reports `InvalidStateError`.
fn is_locked(error: &JsValue) -> bool {
    ["NoModificationAllowedError", "InvalidStateError"].contains(&name(error).as_str())
}

impl StorageHost for WebStorage {
    fn open<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Rc<dyn Storage>> {
        let storage: Rc<dyn Storage> = Rc::new(AreaStorage {
            host: self.clone(),
            area: area.clone(),
            next: Cell::new(0),
            staged: RefCell::default(),
        });
        Box::pin(std::future::ready(Ok(storage)))
    }
}

impl AreaStorage {
    fn item(&self, staged: StagedId) -> Result<Rc<StagedItem>, JsValue> {
        let item = self.staged.borrow().get(&staged).cloned();
        item.ok_or_else(|| "no such staged item".into())
    }

    async fn create(&self, key: &Key, size: u64) -> Result<StagedId, JsValue> {
        let host = &self.host;
        host.before("create", key).await?;
        let staged = StagedId(self.next.get());
        self.next.set(staged.0 + 1);
        let name = unique(&self.area, staged.0);
        // A job's manifest lives in IndexedDB whatever the choice.
        let in_file = host.choice == Choice::Files && !key.as_str().starts_with(JOBS);
        let kind = if in_file { "file" } else { "bytes" };
        // The area knows the name before the bytes exist, so that whatever a dead writer leaves is found.
        let entry = format!("{}/staged/{name}", self.area);
        host.database.put(AREAS, &entry, &kind.into()).await?;
        let handle = match (&host.files, in_file) {
            (Some(files), true) => Some(files.handle(&name, true).await?),
            _ => None,
        };
        if let Some(handle) = &handle {
            host.before("preallocate", &size).await?;
            handle.extend(size)?;
        }
        let item = StagedItem {
            key: key.clone(),
            name,
            handle,
            pending: RefCell::default(),
            written: Cell::new(0),
        };
        self.staged.borrow_mut().insert(staged, Rc::new(item));
        Ok(staged)
    }

    async fn write(&self, staged: StagedId, bytes: &[u8]) -> Result<(), JsValue> {
        let item = self.item(staged)?;
        for piece in bytes.chunks(self.host.probe.piece()) {
            self.host.before("write", &item.key).await?;
            match &item.handle {
                Some(handle) => handle.write(piece, item.written.get())?,
                None => item.pending.borrow_mut().extend_from_slice(piece),
            }
            item.written.set(item.written.get() + piece.len() as u64);
        }
        Ok(())
    }

    async fn sync(&self, staged: StagedId) -> Result<(), JsValue> {
        let item = self.item(staged)?;
        self.host.before("flush", &item.key).await?;
        match &item.handle {
            Some(handle) => handle.flush(),
            None => {
                let bytes = Copied::new(&item.pending.take());
                // Its own transaction asks for strict durability, which is a flush here.
                self.host
                    .database
                    .put(BYTES, &item.name, bytes.bytes())
                    .await
            }
        }
    }

    async fn read_back(&self, staged: StagedId) -> Result<Vec<u8>, JsValue> {
        let item = self.item(staged)?;
        match &item.handle {
            Some(handle) => handle.read_all(),
            None => bytes_of(&self.host.database.get(BYTES, &item.name).await?)
                .ok_or_else(|| "the staged bytes are gone".into()),
        }
    }

    async fn make_visible(&self, staged: &[StagedId]) -> Result<(), StorageError> {
        let failed = |error: JsValue| refused(&error);
        let mut items = Vec::new();
        for id in staged {
            items.push(self.item(*id).map_err(failed)?);
        }
        let names: Vec<_> = items.iter().map(|item| item.key.to_string()).collect();
        self.host
            .before("transaction", &names.join(" "))
            .await
            .map_err(failed)?;
        let transaction = self.host.database.write(&[ITEMS, AREAS]).map_err(failed)?;
        let swapped = async {
            for item in &items {
                let published = transaction.store(ITEMS)?;
                let place = Place {
                    in_file: item.handle.is_some(),
                    size: item.written.get(),
                    name: item.name.clone(),
                };
                let (key, value) = (item.key.as_str().into(), place.to_string().into());
                // `add` refuses a key that is taken, and the transaction then gives up every item.
                result(&published.add_with_key(&value, &key)?).await?;
                let entry = format!("{}/staged/{}", self.area, item.name);
                result(&transaction.store(AREAS)?.delete(&entry.into())?).await?;
            }
            Ok::<(), JsValue>(())
        }
        .await;
        if let Err(error) = swapped {
            transaction.abort().await;
            return Err(refused(&error));
        }
        let durability = transaction.durability();
        transaction.commit().await.map_err(failed)?;
        self.host
            .probe
            .note(&format!("{durability} transaction committed"));
        for id in staged {
            // Dropping the item closes its handle, so that readers can have one.
            self.staged.borrow_mut().remove(id);
        }
        Ok(())
    }

    async fn give_up(&self, staged: StagedId) -> Result<(), JsValue> {
        let Some(item) = self.staged.borrow_mut().remove(&staged) else {
            return Ok(());
        };
        let (name, in_file) = (item.name.clone(), item.handle.is_some());
        drop(item);
        self.host.free(in_file, &name).await?;
        let entry = format!("{}/staged/{name}", self.area);
        self.host.database.delete(AREAS, &entry).await
    }

    async fn read_item(&self, key: &Key) -> Result<Option<Vec<u8>>, StorageError> {
        let host = &self.host;
        let failed = |error: JsValue| refused(&error);
        let Some(place) = host.place(key).await.map_err(failed)? else {
            return Ok(None);
        };
        let gone = |error: &JsValue| name(error) == "NotFoundError";
        if !place.in_file {
            host.before("open", key).await.map_err(failed)?;
            host.probe.note(&format!("read indexeddb {key}"));
            let bytes = host
                .database
                .get(BYTES, &place.name)
                .await
                .map_err(failed)?;
            return Ok(bytes_of(&bytes));
        }
        let Some(files) = &host.files else {
            return Err(StorageError::Failed(
                "the private file system is refused".to_owned(),
            ));
        };
        if host.choice == Choice::Files {
            let opened = match host.before("open", key).await {
                Ok(()) => files.handle(&place.name, false).await,
                Err(error) => Err(error),
            };
            match opened {
                Ok(handle) => {
                    host.probe.note(&format!("read handle {key}"));
                    let bytes = handle.read_all();
                    return bytes
                        .map(Some)
                        .map_err(|error| StorageError::Unreadable(reason(&error)));
                }
                Err(error) if gone(&error) => return Ok(None),
                // Another reader has the file's only lock, and `getFile()` takes none.
                Err(error) if is_locked(&error) => {}
                Err(error) => return Err(refused(&error)),
            }
        } else {
            host.before("open", key).await.map_err(failed)?;
        }
        host.probe.note(&format!("read getFile {key}"));
        match files.read_snapshot(&place.name).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if gone(&error) => Ok(None),
            Err(error) => Err(StorageError::Unreadable(reason(&error))),
        }
    }

    async fn item_size(&self, key: &Key) -> Result<Option<u64>, JsValue> {
        let Some(place) = self.host.place(key).await? else {
            return Ok(None);
        };
        let there = match (&self.host.files, place.in_file) {
            (Some(files), true) => files.exists(&place.name).await?,
            (None, true) => true,
            // A record of bytes goes only with its item, in one transaction or by the browser's hand, which clears the whole origin.
            (_, false) => !self
                .host
                .database
                .keys(BYTES, &place.name)
                .await?
                .is_empty(),
        };
        Ok(there.then_some(place.size))
    }

    async fn drop_item(&self, call: &str, key: &Key) -> Result<(), JsValue> {
        self.host.before(call, key).await?;
        let Some(place) = self.host.place(key).await? else {
            return Ok(());
        };
        self.host.database.delete(ITEMS, key.as_str()).await?;
        self.host.free(place.in_file, &place.name).await
    }

    async fn clear_area(&self, area: &AreaId, claims: bool) -> Result<(), JsValue> {
        let host = &self.host;
        host.before("clear", area).await?;
        if *area == self.area {
            self.staged.borrow_mut().clear();
        }
        for entry in host.database.keys(AREAS, &format!("{area}/")).await? {
            let mut parts = entry.splitn(3, '/').skip(1);
            let (part, name) = (
                parts.next().unwrap_or_default(),
                parts.next().unwrap_or_default(),
            );
            match part {
                "staged" => {
                    let in_file = host
                        .database
                        .get(AREAS, &entry)
                        .await?
                        .as_string()
                        .as_deref()
                        == Some("file");
                    // The entry goes first, since a file that is still held gets one in the quarantine.
                    host.database.delete(AREAS, &entry).await?;
                    host.free(in_file, name).await?;
                }
                "scratch" => {
                    if host.before("delete", &entry).await.is_ok() {
                        host.database.delete(AREAS, &entry).await?;
                        host.probe.note(&format!("deleted {entry}"));
                    } else {
                        let kept = host.database.get(AREAS, &entry).await?;
                        let to = format!("{QUARANTINE}/scratch/{}", unique(area, 0));
                        host.database.put(AREAS, &to, &kept).await?;
                        host.database.delete(AREAS, &entry).await?;
                        host.probe.note(&format!("quarantined {entry}"));
                    }
                }
                _ if claims => host.database.delete(AREAS, &entry).await?,
                _ => {}
            }
        }
        host.probe.note(&format!("cleared {area}"));
        Ok(())
    }

    async fn list_items(&self, prefix: &str) -> Result<Vec<Key>, JsValue> {
        self.host.before("list", &prefix).await?;
        let names = self.host.database.keys(ITEMS, prefix).await?;
        Ok(names.iter().filter_map(|name| key_of(name)).collect())
    }

    async fn claim_key(&self, key: &Key) -> Result<(), JsValue> {
        let Some(name) = key.as_str().strip_prefix(BLOBS) else {
            return Ok(());
        };
        self.host.before("claim", key).await?;
        let entry = format!("{}/claims/{name}", self.area);
        self.host.database.put(AREAS, &entry, &true.into()).await
    }

    async fn list_areas(&self) -> Result<Vec<AreaId>, JsValue> {
        self.host.before("list", &"areas").await?;
        let mut areas = Vec::new();
        for entry in self.host.database.keys(AREAS, "").await? {
            let name = entry.split('/').next().unwrap_or_default().to_owned();
            if let Ok(area) = AreaId::try_from(name)
                && !areas.contains(&area)
            {
                areas.push(area);
            }
        }
        Ok(areas)
    }

    async fn list_claims(&self, area: &AreaId) -> Result<Vec<Key>, JsValue> {
        self.host.before("list", area).await?;
        let entries = self
            .host
            .database
            .keys(AREAS, &format!("{area}/claims/"))
            .await?;
        let chunks = entries
            .iter()
            .filter_map(|entry| entry.rsplit('/').next()?.parse().ok());
        Ok(chunks.map(Key::blob).collect())
    }

    async fn write_scratch_item(&self, name: &JobId, bytes: &[u8]) -> Result<(), JsValue> {
        self.host.before("write scratch", name).await?;
        let entry = format!("{}/scratch/{name}", self.area);
        self.host
            .database
            .put(AREAS, &entry, Copied::new(bytes).bytes())
            .await
    }

    async fn read_scratch_item(&self, name: &JobId) -> Result<Vec<u8>, JsValue> {
        self.host.before("read scratch", name).await?;
        let entry = format!("{}/scratch/{name}", self.area);
        let bytes = self.host.database.get(AREAS, &entry).await?;
        bytes_of(&bytes).ok_or_else(|| "no such scratch file".into())
    }

    async fn hold_back(&self, bytes: u64) -> Result<(), JsValue> {
        self.host.before("reserve", &bytes).await?;
        let entry = format!("{}/reserve", self.area);
        if bytes == 0 {
            return self.host.database.delete(AREAS, &entry).await;
        }
        // The browser charges the origin for these bytes, and stops doing so once they are gone.
        let length =
            u32::try_from(bytes).map_err(|_| JsValue::from_str("a reserve above 4 GiB"))?;
        self.host
            .database
            .put(AREAS, &entry, &Uint8Array::new_with_length(length))
            .await
    }
}

fn bytes_of(value: &JsValue) -> Option<Vec<u8>> {
    let bytes = value.dyn_ref::<Uint8Array>()?;
    Some(Copied::of(bytes.clone()).bytes().to_vec())
}

/// The key that a record's name stands for. The store makes every name there.
fn key_of(name: &str) -> Option<Key> {
    let parts: Vec<_> = name.split('/').collect();
    match parts.as_slice() {
        ["blobs", chunk] => Some(Key::blob(chunk.parse().ok()?)),
        ["weights", chunk] => Some(Key::weight(chunk.parse().ok()?)),
        ["jobs", job, "manifest", generation] => {
            let generation = artefact_store::manifest::Generation(generation.parse().ok()?);
            Some(Key::manifest(&job.parse().ok()?, generation))
        }
        _ => None,
    }
}

/// Awaits a browser call and turns its error into the store's.
macro_rules! call {
    ($call:expr) => {
        Box::pin(async move { $call.await.map_err(|error| refused(&error)) })
    };
}

impl Storage for AreaStorage {
    fn publication(&self) -> Publication {
        Publication::Transaction
    }

    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId> {
        call!(self.create(key, size))
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        call!(self.write(staged, bytes))
    }

    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        call!(self.sync(staged))
    }

    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>> {
        call!(self.read_back(staged))
    }

    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()> {
        Box::pin(self.make_visible(staged))
    }

    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        call!(self.give_up(staged))
    }

    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>> {
        Box::pin(self.read_item(key))
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>> {
        call!(self.list_items(prefix))
    }

    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        call!(self.drop_item("remove", key))
    }

    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            self.drop_item("quarantine", key)
                .await
                .map_err(|error| refused(&error))?;
            self.host.probe.note(&format!("quarantined {key}"));
            Ok(())
        })
    }

    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>> {
        call!(self.item_size(key))
    }

    /// Browsers map no file.
    fn map<'a>(&'a self, _: &'a Key) -> StorageFuture<'a, Option<Chunk>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        call!(self.claim_key(key))
    }

    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>> {
        call!(self.list_areas())
    }

    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>> {
        call!(self.list_claims(area))
    }

    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()> {
        call!(self.clear_area(area, claims))
    }

    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        call!(self.write_scratch_item(name, bytes))
    }

    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>> {
        call!(self.read_scratch_item(name))
    }

    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()> {
        call!(self.hold_back(bytes))
    }
}
