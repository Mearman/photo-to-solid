//! How long work reports its progress, and stops when it is told to.

use std::fmt;

/// Watches work that takes long.
pub trait Work {
    /// Notes one finished work unit.
    fn unit(&self);

    /// Whether the work should stop now.
    fn stopped(&self) -> bool;
}

/// Why the engine gave no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// It was told to stop.
    Stopped,
    /// The host refused this many bytes.
    Memory(u64),
    /// The input cannot be worked on, for this reason.
    Input(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("the work was stopped"),
            Self::Memory(bytes) => write!(f, "the host refused an allocation of {bytes} bytes"),
            Self::Input(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for EngineError {}

/// Notes a finished unit, unless the work was told to stop.
///
/// # Errors
/// Returns [`EngineError::Stopped`] if it was.
pub fn finish_unit(work: &dyn Work) -> Result<(), EngineError> {
    if work.stopped() {
        return Err(EngineError::Stopped);
    }
    work.unit();
    Ok(())
}

/// An empty vector with room for `length` items, or the host's refusal.
///
/// # Errors
/// Returns [`EngineError::Memory`] with the size that was refused.
pub fn room<T>(length: usize) -> Result<Vec<T>, EngineError> {
    let mut items = Vec::new();
    match items.try_reserve_exact(length) {
        Ok(()) => Ok(items),
        Err(_) => Err(EngineError::Memory(
            (length as u64).saturating_mul(size_of::<T>() as u64),
        )),
    }
}

/// A vector of `length` copies of `value`, or the host's refusal.
///
/// # Errors
/// Returns [`EngineError::Memory`] with the size that was refused.
pub fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>, EngineError> {
    let mut items = room(length)?;
    items.resize(length, value);
    Ok(items)
}
