//! The time limits of a stage, judged on ticks that come from outside its boundary (`A-111`, `A-112`).

use artefact_store::manifest::TimeLimit;
use core_contracts::limits::{LimitError, Limits};

/// The limits in milliseconds. The user can change each of them (`A-169`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeLimits {
    /// `heartbeat_timeout`: the longest active time without a new work unit.
    pub heartbeat: u64,
    /// `stage_deadline`: the longest active time of a printable export.
    pub stage_deadline: u64,
    /// `brep_timeout`: the longest active time of an exact export.
    pub exact_export: u64,
    /// `watchdog_tick`: the most that one gap between ticks counts.
    pub tick: u64,
}

impl TimeLimits {
    /// Reads the limits from the project's thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one of them is missing or not in seconds.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        // The thresholds are whole numbers of seconds or a small fraction of one, so a millisecond loses nothing.
        let milliseconds = |key| {
            limits
                .scalar(key, "seconds")
                .map(|seconds| (seconds * 1e3) as u64)
        };
        Ok(Self {
            heartbeat: milliseconds("heartbeat_timeout")?,
            stage_deadline: milliseconds("stage_deadline")?,
            exact_export: milliseconds("brep_timeout")?,
            tick: milliseconds("watchdog_tick")?,
        })
    }

    /// The value of one limit.
    #[must_use]
    pub const fn get(&self, limit: TimeLimit) -> u64 {
        match limit {
            TimeLimit::Heartbeat => self.heartbeat,
            TimeLimit::StageDeadline => self.stage_deadline,
            TimeLimit::ExactExport => self.exact_export,
        }
    }

    /// Changes one limit.
    pub const fn set(&mut self, limit: TimeLimit, milliseconds: u64) {
        match limit {
            TimeLimit::Heartbeat => self.heartbeat = milliseconds,
            TimeLimit::StageDeadline => self.stage_deadline = milliseconds,
            TimeLimit::ExactExport => self.exact_export = milliseconds,
        }
    }
}

/// Counts the active time of one boundary against its limit.
#[derive(Clone, Copy, Debug)]
pub struct Watchdog {
    limit: TimeLimit,
    allowed: u64,
    tick: u64,
    counted: u64,
    units: u64,
}

impl Watchdog {
    /// Starts to count.
    #[must_use]
    pub const fn new(limits: &TimeLimits, limit: TimeLimit) -> Self {
        Self {
            limit,
            allowed: limits.get(limit),
            tick: limits.tick,
            counted: 0,
            units: 0,
        }
    }

    /// The limit that applies.
    #[must_use]
    pub const fn limit(&self) -> TimeLimit {
        self.limit
    }

    /// Takes the number of work units finished so far. Only a higher number than before is progress, and only the heartbeat limit starts again on it.
    pub const fn progress(&mut self, units: u64) {
        if units > self.units {
            self.units = units;
            if matches!(self.limit, TimeLimit::Heartbeat) {
                self.counted = 0;
            }
        }
    }

    /// Counts the time since the last tick, at most one `watchdog_tick` of it, and returns whether the limit is exceeded.
    pub const fn tick(&mut self, elapsed: u64) -> bool {
        self.counted += if elapsed < self.tick {
            elapsed
        } else {
            self.tick
        };
        self.counted > self.allowed
    }
}
