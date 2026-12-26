//! Fields, and how each becomes a mesh: marching tetrahedra on a grid with a border of samples outside the solid (`A-182`).

use crate::mesh::{Mesh, NumberMap};
use crate::vector::{Vector, towards};
use crate::work::{EngineError, Work, finish_unit};

/// How close to a sample, as a share of an edge of the grid, the surface may cross that edge. Without this margin a value near zero would give an edge or a face too small for the gate.
pub const MARGIN: f64 = 0.02;

/// What a sample of a field states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// The signed distance to the surface, negative inside the solid.
    SignedDistance,
    /// The share of the solid at the sample, from zero outside to one inside. The surface lies at one half.
    Occupancy,
}

/// A field of samples on a regular grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// What the samples state.
    pub kind: FieldKind,
    /// The position of the first sample.
    pub origin: Vector,
    /// The distance between neighbouring samples.
    pub spacing: f64,
    /// The number of samples along the first, second, and third axis.
    pub size: [usize; 3],
    /// The samples by the third, second, and first axis.
    pub samples: Vec<f32>,
    /// Which samples lie on a `measured` part of the surface, or empty if none does.
    pub measured: Vec<bool>,
}

impl Field {
    /// Checks the sizes and that every number is finite.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] with the first fault.
    pub fn check(&self) -> Result<(), EngineError> {
        let fault = |reason: &str| Err(EngineError::Input(reason.to_owned()));
        let [x, y, z] = self.size;
        let count = x.checked_mul(y).and_then(|layer| layer.checked_mul(z));
        if count != Some(self.samples.len()) || self.samples.is_empty() {
            return fault("the field has not one sample for each place of its grid");
        }
        if !self.measured.is_empty() && self.measured.len() != self.samples.len() {
            return fault("the field has not one tag for each sample");
        }
        if !(self.spacing.is_finite() && self.spacing > 0.0)
            || self.origin.iter().any(|part| !part.is_finite())
        {
            return fault("the grid of the field has no place or no spacing");
        }
        if self.samples.iter().any(|sample| !sample.is_finite()) {
            return fault("a sample of the field is no finite number");
        }
        Ok(())
    }

    /// The sample at a place of the padded grid, as a signed distance: negative inside. The border is outside at one spacing.
    fn value(&self, [x, y, z]: [usize; 3]) -> f64 {
        let Some(index) = self.index([x, y, z]) else {
            return match self.kind {
                FieldKind::SignedDistance => self.spacing,
                FieldKind::Occupancy => 0.5,
            };
        };
        let sample = f64::from(self.samples[index]);
        match self.kind {
            FieldKind::SignedDistance => sample,
            FieldKind::Occupancy => 0.5 - sample,
        }
    }

    /// The index of the sample at a place of the padded grid, or `None` in the border.
    fn index(&self, place: [usize; 3]) -> Option<usize> {
        let [x, y, z] = place.map(|at| at.wrapping_sub(1));
        let within = x < self.size[0] && y < self.size[1] && z < self.size[2];
        within.then(|| (z * self.size[1] + y) * self.size[0] + x)
    }
}

/// Turns a field into a closed mesh. Each layer of the grid is one work unit.
///
/// A face is `measured` only if every sample beside its corners is.
///
/// # Errors
/// Returns [`EngineError::Input`] for a field that is not valid or holds no solid, or the refusal of the host or of `work`.
pub fn extract(field: &Field, work: &dyn Work) -> Result<Mesh, EngineError> {
    field.check()?;
    let size = field.size.map(|samples| samples + 2);
    let mut marcher = Marcher::new(size);
    let step = field.spacing;
    let place = |at: [usize; 3]| -> Vector {
        std::array::from_fn(|axis| field.origin[axis] + (at[axis] as f64 - 1.0) * step)
    };
    let tag = |at: [usize; 3]| {
        let index = field.index(at);
        !field.measured.is_empty() && index.is_some_and(|index| field.measured[index])
    };
    for z in 0..size[2] - 1 {
        for y in 0..size[1] - 1 {
            for x in 0..size[0] - 1 {
                let values = CORNERS.map(|[i, j, k]| field.value([x + i, y + j, z + k]));
                // A sample on the surface counts as outside, which decides every tie alike.
                let inside = values.map(|value| value < 0.0);
                marcher.cube([x, y, z], inside, |a, b| {
                    let share = values[a] / (values[a] - values[b]);
                    let [at, to] = [a, b].map(|corner| {
                        let [i, j, k] = CORNERS[corner];
                        [x + i, y + j, z + k]
                    });
                    (
                        towards(place(at), place(to), share.clamp(MARGIN, 1.0 - MARGIN)),
                        tag(at) && tag(to),
                    )
                });
            }
        }
        marcher.forget_below(z);
        finish_unit(work)?;
    }
    let mesh = marcher.finish();
    if mesh.triangles.is_empty() {
        return Err(EngineError::Input("the field holds no solid".to_owned()));
    }
    Ok(mesh)
}

