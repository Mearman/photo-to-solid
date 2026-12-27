//! The one stored form of a representation (`A-086`).

use core_contracts::artefact::{CodecError, encode};
use core_contracts::schema::{
    FeatureOperation, ParametricRepresentation, Sketch, SketchCurve, SketchLoop,
};

/// Zero has two forms, which compare as equal but are written differently.
fn plain(number: &mut f64) {
    if *number == 0.0 {
        *number = 0.0;
    }
}

fn numbers(stored: &mut SketchLoop) -> Vec<&mut f64> {
    match stored {
        SketchLoop::Circle { centre, radius } => centre.iter_mut().chain([radius]).collect(),
        SketchLoop::Path { start, curves } => {
            let curves = curves.iter_mut().flat_map(|curve| match curve {
                SketchCurve::Line { to } => to.iter_mut().chain([].iter_mut()),
                SketchCurve::Arc { through, to } => through.iter_mut().chain(to.iter_mut()),
            });
            start.iter_mut().chain(curves).collect()
        }
    }
}

fn compare(a: &[f64], b: &[f64]) -> std::cmp::Ordering {
    let pairs = a.iter().zip(b).map(|(a, b)| a.total_cmp(b));
    pairs
        .fold(std::cmp::Ordering::Equal, std::cmp::Ordering::then)
        .then(a.len().cmp(&b.len()))
}

fn sketch(sketch: &mut Sketch) {
    let plane = [&mut sketch.origin, &mut sketch.x_axis, &mut sketch.normal];
    plane.into_iter().flatten().for_each(plain);
    for stored in std::iter::once(&mut sketch.outer).chain(&mut sketch.inner) {
        numbers(stored).into_iter().for_each(plain);
    }
    // The holes of a profile are a set.
    sketch.inner.sort_by_cached_key(|stored| {
        let mut stored = stored.clone();
        let circle = matches!(stored, SketchLoop::Circle { .. });
        let numbers = numbers(&mut stored).into_iter();
        Key(circle, numbers.map(|number| *number).collect())
    });
}

struct Key(bool, Vec<f64>);

impl Ord for Key {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .cmp(&other.0)
            .then_with(|| compare(&self.1, &other.1))
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Key {}

/// The same part with every number, default, and unordered list in its one form: no negative zero, the holes of a profile and the points of a fillet or chamfer in rising order, and no point twice. The tags of a part count the faces of this form.
#[must_use]
pub fn normalised(part: &ParametricRepresentation) -> ParametricRepresentation {
    let mut part = part.clone();
    for feature in &mut part.features {
        match &mut feature.operation {
            FeatureOperation::Extrusion {
                sketch: profile,
                depth,
                ..
            } => {
                sketch(profile);
                plain(depth);
            }
            FeatureOperation::Revolution {
                sketch: profile,
                axis_origin,
                axis_direction,
                angle_degrees,
                ..
            } => {
                sketch(profile);
                let axis = axis_origin.iter_mut().chain(axis_direction);
                axis.chain([angle_degrees]).for_each(plain);
            }
            FeatureOperation::Fillet {
                edges,
                radius: size,
            }
            | FeatureOperation::Chamfer {
                edges,
                distance: size,
            } => {
                edges.iter_mut().flatten().chain([size]).for_each(plain);
                edges.sort_by(|a, b| compare(a, b));
                edges.dedup();
            }
        }
    }
    part
}

/// The bytes under which a part is stored. Structurally equal parts have the same.
///
/// # Errors
/// Returns [`CodecError`] for a part with a number that is not finite.
pub fn stored(part: &ParametricRepresentation) -> Result<Vec<u8>, CodecError> {
    encode(&normalised(part))
}
