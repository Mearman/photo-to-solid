//! The calls into the shared library.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{fs, io, slice};

use cad_ir::edges::{Edge, EdgeShape};
use cad_ir::exact::{
    BRIDGE, Beside, Description, ExactKernel, ExactSolid, Identity, KernelError, KernelFuture,
    Motion, Operation, Tessellation, Trace,
};
use cad_ir::matching::Face;
use cad_ir::surface::Surface;
use core_contracts::schema::{BooleanOperation, ExactKernelRecord};
use libloading::Library;
use sha2::{Digest, Sha256};

/// The solid that the library holds.
#[repr(C)]
struct Raw {
    _private: [u8; 0],
}

/// A call on the solid with its other arguments, which gives zero if it succeeds.
macro_rules! call {
    ($($argument:ty),*) => { unsafe extern "C" fn(*mut Raw $(, $argument)*) -> c_int };
}

/// Every function of the library, as `shim/occt.cpp` declares it. Faces, edges, nodes, and triangles are numbered from one.
struct Functions {
    version: unsafe extern "C" fn() -> *const c_char,
    open: unsafe extern "C" fn() -> *mut Raw,
    close: unsafe extern "C" fn(*mut Raw),
    error: unsafe extern "C" fn(*const Raw) -> *const c_char,
    line: call!(*const f64),
    arc: call!(*const f64),
    circle: call!(*const f64),
    end_loop: call!(),
    straight: call!(*const f64, c_int),
    round: call!(*const f64, f64, c_int, c_int),
    blend: call!(c_int),
    blend_edge: call!(c_int, f64),
    blended: call!(),
    edges: call!(*mut c_int),
    edge: call!(c_int, *mut c_int, *mut f64),
    edge_point: call!(c_int, f64, *mut f64),
    edge_circle: call!(c_int, *mut f64),
    edge_normals: call!(c_int, *const f64, *mut f64),
    check: call!(*mut c_int, *mut f64, *mut f64),
    faces: call!(c_int, *mut c_int),
    face: call!(c_int, *mut f64),
    divide: call!(f64, f64),
    piece: call!(c_int, *mut c_int, *mut c_int, *mut c_int),
    node: call!(c_int, *mut f64),
    triangle: call!(c_int, *mut c_int),
    write: call!(*mut *const u8, *mut usize),
    read: call!(*const u8, usize),
}

/// OCCT in a folder of its own.
#[derive(Clone, Debug)]
pub struct Occt {
    folder: PathBuf,
    boundary: String,
}

