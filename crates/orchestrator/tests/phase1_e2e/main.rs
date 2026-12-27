//! The Phase 1 pipeline from photographs to files, without a network and without provisioned weights: the suite `e2e` of T-008.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod bench;
mod blocked;
mod hybrids;
mod jobs;
mod networks;
mod parametric;
mod routes;
mod sets;
mod units;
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

/// Tests that the plan states in one sentence for several names. Each runs all that the sentence asserts.
macro_rules! together {
    ($([$($name:ident),+] = $checks:tt,)+) => {
        $(together!(@each [$($name)+] $checks);)+
    };
    (@each [$($name:ident)+] $checks:tt) => {
        $(together!(@one $name $checks);)+
    };
    (@one $name:ident [$($check:path),+]) => {
        #[test]
        fn $name() {
            $($check();)+
        }
    };
}

together! {
    [gate_every_route, report_every_route] =
        [routes::gate_every_route, routes::report_every_route],
    [extrusion_depth, single_view_parametric] = [parametric::single_view_parametric],
    [composition_failures, handoff] = [hybrids::composition_failures, routes::handoff],
    [calibration_status, conflict_blocks_export, uncalibrated_blocks_export] = [
        routes::calibration_status,
        routes::conflict_blocks_export,
        routes::uncalibrated_blocks_export
    ],
    [corrupt_cached_weight, kill_while_caching] =
        [weights::corrupt_cached_weight, weights::kill_while_caching],
    [evicted_weight, resume_after_eviction] =
        [weights::evicted_weight, weights::resume_after_eviction],
    [missing_weights, offline_routes] = [weights::missing_weights, weights::offline_routes],
    [sidecar_every_export, tags_per_route] =
        [routes::sidecar_every_export, routes::tags_per_route],
    [hybrid_composition, hybrid_one_solid] =
        [
        hybrids::envelope_and_views,
        hybrids::hybrid_composition,
        routes::hybrid_one_solid
    ],
    [all_views_forwarded, view_usage] = [sets::all_views_forwarded, routes::view_usage],
}

tests! {
    blocked {
        adapter_graphs,
        cpu_operators_cross_isa,
        cpu_operators_deterministic,
        inflight_cap,
        measured_peak,
        operators_within_limits,
        release_between_models,
        role_selection,
        tiled_operators,
    }
    parametric {
        multi_view_parametric,
    }
    routes {
        dense_route_withheld,
        field_lineage,
        manual_override,
        mode_routing,
        no_silent_organic,
        parametric_lineage,
        registration_failure,
        relief_selection,
        route_selection,
        scale_from_signal,
        swap_components,
        uncalibrated_report,
    }
    sets {
        small_set_rules,
    }
    units {
        work_units,
    }
    weights {
        queue_writes,
        quota_while_caching,
        stage_gate,
        uncleared_slot,
        weight_identifiers,
    }
}
