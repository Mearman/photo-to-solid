//! What the user says about the shape to make, what only the user can settle, and what the user is told of how the shape came about.

use serde::{Deserialize, Serialize};

use crate::artefact::ContentAddress;
use crate::names::{JobMode, Route, ViewStatus};
use crate::schema::{ArrayRef, ImagePoint};

/// The region of one photograph that the user marked as parametric (`A-033`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkedRegion {
    /// The photograph's bytes.
    pub image: ContentAddress,
    /// One `u8` for each pixel, height by width: 255 inside the region and 0 outside.
    pub coverage: ArrayRef,
}

/// The direction from which the user says that a photograph shows the object (`A-151`). Each axis is a unit vector along one axis of the object.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewAxis {
    /// The photograph's bytes.
    pub image: ContentAddress,
    /// The object axis that points from the object towards the camera.
    pub towards: [f64; 3],
    /// The object axis that points up in the photograph.
    pub up: [f64; 3],
}

/// A rectangle in the plane of a part's face, by its corners in the photograph (`A-065`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkedRectangle {
    /// The corners in order round the rectangle. The first side runs from the first to the second one.
    pub corners: [ImagePoint; 4],
    /// The length of the first side divided by that of the second.
    pub side_ratio: f64,
}

/// What the user has said about the shape to make, beyond its mode and route.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserChoices {
    /// The regions that are parametric in a hybrid job.
    #[serde(default)]
    pub regions: Vec<MarkedRegion>,
    /// The view axes that the user assigned.
    #[serde(default)]
    pub axes: Vec<ViewAxis>,
    /// The part's extent along its depth axis in millimetres (`A-095`).
    #[serde(default)]
    pub extrusion_depth: Option<f64>,
    /// A rectangle that lies in the plane of the part's face.
    #[serde(default)]
    pub rectangle: Option<MarkedRectangle>,
    /// Whether the user has confirmed that the printed target lies level with the part's face.
    #[serde(default)]
    pub target_is_level: bool,
    /// The relief shape that the user chose among those offered, from 0.
    #[serde(default)]
    pub relief_shape: Option<u32>,
    /// Whether the user accepted the sparse-view route for a set whose registration did not carry the measured one (`A-008`).
    #[serde(default)]
    pub sparse_view_accepted: bool,
}

/// Where a generated shape stands in the frame of the job's cameras: a point `p` of the shape comes to `scale * rotation(p) + translation`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// The rotation as a unit quaternion, its real part first.
    pub rotation: [f64; 4],
    /// The scale, which is positive.
    pub scale: f64,
    /// The translation.
    pub translation: [f64; 3],
}

/// What became of one accepted view (`A-094`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewUse {
    /// The photograph's bytes.
    pub image: ContentAddress,
    /// Its status.
    pub status: ViewStatus,
    /// Why it was not used, or how it disagrees with the result.
    #[serde(default)]
    pub diagnostic: Option<String>,
}

/// How a job's shape came about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteReport {
    /// The organic route that ran, or `None` for a parametric job.
    pub route: Option<Route>,
    /// Whether the user chose the route.
    pub manual: bool,
    /// The identifier of each component that made geometry.
    pub components: Vec<String>,
    /// Every accepted view, once.
    pub views: Vec<ViewUse>,
    /// What the user is told about the shape.
    pub notices: Vec<String>,
}

/// What only the user can settle before a stage goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Question {
    /// The part's depth is missing (`A-095`).
    ExtrusionDepth,
    /// The measured route cannot run, and the sparse-view one starts only if the user accepts it (`A-008`).
    SparseViewRoute,
    /// Several relief shapes fit the photographs (`A-122`).
    ReliefShape {
        /// The number of shapes offered.
        shapes: u32,
    },
}

/// What a job with this mode and route makes. A request without a mode states it by its route alone.
#[must_use]
pub const fn made(mode: Option<JobMode>, route: Option<Route>) -> JobMode {
    match (mode, route) {
        (Some(mode), _) => mode,
        (None, Some(_)) => JobMode::Organic,
        (None, None) => JobMode::Parametric,
    }
}
