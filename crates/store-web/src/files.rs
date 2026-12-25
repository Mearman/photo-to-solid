//! The origin's private file system.

use js_sys::{ArrayBuffer, Uint8Array};
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    File, FileSystemDirectoryHandle, FileSystemFileHandle, FileSystemGetFileOptions,
    FileSystemReadWriteOptions, FileSystemSyncAccessHandle,
};

use crate::js::{Copied, scope};

const FOLDER: &str = "photo-to-solid";
/// The name of the file with which a store finds out whether it can have handles.
const TRIAL: &str = "trial";

/// The store's folder of files.
#[derive(Clone)]
pub(crate) struct Files {
    folder: FileSystemDirectoryHandle,
}

/// An open handle, which is closed when it is dropped, so that no error leaves a lock behind.
pub(crate) struct Handle(FileSystemSyncAccessHandle);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Handle {
    /// Writes all of `bytes` at `offset`. A browser may take fewer when it runs out of space, which this reports as such.
    pub(crate) fn write(&self, bytes: &[u8], offset: u64) -> Result<(), JsValue> {
        let options = FileSystemReadWriteOptions::new();
        options.set_at(offset as f64);
        let written = self.0.write_with_u8_array_and_options(bytes, &options)?;
        if (written - bytes.len() as f64).abs() > f64::EPSILON {
            return Err(crate::js::exception("QuotaExceededError"));
        }
        Ok(())
    }

    pub(crate) fn flush(&self) -> Result<(), JsValue> {
        self.0.flush()
    }

    pub(crate) fn read_all(&self) -> Result<Vec<u8>, JsValue> {
        let mut bytes = vec![0; self.0.get_size()? as usize];
        let options = FileSystemReadWriteOptions::new();
        options.set_at(0.0);
        self.0
            .read_with_u8_array_and_options(&mut bytes, &options)?;
        Ok(bytes)
    }

    /// Takes space for `size` bytes, as far as the browser accounts for it.
    pub(crate) fn extend(&self, size: u64) -> Result<(), JsValue> {
        self.0.truncate_with_f64(size as f64)
    }
}

impl Files {
    /// Opens the folder, or fails where the interface is absent or refused.
    pub(crate) async fn open() -> Result<Self, JsValue> {
        let manager = scope()?.navigator().storage();
        let offered = js_sys::Reflect::has(&manager, &"getDirectory".into())?;
        if manager.is_undefined() || !offered {
            return Err("this browser has no private file system".into());
        }
        let root = JsFuture::from(manager.get_directory()).await?;
        let root: FileSystemDirectoryHandle = root.dyn_into()?;
        let options = web_sys::FileSystemGetDirectoryOptions::new();
        options.set_create(true);
        let folder =
            JsFuture::from(root.get_directory_handle_with_options(FOLDER, &options)).await?;
        Ok(Self {
            folder: folder.dyn_into()?,
        })
    }

    /// Whether a handle on a new file can be had here. Several workers may try at once, so each has a file of its own.
    pub(crate) async fn try_handle(&self, own: &str) -> Result<(), JsValue> {
        let name = format!("{TRIAL}-{own}");
        let handle = self.handle(&name, true).await;
        let tried = handle.and_then(|handle| handle.write(&[1], 0));
        // The file is empty of meaning, and one that stays is used again under the same name.
        drop(self.remove(&name).await);
        tried
    }

    async fn file(&self, name: &str, create: bool) -> Result<FileSystemFileHandle, JsValue> {
        let options = FileSystemGetFileOptions::new();
        options.set_create(create);
        let file = JsFuture::from(self.folder.get_file_handle_with_options(name, &options)).await?;
        file.dyn_into()
    }

    pub(crate) async fn handle(&self, name: &str, create: bool) -> Result<Handle, JsValue> {
        let file = self.file(name, create).await?;
        let offered = js_sys::Reflect::has(&file, &"createSyncAccessHandle".into())?;
        if !offered {
            return Err("this browser has no synchronous handles here".into());
        }
        let handle = JsFuture::from(file.create_sync_access_handle()).await?;
        // The type check of a dynamic cast fails in engines that hide the constructor, so the call above is the proof.
        Ok(Handle(handle.unchecked_into()))
    }

    /// The file itself, which takes no lock and is read in the background.
    pub(crate) async fn snapshot(&self, name: &str) -> Result<File, JsValue> {
        let file = self.file(name, false).await?;
        JsFuture::from(file.get_file()).await?.dyn_into()
    }

    pub(crate) async fn read_snapshot(&self, name: &str) -> Result<Vec<u8>, JsValue> {
        let file = self.snapshot(name).await?;
        let bytes: ArrayBuffer = JsFuture::from(file.array_buffer()).await?.dyn_into()?;
        Ok(Copied::of(Uint8Array::new(&bytes)).bytes().to_vec())
    }

    pub(crate) async fn exists(&self, name: &str) -> Result<bool, JsValue> {
        match self.file(name, false).await {
            Ok(_) => Ok(true),
            Err(error) if crate::js::name(&error) == "NotFoundError" => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Removes a file. One that is not there is no error.
    pub(crate) async fn remove(&self, name: &str) -> Result<(), JsValue> {
        match JsFuture::from(self.folder.remove_entry(name)).await {
            Err(error) if crate::js::name(&error) == "NotFoundError" => Ok(()),
            removed => removed.map(drop),
        }
    }
}
