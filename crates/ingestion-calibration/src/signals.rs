//! Judges one scale signal at a time (`A-011`, `A-089`, `A-091`).

use std::collections::BTreeMap;

use core_contracts::artefact::ContentAddress;
use core_contracts::schema::{
    CameraPoses, ImagePoint, MeasurementEndpoints, PickView, RawInput, SignalDecision,
};
use fiducial::{Family, distance};

use crate::conditions::{AcceptedConditions, JudgedType, Seen};
use crate::focal::{Corners, target_pose};
use crate::geometry::{
    Camera, Shape, Vector, angle, is_rotation, least_squares, length, minus, plus, rotation, times,
    triangulate, turn,
};
use crate::settings::Settings;
use crate::support::QualifiedSensors;

/// Everything that a signal is judged by.
#[derive(Clone, Copy)]
pub struct Rules<'a> {
    /// The thresholds.
    pub settings: &'a Settings,
    /// The accepted capture conditions.
    pub conditions: &'a AcceptedConditions,
    /// The qualified depth sensors.
    pub sensors: &'a QualifiedSensors,
}

/// What is known of the job, read into memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// The camera of each posed view.
    pub cameras: BTreeMap<ContentAddress, Camera>,
    /// The size of each accepted image in pixels.
    pub sizes: BTreeMap<ContentAddress, [f64; 2]>,
    /// The object, once it is reconstructed.
    pub object: Option<Shape>,
}

impl Scene {
    /// Reads the cameras of `poses`, those that are none left out, and the sizes of `images`.
    #[must_use]
    pub fn new(poses: Option<&CameraPoses>, images: &[RawInput], object: Option<Shape>) -> Self {
        let views = poses.iter().flat_map(|poses| &poses.views);
        Self {
            cameras: views
                .filter_map(|pose| Some((pose.image, Camera::of(pose)?)))
                .collect(),
            sizes: images
                .iter()
                .map(|raw| (raw.image, [f64::from(raw.width), f64::from(raw.height)]))
                .collect(),
            object,
        }
    }
}

/// One marker of a printed target as one photograph shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetView {
    /// The photograph.
    pub image: ContentAddress,
    /// The corners, clockwise from the top left of the upright marker.
    pub corners: Corners,
    /// The contrast.
    pub contrast: f64,
}

pub(crate) fn refused(reason: impl Into<String>) -> SignalDecision {
    SignalDecision::Refused {
        reason: reason.into(),
    }
}

/// The decision about a length of `millimetres` that is `units` long in the reconstruction frame.
fn scaled(millimetres: f64, units: f64) -> f64 {
    millimetres / units
}

fn sound_length(millimetres: f64) -> Result<(), String> {
    if !millimetres.is_finite() {
        return Err("the length is no number: enter it in millimetres".to_owned());
    }
    if millimetres <= 0.0 {
        return Err("the length is not above zero: enter it in millimetres".to_owned());
    }
    Ok(())
}

/// Finds where an endpoint lies that is marked in two views.
fn marked(scene: &Scene, marks: &[ImagePoint; 2]) -> Result<(Vector, [Camera; 2]), String> {
    let camera = |mark: &ImagePoint| {
        if !mark.position.iter().all(|value| value.is_finite()) {
            return Err("an endpoint has no place in its photo: mark it again".to_owned());
        }
        let camera = scene.cameras.get(&mark.image).copied();
        camera.ok_or_else(|| {
            "an endpoint is marked in a photo without a camera pose: mark it in two others"
                .to_owned()
        })
    };
    if marks[0].image == marks[1].image {
        return Err("an endpoint is marked twice in one photo: mark it in two".to_owned());
    }
    let cameras = [camera(&marks[0])?, camera(&marks[1])?];
    let views = [
        (cameras[0], marks[0].position),
        (cameras[1], marks[1].position),
    ];
    let (point, _) = triangulate(&views)
        .ok_or("the marks of an endpoint do not meet in one point: mark it again")?;
    Ok((point, cameras))
}

fn picked(view: &PickView, points: &[Vector; 2], mark_error: f64) -> Result<[Seen; 2], String> {
    let numbers = view
        .translation
        .iter()
        .chain(points.iter().flatten())
        .chain([&view.focal_length_px]);
    if !numbers.copied().all(f64::is_finite)
        || view.focal_length_px <= 0.0
        || !is_rotation(&view.rotation)
    {
        return Err("the endpoints were picked in no view: pick them again".to_owned());
    }
    let camera = Camera {
        rotation: view.rotation,
        translation: view.translation,
        focal: view.focal_length_px,
        centre: [0.0; 2],
    };
    if points.iter().any(|point| camera.local(*point)[2] <= 0.0) {
        return Err("an endpoint lies behind the view: pick it again".to_owned());
    }
    let [a, b] = points.map(|point| camera.project(point));
    let along = turn(&view.rotation, minus(points[1], points[0]));
    let tilt = (along[2].abs() / length(along))
        .min(1.0)
        .asin()
        .to_degrees();
    Ok([
        Seen::span(distance(a, b), mark_error),
        Seen::tilt(tilt, distance(a, b), mark_error),
    ])
}

