//! Which samples of a field a network has to compute, where only its surface matters.
//!
//! The field is computed at every second sample along each axis first, and then in every cell between those through which the surface passes, from neighbour to neighbour. A part of the surface is missed only where it encloses none of the first samples and touches no other part, so it is less than two samples thick.

use std::ops::Range;

/// The distance of the first samples along an axis.
const STRIDE: usize = 2;

/// The samples of a cubic grid, the first axis innermost, and what is known of them.
pub(crate) struct Survey {
    /// The samples along an axis.
    steps: usize,
    /// The cells along an axis.
    cells: usize,
    /// The score at the surface. Those inside are higher.
    level: f32,
    /// The score of each sample, or `None` where it is not known.
    scores: Vec<Option<f32>>,
    /// Whether a cell was opened.
    open: Vec<bool>,
    /// The cells that were opened last.
    front: Vec<[usize; 3]>,
    /// The samples to compute, and which of them were handed out last.
    wanted: Vec<usize>,
    given: Range<usize>,
    began: bool,
}

impl Survey {
    /// The survey of a grid with `steps` samples along each axis, at least two. `border` is the score of every sample on the border of the cube, where it does not come from the network.
    pub(crate) fn new(steps: usize, level: f32, border: Option<f32>) -> Self {
        let cells = (steps - 1).div_ceil(STRIDE);
        let mut own = Self {
            steps,
            cells,
            level,
            scores: vec![None; steps * steps * steps],
            open: vec![false; cells * cells * cells],
            front: Vec::new(),
            wanted: Vec::new(),
            given: 0..0,
            began: false,
        };
        for sample in 0..own.scores.len() {
            let axes = own.axes(sample);
            if axes.iter().any(|at| [0, steps - 1].contains(at)) {
                own.scores[sample] = border;
            }
            let first = |at: &usize| at.is_multiple_of(STRIDE) || *at == steps - 1;
            if own.scores[sample].is_none() && axes.iter().all(first) {
                own.wanted.push(sample);
            }
        }
        own
    }

    /// The survey of a grid of which every sample is computed.
    pub(crate) fn whole(steps: usize) -> Self {
        let mut own = Self::new(steps, 0.0, None);
        own.wanted = (0..own.scores.len()).collect();
        own.began = true;
        own
    }

    /// Where a sample lies along each axis.
    pub(crate) fn axes(&self, sample: usize) -> [usize; 3] {
        let steps = self.steps;
        [
            sample % steps,
            sample / steps % steps,
            sample / (steps * steps),
        ]
    }

    fn sample(&self, [x, y, z]: [usize; 3]) -> usize {
        (z * self.steps + y) * self.steps + x
    }

    /// The first and the last sample of a cell along an axis.
    fn ends(&self, cell: usize) -> [usize; 2] {
        [cell * STRIDE, ((cell + 1) * STRIDE).min(self.steps - 1)]
    }

    /// Whether the known samples of a box, whose ends belong to it, lie on both sides of the surface.
    fn crossed(&self, ends: [[usize; 2]; 3]) -> bool {
        let mut sides = [false; 2];
        for sample in self.within(ends) {
            if let Some(score) = self.scores[sample] {
                sides[usize::from(score > self.level)] = true;
            }
        }
        sides == [true; 2]
    }

