//! The store's items as files.
//!
//! The durable folder holds `blobs/`, `jobs/`, `areas/<area>/{staged,claims,scratch}/`, and `quarantine/`. Cached weights, with what is staged for them, lie in a folder of their own that the host may purge (`A-166`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use artefact_store::manifest::JobId;
use artefact_store::probe::{Probe, Unwatched};
use artefact_store::storage::{
    AreaId, BLOBS, JOBS, Key, Publication, StagedId, Storage, StorageError, StorageFuture,
    StorageHost, WEIGHTS,
};
use core_contracts::stage::Chunk;

use crate::os;
pub use crate::os::StorageClass;

/// Where a host keeps the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    /// Durable storage that is private to the application.
    pub durable: PathBuf,
    /// Storage that the host may purge, where it has one of its own. Weights go there.
    pub purgeable: PathBuf,
    /// Whether the user can see the durable folder in a file manager, as a document folder of a mobile application. The host's shell knows it, and the file system does not.
    pub user_visible: bool,
}

/// Whether published files are mapped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mapping {
    /// Every read is an error-returning call.
    #[default]
    Off,
    /// Files are mapped where [`NativeStorage`] finds them safe to map (`A-132`). Only for a store whose job this instance owns, on a host where mapping has passed its measurement (`A-080`).
    On,
}

/// The native storage of one application.
#[derive(Clone)]
pub struct NativeStorage {
    folders: Rc<Folders>,
    probe: Rc<dyn Probe>,
    mapping: Mapping,
    class: Option<StorageClass>,
}

/// The storage as the writer of one area sees it.
pub struct AreaStorage {
    host: NativeStorage,
    area: AreaId,
    next: Cell<u64>,
    staged: RefCell<BTreeMap<StagedId, StagedFile>>,
}

struct StagedFile {
    path: PathBuf,
    key: Key,
    file: File,
}

/// Turns an error of a call that writes, lists, or opens.
fn refused(error: &io::Error) -> StorageError {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => StorageError::Exhausted,
        _ => StorageError::Failed(error.to_string()),
    }
}

fn no_such_item() -> StorageError {
    StorageError::Failed("no such staged item".to_owned())
}

/// Creates a folder that only its owner can open, and every missing one above it.
fn private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Creates a file that only its owner can open.
fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Fills a folder's absence with nothing.
fn entries(folder: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        listed => listed?.collect(),
    }
}

/// Lets the removal of what is not there succeed.
fn absent(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

impl NativeStorage {
    /// Uses `folders`, which are created when something is written.
    #[must_use]
    pub fn new(folders: Folders) -> Self {
        Self {
            folders: Rc::new(folders),
            probe: Rc::new(Unwatched),
            mapping: Mapping::Off,
            class: None,
        }
    }

    /// Puts a recorder beneath every later call.
    #[must_use]
    pub fn watched(mut self, probe: Rc<dyn Probe>) -> Self {
        self.probe = probe;
        self
    }

    /// Chooses whether published files are mapped.
    #[must_use]
    pub const fn mapped(mut self, mapping: Mapping) -> Self {
        self.mapping = mapping;
        self
    }

    /// Takes the storage for one of `class`, whatever the file system says, for a test on a host that has no such storage.
    #[must_use]
    pub const fn taken_for(mut self, class: StorageClass) -> Self {
        self.class = Some(class);
        self
    }

    /// The folders.
    #[must_use]
    pub fn folders(&self) -> &Folders {
        &self.folders
    }

    /// Opens the storage for the writer of `area`.
    #[must_use]
    pub fn area(&self, area: &AreaId) -> AreaStorage {
        AreaStorage {
            host: self.clone(),
            area: area.clone(),
            next: Cell::new(0),
            staged: RefCell::default(),
        }
    }

    fn root_of(&self, key: &str) -> &Path {
        if key.starts_with(WEIGHTS) {
            &self.folders.purgeable
        } else {
            &self.folders.durable
        }
    }

    fn path(&self, key: &Key) -> PathBuf {
        self.root_of(key.as_str()).join(key.as_str())
    }

    /// Both places in which an area has files.
    fn area_folders(&self, area: &AreaId) -> [PathBuf; 2] {
        let name = format!("areas/{area}");
        [
            self.folders.durable.join(&name),
            self.folders.purgeable.join(name),
        ]
    }

    async fn before(&self, call: &str, item: &impl ToString) -> io::Result<()> {
        let refusal = self.probe.before(call, &item.to_string()).await;
        refusal.map_err(os::injected)
    }

    /// Why a published file may not be mapped, or `None` if it may (`A-132`).
    fn unsafe_to_map(&self, path: &Path) -> io::Result<Option<&'static str>> {
        if self.folders.user_visible {
            return Ok(Some("user-visible storage"));
        }
        let class = match self.class {
            Some(class) => class,
            None => os::storage_class(path)?,
        };
        Ok(match class {
            StorageClass::Removable => Some("removable storage"),
            StorageClass::Networked => Some("networked storage"),
            StorageClass::Unknown => Some("storage of unknown class"),
            StorageClass::Fixed if !os::is_private(path)? => Some("open to other users"),
            StorageClass::Fixed => {
                let folder = path.parent().unwrap_or(path);
                (!os::is_private(folder)?).then_some("in a folder open to other users")
            }
        })
    }
}

