//! The digest that addresses every persistent payload (`A-059`).

use core_contracts::LocalFuture;
use sha2::Digest as _;

/// A digest of 32 bytes, computed by the host. Only SHA-256 is accepted: [`crate::store::ArtefactStore::open`] checks [`VECTORS`].
pub trait Digest {
    /// The digest of `bytes`, or the host's reason for giving none.
    fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>>;
}

/// SHA-256 in portable Rust.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sha256;

impl Digest for Sha256 {
    fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
        Box::pin(async move { Ok(sha2::Sha256::digest(bytes).into()) })
    }
}

/// Messages with their SHA-256 digests, from the examples that NIST publishes for FIPS 180-4 and the empty message of its test vectors.
pub const VECTORS: &[(&[u8], &str)] = &[
    (
        b"",
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    ),
    (
        b"abc",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    ),
    (
        b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
    ),
];
