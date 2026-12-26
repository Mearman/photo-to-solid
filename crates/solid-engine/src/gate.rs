//! The topological gate (`A-012`) with its exhaustive test for self-intersection (`A-137`).

use core_contracts::schema::{GateDefect, GatePredicate};

use crate::mesh::{NumberMap, Solid};
use crate::number::sign;
use crate::predicates::{EdgeLength, FaceArea, Point, faces_meet, turns_beyond, volume_above};
use crate::settings::GateLimits;
use crate::spatial::{Bounds, Tree};
use crate::vector::{Vector, cross, dot, solid_angle};
use crate::work::{EngineError, Work, finish_unit, room};

/// What the gate found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judgement {
    /// Every defect. The solid passed exactly when there is none.
    pub defects: Vec<GateDefect>,
    /// The number of facet pairs that were tested for self-intersection.
    pub tested_pairs: u64,
}

/// The faces round one edge.
#[derive(Clone, Copy)]
struct Side {
    /// The smaller vertex in the upper half and the larger one in the lower.
    edge: u64,
    face: u32,
    /// Whether the face runs from the smaller vertex to the larger one.
    forward: bool,
}

/// How the faces of a solid hang together.
pub struct Shells {
    /// The shell of each face. Shells are numbered in the order of their first faces.
    pub of_face: Vec<u32>,
    /// Six times the volume that each shell encloses, negative if it faces inwards.
    pub volumes: Vec<f64>,
    /// The bounds of each shell.
    bounds: Vec<Bounds>,
    /// The first face of each shell.
    first: Vec<u32>,
}

impl Shells {
    /// Splits a solid into its connected shells.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub fn of(solid: &Solid) -> Result<Self, EngineError> {
        let mut parent: Vec<u32> = room(solid.positions().len())?;
        parent.extend(0..solid.positions().len() as u32);
        for [a, b, c] in solid.triangles() {
            for other in [b, c] {
                let (x, y) = (root(&mut parent, *a), root(&mut parent, *other));
                parent[x.max(y) as usize] = x.min(y);
            }
        }
        let mut names: NumberMap<u32, u32> = NumberMap::default();
        let mut shells = Self {
            of_face: room(solid.triangles().len())?,
            volumes: Vec::new(),
            bounds: Vec::new(),
            first: Vec::new(),
        };
        for (face, triangle) in solid.triangles().iter().enumerate() {
            let next = names.len() as u32;
            let shell = *names.entry(root(&mut parent, triangle[0])).or_insert(next);
            let corners = solid.corners(face);
            let own = Bounds::of(corners);
            let [a, b, c] = corners.map(|corner| corner.map(f64::from));
            if shell == next {
                shells.volumes.push(0.0);
                shells.bounds.push(own);
                shells.first.push(face as u32);
            }
            let shell_index = shell as usize;
            shells.volumes[shell_index] += dot(a, cross(b, c));
            let joined = &mut shells.bounds[shell_index];
            for axis in 0..3 {
                joined.low[axis] = joined.low[axis].min(own.low[axis]);
                joined.high[axis] = joined.high[axis].max(own.high[axis]);
            }
            shells.of_face.push(shell);
        }
        Ok(shells)
    }

    /// How often every other shell winds round each one. Only meaningful for shells that do not touch.
    #[must_use]
    pub fn windings(&self, solid: &Solid) -> Vec<Vec<(u32, i64)>> {
        let points: Vec<Vector> = self
            .first
            .iter()
            .map(|face| solid.corners(*face as usize)[0].map(f64::from))
            .collect();
        let inside = |shell: usize, other: usize| {
            let at = points[shell].map(|part| part as f32);
            let bounds = &self.bounds[other];
            shell != other && bounds.overlap(&Bounds { low: at, high: at })
        };
        let mut sums: Vec<Vec<(u32, f64)>> = (0..points.len())
            .map(|shell| {
                let around = (0..points.len()).filter(|other| inside(shell, *other));
                around.map(|other| (other as u32, 0.0)).collect()
            })
            .collect();
        // The shells inside each one, so that one pass over the faces serves all.
        let mut held: Vec<Vec<(usize, usize)>> = vec![Vec::new(); points.len()];
        for (shell, around) in sums.iter().enumerate() {
            for (slot, (other, _)) in around.iter().enumerate() {
                held[*other as usize].push((shell, slot));
            }
        }
        for (face, shell) in self.of_face.iter().enumerate() {
            for (inner, slot) in &held[*shell as usize] {
                let corners = solid.corners(face).map(|corner| corner.map(f64::from));
                sums[*inner][*slot].1 += solid_angle(points[*inner], corners);
            }
        }
        let whole = |around: Vec<(u32, f64)>| {
            let wound = around.into_iter();
            wound
                .map(|(other, sum)| (other, sum.round() as i64))
                .collect()
        };
        sums.into_iter().map(whole).collect()
    }
}