impl StorageHost for NativeStorage {
    fn open<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Rc<dyn Storage>> {
        let storage: Rc<dyn Storage> = Rc::new(self.area(area));
        Box::pin(std::future::ready(Ok(storage)))
    }
}

impl AreaStorage {
    fn folder(&self, key: &str, part: &str) -> PathBuf {
        let root = self.host.root_of(key);
        root.join(format!("areas/{}/{part}", self.area))
    }

    async fn create(&self, key: &Key, size: u64) -> io::Result<StagedId> {
        let host = &self.host;
        let folder = self.folder(key.as_str(), "staged");
        host.before("create", key).await?;
        private_folder(&folder)?;
        let staged = StagedId(self.next.get());
        self.next.set(staged.0 + 1);
        // One instance may open an area twice, so the name also has the process and the handle in it.
        let name = format!("{}-{:p}-{}", std::process::id(), self, staged.0);
        let path = folder.join(name);
        let file = private_file(&path)?;
        let item = StagedFile {
            path,
            key: key.clone(),
            file,
        };
        self.staged.borrow_mut().insert(staged, item);
        if size > 0 {
            self.preallocate(staged, size).await?;
        }
        Ok(staged)
    }

    /// Asks for the space that the item will take. A file system that cannot promise it still reports a full disk at each write.
    async fn preallocate(&self, staged: StagedId, size: u64) -> io::Result<()> {
        let host = &self.host;
        let asked = match host.before("preallocate", &size).await {
            Ok(()) => {
                let items = self.staged.borrow();
                let item = items.get(&staged).ok_or(io::ErrorKind::NotFound)?;
                // A request beyond the free space is refused here, since some file systems fill the disk before they refuse it.
                if os::free_space(&item.path)? < size {
                    return Err(io::ErrorKind::StorageFull.into());
                }
                os::preallocate(&item.file, size)
            }
            refused => refused,
        };
        match asked {
            Err(error) if os::is_unsupported(&error) => {
                host.probe.note("preallocation unsupported");
                Ok(())
            }
            Err(error) => Err(error),
            Ok(()) => {
                let items = self.staged.borrow();
                let item = items.get(&staged).ok_or(io::ErrorKind::NotFound)?;
                let allocated = os::allocated(&item.file)?;
                host.probe
                    .note(&format!("allocated {allocated} for {size}"));
                Ok(())
            }
        }
    }

    async fn write(&self, staged: StagedId, bytes: &[u8]) -> io::Result<()> {
        for piece in bytes.chunks(self.host.probe.piece()) {
            let key = self.key(staged)?;
            self.host.before("write", &key).await?;
            let mut items = self.staged.borrow_mut();
            let item = items.get_mut(&staged).ok_or(io::ErrorKind::NotFound)?;
            item.file.write_all(piece)?;
        }
        Ok(())
    }

    fn key(&self, staged: StagedId) -> io::Result<Key> {
        let items = self.staged.borrow();
        let item = items.get(&staged).ok_or(io::ErrorKind::NotFound)?;
        Ok(item.key.clone())
    }

