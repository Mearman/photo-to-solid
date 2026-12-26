//! The governor, the dispatch order, and the gate of the accelerators, on figures that the test gives.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, BackendRank, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput, contract_version,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::names::{Capability, ComponentKind, JobState, MemoryKind, StageKind};
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::gate::{
    Comparison, Gate, HostKey, Journal, Measured, Measurer, Subject, Verdict,
};
use orchestrator::governor::{
    Bounds, Budgets, Costs, Estimate, HostProbe, MemoryTelemetry, Parameters, Selection,
    configuration, is_unusable, select,
};
use orchestrator::recovery;
use runtime_testkit::fixture::{Order, own};
use runtime_testkit::memory_host::World;
use runtime_testkit::mocks::peak;

const FULL: (MemoryTier, QualityTier) = (MemoryTier::Full, QualityTier::Full);

fn wait<T>(work: impl Future<Output = T>) -> T {
    pollster::block_on(work)
}

fn limits() -> Limits {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../configs/limits.json");
    Limits::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bounds() -> Bounds {
    Bounds::read(&limits()).unwrap()
}

/// A stage whose memory follows its tiles and weights, and a little its grid, and whose work follows its grid and steps, and a little its weights.
fn costs(bounds: &Bounds) -> Costs {
    let estimate = |memory, quality| {
        let set = bounds.parameters(memory, quality);
        let cells = u64::from(set.grid_resolution).pow(3);
        Estimate {
            peak: 4 * set.tile_bytes + (1 << (28 + set.weight_tier)) + 4 * cells,
            work: cells * u64::from(set.sampling_steps) * (4096 + u64::from(set.weight_tier)),
        }
    };
    Costs::new(estimate).unwrap()
}

struct Figures {
    memory: Cell<Option<u64>>,
    throughput: Cell<Option<u64>>,
    mobile: bool,
}

impl HostProbe for Figures {
    fn free_memory(&self) -> Option<u64> {
        self.memory.get()
    }

    fn throughput(&self) -> LocalFuture<'_, Option<u64>> {
        Box::pin(std::future::ready(self.throughput.get()))
    }

    fn is_mobile(&self) -> bool {
        self.mobile
    }
}

const fn figures(memory: Option<u64>, throughput: Option<u64>, mobile: bool) -> Figures {
    Figures {
        memory: Cell::new(memory),
        throughput: Cell::new(throughput),
        mobile,
    }
}

const AMPLE: u64 = 1 << 60;

fn measure(probe: &Figures) -> Budgets {
    wait(bounds().measure(probe, &MemoryTelemetry::default()))
}

fn chosen(probe: &Figures) -> Selection {
    select(&costs(&bounds()), measure(probe), FULL).unwrap()
}