fn root(parent: &mut [u32], mut vertex: u32) -> u32 {
    while parent[vertex as usize] != vertex {
        let above = parent[parent[vertex as usize] as usize];
        parent[vertex as usize] = above;
        vertex = above;
    }
    vertex
}

/// Judges a solid on the coordinates that a file stores. `batch` bounds the facet pairs that are held at once, never the pairs that are tested.
///
/// A check that `work` stops, or that the size of the solid puts beyond exact arithmetic, is a defect.
///
/// # Errors
/// Returns the host's refusal of memory.
pub fn judge(
    solid: &Solid,
    limits: &GateLimits,
    batch: usize,
    work: &dyn Work,
) -> Result<Judgement, EngineError> {
    let mut judgement = Judgement {
        defects: Vec::new(),
        tested_pairs: 0,
    };
    match inspect(solid, limits, batch, work, &mut judgement) {
        Err(EngineError::Stopped) => judgement.defects.push(GateDefect {
            predicate: GatePredicate::NoSelfIntersection,
            detail: format!(
                "the check was stopped after {} pairs of faces",
                judgement.tested_pairs
            ),
        }),
        ended => ended?,
    }
    Ok(judgement)
}

/// Counts the cases of one fault, with the first of them for the report.
struct Tally {
    predicate: GatePredicate,
    what: &'static str,
    cases: u64,
    first: Option<Point>,
}

impl Tally {
    const fn new(predicate: GatePredicate, what: &'static str) -> Self {
        Self {
            predicate,
            what,
            cases: 0,
            first: None,
        }
    }

    fn note(&mut self, at: Point) {
        self.cases += 1;
        self.first.get_or_insert(at);
    }

    fn close(self, defects: &mut Vec<GateDefect>) {
        if let Some([x, y, z]) = self.first {
            defects.push(GateDefect {
                predicate: self.predicate,
                detail: format!("{} {}, the first at ({x}, {y}, {z})", self.cases, self.what),
            });
        }
    }
}

fn inspect(
    solid: &Solid,
    limits: &GateLimits,
    batch: usize,
    work: &dyn Work,
    judgement: &mut Judgement,
) -> Result<(), EngineError> {
    let defects = &mut judgement.defects;
    let faces = solid.triangles().len();
    let positions = solid.positions();
    let Some(first) = positions.first().filter(|_| faces > 0) else {
        defects.push(GateDefect {
            predicate: GatePredicate::PositiveVolume,
            detail: "the solid has no faces".to_owned(),
        });
        return Ok(());
    };
    let bounds = positions.iter().fold([*first; 2], |[low, high], point| {
        [
            std::array::from_fn(|axis| low[axis].min(point[axis])),
            std::array::from_fn(|axis| high[axis].max(point[axis])),
        ]
    });

    let whole = sides_of(solid, limits, defects)?;
    finish_unit(work)?;
    small_parts(solid, limits, bounds, defects)?;
    finish_unit(work)?;

    let corners = |face: u32| solid.corners(face as usize);
    let volume = || (0..faces).map(|face| solid.corners(face));
    if !volume_above(volume, bounds, limits.volume_min) {
        defects.push(GateDefect {
            predicate: GatePredicate::PositiveVolume,
            detail: "the solid encloses no volume, or too little".to_owned(),
        });
    }
    finish_unit(work)?;

    let mut boxes = room(faces)?;
    boxes.extend(volume().map(Bounds::of));
    let tree = Tree::build(boxes)?;
    let mut crossings = Tally::new(
        GatePredicate::NoSelfIntersection,
        "pairs of faces cross or touch",
    );
    let tested = &mut judgement.tested_pairs;
    let searched = tree.overlapping_pairs(batch, |pairs| {
        for [a, b] in pairs {
            let triangles = [*a, *b].map(|face| solid.triangles()[face as usize]);
            if faces_meet(triangles, [corners(*a), corners(*b)]) {
                crossings.note(corners(*a)[0]);
            }
        }
        *tested += pairs.len() as u64;
        finish_unit(work)
    });
    let crossed = crossings.cases > 0;
    crossings.close(defects);
    searched?;

    // Where shells cross or are open, inside and outside have no meaning.
    if whole && !crossed {
        nesting(solid, defects)?;
        finish_unit(work)?;
    }
    Ok(())
}

