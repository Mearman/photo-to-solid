//! Chooses the route of an organic shape from the photographs and what the user said (`A-008`, `A-041`, `A-084`). Everything here is a pure function of numbers, so equal jobs take equal routes.

use core_contracts::limits::{LimitError, Limits};
use core_contracts::names::Route;

/// The least that `dense_views_min` may be set to, since fewer views fix no surface by measurement.
pub const DENSE_VIEWS_FLOOR: f64 = 3.0;

/// The thresholds of the dispatcher.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteLimits {
    /// `dense_views_min`.
    pub dense_views: usize,
    /// `dense_spread_min` in degrees.
    pub dense_spread: f64,
    /// `dense_overlap_min` as a share.
    pub dense_overlap: f64,
    /// `support_views_min`, which the measured route needs at least.
    pub support_views: usize,
    /// `relief_images_min`.
    pub relief_images: usize,
    /// `scale_conflict_max` as a share.
    pub scale_conflict: f64,
    /// `secondary_iou_min` as a share.
    pub secondary_overlap: f64,
}

impl RouteLimits {
    /// Reads the thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one is missing, has another unit, or is below its floor.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        let dense_views = limits.scalar("dense_views_min", "views")?;
        if dense_views < DENSE_VIEWS_FLOOR {
            return Err(LimitError::of("dense_views_min is below 3"));
        }
        Ok(Self {
            dense_views: dense_views as usize,
            dense_spread: limits.scalar("dense_spread_min", "degrees")?,
            dense_overlap: limits.scalar("dense_overlap_min", "ratio")?,
            support_views: limits.scalar("support_views_min", "views")? as usize,
            relief_images: limits.scalar("relief_images_min", "images")? as usize,
            scale_conflict: limits.scalar("scale_conflict_max", "ratio")?,
            secondary_overlap: limits.scalar("secondary_iou_min", "number")?,
        })
    }
}

/// What registration found out about a set of photographs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coverage {
    /// The number of views that have a camera.
    pub views: usize,
    /// The largest angle in degrees between two of their viewing directions.
    pub spread: f64,
    /// The median share of a view's matched features that its best neighbour sees too.
    pub overlap: f64,
}

/// Which parts of the measured route a build has (`A-150`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shipped {
    /// The dense stages.
    pub dense: bool,
    /// Registration.
    pub registration: bool,
}

/// What the dispatcher does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Run this route.
    Run(Route),
    /// Register the photographs as a dense set, and then ask [`RouteLimits::after_registration`].
    Register,
    /// Refuse the job for this reason, in words for the user.
    Refuse(String),
}

impl RouteLimits {
    /// Decides from the number of accepted photographs and the user's own choice, before anything is computed.
    #[must_use]
    pub fn first(&self, photos: usize, chosen: Option<Route>, shipped: Shipped) -> Decision {
        let refuse = |what: &str, least: usize| {
            Decision::Refuse(format!(
                "The {what} route needs at least {least} photos, and {photos} were accepted."
            ))
        };
        match chosen {
            Some(Route::Relief) if photos < self.relief_images => {
                refuse("relief", self.relief_images)
            }
            Some(Route::SparseView) if photos < 2 => refuse("sparse-view", 2),
            Some(Route::Measured) if !(shipped.dense && shipped.registration) => Decision::Refuse(
                "This build does not contain the measured route. Choose another one.".to_owned(),
            ),
            Some(Route::Measured) if photos < self.support_views => {
                refuse("measured", self.support_views)
            }
            Some(Route::Measured) => Decision::Register,
            Some(route) => Decision::Run(route),
            None if photos == 1 => Decision::Run(Route::SingleImage),
            None if photos >= self.dense_views && shipped.dense && shipped.registration => {
                Decision::Register
            }
            None => Decision::Run(Route::SparseView),
        }
    }

    /// Decides about a set that was registered for the measured route, or for which registration found nothing. A reason means that the measured route does not run by itself.
    ///
    /// # Errors
    /// Returns what the set lacks, in words for the user.
    pub fn after_registration(
        &self,
        coverage: Option<&Coverage>,
        manual: bool,
    ) -> Result<(), String> {
        let Some(found) = coverage else {
            return Err(
                "The photos show too little of the same places to find where they were taken from."
                    .to_owned(),
            );
        };
        let least = if manual {
            self.support_views
        } else {
            self.dense_views
        };
        if found.views < least {
            return Err(format!(
                "The cameras of {} photos were found, and measuring needs {least}.",
                found.views
            ));
        }
        // The other limits guide only the automatic choice (`A-041`).
        if manual {
            return Ok(());
        }
        if found.spread < self.dense_spread {
            return Err(format!(
                "The photos were taken from directions at most {:.0} degrees apart, and measuring needs {}.",
                found.spread, self.dense_spread
            ));
        }
        if found.overlap < self.dense_overlap {
            return Err(format!(
                "Neighbouring photos share {:.0}% of what is recognised in them, and measuring needs {:.0}%.",
                found.overlap * 100.0,
                self.dense_overlap * 100.0
            ));
        }
        Ok(())
    }
}

/// A part of the measured route that no build may contain, as a file of `configs/withheld/` records it with an approval (`A-150`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Withholding {
    /// `dense-route` or `registration`.
    pub component: String,
    /// The targets from which it is withheld, which have to be all of them, so that no target has another route than the rest.
    pub targets: std::collections::BTreeSet<String>,
    /// The failed fixture that is the reason.
    pub reason: String,
}

/// Every target of a build.
pub const TARGETS: [&str; 6] = ["pwa", "linux", "windows", "macos", "ios", "android"];

impl Shipped {
    /// What a build contains under the records of `configs/withheld/`. Registration carries the dense stages, so without it they go too.
    ///
    /// # Errors
    /// Returns why a record is refused.
    pub fn under(records: &[Withholding]) -> Result<Self, String> {
        let mut shipped = Self {
            dense: true,
            registration: true,
        };
        for record in records {
            let missing = TARGETS
                .iter()
                .find(|target| !record.targets.contains(**target));
            if let Some(target) = missing {
                return Err(format!(
                    "{} is withheld, but not from {target}",
                    record.component
                ));
            }
            if record.targets.len() != TARGETS.len() || record.reason.trim().is_empty() {
                return Err(format!(
                    "the record that withholds {} is incomplete",
                    record.component
                ));
            }
            match record.component.as_str() {
                "dense-route" => shipped.dense = false,
                "registration" => {
                    shipped = Self {
                        dense: false,
                        registration: false,
                    }
                }
                other => return Err(format!("{other} cannot be withheld")),
            }
        }
        Ok(shipped)
    }
}
