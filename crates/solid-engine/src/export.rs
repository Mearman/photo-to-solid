//! Reads a stored solid piece by piece and writes it as one stream of bytes, within the buffer of `A-082`.

use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::names::{ElementType, ExportFormat};
use core_contracts::schema::{self, ArrayRef};
use core_contracts::stage::{ArtefactWriter, Chunk, StageContext, StageError, read_artefact};

use crate::mesh::COORDINATES;
use crate::predicates::Point;
use crate::{stl, threemf};

/// How many bytes are gathered before they are handed on.
pub const GATHERED: usize = 1 << 16;

/// A destination for bytes in the order of the file. Every one receives the same bytes, whether or not it could seek.
pub struct Output<'a> {
    writer: Box<dyn ArtefactWriter + 'a>,
    size: u64,
}

impl<'a> Output<'a> {
    /// Starts a new payload.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn start(context: &'a dyn StageContext) -> Result<Self, StageError> {
        Ok(Self {
            writer: context.create().await?,
            size: 0,
        })
    }

    /// Hands on `bytes` and empties them, if there are enough or this is the end.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn drain(&mut self, bytes: &mut Vec<u8>, end: bool) -> Result<(), StageError> {
        if end || bytes.len() >= GATHERED {
            self.writer.append(bytes).await?;
            self.size += bytes.len() as u64;
            bytes.clear();
        }
        Ok(())
    }

    /// Publishes the payload and returns its address and size.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn finish(self) -> Result<(ContentAddress, u64), StageError> {
        Ok((self.writer.finish().await?, self.size))
    }
}

/// The items of a stored array, of which a few chunks are kept in memory.
struct Items<'a> {
    context: &'a dyn StageContext,
    address: ContentAddress,
    count: u64,
    /// The size of an item in bytes.
    size: usize,
    /// The chunks in memory with their indices, the one used last at the end.
    kept: Vec<(u64, Chunk)>,
    keep: usize,
}

impl<'a> Items<'a> {
    fn new(
        context: &'a dyn StageContext,
        array: &ArrayRef,
        element: ElementType,
        keep: usize,
    ) -> Result<Self, StageError> {
        let [count, 3] = array.shape[..] else {
            return Err(StageError::Artefact(
                "an array of the solid has another shape".to_owned(),
            ));
        };
        if array.element != element {
            return Err(StageError::Artefact(
                "an array of the solid has another type".to_owned(),
            ));
        }
        Ok(Self {
            context,
            address: array.address,
            count,
            size: element.size() as usize * 3,
            kept: Vec::new(),
            keep: keep.max(1),
        })
    }

    async fn chunk(&mut self, index: u64) -> Result<&[u8], StageError> {
        if let Some(at) = self.kept.iter().position(|(kept, _)| *kept == index) {
            if at + 1 != self.kept.len() {
                let used = self.kept.remove(at);
                self.kept.push(used);
            }
        } else {
            if self.kept.len() == self.keep {
                self.kept.remove(0);
            }
            let chunk = self.context.read_chunk(self.address, index).await?;
            let chunk = chunk.ok_or_else(|| {
                StageError::Artefact("an array of the solid is shorter than it says".to_owned())
            })?;
            self.kept.push((index, chunk));
        }
        Ok(self.kept.last().map_or(&[], |(_, chunk)| &**chunk))
    }

    /// Copies one item to the front of `into`.
    async fn read(&mut self, item: u64, into: &mut [u8; 24]) -> Result<(), StageError> {
        if item >= self.count {
            return Err(StageError::Artefact(
                "a face of the solid names a vertex that does not exist".to_owned(),
            ));
        }
        let chunk_size = self.context.chunk_size();
        let (mut at, mut done) = (item * self.size as u64, 0);
        while done < self.size {
            let within = (at % chunk_size) as usize;
            let left = self.size - done;
            let chunk = self.chunk(at / chunk_size).await?;
            let part = chunk
                .get(within..chunk.len().min(within + left))
                .unwrap_or(&[]);
            if part.is_empty() {
                return Err(StageError::Artefact(
                    "an array of the solid is shorter than it says".to_owned(),
                ));
            }
            into[done..done + part.len()].copy_from_slice(part);
            done += part.len();
            at += part.len() as u64;
        }
        Ok(())
    }
}

/// A stored solid that is read piece by piece.
pub struct StoredSolid<'a> {
    positions: Items<'a>,
    triangles: Items<'a>,
}

