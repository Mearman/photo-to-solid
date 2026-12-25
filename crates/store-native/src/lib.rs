//! The native adapters of the store's traits: files written through error-returning calls into preallocated space (`A-131`), read-only mapping where it is safe and measured to be faster (`A-080`, `A-132`), file locks (`A-113`), and delivery into a folder (`A-018`).

pub mod delivery;
pub mod locks;
pub mod mapping;
mod os;
pub mod storage;

use artefact_store::digest::Digest;
use core_contracts::LocalFuture;
use sha2::Digest as _;

/// SHA-256 by the processor's own instructions where it has them.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeDigest;

impl Digest for NativeDigest {
    fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
        Box::pin(std::future::ready(Ok(sha2::Sha256::digest(bytes).into())))
    }
}