    async fn sync(&self, staged: StagedId) -> io::Result<()> {
        let key = self.key(staged)?;
        self.host.before(os::FLUSH, &key).await?;
        let items = self.staged.borrow();
        let item = items.get(&staged).ok_or(io::ErrorKind::NotFound)?;
        item.file.sync_all()
    }

    async fn rename(&self, staged: StagedId) -> io::Result<()> {
        let key = self.key(staged)?;
        self.host.before("rename", &key).await?;
        let to = self.host.path(&key);
        let folder = to.parent().ok_or(io::ErrorKind::InvalidFilename)?;
        private_folder(folder)?;
        let taken = self.staged.borrow_mut().remove(&staged);
        let item = taken.ok_or(io::ErrorKind::NotFound)?;
        // Windows renames no file that is still open.
        let StagedFile { path, key, file } = item;
        drop(file);
        if let Err(error) = os::rename_new(&path, &to) {
            // The item stays staged, so that its owner can discard it.
            let file = File::open(&path)?;
            let item = StagedFile { path, key, file };
            self.staged.borrow_mut().insert(staged, item);
            return Err(error);
        }
        self.host.before("flush folder", &key).await?;
        os::flush_folder(folder)
    }

    /// Opens a published file, or returns `None` if there is none. A refusal to open one that is there is an error.
    async fn open(&self, key: &Key) -> Result<Option<File>, StorageError> {
        if let Err(error) = self.host.before("open", key).await {
            return Err(refused(&error));
        }
        match File::open(self.host.path(key)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            opened => opened.map(Some).map_err(|error| refused(&error)),
        }
    }

    async fn read_file(&self, key: &Key) -> Result<Option<Vec<u8>>, StorageError> {
        let Some(mut file) = self.open(key).await? else {
            return Ok(None);
        };
        let unreadable = |error: io::Error| StorageError::Unreadable(error.to_string());
        self.host.before("read", key).await.map_err(unreadable)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(unreadable)?;
        self.host.probe.note(&format!("read unmapped {key}"));
        Ok(Some(bytes))
    }

    async fn map_file(&self, key: &Key) -> Result<Option<Chunk>, StorageError> {
        if self.host.mapping == Mapping::Off {
            return Ok(None);
        }
        let path = self.host.path(key);
        let Some(file) = self.open(key).await? else {
            return Ok(None);
        };
        let reason = self
            .host
            .unsafe_to_map(&path)
            .map_err(|error| refused(&error))?;
        if let Some(reason) = reason {
            self.host.probe.note(&format!("not mapped {key}: {reason}"));
            return Ok(None);
        }
        // An empty file has nothing to map, and some hosts refuse it.
        if file.metadata().map_err(|error| refused(&error))?.len() == 0 {
            return Ok(None);
        }
        self.host
            .before("map", key)
            .await
            .map_err(|error| refused(&error))?;
        let mapped = os::map(&file).map_err(|error| refused(&error))?;
        self.host.probe.note(&format!("read mapped {key}"));
        Ok(Some(Chunk::new(mapped)))
    }

    async fn list_files(&self, prefix: &str) -> io::Result<Vec<Key>> {
        self.host.before("list", &prefix).await?;
        let root = self.host.root_of(prefix);
        let mut keys = Vec::new();
        let mut open = vec![root.join(prefix.split('/').next().unwrap_or(prefix))];
        while let Some(folder) = open.pop() {
            for entry in entries(&folder)? {
                if entry.file_type()?.is_dir() {
                    open.push(entry.path());
                } else if let Some(key) = key_of(root, &entry.path())
                    && key.as_str().starts_with(prefix)
                {
                    keys.push(key);
                }
            }
        }
        keys.sort();
        Ok(keys)
    }

    async fn claim_key(&self, key: &Key) -> io::Result<()> {
        let folder = self
            .host
            .folders
            .durable
            .join(format!("areas/{}/claims", self.area));
        let Some(name) = key.as_str().strip_prefix(BLOBS) else {
            return Ok(());
        };
        self.host.before("claim", key).await?;
        private_folder(&folder)?;
        private_file(&folder.join(name)).map(drop)
    }