impl Occt {
    /// The kernel whose libraries lie in `folder`. Nothing is loaded yet. `boundary` says where the host runs exact exports, for the record.
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>, boundary: impl Into<String>) -> Self {
        Self {
            folder: folder.into(),
            boundary: boundary.into(),
        }
    }

    /// The name of the library that is loaded first, which in turn loads those of OCCT beside it.
    #[must_use]
    pub fn library_name() -> String {
        let name = libloading::library_filename("photo_to_solid_occt");
        name.to_string_lossy().into_owned()
    }

    fn load(&self) -> Result<(Identity, Solid), KernelError> {
        let path = self.folder.join(Self::library_name());
        let missing = |error: &dyn std::fmt::Display| {
            KernelError::Unavailable(format!("the exact kernel does not load: {error}"))
        };
        let (digest, payload) = measured(&self.folder, &path).map_err(|error| missing(&error))?;
        let library = opened(&path).map_err(|error| missing(&error))?;
        macro_rules! functions {
            ($($field:ident: $symbol:literal,)+) => {
                Functions {
                    $($field: {
                        // SAFETY: `shim/occt.cpp` defines the symbol with the type of this field.
                        let symbol = unsafe { library.get($symbol) };
                        // Windows does not say which symbol a library lacks.
                        let name = String::from_utf8_lossy($symbol);
                        let name = name.trim_end_matches('\0');
                        *symbol.map_err(|error| missing(&format!("{name}: {error}")))?
                    },)+
                }
            };
        }
        let functions = functions! {
            version: b"p2s_version\0",
            open: b"p2s_open\0",
            close: b"p2s_close\0",
            error: b"p2s_error\0",
            line: b"p2s_line\0",
            arc: b"p2s_arc\0",
            circle: b"p2s_circle\0",
            straight: b"p2s_straight\0",
            round: b"p2s_round\0",
            blend: b"p2s_blend\0",
            blend_edge: b"p2s_blend_edge\0",
            blended: b"p2s_blended\0",
            edges: b"p2s_edges\0",
            edge: b"p2s_edge\0",
            edge_point: b"p2s_edge_point\0",
            edge_circle: b"p2s_edge_circle\0",
            edge_normals: b"p2s_edge_normals\0",
            check: b"p2s_check\0",
            faces: b"p2s_faces\0",
            face: b"p2s_face\0",
            divide: b"p2s_divide\0",
            piece: b"p2s_piece\0",
            node: b"p2s_node\0",
            triangle: b"p2s_triangle\0",
            write: b"p2s_write\0",
            read: b"p2s_read\0",
            end_loop: b"p2s_loop\0",
        };
        // SAFETY: the function takes nothing and gives a text that lives as long as the library.
        let version = unsafe { CStr::from_ptr((functions.version)()) };
        let identity = Identity {
            bridge: BRIDGE,
            record: ExactKernelRecord {
                kernel: "OCCT".to_owned(),
                version: version.to_string_lossy().into_owned(),
                digest,
                payload,
                boundary: self.boundary.clone(),
                refused: None,
            },
        };
        // SAFETY: the function takes nothing. The solid that it gives is closed when its owner is dropped, before the library is.
        let raw = unsafe { (functions.open)() };
        if raw.is_null() {
            return Err(KernelError::Refused(
                "the library has no memory left".to_owned(),
            ));
        }
        let solid = Solid {
            raw,
            functions,
            _library: library,
        };
        Ok((identity, solid))
    }
}

/// Loads the library and, through it, those beside it.
#[cfg(not(windows))]
fn opened(path: &Path) -> Result<Library, libloading::Error> {
    // SAFETY: the library's initialisers only set up OCCT's own tables. A user may have replaced it, as the licence asks, and then answers for what it does.
    unsafe { Library::new(path) }
}

/// As on other hosts. Windows looks for the libraries that this one needs in the folder of the program, unless it is told to look beside this one.
#[cfg(windows)]
fn opened(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library as Own};
    // SAFETY: as for the other hosts.
    unsafe { Own::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }.map(Into::into)
}

/// The digest of the library that is loaded first, and the size of all files in its folder.
fn measured(folder: &Path, library: &Path) -> io::Result<(String, u64)> {
    let mut digest = String::new();
    for byte in Sha256::digest(fs::read(library)?) {
        write!(digest, "{byte:02x}").map_err(io::Error::other)?;
    }
    let mut payload = 0;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // A link names a library that is counted under its own name.
        if entry.file_type()?.is_file() {
            payload += entry.metadata()?.len();
        }
    }
    Ok((digest, payload))
}

impl ExactKernel for Occt {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        let loaded = self.load().map(|(identity, solid)| {
            let solid: Box<dyn ExactSolid> = Box::new(solid);
            (identity, solid)
        });
        ready(loaded)
    }
}

/// A solid that the library holds.
struct Solid {
    raw: *mut Raw,
    functions: Functions,
    /// Dropped last, since the functions and the solid live in it.
    _library: Library,
}

impl Drop for Solid {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `open` and is closed only here.
        unsafe { (self.functions.close)(self.raw) };
    }
}

/// Reads the sixteen numbers of one face.
fn face(numbers: &[f64; 16]) -> Face {
    let [kind, x, y, z, a, b, c, first, second, bounds @ .., area] = *numbers;
    let (at, along) = ([x, y, z], [a, b, c]);
    let surface = match kind as u8 {
        0 => Surface::Plane {
            point: at,
            normal: along,
        },
        1 => Surface::Cylinder {
            point: at,
            axis: along,
            radius: first,
        },
        // OCCT gives a negative angle to a cone that opens against its axis.
        2 => Surface::Cone {
            tip: at,
            axis: along.map(|part| part * first.signum()),
            half: [first.cos(), first.sin().abs()],
        },
        3 => Surface::Sphere {
            centre: at,
            radius: first,
        },
        4 => Surface::Torus {
            centre: at,
            axis: along,
            major: first,
            minor: second,
        },
        _ => Surface::Other,
    };
    let [low, high] = [0, 3].map(|start| std::array::from_fn(|axis| bounds[start + axis]));
    Face {
        surface,
        bounds: [low, high],
        area: area.abs(),
    }
}

