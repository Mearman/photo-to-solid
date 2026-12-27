//! `truck`: its builder, its Booleans, and its STEP writer.

use truck_modeling::{EuclideanSpace, Point3, Rad, Shell, Solid, Vector3, Wire, builder};
use truck_stepio::out::{CompleteStepDisplay, StepHeaderDescriptor, StepModel};

use crate::part::{Boolean, Outline, Part, Piece, Step, Vector};
use crate::{Stop, TOLERANCE, failed};

fn wire(outline: &Outline) -> Wire {
    let point = |[x, y, z]: Vector| Point3::new(x, y, z);
    let first = builder::vertex(point(outline.start));
    let mut from = first.clone();
    let count = outline.pieces.len();
    let edges = outline.pieces.iter().enumerate().map(|(number, piece)| {
        let (Piece::Line(to) | Piece::Arc(_, to)) = *piece;
        let to = if number + 1 == count {
            first.clone()
        } else {
            builder::vertex(point(to))
        };
        let edge = match *piece {
            Piece::Line(_) => builder::line(&from, &to),
            Piece::Arc(through, _) => builder::circle_arc(&from, &to, point(through)),
        };
        from = to;
        edge
    });
    edges.collect()
}

fn joined(before: Option<Solid>, mut made: Solid, boolean: Boolean) -> Result<Solid, Stop> {
    let Some(before) = before else {
        return Ok(made);
    };
    let (result, function) = match boolean {
        Boolean::Union => (
            truck_shapeops::or(&before, &made, TOLERANCE),
            "truck_shapeops::or",
        ),
        Boolean::Intersection => (
            truck_shapeops::and(&before, &made, TOLERANCE),
            "truck_shapeops::and",
        ),
        Boolean::Difference => {
            made.not();
            (
                truck_shapeops::and(&before, &made, TOLERANCE),
                "truck_shapeops::and",
            )
        }
    };
    result.ok_or_else(|| failed(function)("it gives no solid".to_owned()))
}

/// Builds a part and gives its STEP file.
pub(crate) fn step(part: &Part) -> Result<String, Stop> {
    let mut solid = None;
    for step in &part.0 {
        let (Step::Extrusion { outlines, .. } | Step::Revolution { outlines, .. }) = step else {
            let missing = match step {
                Step::Fillet(..) => "fillet",
                _ => "chamfer",
            };
            return Err(Stop::Missing { missing });
        };
        let wires: Vec<_> = outlines.iter().map(wire).collect();
        let face = builder::try_attach_plane(&wires).map_err(|error| {
            failed("truck_modeling::builder::try_attach_plane")(error.to_string())
        })?;
        let (made, boolean) = match step {
            Step::Extrusion { along, boolean, .. } => {
                (builder::tsweep(&face, Vector3::from(*along)), *boolean)
            }
            Step::Revolution {
                origin,
                axis,
                degrees,
                boolean,
                ..
            } => {
                // Any angle above a whole turn asks for a closed solid.
                let angle = if *degrees >= 360.0 {
                    7.0
                } else {
                    degrees.to_radians()
                };
                let origin = Point3::from_vec(Vector3::from(*origin));
                let axis = Vector3::from(*axis);
                (builder::rsweep(&face, origin, axis, Rad(angle)), *boolean)
            }
            Step::Fillet(..) | Step::Chamfer(..) => continue,
        };
        solid = Some(joined(solid, made, boolean)?);
    }
    let solid = solid.unwrap_or_else(|| Solid::new(Vec::<Shell>::new()));
    let compressed = solid.compress();
    let model = StepModel::from(&compressed);
    Ok(CompleteStepDisplay::new(model, StepHeaderDescriptor::default()).to_string())
}
