//! The registry of weights on a native host (`A-024`), through the client that the operating system brings along, so that no code for secure connections ships with the application. None of these clients is asked to cache.
//!
//! Linux and macOS have `libcurl`. The other systems have clients of their own, for which this crate has no binding yet: there every download is refused with that reason, and no request is made over anything less secure.
#![cfg(not(target_family = "wasm"))]

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod curl;

use std::path::PathBuf;

use core_contracts::LocalFuture;
use orchestrator::registry::{Body, DownloadError, DownloadLimits, Registry, address};

/// What a download is told on a system whose client this build cannot use.
pub const NO_CLIENT: &str = "this build has no secure client for this operating system";

/// A registry below one `https` address.
#[derive(Clone, Debug)]
pub struct NativeRegistry {
    /// The address, with or without a slash at its end.
    pub base: String,
    /// The time limits.
    pub limits: DownloadLimits,
    /// A file with the certificates to trust instead of the system's, for a registry of a private network and for tests.
    pub authorities: Option<PathBuf>,
}

impl Registry for NativeRegistry {
    fn open<'a>(
        &'a self,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>> {
        let place = address(&self.base, weight);
        Box::pin(std::future::ready(self.request(&place)))
    }
}

impl NativeRegistry {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn request<'a>(&self, place: &str) -> Result<Box<dyn Body + 'a>, DownloadError> {
        if !place.starts_with("https://") {
            let reason = "the registry has no secure address".to_owned();
            return Err(DownloadError::Connection(reason));
        }
        let authorities = self.authorities.as_deref();
        let body = curl::Transfer::open(place, authorities, self.limits)?;
        Ok(Box::new(body))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn request<'a>(&self, _: &str) -> Result<Box<dyn Body + 'a>, DownloadError> {
        Err(DownloadError::Connection(NO_CLIENT.to_owned()))
    }
}