    fn within(&self, [x, y, z]: [[usize; 2]; 3]) -> impl Iterator<Item = usize> + '_ {
        (z[0]..=z[1]).flat_map(move |z| {
            (y[0]..=y[1]).flat_map(move |y| (x[0]..=x[1]).map(move |x| self.sample([x, y, z])))
        })
    }

    /// Opens a cell: all its samples will be computed.
    fn enter(&mut self, cell: [usize; 3], next: &mut Vec<[usize; 3]>) {
        let [x, y, z] = cell;
        let place = (z * self.cells + y) * self.cells + x;
        if !std::mem::replace(&mut self.open[place], true) {
            next.push(cell);
        }
    }

    /// Opens the cells through which the surface passes, as far as the known samples tell.
    fn follow(&mut self) {
        let mut next = Vec::new();
        if self.began {
            for cell in std::mem::take(&mut self.front) {
                let ends = cell.map(|at| self.ends(at));
                for axis in 0..3 {
                    for (side, inner) in [(0, cell[axis] > 0), (1, cell[axis] + 1 < self.cells)] {
                        let mut face = ends;
                        face[axis] = [ends[axis][side]; 2];
                        if inner && self.crossed(face) {
                            let mut beside = cell;
                            beside[axis] = cell[axis] + 2 * side - 1;
                            self.enter(beside, &mut next);
                        }
                    }
                }
            }
        } else {
            self.began = true;
            for z in 0..self.cells {
                for y in 0..self.cells {
                    for x in 0..self.cells {
                        if self.crossed([x, y, z].map(|at| self.ends(at))) {
                            self.enter([x, y, z], &mut next);
                        }
                    }
                }
            }
        }
        self.wanted.clear();
        self.given = 0..0;
        for cell in &next {
            let own = self.within(cell.map(|at| self.ends(at)));
            let unknown: Vec<usize> = own.filter(|at| self.scores[*at].is_none()).collect();
            self.wanted.extend(unknown);
        }
        self.wanted.sort_unstable();
        self.wanted.dedup();
        self.front = next;
    }

    /// At most `most` samples to compute next, or none once the surface was followed to its end. Each answer goes to [`Self::learn`] before the next question.
    pub(crate) fn next(&mut self, most: usize) -> &[usize] {
        while self.given.end == self.wanted.len() && (!self.began || !self.front.is_empty()) {
            self.follow();
        }
        let first = self.given.end;
        self.given = first..self.wanted.len().min(first + most);
        &self.wanted[self.given.clone()]
    }

    /// Takes the scores of the samples that were handed out last.
    pub(crate) fn learn(&mut self, scores: &[f32]) {
        for (sample, score) in self.wanted[self.given.clone()].iter().zip(scores) {
            self.scores[*sample] = Some(*score);
        }
    }

    /// The score of every sample. One that was not computed has that of the nearest first sample before it, on whose side of the surface it lies.
    pub(crate) fn finish(&self) -> impl Iterator<Item = f32> + '_ {
        (0..self.scores.len()).filter_map(|sample| {
            let before = self.axes(sample).map(|at| at - at % STRIDE);
            self.scores[sample].or(self.scores[self.sample(before)])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Survey;

    /// The score of a border that nothing reaches.
    const CLOSED: Option<f32> = Some(f32::NEG_INFINITY);

    /// The samples that a survey of a field computes, and its scores.
    fn surveyed(
        steps: usize,
        border: Option<f32>,
        field: impl Fn([f64; 3]) -> f32,
    ) -> (usize, Vec<f32>) {
        let mut survey = Survey::new(steps, 0.0, border);
        let mut computed = 0;
        loop {
            let asked = survey.next(100).to_vec();
            if asked.is_empty() {
                break;
            }
            computed += asked.len();
            let scores: Vec<f32> = asked
                .iter()
                .map(|sample| field(survey.axes(*sample).map(|at| at as f64)))
                .collect();
            survey.learn(&scores);
        }
        (computed, survey.finish().collect())
    }

    /// Whether every pair of neighbouring samples of which one is inside has the scores of the whole field, and every other sample its side.
    fn agrees(
        steps: usize,
        border: Option<f32>,
        scores: &[f32],
        field: impl Fn([f64; 3]) -> f32,
    ) -> bool {
        let whole: Vec<f32> = (0..steps.pow(3))
            .map(|sample| {
                let axes = [
                    sample % steps,
                    sample / steps % steps,
                    sample / (steps * steps),
                ];
                let outer = axes.iter().any(|at| [0, steps - 1].contains(at));
                let own = border.filter(|_| outer);
                own.unwrap_or_else(|| field(axes.map(|at| at as f64)))
            })
            .collect();
        let beside = [1, steps, steps * steps];
        scores.len() == whole.len()
            && (0..whole.len()).all(|at| (scores[at] > 0.0) == (whole[at] > 0.0))
            && beside.iter().all(|step| {
                (0..whole.len() - step).all(|at| {
                    let same = (whole[at] > 0.0) == (whole[at + step] > 0.0);
                    same || (scores[at] == whole[at] && scores[at + step] == whole[at + step])
                })
            })
    }

    #[test]
    fn surface_is_the_same_as_that_of_the_whole_field() {
        // A ball, off the middle, with a pin on it that is thinner than the first samples are apart.
        let field = |[x, y, z]: [f64; 3]| {
            let ball = 9.3 - (x - 14.2).hypot(y - 15.1).hypot(z - 13.7);
            let pin = (0.7 - (x - 15.0).abs().max((y - 17.0).abs()))
                .min(z - 13.0)
                .min(28.4 - z);
            ball.max(pin) as f32
        };
        for (steps, border) in [(32, None), (32, CLOSED), (33, None), (33, CLOSED)] {
            let (computed, scores) = surveyed(steps, border, field);
            assert!(agrees(steps, border, &scores, field), "{steps} samples");
            assert!(
                computed < steps.pow(3) / 2,
                "{computed} samples were computed"
            );
        }
    }

    #[test]
    fn field_that_fills_its_cube_is_closed() {
        let (_, scores) = surveyed(8, CLOSED, |_| 1.0);
        assert!(agrees(8, CLOSED, &scores, |_| 1.0));
    }

    #[test]
    fn whole_survey_asks_for_every_sample_once() {
        let mut survey = Survey::whole(5);
        let mut asked = Vec::new();
        while let [first, rest @ ..] = survey.next(7) {
            let scores = vec![*first as f32; rest.len() + 1];
            asked.push(*first);
            asked.extend_from_slice(rest);
            survey.learn(&scores);
        }
        assert_eq!(asked, (0..125).collect::<Vec<_>>());
        assert_eq!(survey.finish().last(), Some(119.0));
    }

    #[test]
    fn empty_field_costs_only_the_first_samples() {
        let (computed, scores) = surveyed(16, CLOSED, |_| -1.0);
        assert_eq!(computed, 7 * 7 * 7);
        assert!(scores.iter().all(|score| *score < 0.0));
    }
}
