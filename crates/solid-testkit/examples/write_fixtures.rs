//! Writes the stored results of `tests/fixtures/solid/` from this build: `cargo run -p solid-testkit --example write_fixtures FOLDER`, with `configs/limits.json` in the current folder.

use std::path::Path;

use manifold_adapter::Manifold;
use serde::Serialize;
use solid_engine::mesh::Mesh;
use solid_testkit::kernels::booleans;
use solid_testkit::{Checked, checks, limits};

fn write(folder: &str, name: &str, value: &impl Serialize) -> Checked {
    let text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    let path = Path::new(folder).join(name);
    std::fs::write(path, text + "\n").map_err(|error| error.to_string())
}

fn main() -> Checked {
    let folder = std::env::args()
        .nth(1)
        .ok_or("name the folder to write to")?;
    let limits =
        std::fs::read_to_string("configs/limits.json").map_err(|error| error.to_string())?;
    let limits = self::limits(&limits)?;
    write(&folder, "verdicts.json", &checks::gate_predicates(&limits)?)?;
    let pairs = serde_json::json!({ "densest_fixture": checks::self_intersection(&limits)? });
    write(&folder, "pairs.json", &pairs)?;
    write(
        &folder,
        "surfaces.json",
        &checks::repair_methods(&limits, f64::INFINITY, None)?,
    )?;
    let combine = |operation, left: &Mesh, right: &Mesh| Manifold.combine(operation, left, right);
    write(
        &folder,
        "booleans.json",
        &booleans(&limits, f64::INFINITY, None, combine)?,
    )?;
    write(&folder, "serialised.json", &checks::serialise()?)
}
