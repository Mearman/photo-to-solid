//! The provenance sidecar of a printable file (`A-141`).

use core_contracts::artefact::ContentAddress;
use core_contracts::names::{ExportFormat, ProvenanceTag};
use core_contracts::schema::{ExportSidecar, ProvenanceRegion, ProvenanceTags};

/// Why a sidecar does not describe a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatch(pub String);

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Mismatch {}

/// Regions for `faces` faces of which the first `measured` ones are `measured`.
#[must_use]
pub fn regions(measured: u64, faces: u64) -> Vec<ProvenanceRegion> {
    let runs = [
        (0, measured, ProvenanceTag::Measured),
        (measured, faces - measured, ProvenanceTag::Inferred),
    ];
    let runs = runs.into_iter().filter(|(_, faces, _)| *faces > 0);
    runs.map(|(first_face, faces, tag)| ProvenanceRegion {
        first_face,
        faces,
        tag,
    })
    .collect()
}

/// The sidecar of a file whose facets have the order of the faces in `tags`.
///
/// # Errors
/// Returns [`Mismatch`] if a region names a facet that the file does not have.
pub fn describe(
    format: ExportFormat,
    (file, size): (ContentAddress, u64),
    chunk_size: u64,
    facets: u64,
    tags: &ProvenanceTags,
) -> Result<ExportSidecar, Mismatch> {
    let beyond = |region: &ProvenanceRegion| {
        region
            .first_face
            .checked_add(region.faces)
            .is_none_or(|end| end > facets)
    };
    if tags.regions.iter().any(beyond) {
        return Err(Mismatch(
            "a tag names a facet that the solid does not have".to_owned(),
        ));
    }
    Ok(ExportSidecar {
        format,
        file,
        size,
        chunk_size,
        facets,
        regions: tags.regions.clone(),
    })
}

/// The tag of one facet of the file with this digest and size.
///
/// # Errors
/// Returns [`Mismatch`] if the sidecar belongs to another file or the file has no such facet.
pub fn tag(
    sidecar: &ExportSidecar,
    (file, size): (ContentAddress, u64),
    facet: u64,
) -> Result<ProvenanceTag, Mismatch> {
    if sidecar.file != file || sidecar.size != size {
        return Err(Mismatch("the sidecar belongs to another file".to_owned()));
    }
    if facet >= sidecar.facets {
        return Err(Mismatch("the file has no such facet".to_owned()));
    }
    let own = |region: &&ProvenanceRegion| {
        facet
            .checked_sub(region.first_face)
            .is_some_and(|within| within < region.faces)
    };
    let region = sidecar.regions.iter().find(own);
    Ok(region.map_or_else(ProvenanceTag::default, |region| region.tag))
}
