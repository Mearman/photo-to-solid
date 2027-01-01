//! The tokens by which a learned decoder emits a part, and the rule which of them may follow (`A-085`).
//!
//! The table in `grammar.json` is shared with `training/parts.py`, so a decoder is trained on what is decoded here. A part stands in the cube from -1 to 1.

use std::collections::BTreeMap;

use core_contracts::schema::{
    BooleanOperation, Feature, FeatureOperation, ParametricRepresentation, Sketch, SketchCurve,
    SketchLoop,
};
use serde::Deserialize;

/// The text of the table.
pub const TABLE: &str = include_str!("grammar.json");

/// The plane of a sketch.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plane {
    normal: [f64; 3],
    across: [f64; 3],
}

/// What the numbers of one kind stand for: `(number - zero) / step`.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scale {
    zero: f64,
    step: f64,
}

/// What a number means where it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Role {
    /// The place of a sketch along its normal.
    Offset,
    /// The first coordinate of a point.
    U,
    /// The second coordinate of the middle of a circle.
    Centre,
    /// The radius of a circle.
    Radius,
    /// The second coordinate of the start of a loop.
    Start,
    /// That of the end of a line.
    Line,
    /// That of a point on an arc.
    Through,
    /// That of the end of an arc.
    Arc,
    /// That of a point on the arc that ends a loop.
    CloseArc,
    /// The length of an extrusion.
    Depth,
    /// The place of an axis.
    Axis,
    /// The angle of a revolution.
    Angle,
    /// The size of a fillet or chamfer.
    Size,
    /// The first coordinate of a point on an edge.
    X,
    /// The second one.
    Y,
    /// The third one.
    Edge,
}

/// What may come next, and the state that follows.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    #[serde(default)]
    words: BTreeMap<String, String>,
    number: Option<String>,
    role: Option<Role>,
}

/// The table.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grammar {
    words: Vec<String>,
    numbers: usize,
    planes: BTreeMap<String, Plane>,
    scales: BTreeMap<String, Scale>,
    states: BTreeMap<String, State>,
}

/// Why tokens are no part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarError(pub String);

impl std::fmt::Display for GrammarError {
    fn fmt(&self, target: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        target.write_str(&self.0)
    }
}

impl std::error::Error for GrammarError {}

fn wrong(what: impl Into<String>) -> GrammarError {
    GrammarError(what.into())
}

/// The way of a sketch: along which axis its plane stands, and how it is swept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Extrude,
    Revolve,
    Fillet,
    Chamfer,
}

/// The feature that is being told.
#[derive(Clone, Debug)]
struct Open {
    verb: Verb,
    boolean: BooleanOperation,
    plane: Plane,
    offset: f64,
    loops: Vec<SketchLoop>,
    curves: Vec<SketchCurve>,
    through: [f64; 2],
    axis: ([f64; 2], bool),
    at: f64,
    size: f64,
    edges: Vec<[f64; 3]>,
}

/// A part while its tokens arrive.
#[derive(Clone, Debug)]
pub struct Decoding<'a> {
    grammar: &'a Grammar,
    state: &'a str,
    /// The pending first coordinate, and the start of the loop, the last point, and the one before it, as numbers.
    first: Option<usize>,
    start: Option<[usize; 2]>,
    last: Option<[usize; 2]>,
    before: Option<[usize; 2]>,
    pending: [f64; 2],
    open: Open,
    features: Vec<Feature>,
}

impl Grammar {
    /// Reads the table of this crate.
    ///
    /// # Errors
    /// Returns [`GrammarError`] if the table names a state or word that it lacks.
    pub fn read() -> Result<Self, GrammarError> {
        let own: Self = serde_json::from_str(TABLE).map_err(|error| wrong(error.to_string()))?;
        for (name, state) in &own.states {
            let next = state.words.values().chain(&state.number);
            if let Some(lost) = next
                .into_iter()
                .find(|next| !own.states.contains_key(*next))
            {
                return Err(wrong(format!("{name} leads to {lost}, which is no state")));
            }
            if let Some(lost) = state.words.keys().find(|word| own.word(word).is_none()) {
                return Err(wrong(format!("{name} takes {lost}, which is no word")));
            }
            if state.number.is_some() != state.role.is_some() {
                return Err(wrong(format!("a number of {name} has no meaning")));
            }
        }
        for scale in ["place", "depth", "radius", "size", "angle"] {
            own.scale(scale)?;
        }
        Ok(own)
    }

