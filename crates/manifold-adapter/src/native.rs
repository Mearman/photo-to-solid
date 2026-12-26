//! The C interface of the vendored library.

#![allow(unsafe_code)]

use std::ffi::c_int;
use std::ptr::NonNull;

use core_contracts::schema::BooleanOperation;
use solid_engine::mesh::Mesh;
use solid_engine::vector::Vector;
use solid_engine::work::EngineError;

use crate::{checked, refused};

#[repr(C)]
struct RawSolid([u8; 0]);

#[repr(C)]
struct RawMesh([u8; 0]);

unsafe extern "C" {
    fn manifold_meshgl64(
        properties: *const f64,
        vertices: usize,
        width: usize,
        corners: *const u64,
        faces: usize,
    ) -> *mut RawMesh;
    fn manifold_of_meshgl64(mesh: *const RawMesh) -> *mut RawSolid;
    fn manifold_boolean(a: *const RawSolid, b: *const RawSolid, operation: c_int) -> *mut RawSolid;
    fn manifold_status(solid: *const RawSolid) -> c_int;
    fn manifold_get_meshgl64(solid: *const RawSolid) -> *mut RawMesh;
    fn manifold_meshgl64_num_prop(mesh: *const RawMesh) -> usize;
    fn manifold_meshgl64_num_vert(mesh: *const RawMesh) -> usize;
    fn manifold_meshgl64_num_tri(mesh: *const RawMesh) -> usize;
    fn manifold_meshgl64_vert_properties(mesh: *const RawMesh) -> *const f64;
    fn manifold_meshgl64_tri_verts(mesh: *const RawMesh) -> *const u64;
    fn manifold_delete_manifold(solid: *mut RawSolid);
    fn manifold_delete_meshgl64(mesh: *mut RawMesh);
    fn manifold_version(version: *mut c_int);
}

/// A mesh of the library.
struct OwnedMesh(NonNull<RawMesh>);

impl Drop for OwnedMesh {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the library, which gave it to this value alone.
        unsafe { manifold_delete_meshgl64(self.0.as_ptr()) }
    }
}

/// A solid of the library that it has accepted.
struct OwnedSolid(NonNull<RawSolid>);

impl Drop for OwnedSolid {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the library, which gave it to this value alone.
        unsafe { manifold_delete_manifold(self.0.as_ptr()) }
    }
}

impl OwnedSolid {
    fn accept(raw: *mut RawSolid) -> Result<Self, EngineError> {
        let solid = Self(NonNull::new(raw).ok_or_else(|| refused("it gave nothing back"))?);
        // SAFETY: the solid is alive.
        match unsafe { manifold_status(solid.0.as_ptr()) } {
            0 => Ok(solid),
            status => Err(refused(format_args!("its error {status}"))),
        }
    }

    fn of(mesh: &Mesh) -> Result<Self, EngineError> {
        mesh.check()?;
        let corners: Vec<u64> = mesh
            .triangles
            .iter()
            .flatten()
            .map(|v| u64::from(*v))
            .collect();
        let points = mesh.positions.as_flattened();
        // SAFETY: both arrays hold as many numbers as the counts say, every corner names a vertex, and the library copies them.
        let raw = unsafe {
            manifold_meshgl64(
                points.as_ptr(),
                mesh.positions.len(),
                3,
                corners.as_ptr(),
                mesh.triangles.len(),
            )
        };
        let raw = OwnedMesh(NonNull::new(raw).ok_or_else(|| refused("it took no mesh"))?);
        // SAFETY: the mesh is alive, and the solid keeps nothing of it.
        Self::accept(unsafe { manifold_of_meshgl64(raw.0.as_ptr()) })
    }

    fn mesh(&self) -> Result<Mesh, EngineError> {
        // SAFETY: the solid is alive.
        let raw = unsafe { manifold_get_meshgl64(self.0.as_ptr()) };
        let raw = OwnedMesh(NonNull::new(raw).ok_or_else(|| refused("it gave no mesh back"))?);
        let mesh = raw.0.as_ptr();
        // SAFETY: the mesh is alive for all of these calls.
        let (width, vertices, faces) = unsafe {
            (
                manifold_meshgl64_num_prop(mesh),
                manifold_meshgl64_num_vert(mesh),
                manifold_meshgl64_num_tri(mesh),
            )
        };
        if width != 3 {
            return Err(refused(format_args!(
                "it gave {width} numbers for each vertex"
            )));
        }
        if vertices == 0 || faces == 0 {
            return checked(Mesh::default());
        }
        // SAFETY: the library keeps as many numbers as its counts say, at addresses that hold until the mesh is deleted, which is after both copies.
        let (points, corners) = unsafe {
            (
                std::slice::from_raw_parts(manifold_meshgl64_vert_properties(mesh), vertices * 3),
                std::slice::from_raw_parts(manifold_meshgl64_tri_verts(mesh), faces * 3),
            )
        };
        let positions: Vec<Vector> = points.as_chunks::<3>().0.to_vec();
        let corners = corners.as_chunks::<3>().0.iter();
        // A corner that does not fit names no vertex either, which the check finds.
        let corners =
            corners.map(|face| face.map(|vertex| u32::try_from(vertex).unwrap_or(u32::MAX)));
        checked(Mesh::inferred(positions, corners.collect()))
    }
}

/// The library.
#[derive(Clone, Copy, Debug, Default)]
pub struct Manifold;

impl Manifold {
    /// The release that is linked.
    #[must_use]
    pub fn version(&self) -> String {
        let mut parts: [c_int; 3] = [0; 3];
        // SAFETY: the function writes three numbers.
        unsafe { manifold_version(parts.as_mut_ptr()) };
        parts.map(|part| part.to_string()).join(".")
    }

    /// Combines two closed solids. The faces of the result are `inferred`.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] if the library refuses a solid.
    pub fn combine(
        &self,
        operation: BooleanOperation,
        left: &Mesh,
        right: &Mesh,
    ) -> Result<Mesh, EngineError> {
        let (left, right) = (OwnedSolid::of(left)?, OwnedSolid::of(right)?);
        let operation = match operation {
            BooleanOperation::Union => 0,
            BooleanOperation::Difference => 1,
            BooleanOperation::Intersection => 2,
        };
        // SAFETY: both solids are alive, and the operation is one of the library's.
        let result = unsafe { manifold_boolean(left.0.as_ptr(), right.0.as_ptr(), operation) };
        OwnedSolid::accept(result)?.mesh()
    }
}
