//! The recorder that a test build puts beneath an adapter, at the call that it makes to its host.

use core_contracts::LocalFuture;
use serde::{Deserialize, Serialize};

/// An error that a recorder makes a host call return. Each adapter turns it into its host's own error, so that its translation is tested too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// No capacity is left.
    Full,
    /// The host denies access.
    Permission,
    /// The device failed.
    Device,
    /// The host gives an error that has no name of its own.
    Unnamed,
    /// The host does not offer the call here.
    Unsupported,
}

/// Sees every call that an adapter makes to its host.
pub trait Probe {
    /// Called before `call` is made on `item`. It may hold the call back for as long as it likes, or refuse it.
    fn before<'a>(&'a self, call: &'a str, item: &'a str) -> LocalFuture<'a, Result<(), Refusal>>;

    /// Notes a fact about the call just made.
    fn note(&self, line: &str);

    /// The most bytes that one write call may take, so that a harness can stop between two halves of an item.
    fn piece(&self) -> usize {
        usize::MAX
    }
}

/// A recorder that sees nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unwatched;

impl Probe for Unwatched {
    fn before<'a>(&'a self, _: &'a str, _: &'a str) -> LocalFuture<'a, Result<(), Refusal>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn note(&self, _: &str) {}
}
