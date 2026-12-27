//! The Phase 1 pipeline from photographs to files, without a network and without provisioned weights: the suite `e2e` of T-008.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod bench;
mod hybrids;
mod jobs;
mod parametric;
mod routes;
mod weights;

/// Declares the tests of a module under the names that the plan gives them.
macro_rules! tests {
    ($($module:ident { $($name:ident,)+ })+) => {
        $($(#[test]
        fn $name() {
            $module::$name();
        })+)+
    };
}

#[test]
fn registry_answers() {
    weights::answers();
}

#[test]
fn slot_filling() {
    weights::filling();
}

tests! {
    hybrids {
        composition_failures,
        hybrid_composition,
    }
    parametric {
        extrusion_depth,
        multi_view_parametric,
        single_view_parametric,
    }
    routes {
        calibration_status,
        conflict_blocks_export,
        dense_route_withheld,
        field_lineage,
        gate_every_route,
        handoff,
        hybrid_one_solid,
        manual_override,
        mode_routing,
        no_silent_organic,
        parametric_lineage,
        registration_failure,
        relief_selection,
        report_every_route,
        route_selection,
        scale_from_signal,
        sidecar_every_export,
        swap_components,
        tags_per_route,
        uncalibrated_blocks_export,
        uncalibrated_report,
        view_usage,
    }
    weights {
        corrupt_cached_weight,
        evicted_weight,
        kill_while_caching,
        missing_weights,
        offline_routes,
        queue_writes,
        quota_while_caching,
        resume_after_eviction,
        uncleared_slot,
        weight_identifiers,
    }
}