/// Judges a length that the user entered.
#[must_use]
pub fn measurement(
    rules: Rules<'_>,
    scene: &Scene,
    millimetres: f64,
    endpoints: &MeasurementEndpoints,
) -> SignalDecision {
    let mark_error = rules.settings.mark_error_max;
    let judged = || {
        sound_length(millimetres)?;
        let (points, kind, conditions) = match endpoints {
            MeasurementEndpoints::PosedViews([first, second]) => {
                let same_views = [0, 1].map(|index: usize| {
                    second
                        .iter()
                        .position(|mark| mark.image == first[index].image)
                });
                let [(a, cameras), (b, others)] = [marked(scene, first)?, marked(scene, second)?];
                // The endpoints may be marked in different pairs of photos. Each photo that shows both has a span.
                let spans = same_views.iter().enumerate().filter_map(|(index, other)| {
                    Some(distance(first[index].position, second[(*other)?].position))
                });
                let span = spans.fold(f64::INFINITY, f64::min);
                let shown = if span.is_finite() {
                    span
                } else {
                    let all = cameras.iter().chain(&others);
                    all.map(|camera| distance(camera.project(a), camera.project(b)))
                        .fold(f64::INFINITY, f64::min)
                };
                // At the middle of the measurement, so that a near end does not count for more than a far one.
                let middle = plus(a, 0.5, minus(b, a));
                let apart = |[one, other]: [Camera; 2]| {
                    angle(minus(one.place(), middle), minus(other.place(), middle))
                };
                let between = apart(cameras).min(apart(others));
                (
                    [a, b],
                    JudgedType::MarkedMeasurement,
                    [
                        Seen::span(shown, mark_error),
                        Seen::between(between, shown, mark_error),
                    ],
                )
            }
            MeasurementEndpoints::Object { points, view } => {
                if points[0] == points[1] {
                    return Err("both endpoints are the same point: pick two".to_owned());
                }
                (
                    *points,
                    JudgedType::PickedMeasurement,
                    picked(view, points, mark_error)?,
                )
            }
        };
        let along = minus(points[1], points[0]);
        let units = length(along);
        if units.is_nan() || units <= 0.0 {
            return Err("both endpoints are the same point: mark two".to_owned());
        }
        // No order of two numbers that are none, so a condition that cannot be measured is refused, too.
        if conditions.iter().any(|seen| !seen.value.is_finite()) {
            return Err("the endpoints cannot be seen in their photos: mark them again".to_owned());
        }
        rules.conditions.check(kind, &conditions)?;
        let factor = scaled(millimetres, units);
        let Some(object) = &scene.object else {
            return Ok(SignalDecision::Provisional {
                millimetres_per_unit: Some(factor),
            });
        };
        let extent = object
            .extent(along)
            .ok_or("the object has no surface to measure")?;
        let span = units / extent;
        if span.is_nan() || span < rules.settings.measurement_span_min {
            return Err(format!(
                "the measurement spans {:.0}% of the object in its direction, and at least {:.0}% are needed: measure the object from end to end",
                100.0 * span,
                100.0 * rules.settings.measurement_span_min
            ));
        }
        Ok(SignalDecision::Accepted {
            millimetres_per_unit: factor,
        })
    };
    judged().unwrap_or_else(refused)
}

/// The angle at which a camera sees a target, zero where it looks at it squarely.
fn tilt(camera: &Camera, corners: [Vector; 4]) -> f64 {
    let normal =
        crate::geometry::cross(minus(corners[1], corners[0]), minus(corners[3], corners[0]));
    let middle = corners
        .iter()
        .fold([0.0; 3], |sum, corner| plus(sum, 0.25, *corner));
    let steep = angle(normal, minus(middle, camera.place()));
    steep.min(180.0 - steep)
}

fn shortest_side(corners: &Corners) -> f64 {
    (0..4)
        .map(|index| distance(corners[index], corners[(index + 1) % 4]))
        .fold(f64::INFINITY, f64::min)
}