/// Checks the faces round every edge and every vertex, and the folds between neighbours. Returns whether every shell is closed and faces one way.
fn sides_of(
    solid: &Solid,
    limits: &GateLimits,
    defects: &mut Vec<GateDefect>,
) -> Result<bool, EngineError> {
    let positions = solid.positions();
    let mut sides: Vec<Side> = room(solid.triangles().len() * 3)?;
    for (face, [a, b, c]) in solid.triangles().iter().enumerate() {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            sides.push(Side {
                edge: u64::from(*from.min(to)) << 32 | u64::from(*from.max(to)),
                face: face as u32,
                forward: from < to,
            });
        }
    }
    sides.sort_unstable_by_key(|side| (side.edge, side.face, side.forward));
    let mut open = Tally::new(GatePredicate::Watertight, "edges with a single face");
    let mut crowded = Tally::new(GatePredicate::TwoManifold, "edges with more than two faces");
    let mut turned = Tally::new(
        GatePredicate::ConsistentlyOriented,
        "edges whose faces look different ways",
    );
    let mut folded = Tally::new(
        GatePredicate::NoDegenerateElement,
        "pairs of neighbouring faces are folded onto each other",
    );
    let cosine = limits.fold_angle_max.to_radians().cos();
    for around in sides.chunk_by(|a, b| a.edge == b.edge) {
        let at = positions[(around[0].edge >> 32) as usize];
        match around {
            [_] => open.note(at),
            [a, b] => {
                if a.forward == b.forward {
                    turned.note(at);
                }
                let faces = [a, b].map(|side| solid.corners(side.face as usize));
                if turns_beyond(faces, cosine) {
                    folded.note(at);
                }
            }
            _ => crowded.note(at),
        }
    }
    let mut pinched = Tally::new(
        GatePredicate::TwoManifold,
        "vertices join more than one fan of faces, or none",
    );
    fans(solid, &mut pinched)?;
    let whole = [&open, &crowded, &turned, &pinched];
    let whole = whole.iter().all(|tally| tally.cases == 0);
    for tally in [open, crowded, pinched, turned, folded] {
        tally.close(defects);
    }
    Ok(whole)
}

/// Notes every vertex whose faces do not form a single fan.
fn fans(solid: &Solid, pinched: &mut Tally) -> Result<(), EngineError> {
    let count = solid.positions().len();
    // The faces of each vertex, one after another, with where each vertex starts.
    let mut starts: Vec<u32> = room(count + 1)?;
    starts.resize(count + 1, 0);
    for vertex in solid.triangles().iter().flatten() {
        starts[*vertex as usize + 1] += 1;
    }
    for vertex in 0..count {
        starts[vertex + 1] += starts[vertex];
    }
    let mut next = starts.clone();
    let mut own: Vec<u32> = room(solid.triangles().len() * 3)?;
    own.resize(solid.triangles().len() * 3, 0);
    for (face, triangle) in solid.triangles().iter().enumerate() {
        for vertex in triangle {
            own[next[*vertex as usize] as usize] = face as u32;
            next[*vertex as usize] += 1;
        }
    }
    for vertex in 0..count {
        let faces = &own[starts[vertex] as usize..starts[vertex + 1] as usize];
        let others = |face: u32| {
            let corners = solid.triangles()[face as usize].into_iter();
            corners.filter(|corner| *corner as usize != vertex)
        };
        // Faces that share a second vertex are neighbours in the fan.
        let mut reached = vec![false; faces.len()];
        let mut waiting = Vec::from_iter((!faces.is_empty()).then_some(0_usize));
        let mut seen = 0;
        while let Some(at) = waiting.pop() {
            if std::mem::replace(&mut reached[at], true) {
                continue;
            }
            seen += 1;
            for (other, face) in faces.iter().enumerate() {
                if !reached[other] && others(*face).any(|v| others(faces[at]).any(|w| v == w)) {
                    waiting.push(other);
                }
            }
        }
        if seen != faces.len() || faces.is_empty() {
            pinched.note(solid.positions()[vertex]);
        }
    }
    Ok(())
}

