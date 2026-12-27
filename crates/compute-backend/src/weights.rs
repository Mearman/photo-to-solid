//! The project's weight format (`A-057`): a header with the format version, then each tensor row by row, so that a tile of rows can be read alone.
//!
//! The file starts with [`MAGIC`], the major and minor version (16 bits each), and the length of the table that follows (32 bits), all little-endian. The table is JSON. Each tensor starts at a multiple of [`ALIGNMENT`] after it. A row of FP16 weights is padded to a multiple of 4 bytes. A row of INT8 or INT4 weights is a sequence of blocks of 64 weights, or of 32 where the name of the precision says so, each with its scale (FP32) and zero point before its unsigned codes, and the last block is padded. A weight is its scale times the difference of its code and the zero point.

use std::fmt;
use std::ops::Range;

use core_contracts::LocalFuture;
use core_contracts::stage::{StageContext, StageError};
use core_contracts::version::ContractVersion;
use serde::{Deserialize, Serialize};

use crate::half;
use crate::kernel::{BLOCK, BLOCK_HEAD, WeightPrecision};

/// Whether a build that reads version `own` reads a file of version `found`: the same major version with a minor one that is no later (`A-130`).
#[must_use]
pub const fn accepts(own: ContractVersion, found: ContractVersion) -> bool {
    found.major == own.major && found.minor <= own.minor
}

/// The first bytes of a weight file.
pub const MAGIC: [u8; 4] = *b"P2SW";
/// The version that this build writes and reads.
pub const VERSION: ContractVersion = ContractVersion::new(1, 1);
/// The alignment of each tensor in bytes, the largest that a GPU asks of a buffer offset.
pub const ALIGNMENT: u64 = 256;
const HEAD: usize = 12;

/// One tensor of a weight file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tensor {
    /// Its name.
    pub name: String,
    /// How it is stored.
    pub precision: WeightPrecision,
    /// The number of rows.
    pub rows: u32,
    /// The number of weights in a row.
    pub columns: u32,
    /// The offset of the first row from the start of the file.
    pub offset: u64,
}

impl Tensor {
    /// The bytes of a range of rows in the file.
    #[must_use]
    pub const fn range(&self, rows: &Range<u32>) -> Range<u64> {
        let row = self.precision.row_bytes(self.columns);
        self.offset + rows.start as u64 * row..self.offset + rows.end as u64 * row
    }
}

/// Why a weight file is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WeightError {
    /// It is no weight file, or damaged.
    Malformed(String),
    /// This build does not read its version (`A-130`).
    Version(ContractVersion),
}

impl fmt::Display for WeightError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "not a weight file: {reason}"),
            Self::Version(found) => write!(
                f,
                "the weight file has format version {found:?}, and this build reads {VERSION:?}"
            ),
        }
    }
}

impl std::error::Error for WeightError {}

fn malformed(reason: &str) -> WeightError {
    WeightError::Malformed(reason.to_owned())
}

/// The table of a weight file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The tensors in the order of their offsets.
    pub tensors: Vec<Tensor>,
}

