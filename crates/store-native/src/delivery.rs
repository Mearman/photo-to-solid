//! Delivery of a committed export into a folder that the user chose (`A-018`).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::PathBuf;
use std::rc::Rc;

use artefact_store::delivery::{DestinationFuture, Folder};
use artefact_store::probe::{Probe, Unwatched};

use crate::os;

/// A folder of the user.
pub struct UserFolder {
    path: PathBuf,
    probe: Rc<dyn Probe>,
}

impl UserFolder {
    /// Delivers into `path`, which must exist.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            probe: Rc::new(Unwatched),
        }
    }

    /// Puts a recorder beneath every later call.
    #[must_use]
    pub fn watched(mut self, probe: Rc<dyn Probe>) -> Self {
        self.probe = probe;
        self
    }

    /// The final path of `name`, which must be one plain file name.
    fn target(&self, name: &str) -> io::Result<PathBuf> {
        let plain = std::path::Path::new(name);
        let mut parts = plain.components();
        let first = parts.next();
        let is_plain =
            matches!(first, Some(std::path::Component::Normal(_))) && parts.next().is_none();
        if is_plain {
            Ok(self.path.join(plain))
        } else {
            Err(io::ErrorKind::InvalidFilename.into())
        }
    }

    /// The temporary name, which a repeat uses again, so that nothing piles up.
    fn temporary(&self, name: &str) -> io::Result<PathBuf> {
        self.target(name)?;
        Ok(self.path.join(format!(".{name}.partial")))
    }

    async fn before(&self, call: &str, name: &str) -> io::Result<()> {
        self.probe.before(call, name).await.map_err(os::injected)
    }

    async fn start(&self, name: &str, size: u64) -> io::Result<()> {
        self.before("deliver create", name).await?;
        let file = File::create(self.temporary(name)?)?;
        if size == 0 {
            return Ok(());
        }
        if os::free_space(&self.path)? < size {
            return Err(io::ErrorKind::StorageFull.into());
        }
        match os::preallocate(&file, size) {
            Err(error) if os::is_unsupported(&error) => Ok(()),
            allocated => allocated,
        }
    }

    async fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .append(true)
            .open(self.temporary(name)?)?;
        for piece in bytes.chunks(self.probe.piece()) {
            self.before("deliver write", name).await?;
            file.write_all(piece)?;
        }
        Ok(())
    }

    async fn sync(&self, name: &str) -> io::Result<()> {
        self.before(&format!("deliver {}", os::FLUSH), name).await?;
        OpenOptions::new()
            .append(true)
            .open(self.temporary(name)?)?
            .sync_all()
    }

    async fn read(&self, name: &str, offset: u64, length: usize) -> io::Result<Vec<u8>> {
        self.before("deliver read", name).await?;
        let mut file = File::open(self.temporary(name)?)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::with_capacity(length);
        file.take(length as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    async fn rename(&self, name: &str) -> io::Result<()> {
        self.before("deliver rename", name).await?;
        fs::rename(self.temporary(name)?, self.target(name)?)?;
        os::flush_folder(&self.path)
    }

    async fn remove(&self, name: &str) -> io::Result<()> {
        fs::remove_file(self.temporary(name)?)
    }

    /// Adds the destination to an error, which is what the user is shown (`A-160`).
    fn named(&self, result: io::Result<()>) -> Result<(), String> {
        result.map_err(|error| self.error(&error))
    }

    fn error(&self, error: &io::Error) -> String {
        format!("{}: {error}", self.path.display())
    }
}

impl Folder for UserFolder {
    fn begin<'a>(&'a self, name: &'a str, size: u64) -> DestinationFuture<'a, ()> {
        Box::pin(async move { self.named(self.start(name, size).await) })
    }

    fn append<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> DestinationFuture<'a, ()> {
        Box::pin(async move { self.named(self.write(name, bytes).await) })
    }

    fn flush<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()> {
        Box::pin(async move { self.named(self.sync(name).await) })
    }

    fn read_back<'a>(
        &'a self,
        name: &'a str,
        offset: u64,
        length: usize,
    ) -> DestinationFuture<'a, Vec<u8>> {
        Box::pin(async move {
            let read = self.read(name, offset, length).await;
            read.map_err(|error| self.error(&error))
        })
    }

    fn finish<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()> {
        Box::pin(async move { self.named(self.rename(name).await) })
    }

    fn abandon<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()> {
        Box::pin(async move { self.named(self.remove(name).await) })
    }
}