/// Checks edges, faces, and pairs of vertices against their smallest sizes.
fn small_parts(
    solid: &Solid,
    limits: &GateLimits,
    bounds: [Point; 2],
    defects: &mut Vec<GateDefect>,
) -> Result<(), EngineError> {
    let mut short = Tally::new(GatePredicate::NoDegenerateElement, "edges are too short");
    let mut small = Tally::new(GatePredicate::NoDegenerateElement, "faces are too small");
    let is_short = |a: Point, b: Point| {
        sign(&EdgeLength {
            ends: [a, b],
            bounds,
            limit: limits.edge_min,
        })
    };
    for face in 0..solid.triangles().len() {
        let corners = solid.corners(face);
        let [a, b, c] = corners;
        for (from, to) in [(a, b), (b, c), (c, a)] {
            if is_short(from, to).is_lt() {
                short.note(from);
            }
        }
        let area = FaceArea {
            corners,
            bounds,
            limit: limits.area_min,
        };
        if sign(&area).is_lt() {
            small.note(a);
        }
    }
    short.close(defects);
    small.close(defects);

    let mut doubled = Tally::new(
        GatePredicate::NoDegenerateElement,
        "vertices lie in the place of another",
    );
    let span = bounds[1].map(f64::from);
    let low = bounds[0].map(f64::from);
    let diagonal = crate::vector::distance(span, low);
    // The cells are wider than the distance, so that its rounding cannot put a pair two cells apart.
    let cell = diagonal * limits.edge_min * 1.01;
    if cell > 0.0 {
        let place = |point: Point| -> [i64; 3] {
            std::array::from_fn(|axis| ((f64::from(point[axis]) - low[axis]) / cell).floor() as i64)
        };
        let key = |[x, y, z]: [i64; 3]| {
            (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ (y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
                ^ (z as u64).wrapping_mul(0x1656_67b1_9e37_79f9)
        };
        // Each entry points to the vertex that its cell held before.
        let mut heads: NumberMap<u64, u32> = NumberMap::default();
        let mut before: Vec<u32> = room(solid.positions().len())?;
        for (index, point) in solid.positions().iter().enumerate() {
            let [x, y, z] = place(*point);
            let mut close = false;
            for step in 0..27 {
                let beside = [x + step % 3 - 1, y + step / 3 % 3 - 1, z + step / 9 - 1];
                let mut other = heads.get(&key(beside)).copied();
                while let Some(at) = other {
                    close |= is_short(solid.positions()[at as usize], *point).is_le();
                    other = Some(before[at as usize]).filter(|at| *at != u32::MAX);
                }
            }
            if close {
                doubled.note(*point);
            }
            let old = heads.insert(key([x, y, z]), index as u32);
            before.push(old.unwrap_or(u32::MAX));
        }
    }
    doubled.close(defects);
    Ok(())
}

/// Checks that every shell looks out of the material: one that faces outwards lies in no material, and one that faces inwards lies in some.
fn nesting(solid: &Solid, defects: &mut Vec<GateDefect>) -> Result<(), EngineError> {
    let shells = Shells::of(solid)?;
    let mut wrong = Tally::new(
        GatePredicate::ConsistentlyOriented,
        "shells look into their material",
    );
    for (shell, around) in shells.windings(solid).into_iter().enumerate() {
        let depth: i64 = around.iter().map(|(_, wound)| wound).sum();
        let wanted = i64::from(shells.volumes[shell] <= 0.0);
        if depth != wanted {
            wrong.note(solid.corners(shells.first[shell] as usize)[0]);
        }
    }
    wrong.close(defects);
    Ok(())
}