#[test]
fn parameters_respond() {
    let bounds = bounds();
    let mut memory: Vec<Parameters> = Vec::new();
    let mut compute: Vec<Parameters> = Vec::new();
    for shift in (20..45).rev() {
        let selected = select(
            &costs(&bounds),
            measure(&figures(Some(1 << shift), Some(AMPLE), false)),
            FULL,
        );
        if let Some(selected) = selected {
            memory.push(bounds.parameters(selected.memory_tier, selected.quality_tier));
        }
        let selected = chosen(&figures(Some(AMPLE), Some(1 << shift), false));
        compute.push(bounds.parameters(selected.memory_tier, selected.quality_tier));
    }
    let levels = |values: Vec<u64>| values.into_iter().collect::<BTreeSet<_>>().len();
    let by = |all: &[Parameters], read: fn(&Parameters) -> u64| {
        let values: Vec<_> = all.iter().map(read).collect();
        assert!(values.is_sorted_by(|high, low| high >= low), "{values:?}");
        levels(values)
    };
    assert!(by(&memory, |set| set.tile_bytes) > 3);
    assert!(by(&memory, |set| set.precision as u64) > 3);
    assert!(by(&memory, |set| u64::from(set.weight_tier)) > 3);
    assert!(by(&compute, |set| u64::from(set.grid_resolution)) > 3);
    assert!(by(&compute, |set| u64::from(set.sampling_steps)) > 3);

    // The capabilities are an enumeration that no budget reaches: a job with the least of both offers the same as one with the most.
    let offered = |budgets: Budgets| {
        let selected = select(&costs(&bounds), budgets, FULL).unwrap();
        let _ = configuration(selected, Some("gpu"));
        Capability::ALL.to_vec()
    };
    let least = costs(&bounds).of((MemoryTier::Minimum, QualityTier::Minimum));
    let scarce = Budgets {
        memory: least.peak,
        work: least.work,
    };
    let ample = Budgets {
        memory: AMPLE,
        work: AMPLE,
    };
    assert_eq!(offered(scarce), offered(ample));

    // The memory budget is a share of the figure, and the compute budget the work of one stage's time.
    let limits = limits();
    let number = |key, unit| limits.scalar(key, unit).unwrap();
    let share = number("memory_share_max", "ratio");
    let seconds = number("stage_time_target", "seconds");
    let measured = measure(&figures(Some(1 << 32), Some(1 << 30), false));
    assert_eq!(measured.memory, (f64::from(2u32).powi(32) * share) as u64);
    assert_eq!(measured.work, (f64::from(2u32).powi(30) * seconds) as u64);
    let changed = Bounds {
        memory_share: share / 2.0,
        stage_seconds: seconds * 2.0,
        ..bounds
    };
    let halved = changed.budgets(Some(1 << 32), Some(1 << 30), false);
    assert_eq!(halved.memory * 2, measured.memory);
    assert_eq!(halved.work, measured.work * 2);

    // Missing telemetry of one kind or both.
    let cap = number("inflight_cap", "bytes") as u64;
    let desktop = number("desktop_memory_bound", "bytes") as u64;
    let work = number("work_budget_default", "multiply-accumulates") as u64;
    assert_eq!(measure(&figures(None, Some(1), true)).memory, cap);
    assert_eq!(measure(&figures(None, Some(1), false)).memory, desktop);
    assert_eq!(measure(&figures(Some(8), None, true)).work, work);
    assert_eq!(
        measure(&figures(Some(8), None, true)).memory,
        (8.0 * share) as u64
    );
    let neither = Budgets {
        memory: desktop,
        work,
    };
    assert_eq!(measure(&figures(None, None, false)), neither);
}

#[test]
fn ladders_independent() {
    let costs = costs(&bounds());
    let mut lowered = [BTreeSet::new(), BTreeSet::new()];
    for tier in MemoryTier::ALL {
        let budget = costs.of((*tier, QualityTier::Full)).peak;
        let selected = select(
            &costs,
            Budgets {
                memory: budget,
                work: AMPLE,
            },
            FULL,
        )
        .unwrap();
        assert_eq!(selected.quality_tier, QualityTier::Full);
        assert_eq!(selected.memory_tier, *tier);
        lowered[0].insert(tier.name());
    }
    for tier in QualityTier::ALL {
        let budget = costs.of((MemoryTier::Full, *tier)).work;
        let selected = select(
            &costs,
            Budgets {
                memory: AMPLE,
                work: budget,
            },
            FULL,
        )
        .unwrap();
        assert_eq!(selected.memory_tier, MemoryTier::Full);
        assert_eq!(selected.quality_tier, *tier);
        lowered[1].insert(tier.name());
    }
    assert!(lowered.iter().all(|levels| levels.len() == 4));
}

#[test]
fn zero_reading() {
    let bounds = bounds();
    let telemetry = MemoryTelemetry::default();
    let probe = figures(Some(0), None, true);
    assert_eq!(
        wait(bounds.measure(&probe, &telemetry)).memory,
        bounds.inflight_cap
    );
    probe.memory.set(Some(1 << 30));
    assert!(wait(bounds.measure(&probe, &telemetry)).memory > 0);
    probe.memory.set(Some(0));
    let budgets = wait(bounds.measure(&probe, &telemetry));
    assert_eq!(budgets.memory, 0);
    assert_eq!(select(&costs(&bounds), budgets, FULL), None);
}

