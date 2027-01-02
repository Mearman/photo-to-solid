//! A mock exact kernel, which builds the same block whatever it is told and fails on command.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cad_ir::edges::{Edge, EdgeShape};
use cad_ir::exact::{
    BRIDGE, Beside, Description, ExactKernel, ExactSolid, Identity, KernelError, KernelFuture,
    Operation, Tessellation,
};
use cad_ir::matching::Face;
use cad_ir::surface::Surface;
use core_contracts::schema::ExactKernelRecord;
use core_contracts::version::ContractVersion;
use solid_engine::mesh::Mesh;
use solid_testkit::shapes::cuboid;

/// The sides of the block.
pub const BLOCK: [f64; 3] = [40.0, 30.0, 10.0];

/// What the mock kernel does, and what it was asked.
pub struct Script {
    /// The version of the bridge that it claims.
    pub bridge: Cell<ContractVersion>,
    /// The operation that it refuses, counted from zero, with the reason.
    pub refuses: RefCell<Option<(usize, String)>>,
    /// Whether its own test finds the solid valid.
    pub valid: Cell<bool>,
    /// The largest tolerance that it states.
    pub tolerance: Cell<f64>,
    /// The triangles that it gives instead of the block's.
    pub mesh: RefCell<Mesh>,
    /// Everything that it was asked, in order.
    pub calls: RefCell<Vec<String>>,
}

impl Script {
    /// A kernel that does as it is told.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            bridge: Cell::new(BRIDGE),
            refuses: RefCell::default(),
            valid: Cell::new(true),
            tolerance: Cell::new(1e-7),
            mesh: RefCell::new(cuboid([0.0; 3], BLOCK)),
            calls: RefCell::default(),
        })
    }

    fn note(&self, call: &str) {
        self.calls.borrow_mut().push(call.to_owned());
    }
}

/// The mock kernel.
#[derive(Clone)]
pub struct MockKernel(pub Rc<Script>);

struct MockSolid {
    script: Rc<Script>,
    operations: usize,
}

/// The six faces of the block, two for each axis.
fn faces() -> Vec<Face> {
    let faces = (0..6).map(|number| {
        let (axis, high) = (number / 2, number % 2 == 1);
        let mut normal = [0.0; 3];
        normal[axis] = if high { 1.0 } else { -1.0 };
        let mut bounds = [[0.0; 3], BLOCK];
        bounds[usize::from(!high)][axis] = if high { BLOCK[axis] } else { 0.0 };
        Face {
            surface: Surface::Plane {
                point: bounds[0],
                normal,
            },
            bounds,
            area: BLOCK[(axis + 1) % 3] * BLOCK[(axis + 2) % 3],
        }
    });
    faces.collect()
}

fn ready<'a, T: 'a>(value: Result<T, KernelError>) -> KernelFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

const HEAD: &[u8] = b"ISO-10303-21;\n";

impl ExactSolid for MockSolid {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        let number = self.operations;
        self.operations += 1;
        self.script.note(match operation {
            Operation::Sweep { .. } => "sweep",
            Operation::Fillet { .. } => "fillet",
            Operation::Chamfer { .. } => "chamfer",
        });
        let refused = self.script.refuses.borrow().clone();
        ready(match refused {
            Some((at, reason)) if at == number => Err(KernelError::Refused(reason)),
            _ => Ok(()),
        })
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        let [width, height, depth] = BLOCK;
        let corners = [[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
        let edges = (0..4_u32).map(|number| {
            let at = |index: u32| {
                let [x, y] = corners[index as usize % 4];
                [x, y, depth]
            };
            let mut side = [0.0; 3];
            side[1 - number as usize % 2] = if number % 3 == 0 { -1.0 } else { 1.0 };
            Beside {
                edge: Edge {
                    number,
                    shape: EdgeShape::Line {
                        from: at(number),
                        to: at(number + 1),
                    },
                },
                normals: [[0.0, 0.0, 1.0], side],
            }
        });
        ready(Ok(edges.collect()))
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        let [width, height, depth] = BLOCK;
        ready(Ok(Description {
            valid: self.script.valid.get(),
            tolerance: self.script.tolerance.get(),
            // Every operation seems to change something.
            volume: width * height * depth - self.operations as f64,
            faces: faces(),
        }))
    }

    fn tessellate(&self, _: f64, _: f64) -> KernelFuture<'_, Tessellation> {
        self.script.note("tessellate");
        let mesh = self.script.mesh.borrow().clone();
        let faces = mesh.triangles.iter().map(|corners| {
            let points = corners.map(|corner| mesh.positions[corner as usize]);
            let flat =
                (0..3).find(|axis| points.iter().all(|point| point[*axis] == points[0][*axis]));
            flat.map_or(0, |axis| 2 * axis as u32 + u32::from(points[0][axis] > 0.0))
        });
        ready(Ok(Tessellation {
            faces: faces.collect(),
            positions: mesh.positions,
            triangles: mesh.triangles,
        }))
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        self.script.note("write");
        // The file lists the faces in another order than the kernel does.
        let mut faces = faces();
        faces.reverse();
        let text = serde_json::to_vec(&faces);
        let text = text.map_err(|error| KernelError::Refused(error.to_string()));
        ready(text.map(|text| [HEAD, &text].concat()))
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        let text = file.strip_prefix(HEAD).unwrap_or_default();
        ready(serde_json::from_slice(text).map_err(|error| KernelError::Refused(error.to_string())))
    }
}

impl ExactKernel for MockKernel {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        self.0.note("open");
        let identity = Identity {
            bridge: self.0.bridge.get(),
            record: ExactKernelRecord {
                kernel: "mock".to_owned(),
                version: "1".to_owned(),
                digest: String::new(),
                payload: 0,
                boundary: "mock".to_owned(),
                refused: None,
            },
        };
        let solid: Box<dyn ExactSolid> = Box::new(MockSolid {
            script: Rc::clone(&self.0),
            operations: 0,
        });
        ready(Ok((identity, solid)))
    }
}
