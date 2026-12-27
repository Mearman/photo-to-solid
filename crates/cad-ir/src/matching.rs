//! Carries the tags of a part's declared faces to the faces of an exact solid, and from those to the faces of the file that was written from it (`A-040`, `A-141`).

use core_contracts::names::ProvenanceTag;
use core_contracts::schema::ProvenanceRegion;
use serde::{Deserialize, Serialize};
use solid_engine::vector::{Vector, distance};

use crate::surface::Surface;

/// What an exact kernel says of one face.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Face {
    /// The surface on which it lies.
    pub surface: Surface,
    /// The lowest and the highest corner of its bounds.
    pub bounds: [Vector; 2],
    /// Its area.
    pub area: f64,
}

/// The distances within which two faces are the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// The distance within which two lengths are.
    pub length: f64,
    /// The diagonal of the part.
    pub size: f64,
}

/// The one tag that all of `tags` have. None at all, or two that differ, prove nothing, so the face is `inferred`.
fn agreed(mut tags: impl Iterator<Item = ProvenanceTag>) -> ProvenanceTag {
    match tags.next() {
        Some(first) if tags.all(|tag| tag == first) => first,
        _ => ProvenanceTag::Inferred,
    }
}

/// The tag of each face of a solid, given the surface and the tag of every face that the part declares.
#[must_use]
pub fn declared_tags(
    faces: &[Face],
    declared: &[(Surface, ProvenanceTag)],
    reach: Reach,
) -> Vec<ProvenanceTag> {
    let tag = |face: &Face| {
        let same = declared
            .iter()
            .filter(|(surface, _)| surface.same(&face.surface, reach.length, reach.size));
        agreed(same.map(|(_, tag)| *tag))
    };
    faces.iter().map(tag).collect()
}

/// The tag of each face of a file that was read back, matched to the tagged faces of the solid by surface, bounds, and area.
#[must_use]
pub fn file_tags(
    file: &[Face],
    solid: &[(Face, ProvenanceTag)],
    reach: Reach,
) -> Vec<ProvenanceTag> {
    let tag = |face: &Face| {
        let same = solid.iter().filter(|(other, _)| {
            let corners = face.bounds.iter().zip(&other.bounds);
            face.surface.same(&other.surface, reach.length, reach.size)
                && corners
                    .into_iter()
                    .all(|(a, b)| distance(*a, *b) <= 2.0 * reach.length)
                && (face.area - other.area).abs() <= 4.0 * reach.length * reach.size
        });
        agreed(same.map(|(_, tag)| *tag))
    };
    file.iter().map(tag).collect()
}

/// The tags of an exact file's faces as runs, for its sidecar.
#[must_use]
pub fn runs(tags: &[ProvenanceTag]) -> Vec<ProvenanceRegion> {
    let mut runs: Vec<ProvenanceRegion> = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.tag == *tag => run.faces += 1,
            _ => runs.push(ProvenanceRegion {
                first_face: index as u64,
                faces: 1,
                tag: *tag,
            }),
        }
    }
    runs
}