struct Listed {
    id: &'static str,
    rank: BackendRank,
    kernels: &'static [&'static str],
}

impl Component for Listed {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id.to_owned(),
            contract: contract_version(ComponentKind::ComputeBackend),
        }
    }
}

impl ComputeBackend for Listed {
    fn kernels(&self) -> Vec<String> {
        self.kernels.iter().map(|name| (*name).to_owned()).collect()
    }

    fn device(&self) -> DeviceReport {
        DeviceReport {
            rank: self.rank,
            device: self.id.to_owned(),
            version: None,
            software: false,
        }
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, _: &KernelCall<'_>) -> u64 {
        0
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        let error = BackendError::UnknownKernel(call.kernel.to_owned());
        Box::pin(std::future::ready(Err(error)))
    }
}

/// One backend of each rank, each with one kernel fewer than the one after it.
const BACKENDS: [(&str, BackendRank, &[&str]); 5] = [
    ("neural", BackendRank::Neural, &["a"]),
    ("cuda", BackendRank::VendorGpu, &["a", "b"]),
    ("vulkan", BackendRank::NativeGpu, &["a", "b", "c"]),
    ("wgpu", BackendRank::PortableGpu, &["a", "b", "c", "d"]),
    ("cpu", BackendRank::Cpu, &["a", "b", "c", "d", "e"]),
];

fn dispatcher(failed: &[&str]) -> Dispatcher {
    let dispatcher = Dispatcher::default();
    // In the wrong order, so that only the ranks can put it right.
    for (id, rank, kernels) in BACKENDS.into_iter().rev() {
        if failed.contains(&id) {
            let error = BackendError::Unavailable("no driver".to_owned());
            dispatcher.unavailable(id, error);
        } else {
            let backend = Listed { id, rank, kernels };
            dispatcher.add(Rc::new(backend), &Permission::All);
        }
    }
    dispatcher
}

fn route(dispatcher: &Dispatcher, kernel: &str) -> Option<String> {
    dispatcher.route(kernel).map(|backend| backend.info().id)
}

#[test]
fn dispatch_order() {
    let all = dispatcher(&[]);
    for (kernel, id) in [
        ("a", "neural"),
        ("b", "cuda"),
        ("c", "vulkan"),
        ("d", "wgpu"),
        ("e", "cpu"),
    ] {
        assert_eq!(route(&all, kernel).as_deref(), Some(id));
    }
    assert_eq!(route(&all, "f"), None);
    for (index, (id, ..)) in BACKENDS.iter().enumerate().take(4) {
        let failed: Vec<_> = BACKENDS[..=index].iter().map(|(id, ..)| *id).collect();
        let left = dispatcher(&failed);
        assert_eq!(route(&left, "a").as_deref(), Some(BACKENDS[index + 1].0));
        assert_eq!(left.failures().len(), index + 1, "{id} is not named");
    }
    let some = Dispatcher::default();
    let (id, rank, kernels) = BACKENDS[1];
    let only = Permission::Only(BTreeSet::from(["b".to_owned()]));
    some.add(Rc::new(Listed { id, rank, kernels }), &only);
    assert_eq!(route(&some, "a"), None);
    assert_eq!(route(&some, "b").as_deref(), Some("cuda"));
}

