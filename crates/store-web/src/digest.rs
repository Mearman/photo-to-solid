//! SHA-256 by the browser.

use std::rc::Rc;

use artefact_store::digest::Digest;
use artefact_store::probe::{Probe, Unwatched};
use core_contracts::LocalFuture;
use js_sys::{ArrayBuffer, Uint8Array};
use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;

use crate::js::{Copied, reason, scope};

/// `SubtleCrypto.digest()`, which hashes in one shot, so that a caller never hands it more than one chunk.
#[derive(Clone)]
pub struct WebDigest {
    probe: Rc<dyn Probe>,
}

impl Default for WebDigest {
    fn default() -> Self {
        Self {
            probe: Rc::new(Unwatched),
        }
    }
}

impl WebDigest {
    /// Puts a recorder beneath every later call.
    #[must_use]
    pub fn watched(probe: Rc<dyn Probe>) -> Self {
        Self { probe }
    }

    async fn hash(&self, bytes: &[u8]) -> Result<[u8; 32], String> {
        self.probe.note("call SubtleCrypto.digest");
        let text = |error| reason(&error);
        let crypto = scope().and_then(|scope| scope.crypto()).map_err(text)?;
        let input = Copied::new(bytes);
        let promise = crypto
            .subtle()
            .digest_with_str_and_buffer_source("SHA-256", input.bytes());
        let digest = JsFuture::from(promise.map_err(text)?).await.map_err(text)?;
        let digest: ArrayBuffer = digest.dyn_into().map_err(text)?;
        let digest = Uint8Array::new(&digest).to_vec();
        digest
            .try_into()
            .map_err(|_| "a digest that is not 32 bytes long".to_owned())
    }
}

impl Digest for WebDigest {
    fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
        Box::pin(self.hash(bytes))
    }
}
