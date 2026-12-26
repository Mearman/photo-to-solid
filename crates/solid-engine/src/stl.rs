//! The binary STL writer (`A-061`).
//!
//! The layout is that of the Library of Congress's description of `STL_binary`: a header of 80 bytes, the number of facets, and 50 bytes for each facet, all little-endian.

use core_contracts::stage::{StageContext, StageError};

use crate::export::{Output, StoredSolid, check_cancelled};
use crate::vector::{normal, unit};

/// The header. It must not begin with `solid`, by which readers know the text form.
const HEADER: &[u8] = b"Binary STL, unit millimetre where the object was calibrated";

/// Writes a solid.
///
/// # Errors
/// Returns the store's refusal, or [`StageError::Artefact`] for more facets than the format counts.
pub async fn write(
    solid: &mut StoredSolid<'_>,
    output: &mut Output<'_>,
    context: &dyn StageContext,
) -> Result<(), StageError> {
    let count = u32::try_from(solid.facets()).map_err(|_| {
        StageError::Artefact("the solid has more facets than an STL file can count".to_owned())
    })?;
    let mut bytes = HEADER.to_vec();
    bytes.resize(80, 0);
    bytes.extend_from_slice(&count.to_le_bytes());
    for index in 0..solid.facets() {
        check_cancelled(context, index)?;
        let mut corners = [[0.0; 3]; 3];
        for (corner, vertex) in corners.iter_mut().zip(solid.facet(index).await?) {
            *corner = solid.vertex(u64::from(vertex)).await?;
        }
        let facing = unit(normal(corners.map(|corner| corner.map(f64::from))));
        // Adding zero turns a negative zero into a positive one, so the sign of nothing is never written.
        let facing = facing.unwrap_or([0.0; 3]).map(|part| part as f32 + 0.0);
        for part in facing.iter().chain(corners.iter().flatten()) {
            bytes.extend_from_slice(&part.to_le_bytes());
        }
        bytes.extend_from_slice(&[0; 2]);
        output.drain(&mut bytes, false).await?;
    }
    output.drain(&mut bytes, true).await
}