#[test]
fn fallback_lowest_tier() {
    let conditions = [
        BackendError::Unavailable(String::new()),
        BackendError::UnknownKernel(String::new()),
        BackendError::Pipeline(String::new()),
        BackendError::Validation(String::new()),
        BackendError::LimitTooLow {
            needed: 2,
            granted: 1,
        },
    ];
    assert!(conditions.iter().all(is_unusable));
    for other in [
        BackendError::ContextLost,
        BackendError::AllocationFailed(1),
        BackendError::Opaque(String::new()),
    ] {
        assert!(!is_unusable(&other), "{other} has a rule of its own");
    }
    let lowest = (MemoryTier::Minimum, QualityTier::Minimum);
    for memory_tier in MemoryTier::ALL {
        for quality_tier in QualityTier::ALL {
            let selected = Selection {
                memory_tier: *memory_tier,
                quality_tier: *quality_tier,
                estimate: Estimate { peak: 1, work: 1 },
                in_time: true,
            };
            let kept = configuration(selected, Some("gpu"));
            assert_eq!(
                (kept.memory_tier, kept.quality_tier),
                (*memory_tier, *quality_tier)
            );
            let without = configuration(selected, None);
            assert_eq!((without.memory_tier, without.quality_tier), lowest);
            assert_eq!(without.backend, recovery::CPU);
        }
    }

    // A context loss that is not recovered: the stage goes on from the marker's configuration.
    let world = World::new();
    let order = Order::new().told(StageKind::Reconstruction, "submit-hang@gpu");
    let (host, orchestrator) = wait(world.start(Vec::new())).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(order.submit(&orchestrator, &owned)).unwrap();
    let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    assert_eq!(state, JobState::Completed);
    let runs = host.runs();
    assert!(runs.contains(&"geometry-reconstruction balanced balanced gpu".to_owned()));
    assert!(runs.contains(&"geometry-reconstruction minimum minimum cpu".to_owned()));
}

/// Pairs of budgets around every estimate of the stage, and well beyond them on both sides.
fn budgets(costs: &Costs) -> Vec<u64> {
    let mut all = vec![0, 1, AMPLE];
    for memory in MemoryTier::ALL {
        for quality in QualityTier::ALL {
            let Estimate { peak, work } = costs.of((*memory, *quality));
            all.extend([peak - 1, peak, peak + 1, work - 1, work, work + 1]);
        }
    }
    all.sort_unstable();
    all.dedup();
    all
}

/// Stages whose peak and work follow the two tiers in different measure, so that either budget may need both ladders.
fn stages() -> Vec<Costs> {
    let mut stages = vec![costs(&bounds())];
    for (own, other) in [(100, 1), (10, 10), (3, 40)] {
        let estimate = |memory: MemoryTier, quality: QualityTier| {
            let (memory, quality) = (memory as u64 + 1, quality as u64 + 1);
            Estimate {
                peak: 1000 * (own * memory + other * quality),
                work: 1000 * (other * memory + own * quality),
            }
        };
        stages.push(Costs::new(estimate).unwrap());
    }
    stages
}

fn allowed(costs: &Costs, memory: u64) -> Vec<Estimate> {
    let tiers = MemoryTier::ALL
        .iter()
        .flat_map(|memory| QualityTier::ALL.iter().map(|quality| (*memory, *quality)));
    let all = tiers.map(|tiers| costs.of(tiers));
    all.filter(|estimate| estimate.peak <= memory).collect()
}

#[test]
fn peak_within_budget() {
    for costs in stages() {
        for memory in budgets(&costs) {
            for work in budgets(&costs) {
                match select(&costs, Budgets { memory, work }, FULL) {
                    Some(selected) => assert!(selected.estimate.peak <= memory),
                    None => assert!(allowed(&costs, memory).is_empty()),
                }
            }
        }
    }

    // Nothing fits: row 9 takes the ladder down to the clean halt.
    let world = World::new();
    world.budget.set(peak(MemoryTier::Minimum) - 1);
    let (host, orchestrator) = wait(world.start(Vec::new())).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(Order::new().submit(&orchestrator, &owned)).unwrap();
    let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    assert_eq!(state, JobState::Halted);
    assert!(host.runs().is_empty());
}