    async fn clear_area(&self, area: &AreaId, claims: bool) -> io::Result<()> {
        self.host.before("clear", area).await?;
        if *area == self.area {
            self.staged.borrow_mut().clear();
        }
        self.empty_quarantine().await?;
        for folder in self.host.area_folders(area) {
            for part in ["staged", "scratch"] {
                for entry in entries(&folder.join(part))? {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let kept = format!("{area}-{part}-{name}");
                    self.remove_or_quarantine(&entry.path(), &kept).await?;
                }
            }
            if claims {
                absent(fs::remove_dir_all(&folder))?;
            }
        }
        self.host.probe.note(&format!("cleared {area}"));
        Ok(())
    }

    /// Deletes a file or, while the host holds it, takes it to where no attempt looks, under the name `kept`, which no other file there has.
    async fn remove_or_quarantine(&self, path: &Path, kept: &str) -> io::Result<()> {
        let removed = match self.host.before("delete", &path.display()).await {
            Ok(()) => absent(fs::remove_file(path)),
            refused => refused,
        };
        if removed.is_ok() {
            self.host.probe.note(&format!("deleted {}", path.display()));
            return Ok(());
        }
        let folder = self.host.folders.durable.join(QUARANTINE);
        private_folder(&folder)?;
        fs::rename(path, folder.join(kept))?;
        self.host
            .probe
            .note(&format!("quarantined {}", path.display()));
        Ok(())
    }

    /// Deletes what the host has let go of.
    async fn empty_quarantine(&self) -> io::Result<()> {
        for root in [&self.host.folders.durable, &self.host.folders.purgeable] {
            for entry in entries(&root.join(QUARANTINE))? {
                let path = entry.path();
                // A file that is still held waits for the next collection.
                if self.host.before("delete", &path.display()).await.is_ok()
                    && fs::remove_file(&path).is_ok()
                {
                    self.host.probe.note(&format!("deleted {}", path.display()));
                }
            }
        }
        Ok(())
    }

    async fn remove_key(&self, key: &Key) -> io::Result<()> {
        self.host.before("remove", key).await?;
        absent(fs::remove_file(self.host.path(key)))
    }

    async fn quarantine_key(&self, key: &Key) -> io::Result<()> {
        self.host.before("quarantine", key).await?;
        let root = self.host.root_of(key.as_str());
        let folder = root.join(QUARANTINE);
        private_folder(&folder)?;
        let name = key.as_str().replace('/', "-");
        absent(fs::rename(self.host.path(key), folder.join(name)))?;
        self.host.probe.note(&format!("quarantined {key}"));
        Ok(())
    }

    async fn write_scratch_file(&self, name: &JobId, bytes: &[u8]) -> io::Result<()> {
        self.host.before("write scratch", name).await?;
        let folder = self.folder("", "scratch");
        private_folder(&folder)?;
        private_file(&folder.join(name.to_string()))?.write_all(bytes)
    }

    async fn read_scratch_file(&self, name: &JobId) -> io::Result<Vec<u8>> {
        self.host.before("read scratch", name).await?;
        fs::read(self.folder("", "scratch").join(name.to_string()))
    }

