//! Compiles parts through the default mesh compiler, for data preparation, the reward of reinforcement learning, and evaluation: `compile_parts [FOLDER] < parts.jsonl`.
//!
//! A line holds `tokens` or a `part`, and may hold a `reference` in the same form and an `extent` of the third axis. An answer has the line's place, whether the first attempt compiled and else the cause, the volume and extents of the solid, and with a reference the volume that both share and that they fill together, or why the reference did not compile. With a folder, the mesh of line N is written to `N.stl`. `COMPILE_THREADS` sets the number of threads.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cad_ir::compile::{Extent, MeshCompiler};
use cad_ir::grammar::Grammar;
use cad_testkit::checks::{compiled, compiler, limits, memory};
use core_contracts::limits::Limits;
use core_contracts::schema::{BooleanOperation, ParametricRepresentation};
use manifold_adapter::Manifold;
use serde::Deserialize;
use serde_json::{Value, json};
use solid_engine::mesh::Mesh;
use solid_engine::stage::{read_mesh, write_mesh};
use solid_testkit::context::finish;

type Failure = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
enum Told {
    Tokens(Vec<usize>),
    Part(ParametricRepresentation),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    given: Told,
    reference: Option<Told>,
    extent: Option<f64>,
}

struct Bench {
    grammar: Grammar,
    compiler: MeshCompiler,
    error_max: f64,
}

impl Bench {
    fn new(text: &str) -> Result<Self, Failure> {
        let own = Limits::parse(text).map_err(|error| error.to_string())?;
        let error_max = own.scalar("scale_error_max", "ratio");
        Ok(Self {
            grammar: Grammar::read()?,
            compiler: compiler(limits(text)?, Rc::new(Manifold)),
            error_max: error_max.map_err(|error| error.to_string())?,
        })
    }

    /// The mesh of a part, or the reason why it has none.
    fn built(&self, told: &Told, extent: Option<f64>) -> Result<Mesh, String> {
        let part = match told {
            Told::Tokens(tokens) => self.grammar.part(tokens).map_err(|error| error.0)?,
            Told::Part(part) => part.clone(),
        };
        let own = MeshCompiler {
            extent: extent.map(|length| Extent {
                direction: [0.0, 0.0, 1.0],
                length,
                error_max: self.error_max,
            }),
            ..self.compiler.clone()
        };
        let (report, mesh) = compiled(&own, &memory(), &part)?;
        let refused = || {
            let error = report
                .attempts
                .first()
                .and_then(|first| first.error.as_ref());
            error.map_or_else(|| "no solid".to_owned(), |error| error.reason.clone())
        };
        mesh.ok_or_else(refused)
    }

    /// The volume of what `one` and `two` share.
    fn shared(&self, one: &Mesh, two: &Mesh) -> Result<f64, String> {
        let memory = memory();
        let store = |mesh| -> Result<_, String> {
            finish(write_mesh(&memory, mesh))?.map_err(|error| error.to_string())
        };
        let (left, right) = (store(one)?, store(two)?);
        let both = finish(self.compiler.kernel.boolean(
            &memory,
            BooleanOperation::Intersection,
            left,
            right,
        ))?;
        let both = both.map_err(|error| error.to_string())?;
        let mesh = finish(read_mesh(&memory, both))?.map_err(|error| error.to_string())?;
        Ok(mesh.volume())
    }

    fn answer(&self, line: &str) -> Result<(Value, Option<Mesh>), Failure> {
        let line: Line = serde_json::from_str(line)?;
        let mesh = match self.built(&line.given, line.extent) {
            Ok(mesh) => mesh,
            Err(reason) => return Ok((json!({ "valid": false, "reason": reason }), None)),
        };
        let [low, high] = mesh.bounds().ok_or("a solid without a corner")?;
        let mut found = json!({ "valid": true, "volume": mesh.volume(), "low": low, "high": high });
        if let Some(reference) = &line.reference {
            match self.built(reference, None) {
                Ok(right) => {
                    let shared = self.shared(&mesh, &right)?;
                    found["shared"] = json!(shared);
                    found["together"] = json!(mesh.volume() + right.volume() - shared);
                }
                Err(reason) => found["reference"] = json!(reason),
            }
        }
        Ok((found, Some(mesh)))
    }
}

/// The mesh as binary STL.
fn stl(mesh: &Mesh) -> Vec<u8> {
    let mut bytes = vec![0; 80];
    bytes.extend((mesh.triangles.len() as u32).to_le_bytes());
    for face in 0..mesh.triangles.len() {
        bytes.extend([0; 12]);
        for corner in mesh.corners(face) {
            for part in corner {
                bytes.extend((part as f32).to_le_bytes());
            }
        }
        bytes.extend([0; 2]);
    }
    bytes
}

/// The limits of the build, so that the binary also runs where its source is not.
const LIMITS: &str = include_str!("../../../configs/limits.json");

fn main() -> Result<(), Failure> {
    let folder = std::env::args().nth(1).map(PathBuf::from);
    let lines: Vec<String> = std::io::stdin().lock().lines().collect::<Result<_, _>>()?;
    let threads = match std::env::var("COMPILE_THREADS") {
        Ok(count) => count.parse()?,
        Err(_) => std::thread::available_parallelism()?.get(),
    };
    let (next, out) = (AtomicUsize::new(0), Mutex::new(std::io::stdout()));
    std::thread::scope(|scope| {
        let work = || -> Result<(), Failure> {
            let bench = Bench::new(LIMITS)?;
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(line) = lines.get(at) else {
                    return Ok(());
                };
                let answer = bench.answer(line);
                let (mut found, mesh) = answer.map_err(|error| format!("line {at}: {error}"))?;
                found["line"] = json!(at);
                if let (Some(folder), Some(mesh)) = (&folder, &mesh) {
                    std::fs::write(folder.join(format!("{at}.stl")), stl(mesh))?;
                }
                let mut out = out.lock().map_err(|_| "a thread died")?;
                writeln!(out, "{found}")?;
            }
        };
        let all: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        all.into_iter()
            .try_for_each(|one| one.join().map_err(|_| "a thread died")?)
    })
}
