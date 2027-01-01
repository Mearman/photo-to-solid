//! The application composes from the thresholds that it carries.

use std::rc::Rc;

use application::{ModelHost, Parts, workshop};
use cad_ir::exact::Absent;
use compute_backend::cpu::CpuBackend;
use compute_backend::model::StoredModels;
use ingestion_calibration::support::QualifiedSensors;
use manifold_adapter::Manifold;
use orchestrator::compute::Clock;

struct Still;

impl Clock for Still {
    fn milliseconds(&self) -> f64 {
        0.0
    }
}

#[test]
fn the_stages_compose_from_what_the_build_carries() {
    let parts = Parts {
        host: ModelHost::new(&[Rc::new(CpuBackend::new())], Rc::new(Still), 1e8),
        solids: Rc::new(Manifold),
        exact: Rc::new(Absent("this build has none".to_owned())),
        weights: Rc::new(StoredModels),
        sensors: QualifiedSensors::default(),
    };
    workshop(parts).unwrap();
}
