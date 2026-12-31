//! Hands a committed export to the user's destination (`A-018`, `A-160`, `A-161`).

use std::fmt;

use core_contracts::LocalFuture;

use crate::manifest::ArtefactRecord;
use crate::store::{ArtefactStore, StoreError};

/// The result of one call on a destination, with the host's error.
pub type DestinationFuture<'a, T> = LocalFuture<'a, Result<T, String>>;

/// A folder in which files can be renamed. A file is written under a temporary name and takes its final one only when it is whole.
pub trait Folder {
    /// Starts, or starts again, the temporary file that belongs to `name`.
    fn begin<'a>(&'a self, name: &'a str, size: u64) -> DestinationFuture<'a, ()>;

    /// Appends to the temporary file.
    fn append<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> DestinationFuture<'a, ()>;

    /// Hands the temporary file to the device.
    fn flush<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()>;

    /// Reads up to `length` bytes of the temporary file from `offset`.
    fn read_back<'a>(
        &'a self,
        name: &'a str,
        offset: u64,
        length: usize,
    ) -> DestinationFuture<'a, Vec<u8>>;

    /// Gives the temporary file its final name, in place of any file there.
    fn finish<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()>;

    /// Removes the temporary file, if there is one.
    fn abandon<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()>;
}

/// A destination that takes a file and does not say what became of it, such as a browser download or a mobile document picker.
pub trait HandOver {
    /// Opens the hand-over of `name`.
    fn begin<'a>(&'a self, name: &'a str, size: u64) -> DestinationFuture<'a, ()>;

    /// Passes the next bytes on. The caller keeps none of them.
    fn append<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> DestinationFuture<'a, ()>;

    /// Ends the hand-over of `name`.
    fn finish<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()>;
}

/// Where a delivery goes.
#[derive(Clone, Copy)]
pub enum Destination<'a> {
    /// A folder that allows renames.
    Folder(&'a dyn Folder),
    /// A hand-over.
    HandOver(&'a dyn HandOver),
}

/// One file to deliver: its name at the destination and how the store holds it.
#[derive(Clone, Copy, Debug)]
pub struct Parcel<'a> {
    /// The final name.
    pub name: &'a str,
    /// The committed copy.
    pub record: &'a ArtefactRecord,
}

/// What the application may say about a delivery that raised no error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivered {
    /// Both files are at the destination under their final names, with matching digests.
    Saved,
    /// Both files were handed over. Whether they were saved is unknown, so the delivery is offered again.
    HandedOver,
}

/// Why a delivery failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryError {
    /// The committed copy could not be read.
    Store(StoreError),
    /// The destination refused a step on the named file.
    Destination {
        /// The file's name at the destination.
        name: String,
        /// The host's error.
        error: String,
    },
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(formatter),
            Self::Destination { name, error } => write!(formatter, "{name}: {error}"),
        }
    }
}

impl From<StoreError> for DeliveryError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl ArtefactStore {
    /// Delivers an export and its sidecar, the sidecar first. It holds one chunk at a time, and it can be repeated.
    ///
    /// # Errors
    /// Returns [`DeliveryError`]. A folder then holds no partial file under a final name, and no export without its sidecar.
    pub async fn deliver(
        &self,
        sidecar: Parcel<'_>,
        export: Parcel<'_>,
        destination: Destination<'_>,
    ) -> Result<Delivered, DeliveryError> {
        for parcel in [sidecar, export] {
            match destination {
                Destination::Folder(folder) => self.save(parcel, folder).await?,
                Destination::HandOver(target) => self.hand_over(parcel, target).await?,
            }
        }
        Ok(match destination {
            Destination::Folder(_) => Delivered::Saved,
            Destination::HandOver(_) => Delivered::HandedOver,
        })
    }

    async fn save(&self, parcel: Parcel<'_>, folder: &dyn Folder) -> Result<(), DeliveryError> {
        let saved = self.save_checked(parcel, folder).await;
        if saved.is_err() {
            // The error that stopped the delivery is the one to report. A temporary file that stays is replaced by a repeat.
            drop(folder.abandon(parcel.name).await);
        }
        saved
    }

    async fn save_checked(
        &self,
        parcel: Parcel<'_>,
        folder: &dyn Folder,
    ) -> Result<(), DeliveryError> {
        let refused = |error: String| DeliveryError::Destination {
            name: parcel.name.to_owned(),
            error,
        };
        let begun = folder.begin(parcel.name, parcel.record.size).await;
        begun.map_err(refused)?;
        for index in 0..parcel.record.chunks.len() {
            if let Some(chunk) = self.read_chunk(parcel.record, index).await? {
                let appended = folder.append(parcel.name, &chunk).await;
                appended.map_err(refused)?;
            }
        }
        folder.flush(parcel.name).await.map_err(refused)?;
        let mut offset = 0;
        for expected in &parcel.record.chunks {
            let length = (parcel.record.size - offset).min(parcel.record.chunk_size);
            let copy = folder.read_back(parcel.name, offset, length as usize).await;
            if self.hash_chunk(&copy.map_err(refused)?).await? != *expected {
                return Err(refused(
                    "the written file does not match its digest".to_owned(),
                ));
            }
            offset += length;
        }
        folder.finish(parcel.name).await.map_err(refused)
    }

    async fn hand_over(
        &self,
        parcel: Parcel<'_>,
        target: &dyn HandOver,
    ) -> Result<(), DeliveryError> {
        let refused = |error: String| DeliveryError::Destination {
            name: parcel.name.to_owned(),
            error,
        };
        let begun = target.begin(parcel.name, parcel.record.size).await;
        begun.map_err(refused)?;
        for index in 0..parcel.record.chunks.len() {
            if let Some(chunk) = self.read_chunk(parcel.record, index).await? {
                let appended = target.append(parcel.name, &chunk).await;
                appended.map_err(refused)?;
            }
        }
        target.finish(parcel.name).await.map_err(refused)
    }
}