    /// The number of tokens.
    #[must_use]
    pub const fn vocabulary(&self) -> usize {
        self.words.len() + self.numbers
    }

    /// The token of a word.
    #[must_use]
    pub fn word(&self, word: &str) -> Option<usize> {
        self.words.iter().position(|own| own == word)
    }

    fn scale(&self, name: &str) -> Result<Scale, GrammarError> {
        let scale = self.scales.get(name).copied();
        scale.ok_or_else(|| wrong(format!("there is no scale {name}")))
    }

    /// The start of a part.
    #[must_use]
    pub fn begin(&self) -> Decoding<'_> {
        Decoding {
            grammar: self,
            state: "first",
            first: None,
            start: None,
            last: None,
            before: None,
            pending: [0.0; 2],
            open: Open {
                verb: Verb::Extrude,
                boolean: BooleanOperation::Union,
                plane: Plane {
                    normal: [0.0, 0.0, 1.0],
                    across: [1.0, 0.0, 0.0],
                },
                offset: 0.0,
                loops: Vec::new(),
                curves: Vec::new(),
                through: [0.0; 2],
                axis: ([1.0, 0.0], true),
                at: 0.0,
                size: 0.0,
                edges: Vec::new(),
            },
            features: Vec::new(),
        }
    }

    /// The part that whole tokens tell, from `start` to `end`.
    ///
    /// # Errors
    /// Returns [`GrammarError`] for the first token that may not stand where it does.
    pub fn part(&self, tokens: &[usize]) -> Result<ParametricRepresentation, GrammarError> {
        let mut decoding = self.begin();
        for (at, token) in tokens.iter().skip(1).enumerate() {
            if !decoding.allows(*token) {
                return Err(wrong(format!("token {} may not stand there", at + 1)));
            }
            decoding.take(*token)?;
        }
        if !decoding.is_done() {
            return Err(wrong("the part does not end"));
        }
        Ok(decoding.part())
    }
}

