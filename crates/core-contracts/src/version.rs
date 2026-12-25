//! Contract versions and the rule that decides whether two of them fit together.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The version of one contract. A minor step only adds what a reader may ignore or default; anything else is a major step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ContractVersion {
    /// Changes when an existing reader would misread the contract.
    pub major: u16,
    /// Changes when something optional is added.
    pub minor: u16,
}

impl ContractVersion {
    /// Builds a version from its two parts.
    #[must_use]
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// Whether a party at this version works with one at `other`: exactly when the major versions are equal.
    #[must_use]
    pub const fn accepts(self, other: Self) -> bool {
        self.major == other.major
    }

    /// Returns `Ok` if this version accepts `found`, and otherwise an error that names `contract`.
    ///
    /// # Errors
    /// Returns [`VersionMismatch`] when the major versions differ.
    pub fn check(self, contract: &str, found: Self) -> Result<(), VersionMismatch> {
        if self.accepts(found) {
            return Ok(());
        }
        Err(VersionMismatch {
            contract: contract.to_owned(),
            supported: self,
            found,
        })
    }
}

impl fmt::Display for ContractVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Two parties hold different major versions of one contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionMismatch {
    /// The name of the contract.
    pub contract: String,
    /// The version that this build supports.
    pub supported: ContractVersion,
    /// The version that was offered.
    pub found: ContractVersion,
}

impl fmt::Display for VersionMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} is incompatible with version {}",
            self.contract, self.found, self.supported
        )
    }
}

impl std::error::Error for VersionMismatch {}
