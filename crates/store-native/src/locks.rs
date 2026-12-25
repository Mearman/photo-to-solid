//! Locks on files, which the operating system releases when their holder's process ends, however it ends (`A-113`).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::PathBuf;

use artefact_store::lock::{LockGuard, LockProvider};
use core_contracts::LocalFuture;

/// The locks of one application, each a file in one folder.
#[derive(Clone, Debug)]
pub struct FileLocks {
    folder: PathBuf,
}

/// A lock that is held for as long as this value lives.
#[derive(Debug)]
pub struct FileLock {
    /// Closing the file releases the lock.
    _file: File,
    signature: PathBuf,
}

impl LockGuard for FileLock {}

impl FileLock {
    /// Writes the identifier of this process beside the lock, for whoever finds the lock held. It has a file of its own, since Windows lets nobody read a locked one.
    ///
    /// # Errors
    /// Returns the host's error.
    pub fn sign(&mut self) -> io::Result<()> {
        fs::write(&self.signature, std::process::id().to_string())
    }
}

impl FileLocks {
    /// Keeps the locks in `folder`, which is created when the first one is taken.
    #[must_use]
    pub const fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    fn open(&self, name: &str) -> io::Result<File> {
        fs::create_dir_all(&self.folder)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        options.open(self.folder.join(name))
    }

    /// Takes the lock called `name`, or returns `None` at once while another holder has it.
    ///
    /// # Errors
    /// Returns the host's error.
    pub fn take(&self, name: &str) -> io::Result<Option<FileLock>> {
        let file = self.open(name)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(FileLock {
                _file: file,
                signature: self.signature(name),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// The process that has signed the lock called `name`. Only while the lock is held does that process live.
    ///
    /// # Errors
    /// Returns the host's error.
    pub fn holder(&self, name: &str) -> io::Result<Option<u32>> {
        match fs::read_to_string(self.signature(name)) {
            // The holder has the lock and has not signed yet.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            text => Ok(text?.trim().parse().ok()),
        }
    }

    /// Removes the files of a lock whose name is never used again.
    ///
    /// # Errors
    /// Returns the host's error.
    pub fn forget(&self, name: &str) -> io::Result<()> {
        for path in [self.signature(name), self.folder.join(name)] {
            match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    fn signature(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.process"))
    }
}

impl LockProvider for FileLocks {
    fn try_acquire<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Option<Box<dyn LockGuard>>, String>> {
        let taken = self.take(name).map_err(|error| error.to_string());
        let guard = taken.map(|lock| lock.map(|lock| Box::new(lock) as Box<dyn LockGuard>));
        Box::pin(std::future::ready(guard))
    }
}