impl Decoding<'_> {
    fn rule(&self) -> Option<&State> {
        self.grammar.states.get(self.state)
    }

    /// Whether the part is complete.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.state == "done"
    }

    /// Whether `token` may come next.
    #[must_use]
    pub fn allows(&self, token: usize) -> bool {
        let Some(rule) = self.rule() else {
            return false;
        };
        let count = self.grammar.words.len();
        let Some(number) = token.checked_sub(count) else {
            let word = self.grammar.words[token].as_str();
            // A line of no length closes nothing.
            return rule.words.contains_key(word)
                && (word != "close-line" || self.last != self.start);
        };
        let place = self.first.map(|first| [first, number]);
        let barred = match rule.role {
            Some(Role::Line | Role::Through) => place == self.last,
            Some(Role::Arc) => place == self.last || place == self.before,
            Some(Role::CloseArc) => place == self.last || place == self.start,
            _ => false,
        };
        rule.number.is_some() && number < self.grammar.numbers && !barred
    }

    /// The features that are complete, each with its curves and edges, as `features_max` counts them.
    #[must_use]
    pub fn counted(&self) -> usize {
        let open = self
            .open
            .loops
            .iter()
            .map(SketchLoop::curves)
            .sum::<usize>()
            + self.open.curves.len()
            + self.open.edges.len();
        let done = ParametricRepresentation {
            features: self.features.clone(),
        };
        crate::check::counted(&done) + open
    }

    /// What was told so far, without an unfinished feature.
    #[must_use]
    pub fn part(&self) -> ParametricRepresentation {
        ParametricRepresentation {
            features: self.features.clone(),
        }
    }

    fn value(&self, scale: &str, number: usize) -> Result<f64, GrammarError> {
        let Scale { zero, step } = self.grammar.scale(scale)?;
        Ok((number as f64 - zero) / step)
    }

    /// Goes on by a token that [`Self::allows`] permits.
    ///
    /// # Errors
    /// Returns [`GrammarError`] for one that it does not.
    pub fn take(&mut self, token: usize) -> Result<(), GrammarError> {
        if !self.allows(token) {
            return Err(wrong(format!(
                "token {token} may not follow {}",
                self.state
            )));
        }
        let grammar = self.grammar;
        let rule = grammar.states.get(self.state);
        let rule = rule.ok_or_else(|| wrong("the state is lost"))?;
        if let Some(number) = token.checked_sub(grammar.words.len()) {
            let role = rule.role.ok_or_else(|| wrong("a number has no meaning"))?;
            self.number(role, number)?;
            self.state = rule.number.as_deref().unwrap_or(self.state);
        } else {
            let word = grammar.words[token].as_str();
            self.told(word)?;
            self.state = rule.words.get(word).map_or(self.state, String::as_str);
        }
        Ok(())
    }

    fn told(&mut self, word: &str) -> Result<(), GrammarError> {
        let verbs = [
            ("extrude", Verb::Extrude),
            ("revolve", Verb::Revolve),
            ("fillet", Verb::Fillet),
            ("chamfer", Verb::Chamfer),
        ];
        let (head, tail) = word.split_once('-').unwrap_or((word, ""));
        if let Some((_, verb)) = verbs.iter().find(|(name, _)| *name == head) {
            self.open.verb = *verb;
            self.open.boolean = match tail {
                "difference" => BooleanOperation::Difference,
                "intersection" => BooleanOperation::Intersection,
                _ => BooleanOperation::Union,
            };
            self.open.loops.clear();
            self.open.curves.clear();
            self.open.edges.clear();
        } else if let Some(plane) = self.grammar.planes.get(word) {
            self.open.plane = *plane;
        } else if word == "close-line" {
            let to = self.loop_start()?;
            self.open.curves.push(SketchCurve::Line { to });
            self.close()?;
        } else if head == "axis" {
            let sign = if tail.ends_with("back") { -1.0 } else { 1.0 };
            let flat = tail.starts_with('u');
            self.open.axis = (if flat { [sign, 0.0] } else { [0.0, sign] }, flat);
        } else if word == "edges-end" {
            let edges = std::mem::take(&mut self.open.edges);
            let size = self.open.size;
            self.push(match self.open.verb {
                Verb::Chamfer => FeatureOperation::Chamfer {
                    edges,
                    distance: size,
                },
                _ => FeatureOperation::Fillet {
                    edges,
                    radius: size,
                },
            });
        }
        Ok(())
    }

    fn number(&mut self, role: Role, number: usize) -> Result<(), GrammarError> {
        let place = self.value("place", number)?;
        let point = [self.pending[0], place];
        let numbers = self.first.map(|first| [first, number]);
        match role {
            Role::Offset => self.open.offset = place,
            Role::U => {
                self.first = Some(number);
                self.pending[0] = place;
            }
            Role::Centre => self.pending[1] = place,
            Role::Radius => {
                let radius = self.value("radius", number)?;
                let centre = self.pending;
                self.open.loops.push(SketchLoop::Circle { centre, radius });
            }
            Role::Start => {
                self.start = numbers;
                self.last = numbers;
                self.open.loops.push(SketchLoop::Path {
                    start: point,
                    curves: Vec::new(),
                });
            }
            Role::Line => {
                self.before = self.last;
                self.last = numbers;
                self.open.curves.push(SketchCurve::Line { to: point });
            }
            Role::Through => {
                self.before = self.last;
                self.last = numbers;
                self.open.through = point;
            }
            Role::Arc => {
                self.before = self.last;
                self.last = numbers;
                let through = self.open.through;
                self.open
                    .curves
                    .push(SketchCurve::Arc { through, to: point });
            }
            Role::CloseArc => {
                let to = self.loop_start()?;
                self.open
                    .curves
                    .push(SketchCurve::Arc { through: point, to });
                self.close()?;
            }
            Role::Depth => {
                let depth = self.value("depth", number)?;
                let (sketch, boolean) = (self.sketch()?, self.open.boolean);
                self.push(FeatureOperation::Extrusion {
                    sketch,
                    depth,
                    boolean,
                });
            }
            Role::Axis => self.open.at = place,
            Role::Angle => {
                let angle_degrees = self.value("angle", number)?;
                let (axis_direction, flat) = self.open.axis;
                let at = self.open.at;
                let (sketch, boolean) = (self.sketch()?, self.open.boolean);
                self.push(FeatureOperation::Revolution {
                    sketch,
                    axis_origin: if flat { [0.0, at] } else { [at, 0.0] },
                    axis_direction,
                    angle_degrees,
                    boolean,
                });
            }
            Role::Size => self.open.size = self.value("size", number)?,
            Role::X => self.pending[0] = place,
            Role::Y => self.pending[1] = place,
            Role::Edge => {
                let [x, y] = self.pending;
                self.open.edges.push([x, y, place]);
            }
        }
        Ok(())
    }

    fn loop_start(&self) -> Result<[f64; 2], GrammarError> {
        match self.open.loops.last() {
            Some(SketchLoop::Path { start, .. }) => Ok(*start),
            _ => Err(wrong("a curve belongs to no loop")),
        }
    }

    fn close(&mut self) -> Result<(), GrammarError> {
        let own = std::mem::take(&mut self.open.curves);
        match self.open.loops.last_mut() {
            Some(SketchLoop::Path { curves, .. }) => *curves = own,
            _ => return Err(wrong("a curve belongs to no loop")),
        }
        Ok(())
    }

    fn sketch(&mut self) -> Result<Sketch, GrammarError> {
        let Plane { normal, across } = self.open.plane;
        let mut loops = std::mem::take(&mut self.open.loops).into_iter();
        let outer = loops.next().ok_or_else(|| wrong("a sketch has no loop"))?;
        Ok(Sketch {
            origin: normal.map(|part| part.abs() * self.open.offset),
            x_axis: across,
            normal,
            outer,
            inner: loops.collect(),
        })
    }

    fn push(&mut self, operation: FeatureOperation) {
        let name = format!("feature-{}", self.features.len() + 1);
        self.features.push(Feature { name, operation });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The tokens of a text, in which a number stands for itself.
    fn told(grammar: &Grammar, text: &str) -> Vec<usize> {
        let token = |own: &str| match own.parse::<usize>() {
            Ok(number) => grammar.words.len() + number,
            Err(_) => grammar.word(own).unwrap(),
        };
        text.split_whitespace().map(token).collect()
    }

    const SQUARE: &str =
        "start extrude-union +z 128 path 1 1 line 255 1 line 255 255 line 1 255 close-line";

    #[test]
    fn whole_part() {
        let grammar = Grammar::read().unwrap();
        let text = format!(
            "{SQUARE} circle 128 128 126 sketch-end 126 fillet 50 1 1 191 255 1 191 edges-end end"
        );
        let part = grammar.part(&told(&grammar, &text)).unwrap();
        assert_eq!(part.features.len(), 2);
        let FeatureOperation::Extrusion { sketch, depth, .. } = &part.features[0].operation else {
            panic!("the first feature is no extrusion");
        };
        assert_eq!((sketch.outer.curves(), sketch.inner.len()), (4, 1));
        assert!((depth - 1.0).abs() < 1e-12);
        let FeatureOperation::Fillet { edges, .. } = &part.features[1].operation else {
            panic!("the second feature is no fillet");
        };
        assert_eq!(
            edges,
            &[[-1.0, -1.0, 63.0 / 127.0], [1.0, -1.0, 63.0 / 127.0]]
        );
    }

    #[test]
    fn invalid_tokens() {
        let grammar = Grammar::read().unwrap();
        for text in [
            // A first feature that takes something away.
            "start extrude-difference",
            // An end before any feature.
            "start end",
            // A line without a length.
            "start extrude-union +z 128 path 1 1 line 1 1",
            // A loop that is closed where it already ends.
            "start extrude-union +z 128 path 1 1 line 9 1 line 9 9 line 1 1 close-line",
            // A part that does not end.
            SQUARE,
        ] {
            assert!(grammar.part(&told(&grammar, text)).is_err(), "{text}");
        }
    }

    #[test]
    fn some_token_always_follows() {
        let grammar = Grammar::read().unwrap();
        let mut decoding = grammar.begin();
        let mut seed = 7_usize;
        for _ in 0..20_000 {
            let open: Vec<usize> = (0..grammar.vocabulary())
                .filter(|token| decoding.allows(*token))
                .collect();
            if decoding.is_done() {
                assert!(open.is_empty());
                decoding = grammar.begin();
                continue;
            }
            assert!(!open.is_empty(), "nothing may follow {}", decoding.state);
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
            decoding.take(open[(seed >> 8) % open.len()]).unwrap();
        }
    }
}