#[test]
fn work_within_budget() {
    let mut late = 0;
    for costs in stages() {
        for memory in budgets(&costs) {
            for work in budgets(&costs) {
                let Some(selected) = select(&costs, Budgets { memory, work }, FULL) else {
                    continue;
                };
                let allowed = allowed(&costs, memory);
                let least = allowed.iter().map(|estimate| estimate.work).min().unwrap();
                assert_eq!(selected.in_time, selected.estimate.work <= work);
                if least <= work {
                    assert!(selected.in_time);
                } else {
                    assert_eq!(selected.estimate.work, least);
                    late += 1;
                }
            }
        }
    }
    assert!(late > 0);
}

#[test]
fn tightening_is_monotone() {
    for costs in stages() {
        let budgets = budgets(&costs);
        for fixed in &budgets {
            for pair in budgets.windows(2) {
                let by_memory = |memory| {
                    let work = *fixed;
                    let selected = select(&costs, Budgets { memory, work }, FULL);
                    selected.map_or(0, |selected| selected.estimate.peak)
                };
                assert!(by_memory(pair[0]) <= by_memory(pair[1]));
                let by_work = |work| {
                    let memory = *fixed;
                    let selected = select(&costs, Budgets { memory, work }, FULL);
                    selected.map_or(0, |selected| selected.estimate.work)
                };
                assert!(by_work(pair[0]) <= by_work(pair[1]));
            }
        }
    }
    let falling = Costs::new(|memory, _| Estimate {
        peak: 10 - memory as u64,
        work: 1,
    });
    assert!(falling.is_err(), "no selection could be monotone");
}

#[derive(Default)]
struct Notes {
    texts: RefCell<BTreeMap<String, String>>,
    full: Cell<bool>,
}

impl Journal for Notes {
    fn load<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Option<String>> {
        Box::pin(std::future::ready(self.texts.borrow().get(name).cloned()))
    }

    fn store<'a>(&'a self, name: &'a str, text: &'a str) -> LocalFuture<'a, Result<(), String>> {
        if self.full.get() {
            return Box::pin(std::future::ready(Err("the disk is full".to_owned())));
        }
        self.texts
            .borrow_mut()
            .insert(name.to_owned(), text.to_owned());
        Box::pin(std::future::ready(Ok(())))
    }
}

struct Scale {
    result: Result<Measured, String>,
    runs: Cell<u32>,
    dies: bool,
}

impl Measurer for Scale {
    fn measure<'a>(&'a self, _: &'a Subject) -> LocalFuture<'a, Result<Measured, String>> {
        self.runs.set(self.runs.get() + 1);
        if self.dies {
            return Box::pin(std::future::pending());
        }
        Box::pin(std::future::ready(self.result.clone()))
    }
}

fn measured(ratio: f64) -> Measured {
    let comparison = Comparison::new;
    Measured {
        ratio: Some(ratio),
        kernels: BTreeMap::from([
            ("good".to_owned(), comparison(0.5, Some(0.5))),
            ("far-from-cpu".to_owned(), comparison(1.5, Some(0.5))),
            ("far-from-portable".to_owned(), comparison(0.5, Some(1.5))),
            ("no-number".to_owned(), comparison(f64::NAN, None)),
        ]),
        quantised: BTreeMap::new(),
    }
}

fn scale(ratio: f64) -> Scale {
    Scale {
        result: Ok(measured(ratio)),
        runs: Cell::new(0),
        dies: false,
    }
}

fn key() -> HostKey {
    HostKey {
        build: "1".to_owned(),
        operating_system: "os 1".to_owned(),
        device: "device".to_owned(),
        version: Some("driver 1".to_owned()),
    }
}