impl<'a> StoredSolid<'a> {
    /// Opens a solid, keeping at most `keep` chunks of its vertices in memory.
    ///
    /// # Errors
    /// Returns the store's refusal, or [`StageError::Artefact`] for arrays that are not a mesh.
    pub async fn open(
        context: &'a dyn StageContext,
        solid: ArtefactRef<schema::Mesh>,
        keep: usize,
    ) -> Result<Self, StageError> {
        let mesh = read_artefact(context, solid).await?;
        Ok(Self {
            positions: Items::new(context, &mesh.positions, ElementType::F64, keep)?,
            triangles: Items::new(context, &mesh.triangles, ElementType::U32, 1)?,
        })
    }

    /// The number of vertices.
    #[must_use]
    pub const fn vertices(&self) -> u64 {
        self.positions.count
    }

    /// The number of facets.
    #[must_use]
    pub const fn facets(&self) -> u64 {
        self.triangles.count
    }

    /// One vertex, as a file stores it.
    ///
    /// # Errors
    /// Returns the store's refusal, or [`StageError::Artefact`] for a vertex that a file could not store without changing it, which the gate therefore cannot have judged.
    pub async fn vertex(&mut self, index: u64) -> Result<Point, StageError> {
        let mut bytes = [0; 24];
        self.positions.read(index, &mut bytes).await?;
        let (parts, _) = bytes.as_chunks::<8>();
        let mut point = [0.0; 3];
        for (axis, part) in parts.iter().enumerate() {
            let exact = f64::from_le_bytes(*part);
            let stored = exact as f32;
            let size = stored.abs();
            let fits = f64::from(stored).to_bits() == exact.to_bits()
                && ((COORDINATES[0]..=COORDINATES[1]).contains(&size) || stored.to_bits() == 0);
            if !fits {
                return Err(StageError::Artefact(
                    "a vertex of the solid is not in the form that a file stores".to_owned(),
                ));
            }
            point[axis] = stored;
        }
        Ok(point)
    }

    /// The vertices of one facet.
    ///
    /// # Errors
    /// Returns the store's refusal, or [`StageError::Artefact`] if the facet names a vertex that does not exist.
    pub async fn facet(&mut self, index: u64) -> Result<[u32; 3], StageError> {
        let mut bytes = [0; 24];
        self.triangles.read(index, &mut bytes).await?;
        let (parts, _) = bytes.as_chunks::<4>();
        let facet = [parts[0], parts[1], parts[2]].map(u32::from_le_bytes);
        if facet
            .iter()
            .any(|vertex| u64::from(*vertex) >= self.positions.count)
        {
            return Err(StageError::Artefact(
                "a face of the solid names a vertex that does not exist".to_owned(),
            ));
        }
        Ok(facet)
    }
}

/// Writes a stored solid to a file and returns the file's address and size and the number of facets.
///
/// The buffer is `buffer_max` bytes at most: a third of it keeps vertices, and the rest is left to the chunks that the store and the host hold for reads, writes, and digests.
///
/// # Errors
/// Returns the store's refusal, or [`StageError::Artefact`] for a solid that the format cannot hold.
pub async fn write_file(
    context: &dyn StageContext,
    format: ExportFormat,
    solid: ArtefactRef<schema::Mesh>,
    buffer_max: u64,
) -> Result<(ContentAddress, u64, u64), StageError> {
    let keep = buffer_max / 3 / context.chunk_size().max(1);
    let mut stored = StoredSolid::open(context, solid, keep as usize).await?;
    let mut output = Output::start(context).await?;
    match format {
        ExportFormat::ThreeMf => threemf::write(&mut stored, &mut output, context).await?,
        ExportFormat::Stl => stl::write(&mut stored, &mut output, context).await?,
        ExportFormat::Step => {
            return Err(StageError::Artefact(
                "a mesh cannot be written as STEP".to_owned(),
            ));
        }
    }
    let facets = stored.facets();
    let (address, size) = output.finish().await?;
    Ok((address, size, facets))
}

/// The number of facets or vertices between two looks at whether the export was cancelled.
pub const CANCEL_BATCH: u64 = 1 << 12;

/// Stops an export that was cancelled.
///
/// # Errors
/// Returns [`StageError::Cancelled`] if it was.
pub fn check_cancelled(context: &dyn StageContext, done: u64) -> Result<(), StageError> {
    if done.is_multiple_of(CANCEL_BATCH) && context.is_cancelled() {
        return Err(StageError::Cancelled);
    }
    Ok(())
}
