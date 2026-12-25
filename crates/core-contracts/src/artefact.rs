//! Content addresses and the versioned envelope in which every structured artefact is stored.

use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::version::{ContractVersion, VersionMismatch};

/// The SHA-256 address of a stored payload, spelled as 64 lowercase hexadecimal digits.
///
/// A path or raw data does not parse as one, so a request that carries either is rejected before anything reads it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentAddress([u8; 32]);

impl ContentAddress {
    /// Wraps a raw digest.
    #[must_use]
    pub const fn from_digest(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    /// The raw digest.
    #[must_use]
    pub const fn digest(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ContentAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ContentAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentAddress({self})")
    }
}

/// A string that is not a content address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidAddress;

impl fmt::Display for InvalidAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a content address is 64 lowercase hexadecimal digits")
    }
}

impl std::error::Error for InvalidAddress {}

impl FromStr for ContentAddress {
    type Err = InvalidAddress;

    fn from_str(text: &str) -> Result<Self, InvalidAddress> {
        let nibble = |byte: u8| match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            _ => Err(InvalidAddress),
        };
        let (pairs, rest) = text.as_bytes().as_chunks::<2>();
        if pairs.len() != 32 || !rest.is_empty() {
            return Err(InvalidAddress);
        }
        let mut digest = [0; 32];
        for (slot, [high, low]) in digest.iter_mut().zip(pairs) {
            *slot = nibble(*high)? << 4 | nibble(*low)?;
        }
        Ok(Self(digest))
    }
}

impl Serialize for ContentAddress {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ContentAddress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

/// A structured artefact with a stable name and version.
pub trait Schema: Serialize + DeserializeOwned {
    /// The stable name.
    const NAME: &'static str;
    /// The version that this build writes.
    const VERSION: ContractVersion;
}

/// The address of an artefact that holds a `T`.
#[derive(Serialize, Deserialize)]
#[serde(transparent, bound = "")]
pub struct ArtefactRef<T> {
    address: ContentAddress,
    #[serde(skip)]
    schema: PhantomData<fn() -> T>,
}

impl<T> ArtefactRef<T> {
    /// Declares that `address` holds a `T`. The stage runner checks the claim before a stage starts.
    #[must_use]
    pub const fn new(address: ContentAddress) -> Self {
        Self {
            address,
            schema: PhantomData,
        }
    }

    /// The address.
    #[must_use]
    pub const fn address(&self) -> ContentAddress {
        self.address
    }
}

impl<T> Clone for ArtefactRef<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ArtefactRef<T> {}

impl<T> PartialEq for ArtefactRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.address == other.address
    }
}

impl<T> Eq for ArtefactRef<T> {}

impl<T> fmt::Debug for ArtefactRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ArtefactRef({})", self.address)
    }
}

/// Why bytes are not a usable artefact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodecError {
    /// The value cannot be written so that it reads back equal, or the bytes are not of the schema's form.
    Malformed(String),
    /// The bytes hold another schema.
    WrongSchema {
        /// The schema that the reader wanted.
        expected: String,
        /// The schema that the bytes name.
        found: String,
    },
    /// The bytes were written at an incompatible version.
    Version(VersionMismatch),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "malformed artefact: {reason}"),
            Self::WrongSchema { expected, found } => {
                write!(f, "expected a {expected} artefact, found {found}")
            }
            Self::Version(mismatch) => mismatch.fmt(f),
        }
    }
}

impl std::error::Error for CodecError {}

#[derive(Serialize)]
struct EnvelopeOut<'a, T> {
    schema: &'a str,
    version: ContractVersion,
    body: &'a T,
}

#[derive(Deserialize)]
struct EnvelopeIn {
    schema: String,
    version: ContractVersion,
    body: serde_json::Value,
}

/// Serialises `value` in its envelope. Equal values give equal bytes.
///
/// # Errors
/// Returns [`CodecError::Malformed`] for a value that has no such form, such as one with a non-finite number.
pub fn encode<T: Schema>(value: &T) -> Result<Vec<u8>, CodecError> {
    let bytes = serde_json::to_vec(&EnvelopeOut {
        schema: T::NAME,
        version: T::VERSION,
        body: value,
    })
    .map_err(|error| CodecError::Malformed(error.to_string()))?;
    // JSON writes a non-finite number as null, which only fails when it is read, so the writer reads it first.
    decode::<T>(&bytes)?;
    Ok(bytes)
}

/// Reads a `T` from its envelope. Fields that this build does not know are ignored.
///
/// # Errors
/// Returns [`CodecError`] if the bytes hold another schema, an incompatible version, or no valid `T`.
pub fn decode<T: Schema>(bytes: &[u8]) -> Result<T, CodecError> {
    let envelope: EnvelopeIn =
        serde_json::from_slice(bytes).map_err(|error| CodecError::Malformed(error.to_string()))?;
    if envelope.schema != T::NAME {
        return Err(CodecError::WrongSchema {
            expected: T::NAME.to_owned(),
            found: envelope.schema,
        });
    }
    T::VERSION
        .check(T::NAME, envelope.version)
        .map_err(CodecError::Version)?;
    serde_json::from_value(envelope.body).map_err(|error| CodecError::Malformed(error.to_string()))
}

/// The schema name that an envelope states, without reading its body.
///
/// # Errors
/// Returns [`CodecError::Malformed`] if the bytes are no envelope.
pub fn schema_name(bytes: &[u8]) -> Result<String, CodecError> {
    #[derive(Deserialize)]
    struct Head {
        schema: String,
    }
    serde_json::from_slice::<Head>(bytes)
        .map(|head| head.schema)
        .map_err(|error| CodecError::Malformed(error.to_string()))
}