#[test]
fn override_gate() {
    let limits = limits();
    let bar = |key| limits.scalar(key, "number").unwrap();
    let (slowest, least) = (bar("override_ratio_max"), bar("multicore_ratio_min"));
    let good = Verdict::On(Permission::Only(BTreeSet::from(["good".to_owned()])));
    let subjects = [
        (Subject::Native("metal".to_owned()), slowest, slowest * 1.01),
        (
            Subject::Native("core-ml".to_owned()),
            slowest * 0.5,
            slowest * 2.0,
        ),
        (Subject::Multicore, least, least * 0.99),
    ];
    for (subject, met, missed) in subjects {
        let notes = Notes::default();
        let gate = Gate::new(&notes, &limits).unwrap();
        let off = |verdict: Verdict| matches!(verdict, Verdict::Off(_));

        // Nothing is stored.
        assert!(off(wait(gate.judge(&subject, &key()))));
        assert!(wait(gate.is_due(&subject, &key())));

        // It meets its bar, and only compared kernels within tolerance are on. It is not measured twice.
        let quick = scale(met);
        assert_eq!(wait(gate.admit(&subject, &key(), &quick)), good);
        assert_eq!(wait(gate.admit(&subject, &key(), &quick)), good);
        assert_eq!(quick.runs.get(), 1);

        // Every change makes a new measurement due.
        let changes: [fn(&mut HostKey); 4] = [
            |key| key.build = "2".to_owned(),
            |key| key.operating_system = "os 2".to_owned(),
            |key| key.device = "other".to_owned(),
            |key| key.version = Some("driver 2".to_owned()),
        ];
        for change in changes {
            let mut other = key();
            change(&mut other);
            assert!(off(wait(gate.judge(&subject, &other))), "{other:?}");
            let again = scale(met);
            assert_eq!(wait(gate.admit(&subject, &other, &again)), good);
            assert_eq!(again.runs.get(), 1);
            assert_eq!(wait(gate.admit(&subject, &key(), &scale(met))), good);
        }

        // A provider without a version is never measured.
        let nameless = HostKey {
            version: None,
            ..key()
        };
        let never = scale(met);
        assert!(off(wait(gate.admit(&subject, &nameless, &never))));
        assert_eq!(never.runs.get(), 0);

        // The wrong side of the bar.
        let notes = Notes::default();
        let gate = Gate::new(&notes, &limits).unwrap();
        assert!(off(wait(gate.admit(&subject, &key(), &scale(missed)))));

        // No ratio, and no comparison.
        for (ratio, kernels) in [(None, true), (Some(met), false)] {
            let notes = Notes::default();
            let gate = Gate::new(&notes, &limits).unwrap();
            let mut result = measured(met);
            result.ratio = ratio;
            if !kernels {
                result.kernels.clear();
            }
            let partial = Scale {
                result: Ok(result),
                ..scale(met)
            };
            let verdict = wait(gate.admit(&subject, &key(), &partial));
            let nothing = Verdict::On(Permission::Only(BTreeSet::new()));
            assert!(off(verdict.clone()) || verdict == nothing, "{verdict:?}");
        }

        // One that ends with an error, and one that kills its host, are not repeated.
        for dies in [false, true] {
            let notes = Notes::default();
            let gate = Gate::new(&notes, &limits).unwrap();
            let failing = Scale {
                result: Err("the measurement hangs".to_owned()),
                runs: Cell::new(0),
                dies,
            };
            if dies {
                let host = key();
                let mut work = Box::pin(gate.admit(&subject, &host, &failing));
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                assert!(work.as_mut().poll(&mut context).is_pending());
            } else {
                assert!(off(wait(gate.admit(&subject, &key(), &failing))));
            }
            let later = scale(met);
            assert!(off(wait(gate.admit(&subject, &key(), &later))));
            assert_eq!(later.runs.get(), 0);
        }

        // A measurement whose beginning cannot be noted does not run.
        let notes = Notes::default();
        notes.full.set(true);
        let gate = Gate::new(&notes, &limits).unwrap();
        let blocked = scale(met);
        assert!(off(wait(gate.admit(&subject, &key(), &blocked))));
        assert_eq!(blocked.runs.get(), 0);
    }

    // The bar itself is a threshold.
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../configs/limits.json"
    ));
    let mut changed: serde_json::Value = serde_json::from_str(&text.unwrap()).unwrap();
    changed["override_ratio_max"]["value"] = (slowest / 4.0).into();
    let changed = Limits::parse(&changed.to_string()).unwrap();
    let notes = Notes::default();
    let gate = Gate::new(&notes, &changed).unwrap();
    let subject = Subject::Native("metal".to_owned());
    let verdict = wait(gate.admit(&subject, &key(), &scale(slowest / 2.0)));
    assert!(matches!(verdict, Verdict::Off(_)));

    // The portable backend has no speed bar, and only its compared kernels are on.
    let notes = Notes::default();
    let gate = Gate::new(&notes, &limits).unwrap();
    let portable = Subject::Portable("wgpu".to_owned());
    let mut result = measured(1.0);
    result.ratio = None;
    let compared = Scale {
        result: Ok(result),
        ..scale(1.0)
    };
    assert_eq!(wait(gate.admit(&portable, &key(), &compared)), good);
}

