//! `monstertruck`: its builder, its Booleans, its fillets with both profiles, and its STEP writer.

use monstertruck::modeling::builder::SweepAngle;
use monstertruck::modeling::{
    BoundedCurve, EuclideanSpace, FilletOptions, FilletProfile, ParametricCurve, Point3, Rad,
    Shell, Solid, Vector3, Wire, builder, fillet_edges,
};
use monstertruck::step::save::{CompleteStepDisplay, StepHeaderDescriptor, StepModel};

use crate::part::{Boolean, Outline, Part, Piece, Step, Vector, apart};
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

fn joined(before: Option<Solid>, made: Solid, boolean: Boolean) -> Result<Solid, Stop> {
    let Some(before) = before else {
        return Ok(made);
    };
    let (result, function) = match boolean {
        Boolean::Union => (
            monstertruck::solid::or(&before, &made, TOLERANCE),
            "monstertruck_solid::or",
        ),
        Boolean::Intersection => (
            monstertruck::solid::and(&before, &made, TOLERANCE),
            "monstertruck_solid::and",
        ),
        Boolean::Difference => (
            monstertruck::solid::difference(&before, &made, TOLERANCE),
            "monstertruck_solid::difference",
        ),
    };
    result.map_err(|error| failed(function)(error.to_string()))
}

fn blended(solid: Solid, points: &[Vector], options: &FilletOptions) -> Result<Solid, Stop> {
    let mut shells: Vec<Shell> = solid.into_boundaries();
    for shell in &mut shells {
        let away = |edge: &monstertruck::modeling::Edge, point: Vector| {
            let curve = edge.curve();
            let (from, to) = curve.range_tuple();
            const PIECES: u32 = 64;
            let distances = (0..=PIECES).map(|piece| {
                let share = f64::from(piece) / f64::from(PIECES);
                let on = curve.evaluate(from + (to - from) * share);
                apart([on.x, on.y, on.z], point)
            });
            distances.fold(f64::INFINITY, f64::min)
        };
        let mut chosen: Vec<monstertruck::modeling::Edge> = Vec::new();
        for point in points {
            let all = shell.edge_iter();
            let nearest = all.min_by(|a, b| away(a, *point).total_cmp(&away(b, *point)));
            // Both halves of a circle belong to one edge of the part.
            let Some(nearest) = nearest else { continue };
            if !chosen.iter().any(|edge| edge.id() == nearest.id()) {
                chosen.push(nearest);
            }
        }
        fillet_edges(shell, &chosen, Some(options)).map_err(|error| {
            failed("monstertruck_fillet::fillet_edges_generic")(error.to_string())
        })?;
    }
    Solid::try_new(shells)
        .map_err(|error| failed("monstertruck_topology::Solid::try_new")(error.to_string()))
}

/// Builds a part and gives its STEP file.
pub(crate) fn step(part: &Part) -> Result<String, Stop> {
    let mut solid: Option<Solid> = None;
    for step in &part.0 {
        let face = |outlines: &[Outline]| {
            let wires: Vec<_> = outlines.iter().map(wire).collect();
            builder::try_attach_plane(wires).map_err(|error| {
                failed("monstertruck_modeling::builder::try_attach_plane")(error.to_string())
            })
        };
        let next = match step {
            Step::Extrusion {
                outlines,
                along,
                boolean,
            } => {
                let face: monstertruck::modeling::Face = face(outlines)?;
                joined(
                    solid.take(),
                    builder::extrude(&face, Vector3::from(*along)),
                    *boolean,
                )?
            }
            Step::Revolution {
                outlines,
                origin,
                axis,
                degrees,
                boolean,
            } => {
                let face: monstertruck::modeling::Face = face(outlines)?;
                let sweep = if *degrees >= 360.0 {
                    SweepAngle::Closed
                } else {
                    SweepAngle::Partial(Rad(degrees.to_radians()))
                };
                let origin = Point3::from_vec(Vector3::from(*origin));
                let made = builder::revolve(&face, origin, Vector3::from(*axis), sweep, 2);
                joined(solid.take(), made, *boolean)?
            }
            Step::Fillet(points, size) | Step::Chamfer(points, size) => {
                let profile = if matches!(step, Step::Chamfer(..)) {
                    FilletProfile::Chamfer
                } else {
                    FilletProfile::Round
                };
                let options = FilletOptions::constant(*size).with_profile(profile);
                let before = solid.take().unwrap_or_else(|| Solid::new(Vec::new()));
                blended(before, points, &options)?
            }
        };
        solid = Some(next);
    }
    let solid = solid.unwrap_or_else(|| Solid::new(Vec::new()));
    let compressed = solid.compress();
    let model = StepModel::from(&compressed);
    Ok(CompleteStepDisplay::new(model, StepHeaderDescriptor::default()).to_string())
}
