//! The registry of weights on a native host (`A-024`), through the client that the operating system brings along, so that no code for secure connections ships with the application. None of these clients is asked to cache.
//!
//! Linux and macOS have `libcurl`, Windows has `WinHTTP`, Android `HttpsURLConnection`, and iOS `NSURLSession`. No request is made over anything less secure than `https`.
#![cfg(not(target_family = "wasm"))]

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod curl;
#[cfg(target_os = "android")]
mod java;
#[cfg(target_os = "ios")]
mod session;
#[cfg(any(windows, target_os = "ios", target_os = "android", test))]
mod waiting;
#[cfg(windows)]
mod winhttp;

use std::path::PathBuf;

use core_contracts::LocalFuture;
use orchestrator::registry::{Body, DownloadError, DownloadLimits, Registry, address};

/// A registry below one `https` address.
#[derive(Clone, Debug)]
pub struct NativeRegistry {
    /// The address, with or without a slash at its end.
    pub base: String,
    /// The time limits.
    pub limits: DownloadLimits,
    /// A file with the certificates to trust instead of the system's, for a registry of a private network and for tests. Only `libcurl` takes one: the other systems keep such a certificate themselves.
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
    fn request<'a>(&self, place: &str) -> Result<Box<dyn Body + 'a>, DownloadError> {
        if !place.starts_with("https://") {
            let reason = "the registry has no secure address".to_owned();
            return Err(DownloadError::Connection(reason));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let body = curl::Transfer::open(place, self.authorities.as_deref(), self.limits)?;
        #[cfg(windows)]
        let body =
            waiting::Transfer::open(self.limits, waiting::on_a_thread(place, winhttp::fetch))?;
        #[cfg(target_os = "android")]
        let body = waiting::Transfer::open(self.limits, waiting::on_a_thread(place, java::fetch))?;
        #[cfg(target_os = "ios")]
        let body = waiting::Transfer::open(self.limits, |sent| session::start(place, sent))?;
        Ok(Box::new(body))
    }
}
