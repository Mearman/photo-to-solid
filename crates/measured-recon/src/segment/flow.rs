//! The cheapest cut of a grid of pixels between a source and a sink, by the push-relabel method of Goldberg and Tarjan.

use std::collections::VecDeque;

use crate::work::{ReconError, Work, filled, finish_unit};

/// The steps to the eight neighbours of a pixel. The opposite of each is seven less its number.
pub const STEPS: [[i32; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [-1, 0],
    [1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// The pixels that are worked on between two reports of progress.
const RUN: usize = 1 << 16;

/// A grid of pixels, each tied to its neighbours, to the source, and to the sink. All capacities are whole numbers, so the cut does not depend on rounding.
#[derive(Clone, Debug)]
pub struct Grid {
    width: usize,
    height: usize,
    /// What can still flow from each pixel to each neighbour.
    rest: Vec<[i64; 8]>,
    /// What can still flow to the sink.
    sink: Vec<i64>,
    /// What has arrived and not left. It starts with all that the source can send.
    excess: Vec<i64>,
}

impl Grid {
    /// A grid without ties.
    ///
    /// # Errors
    /// Returns the host's refusal of memory.
    pub fn new(width: usize, height: usize) -> Result<Self, ReconError> {
        let count = width * height;
        Ok(Self {
            width,
            height,
            rest: filled(count, [0; 8])?,
            sink: filled(count, 0)?,
            excess: filled(count, 0)?,
        })
    }

    /// The neighbour of a pixel in one direction.
    #[must_use]
    pub fn neighbour(&self, at: usize, direction: usize) -> Option<usize> {
        let [dx, dy] = STEPS[direction];
        let (x, y) = ((at % self.width) as i32 + dx, (at / self.width) as i32 + dy);
        let inside = x >= 0 && y >= 0 && x < self.width as i32 && y < self.height as i32;
        inside.then(|| y as usize * self.width + x as usize)
    }

    /// Ties a pixel to both ends: what the cut costs if it falls to the sink's side, and if it falls to the source's.
    pub fn tie(&mut self, at: usize, to_source: i64, to_sink: i64) {
        // Only the difference decides, so the smaller one is left out.
        let shared = to_source.min(to_sink);
        self.excess[at] = to_source - shared;
        self.sink[at] = to_sink - shared;
    }

    /// What it costs to part a pixel from its neighbour.
    pub fn join(&mut self, at: usize, direction: usize, cost: i64) {
        self.rest[at][direction] = cost;
    }

    /// The steps that each pixel is from the sink along ties that are not used up. `count` marks one that cannot reach it.
    fn levels(&self, levels: &mut [u32]) {
        let count = levels.len() as u32;
        levels.fill(count);
        let mut queue: VecDeque<usize> = VecDeque::new();
        for at in (0..levels.len()).filter(|at| self.sink[*at] > 0) {
            levels[at] = 1;
            queue.push_back(at);
        }
        while let Some(at) = queue.pop_front() {
            for direction in 0..8 {
                let Some(other) = self.neighbour(at, direction) else {
                    continue;
                };
                if levels[other] == count && self.rest[other][7 - direction] > 0 {
                    levels[other] = levels[at] + 1;
                    queue.push_back(other);
                }
            }
        }
    }

    /// Cuts the grid and tells for each pixel whether it falls to the source's side. Where several cuts cost the same, the source's side is the largest. Each run of 65,536 pixels is one work unit.
    ///
    /// # Errors
    /// Returns a refusal of memory, or that the work was stopped.
    pub fn cut(mut self, work: &dyn Work) -> Result<Vec<bool>, ReconError> {
        let count = self.excess.len();
        let mut levels = filled(count, 0u32)?;
        self.levels(&mut levels);
        let far = count as u32;
        let mut queued = filled(count, false)?;
        let mut queue: VecDeque<usize> = VecDeque::new();
        for at in 0..count {
            if self.excess[at] > 0 && levels[at] < far {
                queued[at] = true;
                queue.push_back(at);
            }
        }
        let (mut done, mut raised) = (0, 0);
        while let Some(at) = queue.pop_front() {
            queued[at] = false;
            while self.excess[at] > 0 && levels[at] < far {
                if levels[at] == 1 && self.sink[at] > 0 {
                    let moved = self.excess[at].min(self.sink[at]);
                    self.excess[at] -= moved;
                    self.sink[at] -= moved;
                    continue;
                }
                let mut lowest = if self.sink[at] > 0 { 0 } else { far };
                for direction in 0..8 {
                    if self.rest[at][direction] <= 0 || self.excess[at] <= 0 {
                        continue;
                    }
                    let Some(other) = self.neighbour(at, direction) else {
                        continue;
                    };
                    if levels[other] + 1 == levels[at] {
                        let moved = self.excess[at].min(self.rest[at][direction]);
                        self.rest[at][direction] -= moved;
                        self.rest[other][7 - direction] += moved;
                        self.excess[at] -= moved;
                        self.excess[other] += moved;
                        if !queued[other] {
                            queued[other] = true;
                            queue.push_back(other);
                        }
                    }
                    if self.rest[at][direction] > 0 {
                        lowest = lowest.min(levels[other]);
                    }
                }
                if self.excess[at] > 0 {
                    levels[at] = (lowest + 1)
                        .max(levels[at] + u32::from(lowest + 1 == levels[at]))
                        .min(far);
                    raised += 1;
                }
            }
            done += 1;
            if done % RUN == 0 {
                finish_unit(work)?;
            }
            // Levels grow stale as ties are used up. Fresh ones cost one pass over the grid.
            if raised >= count {
                raised = 0;
                self.levels(&mut levels);
                queue.retain(|at| {
                    queued[*at] = levels[*at] < far;
                    queued[*at]
                });
            }
        }
        finish_unit(work)?;
        // What still reaches the sink is on its side.
        self.levels(&mut levels);
        Ok(levels.into_iter().map(|level| level == far).collect())
    }
}
