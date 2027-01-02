//! The tests that only call the kernel.

use std::rc::Rc;

use cad_ir::exact::ExactKernel;
use cad_ir::settings::CadLimits;
use cad_testkit::checks::{self, memory};
use cad_testkit::exact::{self, Exported, Observed, Order, export};
use cad_testkit::parts::known;
use cad_testkit::struck::Supply;
use cad_testkit::{Checked, ensure};
use core_contracts::schema::ParametricRepresentation;
use pollster::block_on;
use solid_engine::settings::SolidLimits;

use crate::host;

/// The tests that have a part here and another in the application.
pub const SHARED: &[&str] = &["exact_gate", "export_rerun", "export_timeout"];

pub const NAMES: &[&str] = &[
    "conformance",
    "exact_report",
    "marker_before_feature",
    "repeat_compile",
    "step_provenance",
    "step_sidecar",
];

pub fn run(name: &str) -> Checked {
    match name {
        "conformance" => {
            let fixture = include_str!("../../../../tests/fixtures/brep/conformance.json");
            block_on(exact::conformance(occt(), limits()?, fixture))
        }
        "exact_gate" => block_on(exact::exact_gate(occt(), limits()?)),
        "export_rerun" | "export_timeout" => {
            block_on(exact::cancelled_between_features(occt(), limits()?))
        }
        "exact_report" => block_on(exact::exact_report(occt(), limits()?)),
        "marker_before_feature" => block_on(exact::marker_before_feature(occt(), limits()?)),
        "repeat_compile" => repeat_compile(),
        "step_provenance" => block_on(exact::step_sidecar(occt(), limits()?)).map(drop),
        "step_sidecar" => {
            let made = block_on(exact::step_sidecar(occt(), limits()?))?;
            let version = made.kernel.version;
            ensure(version == host::RELEASE, || format!("OCCT {version}"))
        }
        name => Err(format!("no test {name}")),
    }
}

fn occt() -> Rc<dyn ExactKernel> {
    Rc::new(host::occt(&Supply::Shipped))
}

fn limits() -> Checked<(CadLimits, SolidLimits)> {
    checks::limits(include_str!("../../../../configs/limits.json"))
}

fn exported(kernel: Rc<dyn ExactKernel>, part: &ParametricRepresentation) -> Checked<Exported> {
    let (memory, order) = (memory(), Order::default());
    let made = block_on(export(kernel, limits()?, &memory, part, &order))?;
    made.map_err(|error| error.to_string())
}

fn repeat_compile() -> Checked {
    for known in known() {
        let once = || {
            let observed = Observed::new(occt());
            let made = exported(Rc::clone(&observed) as _, &known.part)?;
            // The address of the tessellation stands for its every coordinate and face.
            Ok::<_, String>((observed.last.borrow().clone(), made.verdict.solid))
        };
        ensure(once()? == once()?, || {
            format!("{} compiles differently a second time", known.name)
        })?;
    }
    Ok(())
}