/// What the user is asked for where every view of a target is too frontal or too small to give the camera (`A-176`).
const UNFIT: &str = "no photo that shows the target has a focal length that fits it: take one that shows it larger, and at a slant of about 45 degrees";

fn sound_target(
    rules: Rules<'_>,
    family: &str,
    side: f64,
    views: &[TargetView],
) -> Result<(), String> {
    if Family::named(family).is_none() {
        return Err(format!(
            "{family} is no family of printed targets that can be read"
        ));
    }
    if side == 0.0 {
        return Err(
            "the target has no declared size: enter the side of its black square in millimetres"
                .to_owned(),
        );
    }
    sound_length(side).map_err(|reason| format!("the size of the target: {reason}"))?;
    for view in views {
        let sound = view.corners.iter().flatten().all(|value| value.is_finite());
        if !sound
            || fiducial::Homography::from_unit_square(&view.corners).is_none()
            || shortest_side(&view.corners) <= 0.0
        {
            return Err(
                "the corners of the target are those of no square: take the photo again".to_owned(),
            );
        }
    }
    let spans = views
        .iter()
        .map(|view| shortest_side(&view.corners))
        .fold(f64::INFINITY, f64::min);
    let contrast = views
        .iter()
        .map(|view| view.contrast)
        .fold(f64::INFINITY, f64::min);
    if contrast.is_nan() || views.iter().any(|view| view.contrast.is_nan()) {
        return Err("the contrast of the target is not known: take the photo again".to_owned());
    }
    rules.conditions.check(
        JudgedType::PrintedTarget,
        &[
            Seen::span(spans, rules.settings.corner_error_max),
            Seen::contrast(contrast),
        ],
    )
}

/// Judges a printed target of side `side` millimetres from every photograph that shows it. Its side in units of the reconstruction frame follows from two or more posed views.
#[must_use]
pub fn target(
    rules: Rules<'_>,
    scene: &Scene,
    family: &str,
    side: f64,
    views: &[TargetView],
) -> SignalDecision {
    let judged = || {
        sound_target(rules, family, side, views)?;
        let corner_error = rules.settings.corner_error_max;
        let spans = views.iter().map(|view| shortest_side(&view.corners));
        let span = spans.fold(f64::INFINITY, f64::min);
        let mut posed: Vec<(Camera, Corners)> = Vec::new();
        for view in views {
            posed.extend(
                scene
                    .cameras
                    .get(&view.image)
                    .map(|camera| (*camera, view.corners)),
            );
        }
        if let Some(steepest) = own_frame(&posed, side, rules.settings.corner_error_max) {
            rules.conditions.check(
                JudgedType::PrintedTarget,
                &[Seen::tilt(steepest, span, corner_error)],
            )?;
            return Ok(SignalDecision::Accepted {
                millimetres_per_unit: 1.0,
            });
        }
        if posed.is_empty() {
            return Err(UNFIT.to_owned());
        }
        if posed.len() < 2 {
            return Err(
                "fewer than two posed photos show the target: take another one of it from the side"
                    .to_owned(),
            );
        }
        let mut corners = [[0.0; 3]; 4];
        for (index, corner) in corners.iter_mut().enumerate() {
            let seen: Vec<_> = posed
                .iter()
                .map(|(camera, corners)| (*camera, corners[index]))
                .collect();
            *corner = triangulate(&seen)
                .ok_or(
                    "the photos do not agree on where the target lies: do not move it between them",
                )?
                .0;
        }
        let fitted = fit_square(&posed, corners);
        let (units, corners, off) = fitted.ok_or(
            "the photos do not agree on where the target lies: do not move it between them",
        )?;
        // Corners off by what a detection may be off leave a mean error below that bound.
        if off > rules.settings.corner_error_max {
            return Err(
                "the photos do not agree on where the target lies: do not move it between them"
                    .to_owned(),
            );
        }
        let steepest = posed
            .iter()
            .map(|(camera, _)| tilt(camera, corners))
            .fold(0.0, f64::max);
        let middle = corners
            .iter()
            .fold([0.0; 3], |sum, corner| plus(sum, 0.25, *corner));
        let rays: Vec<_> = posed
            .iter()
            .map(|(camera, _)| minus(camera.place(), middle))
            .collect();
        let pairs = rays
            .iter()
            .enumerate()
            .flat_map(|(index, a)| rays[index + 1..].iter().map(move |b| angle(*a, *b)));
        let apart = pairs.fold(0.0, f64::max);
        rules.conditions.check(
            JudgedType::PrintedTarget,
            &[
                Seen::tilt(steepest, span, corner_error),
                Seen::between(apart, span, corner_error),
            ],
        )?;
        Ok(SignalDecision::Accepted {
            millimetres_per_unit: scaled(side, units),
        })
    };
    judged().unwrap_or_else(refused)
}

