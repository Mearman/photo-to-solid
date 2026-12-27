//! Writes the results of the native build to which the other builds are held: `cargo run -p cad-testkit --example write_fixtures`.

use std::path::Path;
use std::rc::Rc;

use cad_testkit::Checked;
use cad_testkit::checks::{canonical, compile_all, compiler, contour_digest, limits};
use manifold_adapter::Manifold;

fn main() -> Checked {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read =
        |path: &str| std::fs::read_to_string(root.join(path)).map_err(|error| error.to_string());
    let write = |name: &str, text: &str| {
        let path = root.join("tests/fixtures/cad").join(name);
        std::fs::write(path, format!("{text}\n")).map_err(|error| error.to_string())
    };
    let outcomes = compile_all(&compiler(
        limits(&read("configs/limits.json")?)?,
        Rc::new(Manifold),
    ))?;
    let text = serde_json::to_string_pretty(&outcomes).map_err(|error| error.to_string())?;
    write("compiled.json", &text)?;
    write("../brep/conformance.json", &cad_testkit::exact::cases()?)?;
    write("contour.txt", &contour_digest()?)?;
    let parts: Vec<serde_json::Value> =
        serde_json::from_str(&read("tests/fixtures/cad/equal_parts.json")?)
            .map_err(|error| error.to_string())?;
    let parts: Vec<_> = parts.iter().map(ToString::to_string).collect();
    write("canonical.txt", &canonical(&parts)?[0])
}