/// The corners of a cube: the bits of the index are the steps along the axes.
pub const CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [0, 1, 0],
    [1, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [0, 1, 1],
    [1, 1, 1],
];

/// The six tetrahedra of a cube, all round the diagonal from its first corner to its last. The same split in every cube makes neighbours agree on their common faces. Each lists its corners so that the last lies on the side to which the first three turn anticlockwise.
const TETRAHEDRA: [[usize; 4]; 6] = [
    [0, 1, 3, 7],
    [0, 3, 2, 7],
    [0, 2, 6, 7],
    [0, 6, 4, 7],
    [0, 4, 5, 7],
    [0, 5, 1, 7],
];

/// Builds a mesh cube by cube. Cubes share the vertices on their common edges.
pub struct Marcher {
    size: [usize; 3],
    /// The vertex on each edge of the grid that the surface crosses, with whether its place is `measured`.
    vertices: NumberMap<u64, (u32, bool)>,
    mesh: Mesh,
}

impl Marcher {
    /// Starts a mesh on a grid of `size` samples.
    #[must_use]
    pub fn new(size: [usize; 3]) -> Self {
        Self {
            size,
            vertices: NumberMap::default(),
            mesh: Mesh::default(),
        }
    }

    /// Adds the faces in the cube whose first corner is at `at`. `crossing` gives the point where the surface crosses the edge from a corner inside to one outside, and whether that point is `measured`.
    pub fn cube(
        &mut self,
        [x, y, z]: [usize; 3],
        inside: [bool; 8],
        mut crossing: impl FnMut(usize, usize) -> (Vector, bool),
    ) {
        if inside == [inside[0]; 8] {
            return;
        }
        let first = ((z * self.size[1] + y) * self.size[0] + x) as u64;
        let steps = [1, self.size[0] as u64, (self.size[0] * self.size[1]) as u64];
        let mut vertex = |mesh: &mut Mesh, a: usize, b: usize| {
            let (low, high) = (a.min(b), a.max(b));
            let corner = CORNERS[low];
            let sample = first
                + (0..3)
                    .map(|axis| corner[axis] as u64 * steps[axis])
                    .sum::<u64>();
            // Every edge of the split runs from a corner to one with more steps, so the two corners give its direction.
            let key = sample << 3 | (high ^ low) as u64;
            *self.vertices.entry(key).or_insert_with(|| {
                let (point, measured) = crossing(a, b);
                mesh.positions.push(point);
                (mesh.positions.len() as u32 - 1, measured)
            })
        };
        let mesh = &mut self.mesh;
        let face = |mesh: &mut Mesh, corners: [(u32, bool); 3]| {
            mesh.triangles.push(corners.map(|(vertex, _)| vertex));
            mesh.measured.push(corners.iter().all(|(_, tag)| *tag));
        };
        for tetrahedron in TETRAHEDRA {
            let mut order = tetrahedron;
            let count = order.iter().filter(|corner| inside[**corner]).count();
            if count == 0 || count == 4 {
                continue;
            }
            // Three swaps of neighbours at most bring the corners inside to the front. An odd number of swaps mirrors the tetrahedron.
            let mut mirrored = false;
            for _ in 0..3 {
                for at in 0..3 {
                    if !inside[order[at]] && inside[order[at + 1]] {
                        order.swap(at, at + 1);
                        mirrored = !mirrored;
                    }
                }
            }
            if mirrored {
                // Exchanging two corners on the same side restores the turn.
                if count >= 2 {
                    order.swap(0, 1);
                } else {
                    order.swap(2, 3);
                }
            }
            let [a, b, c, d] = order;
            match count {
                1 => {
                    let corners = [(a, b), (a, c), (a, d)];
                    let corners = corners.map(|(from, to)| vertex(mesh, from, to));
                    face(mesh, corners);
                }
                2 => {
                    let corners = [(a, c), (a, d), (b, d), (b, c)];
                    let [ac, ad, bd, bc] = corners.map(|(from, to)| vertex(mesh, from, to));
                    face(mesh, [ac, ad, bd]);
                    face(mesh, [ac, bd, bc]);
                }
                _ => {
                    // Seen from the corner outside, the order of the others turns the other way.
                    let corners = [(a, d), (b, d), (c, d)];
                    let corners = corners.map(|(from, to)| vertex(mesh, from, to));
                    face(mesh, corners);
                }
            }
        }
    }

    /// Forgets the vertices that no cube above the layer `z` can use.
    pub fn forget_below(&mut self, z: usize) {
        let first = ((z + 1) * self.size[1] * self.size[0]) as u64;
        self.vertices.retain(|key, _| key >> 3 >= first);
    }

    /// The finished mesh.
    #[must_use]
    pub fn finish(self) -> Mesh {
        self.mesh
    }
}