/// The pieces into which a curve that is neither a line nor a circle is cut to say where it runs.
const PIECES: u32 = 64;

/// Calls a function of the library on the solid, and gives its error if it fails.
macro_rules! ask {
    ($solid:ident.$function:ident($($argument:expr),*)) => {{
        // SAFETY: the shim's function has this type, every place and array handed in outlives the call and has the length that `shim/occt.cpp` states for it, and `raw` is open.
        let status = unsafe { ($solid.functions.$function)($solid.raw $(, $argument)*) };
        $solid.told(status)
    }};
}

impl Solid {
    /// The error of a call that gave `status`.
    fn told(&self, status: c_int) -> Result<(), KernelError> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: the text lives until the next call, and is copied before that.
        let reason = unsafe { CStr::from_ptr((self.functions.error)(self.raw)) };
        Err(KernelError::Refused(reason.to_string_lossy().into_owned()))
    }

    fn sweep(
        &self,
        loops: &[Vec<Trace>],
        motion: &Motion,
        boolean: BooleanOperation,
    ) -> Result<(), KernelError> {
        for curves in loops {
            for curve in curves {
                match curve {
                    Trace::Line(ends) => ask!(self.line(ends.as_flattened().as_ptr()))?,
                    Trace::Arc(points) => ask!(self.arc(points.as_flattened().as_ptr()))?,
                    Trace::Circle {
                        centre: [x, y, z],
                        axis: [a, b, c],
                        radius,
                    } => ask!(self.circle([*x, *y, *z, *a, *b, *c, *radius].as_ptr()))?,
                }
            }
            ask!(self.end_loop())?;
        }
        let boolean = match boolean {
            BooleanOperation::Union => 0,
            BooleanOperation::Difference => 1,
            BooleanOperation::Intersection => 2,
        };
        match motion {
            Motion::Straight(vector) => ask!(self.straight(vector.as_ptr(), boolean)),
            Motion::Round {
                origin,
                axis,
                degrees,
            } => {
                let line = [*origin, *axis];
                let whole = c_int::from(*degrees >= 360.0);
                ask!(self.round(
                    line.as_flattened().as_ptr(),
                    degrees.to_radians(),
                    whole,
                    boolean
                ))
            }
        }
    }

    fn blend(&self, edges: &[u32], size: f64, bevel: c_int) -> Result<(), KernelError> {
        ask!(self.blend(bevel))?;
        for number in edges {
            ask!(self.blend_edge(*number as c_int, size))?;
        }
        ask!(self.blended())
    }

    fn done(&self, operation: &Operation) -> Result<(), KernelError> {
        match operation {
            Operation::Sweep {
                loops,
                motion,
                boolean,
            } => self.sweep(loops, motion, *boolean),
            Operation::Fillet { edges, radius } => self.blend(edges, *radius, 0),
            Operation::Chamfer { edges, distance } => self.blend(edges, *distance, 1),
        }
    }

    fn all_edges(&self) -> Result<Vec<Beside>, KernelError> {
        let mut count = 0;
        ask!(self.edges(&mut count))?;
        let mut edges = Vec::new();
        for number in 1..=count {
            let (mut kind, mut range) = (0, [0.0; 2]);
            ask!(self.edge(number, &mut kind, range.as_mut_ptr()))?;
            let [first, last] = range;
            let at = |share: f64| {
                let mut point = [0.0; 3];
                let parameter = first + (last - first) * share;
                ask!(self.edge_point(number, parameter, point.as_mut_ptr())).map(|()| point)
            };
            let shape = match kind {
                // An edge that is not between two faces.
                -1 => continue,
                0 => EdgeShape::Line {
                    from: at(0.0)?,
                    to: at(1.0)?,
                },
                1 => {
                    let mut circle = [[0.0; 3]; 2];
                    ask!(self.edge_circle(number, circle.as_flattened_mut().as_mut_ptr()))?;
                    let [centre, axis] = circle;
                    EdgeShape::Arc {
                        from: at(0.0)?,
                        centre,
                        axis,
                        degrees: (last - first).to_degrees().min(360.0),
                    }
                }
                _ => {
                    let points = (0..=PIECES).map(|piece| at(f64::from(piece) / f64::from(PIECES)));
                    EdgeShape::Points(points.collect::<Result<_, _>>()?)
                }
            };
            let (middle, mut normals) = (at(0.5)?, [[0.0; 3]; 2]);
            ask!(self.edge_normals(
                number,
                middle.as_ptr(),
                normals.as_flattened_mut().as_mut_ptr()
            ))?;
            edges.push(Beside {
                edge: Edge {
                    number: number as u32,
                    shape,
                },
                normals,
            });
        }
        Ok(edges)
    }

    /// The faces of the solid, or of the one that a file gave back.
    fn all_faces(&self, read: c_int) -> Result<Vec<Face>, KernelError> {
        let mut count = 0;
        ask!(self.faces(read, &mut count))?;
        let faces = (1..=count).map(|number| {
            let mut numbers = [0.0; 16];
            ask!(self.face(number, numbers.as_mut_ptr())).map(|()| face(&numbers))
        });
        faces.collect()
    }

    fn description(&self) -> Result<Description, KernelError> {
        let (mut valid, mut tolerance, mut volume) = (0, 0.0, 0.0);
        ask!(self.check(&mut valid, &mut tolerance, &mut volume))?;
        Ok(Description {
            valid: valid == 1,
            tolerance,
            volume,
            faces: self.all_faces(0)?,
        })
    }

    fn divided(&self, chord: f64, degrees: f64) -> Result<Tessellation, KernelError> {
        ask!(self.divide(chord, degrees.to_radians()))?;
        let mut count = 0;
        ask!(self.faces(0, &mut count))?;
        let mut all = Tessellation {
            positions: Vec::new(),
            triangles: Vec::new(),
            faces: Vec::new(),
        };
        for number in 1..=count {
            let (mut nodes, mut triangles, mut reversed) = (0, 0, 0);
            ask!(self.piece(number, &mut nodes, &mut triangles, &mut reversed))?;
            let before = all.positions.len() as u32;
            for node in 1..=nodes {
                let mut point = [0.0; 3];
                ask!(self.node(node, point.as_mut_ptr()))?;
                all.positions.push(point);
            }
            for triangle in 1..=triangles {
                let mut corners = [0; 3];
                ask!(self.triangle(triangle, corners.as_mut_ptr()))?;
                if reversed == 1 {
                    corners.swap(1, 2);
                }
                all.triangles
                    .push(corners.map(|corner| before + corner as u32 - 1));
                all.faces.push(number as u32 - 1);
            }
        }
        Ok(all)
    }

    fn file(&self) -> Result<Vec<u8>, KernelError> {
        let (mut bytes, mut length) = (std::ptr::null(), 0);
        ask!(self.write(&mut bytes, &mut length))?;
        if length == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: the call gave this address and this length of a file that the solid keeps until the next one is written, and it is copied at once.
        Ok(unsafe { slice::from_raw_parts(bytes, length) }.to_vec())
    }

    fn read_back(&self, file: &[u8]) -> Result<Vec<Face>, KernelError> {
        ask!(self.read(file.as_ptr(), file.len()))?;
        self.all_faces(1)
    }
}

fn ready<'a, T: 'a>(value: Result<T, KernelError>) -> KernelFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

impl ExactSolid for Solid {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        ready(self.done(operation))
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        ready(self.all_edges())
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        ready(self.description())
    }

    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation> {
        ready(self.divided(chord, degrees))
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        ready(self.file())
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        ready(self.read_back(file))
    }
}