/// The corners of a target of side `side` in its own frame.
const fn canonical(side: f64) -> [Vector; 4] {
    [
        [0.0, 0.0, 0.0],
        [side, 0.0, 0.0],
        [side, side, 0.0],
        [0.0, side, 0.0],
    ]
}

/// The steepest tilt of a target in whose own frame, in millimetres, every camera stands, as [`target_frame`] places them. `None` if the poses are in another frame.
fn own_frame(posed: &[(Camera, Corners)], side: f64, near: f64) -> Option<f64> {
    let corners = canonical(side);
    let shown = posed.iter().all(|(camera, seen)| {
        corners.iter().zip(seen).all(|(corner, seen)| {
            camera.local(*corner)[2] > 0.0 && distance(camera.project(*corner), *seen) <= near
        })
    });
    (shown && !posed.is_empty()).then(|| {
        posed
            .iter()
            .map(|(camera, _)| tilt(camera, corners))
            .fold(0.0, f64::max)
    })
}

/// The side and corners of the square that fits every view best, with the root mean square error of its corners in pixels.
fn fit_square(views: &[(Camera, Corners)], start: [Vector; 4]) -> Option<(f64, [Vector; 4], f64)> {
    let edges = [
        minus(start[1], start[0]),
        minus(start[2], start[3]),
        minus(start[3], start[0]),
        minus(start[2], start[1]),
    ];
    let side = edges.iter().map(|edge| length(*edge)).sum::<f64>() / 4.0;
    let x = crate::geometry::unit(plus(edges[0], 1.0, edges[1]))?;
    let y = plus(edges[2], 1.0, edges[3]);
    let y = crate::geometry::unit(plus(y, -crate::geometry::dot(x, y), x))?;
    let z = crate::geometry::cross(x, y);
    let turned = [0, 1, 2].map(|row| [x[row], y[row], z[row]]);
    let middle = start
        .iter()
        .fold([0.0; 3], |sum, corner| plus(sum, 0.25, *corner));
    let square = |values: &[f64; 7]| {
        let axes = times(&rotation([values[0], values[1], values[2]]), &turned);
        let half = side * values[6].exp() / 2.0;
        let centre = plus(middle, side, [values[3], values[4], values[5]]);
        [[-half, -half], [half, -half], [half, half], [-half, half]]
            .map(|[u, v]| plus(centre, 1.0, turn(&axes, [u, v, 0.0])))
    };
    let errors = |values: &[f64; 7]| {
        let corners = square(values);
        let mut errors = Vec::with_capacity(8 * views.len());
        for (camera, seen) in views {
            for (corner, seen) in corners.iter().zip(seen) {
                let shown = camera.project(*corner);
                errors.extend([shown[0] - seen[0], shown[1] - seen[1]]);
            }
        }
        errors
    };
    let (found, off) = least_squares([0.0; 7], errors)?;
    let corners = square(&found);
    let before = views
        .iter()
        .all(|(camera, _)| corners.iter().all(|corner| camera.local(*corner)[2] > 0.0));
    before.then_some((side * found[6].exp(), corners, off))
}

/// The cameras in the frame of a target, in millimetres, for photographs that have no poses yet. A view without a focal length in `focal` has none.
///
/// # Errors
/// Returns why the target gives no frame.
pub fn target_frame(
    rules: Rules<'_>,
    sizes: &BTreeMap<ContentAddress, [f64; 2]>,
    focal: &BTreeMap<ContentAddress, f64>,
    family: &str,
    side: f64,
    views: &[TargetView],
) -> Result<BTreeMap<ContentAddress, Camera>, String> {
    sound_target(rules, family, side, views)?;
    let mut cameras = BTreeMap::new();
    for view in views {
        let (Some(size), Some(focal)) = (sizes.get(&view.image), focal.get(&view.image)) else {
            continue;
        };
        let centre = size.map(|side| side / 2.0);
        let Some((camera, off)) = target_pose(&view.corners, side, *focal, centre) else {
            continue;
        };
        if off > rules.settings.corner_error_max {
            continue;
        }
        rules.conditions.check(
            JudgedType::PrintedTarget,
            &[Seen::tilt(
                tilt(&camera, canonical(side)),
                shortest_side(&view.corners),
                rules.settings.corner_error_max,
            )],
        )?;
        cameras.insert(view.image, camera);
    }
    if cameras.is_empty() {
        return Err(UNFIT.to_owned());
    }
    Ok(cameras)
}
