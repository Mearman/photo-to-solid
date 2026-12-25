//! The governor's two independent ladders (`A-003`).

use serde::{Deserialize, Serialize};

/// Declares one ladder as a type of its own, so that a memory tier cannot be passed for a quality tier.
macro_rules! ladder {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name {
            /// The lowest level, which every host must be able to run.
            Minimum,
            /// One level above the lowest.
            Reduced,
            /// The level of the benchmark job.
            Balanced,
            /// The highest level.
            Full,
        }

        impl $name {
            /// Every level from the lowest to the highest.
            pub const ALL: &'static [Self] =
                &[Self::Minimum, Self::Reduced, Self::Balanced, Self::Full];

            /// The level's stable spelling.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    Self::Minimum => "minimum",
                    Self::Reduced => "reduced",
                    Self::Balanced => "balanced",
                    Self::Full => "full",
                }
            }

            /// The next lower level, or `None` at the minimum.
            #[must_use]
            pub const fn step_down(self) -> Option<Self> {
                match self {
                    Self::Minimum => None,
                    Self::Reduced => Some(Self::Minimum),
                    Self::Balanced => Some(Self::Reduced),
                    Self::Full => Some(Self::Balanced),
                }
            }
        }
    };
}

ladder! {
    /// How much memory a stage may plan for.
    MemoryTier
}

ladder! {
    /// How much work a stage may spend on fidelity.
    QualityTier
}

/// The levels and the backend that one attempt runs with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Configuration {
    /// The level of the memory ladder.
    pub memory_tier: MemoryTier,
    /// The level of the quality ladder.
    pub quality_tier: QualityTier,
    /// The identifier of the chosen compute backend.
    pub backend: String,
}

impl Configuration {
    /// This configuration one memory level lower, or `None` at the minimum.
    #[must_use]
    pub fn step_down_memory(&self) -> Option<Self> {
        self.memory_tier.step_down().map(|memory_tier| Self {
            memory_tier,
            ..self.clone()
        })
    }

    /// This configuration one quality level lower, or `None` at the minimum.
    #[must_use]
    pub fn step_down_quality(&self) -> Option<Self> {
        self.quality_tier.step_down().map(|quality_tier| Self {
            quality_tier,
            ..self.clone()
        })
    }
}
