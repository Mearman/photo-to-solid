//! Divides tasks among workers, of which each one that runs out takes half of what another has left.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// How the tasks are first dealt out and who is robbed. The results never depend on it (`A-071`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StealOrder {
    /// Every worker starts with an equal share and robs its next neighbour first.
    Even,
    /// The first worker starts with every task, and the others rob in an order that the number shifts.
    Forced(usize),
}

/// The tasks that each worker has left, as a start in the upper and an end in the lower half.
struct Shares(Vec<AtomicU64>);

const fn pack(start: u32, end: u32) -> u64 {
    (start as u64) << 32 | end as u64
}

const fn unpack(share: u64) -> (u32, u32) {
    ((share >> 32) as u32, share as u32)
}

impl Shares {
    fn new(tasks: u32, workers: u32, order: StealOrder) -> Self {
        let share = |worker: u32| match order {
            StealOrder::Even => {
                let bound = |worker: u32| {
                    (u64::from(tasks) * u64::from(worker) / u64::from(workers)) as u32
                };
                pack(bound(worker), bound(worker + 1))
            }
            StealOrder::Forced(_) if worker == 0 => pack(0, tasks),
            StealOrder::Forced(_) => pack(0, 0),
        };
        Self(
            (0..workers)
                .map(|worker| AtomicU64::new(share(worker)))
                .collect(),
        )
    }

    /// Takes the next task of a worker's own share.
    fn next(&self, worker: usize) -> Option<u32> {
        let taken = self.0[worker].try_update(Ordering::AcqRel, Ordering::Acquire, |share| {
            let (start, end) = unpack(share);
            (start < end).then(|| pack(start + 1, end))
        });
        taken.ok().map(|share| unpack(share).0)
    }

    /// Takes the rear half of a victim's share.
    fn rob(&self, victim: usize) -> Option<(u32, u32)> {
        let middle = |start: u32, end: u32| start + (end - start) / 2;
        let taken = self.0[victim].try_update(Ordering::AcqRel, Ordering::Acquire, |share| {
            let (start, end) = unpack(share);
            (start < end).then(|| pack(start, middle(start, end)))
        });
        taken.ok().map(|share| {
            let (start, end) = unpack(share);
            (middle(start, end), end)
        })
    }
}

/// Runs `work` once for each of `tasks` on `workers` threads, the caller's own included, and returns how often one robbed another.
pub fn run(tasks: u32, workers: u32, order: StealOrder, work: &(dyn Fn(u32) + Sync)) -> usize {
    let workers = workers.clamp(1, tasks.max(1));
    if workers == 1 {
        (0..tasks).for_each(work);
        return 0;
    }
    let shares = Shares::new(tasks, workers, order);
    let steals = AtomicUsize::new(0);
    let count = workers as usize;
    let serve = |worker: usize| {
        loop {
            while let Some(task) = shares.next(worker) {
                work(task);
            }
            let shift = match order {
                StealOrder::Even => 0,
                StealOrder::Forced(shift) => shift,
            };
            let mut victims = (0..count).map(|step| (worker + 1 + shift + step) % count);
            let robbed = victims.find_map(|victim| {
                let other = victim != worker;
                other.then(|| shares.rob(victim)).flatten()
            });
            let Some((start, end)) = robbed else {
                return;
            };
            steals.fetch_add(1, Ordering::Relaxed);
            // The worker's own share is empty, and nobody but its owner fills an empty share.
            shares.0[worker].store(pack(start, end), Ordering::Release);
        }
    };
    std::thread::scope(|scope| {
        for worker in 1..count {
            let serve = &serve;
            scope.spawn(move || serve(worker));
        }
        serve(0);
    });
    steals.into_inner()
}
