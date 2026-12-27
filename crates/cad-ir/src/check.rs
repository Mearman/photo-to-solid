//! What a representation must be before any kernel sees it, and how a failed compilation is told (`A-023`).

use std::collections::BTreeSet;

use core_contracts::names::StageKind;
use core_contracts::schema::{
    BooleanOperation, Diagnostic, Feature, FeatureOperation, ParametricRepresentation, Sketch,
    SketchCurve, SketchLoop,
};

use crate::settings::CadLimits;

/// The kind of a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cause {
    /// The representation has more features than `features_max`.
    TooManyFeatures,
    /// The representation is no part, before any kernel sees it.
    Invalid,
    /// The compiler or its kernel refused a feature.
    Refused,
    /// A feature changed the part by no more than `volume_min`.
    NoEffect,
    /// Nothing is left of the part.
    Empty,
    /// The part is no larger than `volume_min`.
    TooSmall,
    /// A coordinate is no finite number.
    NotFinite,
    /// The part did not pass the topological gate.
    Gate,
    /// The part misses the dimension that the user gave (`A-095`).
    Extent,
}

/// Why a part did not compile.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The kind of the failure.
    pub cause: Cause,
    /// The feature at fault with its operation, where there is one.
    pub feature: Option<(String, &'static str)>,
    /// The reason in words.
    pub reason: String,
}

impl Failure {
    /// A failure of one feature.
    #[must_use]
    pub fn of(cause: Cause, feature: &Feature, reason: impl Into<String>) -> Self {
        Self {
            cause,
            feature: Some((feature.name.clone(), feature.operation_name())),
            reason: reason.into(),
        }
    }

    /// A failure of the whole part.
    #[must_use]
    pub fn whole(cause: Cause, reason: impl Into<String>) -> Self {
        Self {
            cause,
            feature: None,
            reason: reason.into(),
        }
    }

    /// The failure as the user is told of it. One that no feature caused names the last attempted step.
    #[must_use]
    pub fn diagnostic(&self, stage: StageKind, last_step: Option<&str>) -> Diagnostic {
        let Self {
            feature, reason, ..
        } = self;
        match feature {
            Some((name, operation)) => Diagnostic {
                stage,
                reason: format!("the {operation} `{name}` failed: {reason}"),
                subject: Some(name.clone()),
            },
            None => Diagnostic {
                stage,
                reason: match last_step {
                    Some(step) => format!("{reason}, after the step `{step}`"),
                    None => reason.clone(),
                },
                subject: last_step.map(ToOwned::to_owned),
            },
        }
    }
}

/// The features of a part as `features_max` counts them: each curve of a sketch, and each other feature, is one.
#[must_use]
pub fn counted(part: &ParametricRepresentation) -> usize {
    let counts =
        part.features
            .iter()
            .map(|feature| match &feature.operation {
                FeatureOperation::Extrusion { sketch, .. }
                | FeatureOperation::Revolution { sketch, .. } => {
                    1 + sketch.loops().map(SketchLoop::curves).sum::<usize>()
                }
                FeatureOperation::Fillet { edges, .. }
                | FeatureOperation::Chamfer { edges, .. } => edges.len().max(1),
            });
    counts.sum()
}

fn finite(numbers: &[f64]) -> bool {
    numbers.iter().all(|number| number.is_finite())
}

fn check_loop(stored: &SketchLoop) -> Result<(), &'static str> {
    const NOT_FINITE: &str = "a number of its sketch is not finite";
    match stored {
        SketchLoop::Circle { centre, radius } => {
            if !finite(centre) || !radius.is_finite() {
                return Err(NOT_FINITE);
            }
            if *radius <= 0.0 {
                return Err("a circle has no radius");
            }
        }
        SketchLoop::Path { start, curves } => {
            let mut end = *start;
            for curve in curves {
                let points: &[[f64; 2]] = match curve {
                    SketchCurve::Line { to } => &[*to],
                    SketchCurve::Arc { through, to } => &[*through, *to],
                };
                if !finite(points.as_flattened()) {
                    return Err(NOT_FINITE);
                }
                end = points[points.len() - 1];
            }
            if !finite(start) {
                return Err(NOT_FINITE);
            }
            if curves.len() < 2 || end != *start {
                return Err("a loop of its sketch does not end where it starts");
            }
        }
    }
    Ok(())
}

fn check_sketch(sketch: &Sketch) -> Result<(), &'static str> {
    if !finite([sketch.origin, sketch.x_axis, sketch.normal].as_flattened()) {
        return Err("a number of its sketch is not finite");
    }
    sketch.loops().try_for_each(check_loop)
}

fn check_feature(feature: &Feature, first: bool) -> Result<(), &'static str> {
    let positive = |number: f64| number.is_finite() && number > 0.0;
    let joins = |boolean: BooleanOperation| {
        if first && boolean != BooleanOperation::Union {
            return Err("there is no part yet from which it could take anything");
        }
        Ok(())
    };
    match &feature.operation {
        FeatureOperation::Extrusion {
            sketch,
            depth,
            boolean,
        } => {
            joins(*boolean)?;
            check_sketch(sketch)?;
            if !positive(*depth) {
                return Err("its depth is not positive");
            }
        }
        FeatureOperation::Revolution {
            sketch,
            axis_origin,
            axis_direction,
            angle_degrees,
            boolean,
        } => {
            joins(*boolean)?;
            check_sketch(sketch)?;
            if !finite(axis_origin) || !finite(axis_direction) || *axis_direction == [0.0; 2] {
                return Err("its axis has no direction");
            }
            if !positive(*angle_degrees) || *angle_degrees > 360.0 {
                return Err("its angle is not above 0 and at most 360 degrees");
            }
        }
        FeatureOperation::Fillet {
            edges,
            radius: size,
        }
        | FeatureOperation::Chamfer {
            edges,
            distance: size,
        } => {
            if first {
                return Err("there is no part yet whose edges it could change");
            }
            if edges.is_empty() {
                return Err("it names no edge");
            }
            if !finite(edges.as_flattened()) || !positive(*size) {
                return Err("its size is not positive, or a point is not finite");
            }
        }
    }
    Ok(())
}

/// Checks a representation without compiling anything.
///
/// # Errors
/// Returns the first [`Failure`].
pub fn check(part: &ParametricRepresentation, limits: &CadLimits) -> Result<(), Failure> {
    let count = counted(part);
    if count > limits.features_max {
        return Err(Failure::whole(
            Cause::TooManyFeatures,
            format!(
                "the part has {count} features, and at most {} are allowed",
                limits.features_max
            ),
        ));
    }
    if part.features.is_empty() {
        return Err(Failure::whole(Cause::Empty, "the part has no feature"));
    }
    let mut names = BTreeSet::new();
    for (index, feature) in part.features.iter().enumerate() {
        let invalid = |reason: &str| Err(Failure::of(Cause::Invalid, feature, reason));
        if feature.name.trim().is_empty() {
            return invalid("it has no name");
        }
        if !names.insert(&feature.name) {
            return invalid("another feature has the same name");
        }
        check_feature(feature, index == 0).or_else(invalid)?;
    }
    Ok(())
}
