//! Divides tasks among workers, of which each one that runs out takes half of what another has left.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// How the tasks are first dealt out and who is robbed. The results never depend on it (`A-071`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StealOrder {
    /// Every worker starts with an equal share and robs its next neighbour first.
    Even,
    /// The first worker starts with every task, and the others rob in an order that the number shifts.
    Forced(u32),
}

impl StealOrder {
    /// The tasks that `worker` starts with, from the first up to but not including the second number.
    #[must_use]
    pub fn first_share(self, tasks: u32, workers: u32, worker: u32) -> (u32, u32) {
        match self {
            Self::Even => {
                let bound = |worker: u32| {
                    (u64::from(tasks) * u64::from(worker) / u64::from(workers)) as u32
                };
                (bound(worker), bound(worker + 1))
            }
            Self::Forced(_) if worker == 0 => (0, tasks),
            Self::Forced(_) => (0, 0),
        }
    }
}

/// The tasks that each worker has left, in memory that all of them share.
pub trait Shares {
    /// The number of workers.
    fn workers(&self) -> u32;

    /// Replaces the share of a worker by what `change` makes of it in one step that no other worker sees half of, and returns the share as it was. If `change` gives nothing, nothing happens.
    fn change(
        &self,
        worker: u32,
        change: &dyn Fn(u32, u32) -> Option<(u32, u32)>,
    ) -> Option<(u32, u32)>;
}

const fn middle(start: u32, end: u32) -> u32 {
    start + (end - start) / 2
}

/// Runs tasks as `worker` until no worker has one left, and returns how often it robbed another.
pub fn serve(shares: &dyn Shares, worker: u32, order: StealOrder, work: &dyn Fn(u32)) -> u32 {
    let next = |start, end| (start < end).then(|| (start + 1, end));
    let rob = |start, end| (start < end).then(|| (start, middle(start, end)));
    let count = shares.workers();
    let shift = match order {
        StealOrder::Even => 0,
        StealOrder::Forced(shift) => shift,
    };
    let mut steals = 0;
    loop {
        while let Some((task, _)) = shares.change(worker, &next) {
            work(task);
        }
        let mut victims = (0..count).map(|step| (worker + 1 + shift + step) % count);
        let robbed = victims.find_map(|victim| {
            let other = victim != worker;
            other.then(|| shares.change(victim, &rob)).flatten()
        });
        let Some((start, end)) = robbed else {
            return steals;
        };
        steals += 1;
        // The worker's own share is empty, and nobody but its owner fills an empty share.
        shares.change(worker, &|_, _| Some((middle(start, end), end)));
    }
}

/// Shares in the memory of one process, with the start in the upper and the end in the lower half of a number.
struct Threads(Vec<AtomicU64>);

const fn pack((start, end): (u32, u32)) -> u64 {
    (start as u64) << 32 | end as u64
}

const fn unpack(share: u64) -> (u32, u32) {
    ((share >> 32) as u32, share as u32)
}

impl Shares for Threads {
    fn workers(&self) -> u32 {
        self.0.len() as u32
    }

    fn change(
        &self,
        worker: u32,
        change: &dyn Fn(u32, u32) -> Option<(u32, u32)>,
    ) -> Option<(u32, u32)> {
        let share = &self.0[worker as usize];
        let changed = share.try_update(Ordering::AcqRel, Ordering::Acquire, |share| {
            let (start, end) = unpack(share);
            change(start, end).map(pack)
        });
        changed.ok().map(unpack)
    }
}

/// Runs `work` once for each of `tasks` on `workers` threads, the caller's own included, and returns how often one robbed another.
pub fn run(tasks: u32, workers: u32, order: StealOrder, work: &(dyn Fn(u32) + Sync)) -> usize {
    let workers = workers.clamp(1, tasks.max(1));
    if workers == 1 {
        (0..tasks).for_each(work);
        return 0;
    }
    let first = |worker| AtomicU64::new(pack(order.first_share(tasks, workers, worker)));
    let shares = Threads((0..workers).map(first).collect());
    let steals = AtomicUsize::new(0);
    let part = |worker: u32| {
        let own = serve(&shares, worker, order, &|task| work(task));
        steals.fetch_add(own as usize, Ordering::Relaxed);
    };
    std::thread::scope(|scope| {
        for worker in 1..workers {
            let part = &part;
            scope.spawn(move || part(worker));
        }
        part(0);
    });
    steals.into_inner()
}
