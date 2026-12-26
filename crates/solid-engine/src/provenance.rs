//! Which faces of a new surface may keep the tag `measured` (`A-040`).

use crate::mesh::Mesh;
use crate::spatial::Tree;
use crate::vector::{Vector, add, distance, scale, towards};
use crate::work::{EngineError, Work, finish_unit, room};

/// The number of faces whose tags are carried in one work unit.
pub const CARRY_BATCH: usize = 1 << 16;

/// Tags every face of `new` from the surface that it replaces: `measured` if the nearest point of `old` to each of its corners, and to points inside it no farther apart than `spacing`, is `measured` and within `reach`.
///
/// A point that is as near to an `inferred` face as to a `measured` one does not pass, so a face that crosses a boundary between tags is `inferred`.
///
/// # Errors
/// Returns the refusal of the host or of `work`.
pub fn carry(
    old: &Mesh,
    new: &mut Mesh,
    spacing: f64,
    reach: f64,
    work: &dyn Work,
) -> Result<(), EngineError> {
    let mut parts = [Vec::new(), Vec::new()];
    for face in 0..old.triangles.len() {
        parts[usize::from(old.measured[face])].push(face as u32);
    }
    let [inferred, measured] = &parts;
    let tree = |faces: &[u32]| Tree::over(faces.iter().map(|face| old.corners(*face as usize)));
    let trees = [tree(inferred)?, tree(measured)?];
    let near = |tag: usize, point: Vector, within: f64| {
        let corners = |face: u32| old.corners(parts[tag][face as usize] as usize);
        trees[tag].nearest(corners, point, within)
    };
    let passes = |point: Vector| {
        // The nearest point has to lie within reach, so nothing beyond it is looked at. Rounding must not refuse a surface that stayed where it was.
        near(1, point, reach * reach).is_some_and(|hit| {
            near(0, point, hit.squared.next_up()).is_none_or(|other| other.squared > hit.squared)
        })
    };
    let mut tags = room(new.triangles.len())?;
    for face in 0..new.triangles.len() {
        tags.push(!measured.is_empty() && spread(new.corners(face), spacing).all(passes));
        if (face + 1) % CARRY_BATCH == 0 {
            finish_unit(work)?;
        }
    }
    finish_unit(work)?;
    new.measured = tags;
    Ok(())
}

/// The corners of a triangle and points inside it, no farther apart than `spacing`.
fn spread(corners: [Vector; 3], spacing: f64) -> impl Iterator<Item = Vector> {
    let [a, b, c] = corners;
    let longest = distance(a, b).max(distance(b, c)).max(distance(c, a));
    let rows = if spacing > 0.0 {
        (longest / spacing).ceil().max(1.0) as usize
    } else {
        1
    };
    let centre = scale(add(add(a, b), c), 1.0 / 3.0);
    (0..=rows)
        .flat_map(move |row| {
            let share = row as f64 / rows as f64;
            let (from, to) = (towards(a, b, share), towards(a, c, share));
            (0..=row).map(move |at| match row {
                0 => a,
                _ => towards(from, to, at as f64 / row as f64),
            })
        })
        .chain([centre])
}
