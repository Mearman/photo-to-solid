//! How long work reports its progress, and stops when it is told to.

use std::fmt;

use core_contracts::names::StageKind;
use core_contracts::schema::Diagnostic;
use core_contracts::stage::{StageContext, StageError};

/// Watches work that takes long.
pub trait Work {
    /// Notes one finished work unit.
    fn unit(&self);

    /// Whether the work should stop now.
    fn stopped(&self) -> bool;
}

/// A running stage watches the work that it does.
pub struct StageWork<'a>(pub &'a dyn StageContext);

impl Work for StageWork<'_> {
    fn unit(&self) {
        self.0.work_unit_done();
    }

    fn stopped(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// Why a reconstruction gave no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconError {
    /// It was told to stop.
    Stopped,
    /// The host refused this many bytes.
    Memory(u64),
    /// The photographs do not give a shape, for this reason, which the user is told.
    Unfit(String),
}

impl fmt::Display for ReconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("the work was stopped"),
            Self::Memory(bytes) => write!(f, "the host refused an allocation of {bytes} bytes"),
            Self::Unfit(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for ReconError {}

impl ReconError {
    /// The error as a stage reports it.
    #[must_use]
    pub fn of_stage(self, stage: StageKind) -> StageError {
        match self {
            Self::Stopped => StageError::Cancelled,
            Self::Memory(requested) => StageError::AllocationFailed { requested },
            Self::Unfit(reason) => StageError::Diagnosed(Diagnostic {
                stage,
                reason,
                subject: None,
            }),
        }
    }
}

/// Notes a finished unit, unless the work was told to stop.
///
/// # Errors
/// Returns [`ReconError::Stopped`] if it was.
pub fn finish_unit(work: &dyn Work) -> Result<(), ReconError> {
    if work.stopped() {
        return Err(ReconError::Stopped);
    }
    work.unit();
    Ok(())
}

/// A vector of `length` copies of `value`, or the host's refusal.
///
/// # Errors
/// Returns [`ReconError::Memory`] with the size that was refused.
pub fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>, ReconError> {
    let mut items = Vec::new();
    let refused = |_| ReconError::Memory((length as u64).saturating_mul(size_of::<T>() as u64));
    items.try_reserve_exact(length).map_err(refused)?;
    items.resize(length, value);
    Ok(items)
}