#[test]
fn recovered_tier_caps() {
    let costs = costs(&bounds());
    let ample = Budgets {
        memory: AMPLE,
        work: AMPLE,
    };
    for tier in MemoryTier::ALL {
        let ceiling = (*tier, QualityTier::Full);
        let selected = select(&costs, ample, ceiling).unwrap();
        assert_eq!(selected.memory_tier, *tier);
        if let Some(lower) = tier.step_down() {
            let budget = costs.of((lower, QualityTier::Full)).peak;
            let fallen = Budgets {
                memory: budget,
                ..ample
            };
            let selected = select(&costs, fallen, ceiling).unwrap();
            assert_eq!(selected.memory_tier, lower);
        }
    }

    // An attempt that ran out of memory leaves the lower tier as the job's ceiling.
    let world = World::new();
    let order = Order::new().told(StageKind::Reconstruction, "oom@balanced");
    let (host, orchestrator) = wait(world.start(Vec::new())).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(order.submit(&orchestrator, &owned)).unwrap();
    let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    assert_eq!(state, JobState::Completed);
    let resumed = host.runs();
    assert!(resumed.contains(&"geometry-reconstruction reduced balanced gpu".to_owned()));
    assert!(
        !resumed
            .iter()
            .skip_while(|run| !run.contains("reduced"))
            .any(|run| run.contains("balanced balanced"))
    );
}

#[test]
fn inflight_cap() {
    let bounds = bounds();
    let cap = bounds.allocation_cap(None, true).unwrap();
    assert_eq!(
        cap,
        limits().scalar("inflight_cap", "bytes").unwrap() as u64
    );
    assert_eq!(bounds.allocation_cap(Some(1), true), None);
    assert_eq!(bounds.allocation_cap(None, false), None);

    // The attempt's budget is the cap, and what would pass it is refused before the host is asked.
    let world = World::new();
    world.budget.set(cap);
    let held = peak(MemoryTier::Minimum);
    let request = cap - held + 1;
    let order = Order::new()
        .on(MemoryTier::Minimum, "gpu")
        .told(StageKind::Reconstruction, &format!("allocate:{request}"));
    let (host, orchestrator) = wait(world.start(Vec::new())).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(order.submit(&orchestrator, &owned)).unwrap();
    let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    assert_eq!(state, JobState::Halted);
    assert!(
        host.lines(&format!("allocate {} {request}", MemoryKind::Heap))
            .is_empty()
    );
    let fits = Order::new().on(MemoryTier::Minimum, "gpu").told(
        StageKind::Reconstruction,
        &format!("allocate:{}", request - 1),
    );
    let world = World::new();
    world.budget.set(cap);
    let (host, orchestrator) = wait(world.start(Vec::new())).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(fits.submit(&orchestrator, &owned)).unwrap();
    let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    assert_eq!(state, JobState::Completed);
}
