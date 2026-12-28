//! Handing an export over to the browser's download (`A-018`, `A-082`).

use std::cell::RefCell;
use std::rc::Rc;

use artefact_store::delivery::{DestinationFuture, HandOver};
use artefact_store::probe::{Probe, Unwatched};
use js_sys::Array;
use wasm_bindgen::JsValue;
use web_sys::{Blob, File};

use crate::database::{BYTES, Database};
use crate::files::{Files, Handle};
use crate::js::{Copied, exception, reason};

/// The type of every file that is handed over. A browser guesses that of a file without one, and Android then adds the extension of its guess to the file's name.
const TYPE: &str = "application/octet-stream";

/// Gets a finished file with its name.
pub type Deliver = Box<dyn Fn(&str, &Blob)>;

/// Collects a file where the browser keeps it out of this worker's memory, and passes it on whole.
///
/// The file is assembled in the private file system where handles are to be had. Otherwise each part goes through IndexedDB, which gives back a [`Blob`] that lies on the disk, and the file is a blob of these.
pub struct Download {
    /// Takes the finished file. It runs in a worker, so it sends both to the page, which alone can start a download.
    deliver: Deliver,
    files: Option<Files>,
    database: Database,
    open: RefCell<Option<Assembly>>,
    probe: Rc<dyn Probe>,
}

struct Assembly {
    handle: Option<Handle>,
    written: u64,
    parts: Array,
}

impl Download {
    /// Prepares hand-overs that end in `deliver`.
    ///
    /// # Errors
    /// Returns the browser's refusal of IndexedDB.
    pub async fn new(deliver: Deliver) -> Result<Self, String> {
        let database = Database::open().await.map_err(|error| reason(&error))?;
        let files = Files::open().await.ok();
        let usable = match &files {
            Some(files) => files.try_handle("download").await.is_ok(),
            None => false,
        };
        Ok(Self {
            deliver,
            files: files.filter(|_| usable),
            database,
            open: RefCell::default(),
            probe: Rc::new(Unwatched),
        })
    }

    /// Puts a recorder beneath every later call.
    #[must_use]
    pub fn watched(mut self, probe: Rc<dyn Probe>) -> Self {
        self.probe = probe;
        self
    }

    fn file_name(name: &str) -> String {
        format!("download-{name}")
    }

    async fn before(&self, call: &str, name: &str) -> Result<(), JsValue> {
        let refusal = self.probe.before(&format!("hand over {call}"), name).await;
        refusal.map_err(|_| exception("UnknownError"))
    }

    async fn start(&self, name: &str) -> Result<(), JsValue> {
        self.before("begin", name).await?;
        let handle = match &self.files {
            Some(files) => {
                // What an earlier hand-over left under this name has been downloaded or was cut short.
                files.remove(&Self::file_name(name)).await?;
                Some(files.handle(&Self::file_name(name), true).await?)
            }
            None => None,
        };
        self.open.replace(Some(Assembly {
            handle,
            written: 0,
            parts: Array::new(),
        }));
        Ok(())
    }

    async fn add(&self, name: &str, bytes: &[u8]) -> Result<(), JsValue> {
        self.before("append", name).await?;
        let mut assembly = self
            .open
            .borrow_mut()
            .take()
            .ok_or("no hand-over is open")?;
        let added = match &assembly.handle {
            Some(handle) => handle.write(bytes, assembly.written),
            None => self.part(name, bytes, &assembly).await,
        };
        assembly.written += bytes.len() as u64;
        self.open.replace(Some(assembly));
        added
    }

    /// Passes one part through IndexedDB.
    async fn part(&self, name: &str, bytes: &[u8], assembly: &Assembly) -> Result<(), JsValue> {
        let copy = Copied::new(bytes);
        let blob = Blob::new_with_u8_array_sequence(&Array::of1(copy.bytes()))?;
        let key = format!("{}-{}", Self::file_name(name), assembly.written);
        self.database.put(BYTES, &key, &blob).await?;
        let stored = self.database.get(BYTES, &key).await?;
        // The blob that comes back outlives its record.
        self.database.delete(BYTES, &key).await?;
        assembly.parts.push(&stored);
        Ok(())
    }

    async fn close(&self, name: &str) -> Result<(), JsValue> {
        self.before("finish", name).await?;
        let assembly = self
            .open
            .borrow_mut()
            .take()
            .ok_or("no hand-over is open")?;
        let blob: Blob = match (assembly.handle, &self.files) {
            (Some(handle), Some(files)) => {
                handle.flush()?;
                drop(handle);
                let file: File = files.snapshot(&Self::file_name(name)).await?;
                file.into()
            }
            _ => Blob::new_with_blob_sequence(&assembly.parts)?,
        };
        // The same bytes, not a copy of them.
        let typed = blob.slice_with_f64_and_f64_and_content_type(0.0, blob.size(), TYPE)?;
        (self.deliver)(name, &typed);
        Ok(())
    }
}

/// Adds the destination to an error, which is what the user is shown (`A-160`).
fn named(result: Result<(), JsValue>) -> Result<(), String> {
    result.map_err(|error| format!("the browser's download destination: {}", reason(&error)))
}

impl HandOver for Download {
    fn begin<'a>(&'a self, name: &'a str, _: u64) -> DestinationFuture<'a, ()> {
        Box::pin(async move { named(self.start(name).await) })
    }

    fn append<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> DestinationFuture<'a, ()> {
        Box::pin(async move { named(self.add(name, bytes).await) })
    }

    fn finish<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()> {
        Box::pin(async move { named(self.close(name).await) })
    }
}
