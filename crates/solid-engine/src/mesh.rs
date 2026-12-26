//! Triangle meshes in working precision, and solids as a file stores them.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use core_contracts::names::ProvenanceTag;

use crate::predicates::Point;
use crate::vector::{Vector, add, cross, dot, length, scale, sub};
use crate::work::{EngineError, Work, finish_unit, room};

/// A hasher for whole numbers. It draws no random key, so every run does the same work.
#[derive(Default)]
pub struct NumberHasher(u64);

impl Hasher for NumberHasher {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        // The odd number nearest to 2^64 divided by the golden ratio spreads neighbouring keys.
        self.0 = (self.0.rotate_left(26) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
}

/// A map from whole numbers.
pub type NumberMap<K, V> = HashMap<K, V, BuildHasherDefault<NumberHasher>>;

/// A triangle mesh in working precision, with a tag for each face (`A-040`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// The vertices.
    pub positions: Vec<Vector>,
    /// The faces, by vertex index, anticlockwise when seen from outside.
    pub triangles: Vec<[u32; 3]>,
    /// Whether each face is `measured`.
    pub measured: Vec<bool>,
}

impl Mesh {
    /// A mesh without measured faces.
    #[must_use]
    pub fn inferred(positions: Vec<Vector>, triangles: Vec<[u32; 3]>) -> Self {
        let measured = vec![false; triangles.len()];
        Self {
            positions,
            triangles,
            measured,
        }
    }

    /// Checks that every face names existing vertices, that every number is finite, and that there is a tag for each face.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] with the first fault.
    pub fn check(&self) -> Result<(), EngineError> {
        let fault = |reason: &str| Err(EngineError::Input(reason.to_owned()));
        let vertices = self.positions.len();
        if self
            .positions
            .iter()
            .flatten()
            .any(|part| !part.is_finite())
        {
            return fault("a vertex of the mesh is no finite point");
        }
        if self
            .triangles
            .iter()
            .flatten()
            .any(|v| *v as usize >= vertices)
        {
            return fault("a face of the mesh names a vertex that does not exist");
        }
        if self.measured.len() != self.triangles.len() {
            return fault("the mesh has not one tag for each face");
        }
        Ok(())
    }

    /// The corners of a face.
    #[must_use]
    pub fn corners(&self, face: usize) -> [Vector; 3] {
        self.triangles[face].map(|vertex| self.positions[vertex as usize])
    }

    /// The lowest and the highest corner of the bounds, or `None` for a mesh without vertices.
    #[must_use]
    pub fn bounds(&self) -> Option<[Vector; 2]> {
        let used = self.triangles.iter().flatten();
        used.map(|vertex| self.positions[*vertex as usize])
            .fold(None, |bounds, point| {
                let [low, high] = bounds.unwrap_or([point, point]);
                Some([
                    std::array::from_fn(|axis| low[axis].min(point[axis])),
                    std::array::from_fn(|axis| high[axis].max(point[axis])),
                ])
            })
    }

    /// The diagonal of the bounds, which is `D` in the architecture's tolerances.
    #[must_use]
    pub fn diagonal(&self) -> f64 {
        self.bounds()
            .map_or(0.0, |[low, high]| length(sub(high, low)))
    }

    /// The enclosed volume, where faces that look inwards count as negative.
    #[must_use]
    pub fn volume(&self) -> f64 {
        let faces = (0..self.triangles.len()).map(|face| self.corners(face));
        faces.map(|[a, b, c]| dot(a, cross(b, c))).sum::<f64>() / 6.0
    }

    /// Turns, scales, and moves the mesh so that its bounds start at the origin.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] if the rotation has no direction or the scale is not positive.
    pub fn placed(&self, rotation: [f64; 4], factor: f64) -> Result<Self, EngineError> {
        let norm = rotation.iter().map(|part| part * part).sum::<f64>();
        if !(norm.is_finite() && norm > 0.0) {
            return Err(EngineError::Input(
                "the build orientation is no rotation".to_owned(),
            ));
        }
        if !(factor.is_finite() && factor > 0.0) {
            return Err(EngineError::Input("the scale is not positive".to_owned()));
        }
        let [w, x, y, z] = rotation;
        let twice = 2.0 / norm;
        let rows = [
            [
                1.0 - twice * (y * y + z * z),
                twice * (x * y - w * z),
                twice * (x * z + w * y),
            ],
            [
                twice * (x * y + w * z),
                1.0 - twice * (x * x + z * z),
                twice * (y * z - w * x),
            ],
            [
                twice * (x * z - w * y),
                twice * (y * z + w * x),
                1.0 - twice * (x * x + y * y),
            ],
        ];
        let mut placed = self.clone();
        for point in &mut placed.positions {
            *point = scale(rows.map(|row| dot(row, *point)), factor);
        }
        if let Some([low, _]) = placed.bounds() {
            let shift = scale(low, -1.0);
            for point in &mut placed.positions {
                *point = add(*point, shift);
            }
        }
        Ok(placed)
    }
}