    async fn hold_back(&self, bytes: u64) -> io::Result<()> {
        let folder = self.host.folders.durable.join(RESERVES);
        let path = folder.join(self.area.to_string());
        self.host.before("reserve", &bytes).await?;
        absent(fs::remove_file(&path))?;
        if bytes == 0 {
            return Ok(());
        }
        private_folder(&folder)?;
        if os::free_space(&folder)? < bytes {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let file = private_file(&path)?;
        match os::preallocate(&file, bytes) {
            Err(error) if os::is_unsupported(&error) => {
                // Zeroes take the space on a file system that promises none.
                io::copy(&mut io::repeat(0).take(bytes), &mut &file)?;
                file.sync_all()
            }
            reserved => reserved,
        }
    }

    async fn list_areas(&self) -> io::Result<Vec<AreaId>> {
        self.host.before("list", &"areas").await?;
        let mut areas = Vec::new();
        for root in [&self.host.folders.durable, &self.host.folders.purgeable] {
            for entry in entries(&root.join("areas"))? {
                let name = entry.file_name().to_string_lossy().into_owned();
                // The store makes every name there, so another one is none of its areas.
                if let Ok(area) = AreaId::try_from(name)
                    && !areas.contains(&area)
                {
                    areas.push(area);
                }
            }
            // Files that the host held when their area was cleared wait for the next collection, which clears this one too.
            if !entries(&root.join(QUARANTINE))?.is_empty()
                && let Ok(area) = AreaId::try_from(QUARANTINE.to_owned())
                && !areas.contains(&area)
            {
                areas.push(area);
            }
        }
        Ok(areas)
    }

    async fn list_claims(&self, area: &AreaId) -> io::Result<Vec<Key>> {
        self.host.before("list", area).await?;
        let folder = self
            .host
            .folders
            .durable
            .join(format!("areas/{area}/claims"));
        let mut keys = Vec::new();
        for entry in entries(&folder)? {
            if let Ok(chunk) = entry.file_name().to_string_lossy().parse() {
                keys.push(Key::blob(chunk));
            }
        }
        Ok(keys)
    }
}

const QUARANTINE: &str = "quarantine";
const RESERVES: &str = "reserves";

/// The key that a file stands for, or `None` for a file that the store did not name.
fn key_of(root: &Path, path: &Path) -> Option<Key> {
    let parts: Vec<_> = path
        .strip_prefix(root)
        .ok()?
        .iter()
        .map(|part| part.to_string_lossy())
        .collect();
    let parts: Vec<_> = parts.iter().map(AsRef::as_ref).collect();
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

impl Storage for AreaStorage {
    fn publication(&self) -> Publication {
        Publication::Rename
    }

    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId> {
        Box::pin(async move {
            self.create(key, size)
                .await
                .map_err(|error| refused(&error))
        })
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            self.write(staged, bytes)
                .await
                .map_err(|error| refused(&error))
        })
    }

    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        Box::pin(async move { self.sync(staged).await.map_err(|error| refused(&error)) })
    }

    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>> {
        let path = self
            .staged
            .borrow()
            .get(&staged)
            .map(|item| item.path.clone());
        let read = path.ok_or_else(no_such_item);
        let read = read.and_then(|path| fs::read(path).map_err(|error| refused(&error)));
        Box::pin(std::future::ready(read))
    }

    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            for item in staged {
                if let Err(error) = self.rename(*item).await {
                    return Err(match error.kind() {
                        io::ErrorKind::AlreadyExists => StorageError::Exists,
                        _ => refused(&error),
                    });
                }
            }
            Ok(())
        })
    }

    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        let item = self.staged.borrow_mut().remove(&staged);
        let removed = item.map_or(Ok(()), |StagedFile { path, file, .. }| {
            drop(file);
            absent(fs::remove_file(path))
        });
        Box::pin(std::future::ready(removed.map_err(|error| refused(&error))))
    }

    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>> {
        Box::pin(self.read_file(key))
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>> {
        debug_assert!(
            [BLOBS, WEIGHTS, JOBS]
                .iter()
                .any(|known| prefix.starts_with(known))
        );
        Box::pin(async move {
            self.list_files(prefix)
                .await
                .map_err(|error| refused(&error))
        })
    }

    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        Box::pin(async move { self.remove_key(key).await.map_err(|error| refused(&error)) })
    }

    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            self.quarantine_key(key)
                .await
                .map_err(|error| refused(&error))
        })
    }

    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>> {
        let size = match fs::metadata(self.host.path(key)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            found => found
                .map(|found| Some(found.len()))
                .map_err(|error| refused(&error)),
        };
        Box::pin(std::future::ready(size))
    }

    fn map<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Chunk>> {
        Box::pin(self.map_file(key))
    }

    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        Box::pin(async move { self.claim_key(key).await.map_err(|error| refused(&error)) })
    }

    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>> {
        Box::pin(async move { self.list_areas().await.map_err(|error| refused(&error)) })
    }

    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>> {
        Box::pin(async move {
            self.list_claims(area)
                .await
                .map_err(|error| refused(&error))
        })
    }

    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let cleared = self.clear_area(area, claims).await;
            cleared.map_err(|error| refused(&error))
        })
    }

    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let written = self.write_scratch_file(name, bytes).await;
            written.map_err(|error| refused(&error))
        })
    }

    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>> {
        Box::pin(async move {
            self.read_scratch_file(name)
                .await
                .map_err(|error| refused(&error))
        })
    }

    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()> {
        Box::pin(async move { self.hold_back(bytes).await.map_err(|error| refused(&error)) })
    }
}
