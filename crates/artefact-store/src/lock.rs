//! Exclusive locks that the host releases when their owner ends (`A-113`).

use core_contracts::LocalFuture;

/// Proof that this instance holds a lock. Dropping it releases the lock.
pub trait LockGuard {}

/// The host's exclusive locks.
pub trait LockProvider {
    /// Takes the lock called `name`, or returns `None` at once while another owner holds it.
    fn try_acquire<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Option<Box<dyn LockGuard>>, String>>;
}