impl Header {
    /// The number of bytes from the start of the file that hold the header, read from its first 12 bytes. The version is judged first, so nothing of an incompatible file is read as if it were this version.
    ///
    /// # Errors
    /// Returns [`WeightError`] if the file is none or has another version.
    pub fn length(start: &[u8]) -> Result<u64, WeightError> {
        let Some(([m0, m1, m2, m3, a, b, c, d, w, x, y, z], _)) = start.split_first_chunk::<HEAD>()
        else {
            return Err(malformed("it is too short"));
        };
        if [*m0, *m1, *m2, *m3] != MAGIC {
            return Err(malformed("its first bytes are others"));
        }
        let version =
            ContractVersion::new(u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]));
        if !accepts(VERSION, version) {
            return Err(WeightError::Version(version));
        }
        Ok(HEAD as u64 + u64::from(u32::from_le_bytes([*w, *x, *y, *z])))
    }

    /// Reads the header of a file of `size` bytes from its start.
    ///
    /// # Errors
    /// Returns [`WeightError`] if the file is none, has another version, or names bytes that it does not have.
    pub fn read(start: &[u8], size: u64) -> Result<Self, WeightError> {
        let length = usize::try_from(Self::length(start)?).map_err(|_| malformed("its table"))?;
        let table = start
            .get(HEAD..length)
            .ok_or_else(|| malformed("its table is cut short"))?;
        let tensors: Vec<Tensor> =
            serde_json::from_slice(table).map_err(|error| malformed(&error.to_string()))?;
        let mut end = length as u64;
        for tensor in &tensors {
            let bytes = u64::from(tensor.rows)
                .checked_mul(tensor.precision.row_bytes(tensor.columns))
                .and_then(|bytes| bytes.checked_add(tensor.offset));
            let Some(last) = bytes else {
                return Err(malformed("a tensor has no size"));
            };
            if tensor.offset < end || !tensor.offset.is_multiple_of(ALIGNMENT) || last > size {
                return Err(malformed(&format!(
                    "{} lies outside its place",
                    tensor.name
                )));
            }
            end = last;
        }
        Ok(Self { tensors })
    }

    /// The tensor with this name.
    ///
    /// # Errors
    /// Returns [`WeightError::Malformed`] if there is none.
    pub fn tensor(&self, name: &str) -> Result<&Tensor, WeightError> {
        let mut tensors = self.tensors.iter();
        let found = tensors.find(|tensor| tensor.name == name);
        found.ok_or_else(|| malformed(&format!("it has no tensor {name}")))
    }
}

/// Writes a weight file from tensors that are already in rows of the format. The offsets that they carry are replaced.
///
/// # Errors
/// Returns [`WeightError::Malformed`] if a tensor does not have the size that its shape gives.
pub fn write(
    tensors: &[(Tensor, &[u8])],
    version: ContractVersion,
) -> Result<Vec<u8>, WeightError> {
    let mut placed: Vec<Tensor> = tensors.iter().map(|(tensor, _)| tensor.clone()).collect();
    for (tensor, bytes) in tensors {
        let row = tensor.precision.row_bytes(tensor.columns);
        if bytes.len() as u64 != u64::from(tensor.rows) * row {
            return Err(malformed(&format!("{} has another size", tensor.name)));
        }
    }
    // The digits of the offsets change the length of the table, so the table is padded with spaces to a fixed bound.
    let widest = tensors.len() * u64::MAX.to_string().len();
    let encode = |placed: &[Tensor]| {
        serde_json::to_vec(placed).map_err(|error| malformed(&error.to_string()))
    };
    let length = encode(&placed)?.len() + widest;
    let mut end = (HEAD + length) as u64;
    for (tensor, (_, bytes)) in placed.iter_mut().zip(tensors) {
        tensor.offset = end.next_multiple_of(ALIGNMENT);
        end = tensor.offset + bytes.len() as u64;
    }
    let mut table = encode(&placed)?;
    table.resize(length, b' ');
    let mut file = MAGIC.to_vec();
    file.extend(version.major.to_le_bytes());
    file.extend(version.minor.to_le_bytes());
    file.extend(
        u32::try_from(length)
            .map_err(|_| malformed("its table"))?
            .to_le_bytes(),
    );
    file.extend(table);
    for (tensor, (_, bytes)) in placed.iter().zip(tensors) {
        file.resize(tensor.offset as usize, 0);
        file.extend_from_slice(bytes);
    }
    Ok(file)
}

/// Unpacks one weight row into `target`, whose length is the number of columns.
#[inline(always)]
pub fn unpack_row(precision: WeightPrecision, row: &[u8], target: &mut [f32]) {
    match precision {
        WeightPrecision::Fp16 => {
            for (value, bits) in target.iter_mut().zip(row.as_chunks::<2>().0) {
                *value = half::widen(u16::from_le_bytes(*bits));
            }
        }
        WeightPrecision::Fp32 => {
            for (value, word) in target.iter_mut().zip(row.as_chunks::<4>().0) {
                *value = f32::from_le_bytes(*word);
            }
        }
        WeightPrecision::Int8 => {
            unpack_blocks::<{ (BLOCK_HEAD + BLOCK) as usize }, { BLOCK as usize }>(
                row, target, byte,
            );
        }
        WeightPrecision::Int4 => {
            unpack_blocks::<{ (BLOCK_HEAD + BLOCK / 2) as usize }, { BLOCK as usize }>(
                row, target, nibble,
            );
        }
        WeightPrecision::Int8Fine => {
            unpack_blocks::<{ (BLOCK_HEAD + BLOCK / 2) as usize }, { BLOCK as usize / 2 }>(
                row, target, byte,
            );
        }
        WeightPrecision::Int4Fine => {
            unpack_blocks::<{ (BLOCK_HEAD + BLOCK / 4) as usize }, { BLOCK as usize / 2 }>(
                row, target, nibble,
            );
        }
    }
}