/// The number of vertices that are rounded in one work unit.
pub const ROUNDING_BATCH: usize = 1 << 18;

/// The smallest coordinate beside zero, and the largest one, that a solid may have. Within them no formula of [`crate::predicates`] leaves the range of `f64`.
pub const COORDINATES: [f32; 2] = [f32::from_bits(0x1c80_0000), f32::from_bits(0x5880_0000)];

/// A solid with the coordinates that the export formats store.
///
/// Both formats store what `f32` holds: STL by its definition, and 3MF because its readers need keep no more. The measured faces come first, so that few regions describe every tag.
#[derive(Clone, Debug, PartialEq)]
pub struct Solid {
    positions: Vec<Point>,
    triangles: Vec<[u32; 3]>,
    measured: usize,
}

impl Solid {
    /// Rounds a mesh and puts its measured faces first. Vertices that no face uses are left out, and the rest keep the order in which the faces first use them.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] for a mesh with a coordinate beyond [`COORDINATES`], or the refusal of the host or of `work`.
    pub fn round(mesh: &Mesh, work: &dyn Work) -> Result<Self, EngineError> {
        mesh.check()?;
        let mut triangles = room(mesh.triangles.len())?;
        for wanted in [true, false] {
            let faces = mesh.triangles.iter().zip(&mesh.measured);
            triangles.extend(
                faces
                    .filter(|(_, tag)| **tag == wanted)
                    .map(|(face, _)| *face),
            );
        }
        let mut places = room(mesh.positions.len())?;
        places.resize(mesh.positions.len(), u32::MAX);
        let mut positions = room(mesh.positions.len())?;
        for vertex in triangles.iter_mut().flatten() {
            let old = *vertex as usize;
            if places[old] == u32::MAX {
                places[old] = positions.len() as u32;
                let [x, y, z] = mesh.positions[old];
                positions.push([rounded(x)?, rounded(y)?, rounded(z)?]);
                if positions.len() % ROUNDING_BATCH == 0 {
                    finish_unit(work)?;
                }
            }
            *vertex = places[old];
        }
        finish_unit(work)?;
        Ok(Self {
            positions,
            triangles,
            measured: mesh.measured.iter().filter(|tag| **tag).count(),
        })
    }

    /// A solid from what a store holds.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] if a coordinate is not what a file stores, or a face names no vertex.
    pub fn from_parts(
        positions: Vec<Point>,
        triangles: Vec<[u32; 3]>,
        measured: usize,
    ) -> Result<Self, EngineError> {
        for part in positions.iter().flatten() {
            if rounded(f64::from(*part))?.to_bits() != part.to_bits() {
                return Err(EngineError::Input(
                    "a coordinate is not in the form that a file stores".to_owned(),
                ));
            }
        }
        if triangles
            .iter()
            .flatten()
            .any(|v| *v as usize >= positions.len())
            || measured > triangles.len()
        {
            return Err(EngineError::Input(
                "a face or a tag of the solid does not exist".to_owned(),
            ));
        }
        Ok(Self {
            positions,
            triangles,
            measured,
        })
    }

    /// The vertices.
    #[must_use]
    pub fn positions(&self) -> &[Point] {
        &self.positions
    }

    /// The faces, the measured ones first.
    #[must_use]
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// The number of measured faces.
    #[must_use]
    pub const fn measured(&self) -> usize {
        self.measured
    }

    /// The tag of a face.
    #[must_use]
    pub const fn tag(&self, face: usize) -> ProvenanceTag {
        if face < self.measured {
            ProvenanceTag::Measured
        } else {
            ProvenanceTag::Inferred
        }
    }

    /// The corners of a face as they are stored.
    #[must_use]
    pub fn corners(&self, face: usize) -> [Point; 3] {
        self.triangles[face].map(|vertex| self.positions[vertex as usize])
    }

    /// The solid as a mesh in working precision, with equal coordinates.
    #[must_use]
    pub fn mesh(&self) -> Mesh {
        Mesh {
            positions: self.positions.iter().map(|p| p.map(f64::from)).collect(),
            triangles: self.triangles.clone(),
            measured: (0..self.triangles.len())
                .map(|f| f < self.measured)
                .collect(),
        }
    }
}

/// The stored form of a coordinate. A magnitude below the smallest one, and negative zero, become zero.
fn rounded(value: f64) -> Result<f32, EngineError> {
    let near = value as f32;
    if near.abs() < COORDINATES[0] {
        return Ok(0.0);
    }
    if near.abs() > COORDINATES[1] || near.is_nan() {
        return Err(EngineError::Input(
            "the solid is too large to be stored exactly".to_owned(),
        ));
    }
    Ok(near)
}