/// The code at `index` among codes of a byte each.
#[inline(always)]
fn byte(codes: &[u8], index: usize) -> u8 {
    codes[index]
}

/// The code at `index` among codes of half a byte each, the lower half first.
#[inline(always)]
fn nibble(codes: &[u8], index: usize) -> u8 {
    codes[index / 2] >> (index % 2 * 4) & 15
}

/// Unpacks blocks of `SIZE` bytes that hold `LENGTH` weights each.
#[inline(always)]
fn unpack_blocks<const SIZE: usize, const LENGTH: usize>(
    row: &[u8],
    target: &mut [f32],
    code: impl Fn(&[u8], usize) -> u8,
) {
    let blocks = row.as_chunks::<SIZE>().0;
    for (values, block) in target.chunks_mut(LENGTH).zip(blocks) {
        let [a, b, c, d, w, x, y, z, codes @ ..] = block.as_slice() else {
            continue;
        };
        let scale = f32::from_le_bytes([*a, *b, *c, *d]);
        let zero = i32::from_le_bytes([*w, *x, *y, *z]);
        for (index, value) in values.iter_mut().enumerate() {
            *value = scale * (i32::from(code(codes, index)) - zero) as f32;
        }
    }
}

/// Writes the FP16 form of weight rows (`A-057`).
#[must_use]
pub fn dequantised(precision: WeightPrecision, columns: u32, rows: &[u8]) -> Vec<u8> {
    let mut values = vec![0.0; columns as usize];
    let mut result = Vec::new();
    let stride = precision.row_bytes(columns) as usize;
    for row in rows.chunks_exact(stride) {
        unpack_row(precision, row, &mut values);
        let start = result.len();
        result.extend(
            values
                .iter()
                .flat_map(|value| half::narrow(*value).to_le_bytes()),
        );
        result.resize(start + WeightPrecision::Fp16.row_bytes(columns) as usize, 0);
    }
    result
}

/// Reads byte ranges of a weight file.
pub trait WeightFile {
    /// Fills `target` from `offset`.
    fn read<'a>(
        &'a self,
        context: &'a dyn StageContext,
        offset: u64,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>>;
}

/// A weight in the artefact store. It is read chunk by chunk, and only the chunks that a tile touches (`A-121`).
#[derive(Clone, Debug)]
pub struct StoredWeight {
    /// The identifier under which the stage may read it.
    pub identifier: String,
    /// The size of the store's chunks in bytes.
    pub chunk: u64,
}

impl WeightFile for StoredWeight {
    fn read<'a>(
        &'a self,
        context: &'a dyn StageContext,
        offset: u64,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let short = || StageError::Artefact(format!("{} is too short", self.identifier));
            let mut done = 0;
            while done < target.len() {
                let at = offset + done as u64;
                let index = at / self.chunk;
                let chunk = context.read_weight(&self.identifier, index).await?;
                let chunk = chunk.ok_or_else(short)?;
                let from = (at - index * self.chunk) as usize;
                let bytes = chunk.get(from..).filter(|bytes| !bytes.is_empty());
                let bytes = bytes.ok_or_else(short)?;
                let count = bytes.len().min(target.len() - done);
                target[done..done + count].copy_from_slice(&bytes[..count]);
                done += count;
            }
            Ok(())
        })
    }
}

/// A weight file in memory, for tests and for the comparison inputs that ship with the application.
#[derive(Clone, Debug)]
pub struct LoadedWeight(pub std::rc::Rc<[u8]>);

impl WeightFile for LoadedWeight {
    fn read<'a>(
        &'a self,
        _: &'a dyn StageContext,
        offset: u64,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let from = offset as usize;
        let bytes = self.0.get(from..from + target.len());
        let read = bytes.map(|bytes| target.copy_from_slice(bytes));
        let read = read.ok_or_else(|| StageError::Artefact("the weight is too short".to_owned()));
        Box::pin(std::future::ready(read))
    }
}
