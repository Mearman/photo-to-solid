//! Fixtures with known answers for the kernels of `A-028` and `A-135`, whichever build of a kernel runs them.

use std::collections::BTreeMap;

use clipper_adapter::{Join, Operation, Paths, Refusal};
use clipper2_rust::core::{FillRule, Path64, Paths64, Point64};
use clipper2_rust::{ClipType, EndType, JoinType, boolean_op_64, inflate_paths_64};
use core_contracts::schema::BooleanOperation;
use serde::{Deserialize, Serialize};
use solid_engine::gate::Shells;
use solid_engine::mesh::{Mesh, Solid};
use solid_engine::settings::SolidLimits;
use solid_engine::work::EngineError;

use crate::checks::{deviation, judged, told};
use crate::shapes::{ball, cuboid, moved, prism, round_outline};
use crate::{Checked, Counter, ensure};

/// What a Boolean gave, for the comparison of builds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Combined {
    /// The number of bodies.
    pub bodies: usize,
    /// Vertices less edges plus faces, which counts bodies and holes through them.
    pub euler: i64,
    /// The enclosed volume.
    pub volume: f64,
    /// Points of the surface.
    pub points: Vec<[f64; 3]>,
}

/// The results of every Boolean fixture by its name.
pub type Results = BTreeMap<String, Combined>;

/// A fixture: its name, both solids, the operation, and the volume, bodies, and Euler characteristic of the result.
type Fixture = (&'static str, Mesh, Mesh, BooleanOperation, f64, usize, i64);

fn fixtures() -> Vec<Fixture> {
    use BooleanOperation::{Difference, Intersection, Union};
    let block = cuboid([0.0; 3], [10.0, 8.0, 6.0]);
    let corner = cuboid([6.0, 5.0, 4.0], [10.0, 8.0, 6.0]);
    let shared = 4.0 * 3.0 * 2.0;
    let post = cuboid([4.0, 3.0, -1.0], [2.0, 2.0, 8.0]);
    let blade = cuboid([4.0, -1.0, -1.0], [1.0, 10.0, 8.0]);
    let rod = moved(&prism(&round_outline(2.0, 48), -1.0, 7.0), [5.0, 4.0, 0.0]);
    let round = rod.volume() * 6.0 / 8.0;
    let globe = moved(&ball(2.5, 4), [5.0, 4.0, 3.0]);
    let hollow = 480.0 - globe.volume();
    vec![
        (
            "a corner joined",
            block.clone(),
            corner.clone(),
            Union,
            960.0 - shared,
            1,
            2,
        ),
        (
            "a corner cut away",
            block.clone(),
            corner.clone(),
            Difference,
            480.0 - shared,
            1,
            2,
        ),
        (
            "a corner shared",
            block.clone(),
            corner,
            Intersection,
            shared,
            1,
            2,
        ),
        (
            "a square hole",
            block.clone(),
            post,
            Difference,
            480.0 - 24.0,
            1,
            0,
        ),
        (
            "a block cut in two",
            block.clone(),
            blade,
            Difference,
            480.0 - 48.0,
            2,
            4,
        ),
        (
            "a drilled hole",
            block.clone(),
            rod.clone(),
            Difference,
            480.0 - round,
            1,
            0,
        ),
        (
            "a rod through a block",
            block.clone(),
            rod,
            Union,
            480.0 + round / 3.0,
            1,
            2,
        ),
        ("a void", block, globe, Difference, hollow, 1, 4),
    ]
}

/// Runs every Boolean fixture through `combine`, checks it against its known answer, and against the results of another build where they are given.
///
/// # Errors
/// Names the first fixture that the kernel gets wrong.
pub fn booleans(
    limits: &SolidLimits,
    tolerance: f64,
    known: Option<&Results>,
    combine: impl Fn(BooleanOperation, &Mesh, &Mesh) -> Result<Mesh, EngineError>,
) -> Checked<Results> {
    let mut results = Results::new();
    for (name, left, right, operation, volume, bodies, euler) in fixtures() {
        let result = combine(operation, &left, &right);
        let result = result.map_err(|error| format!("{name}: {error}"))?;
        let placed = told(result.placed([1.0, 0.0, 0.0, 0.0], 1.0))?;
        let (solid, judgement) = judged(&placed, limits)?;
        ensure(judgement.defects.is_empty(), || {
            format!("{name}: {:?}", judgement.defects)
        })?;
        let shells = told(Shells::of(&solid))?;
        let step = (result.positions.len() / 200).max(1);
        let found = Combined {
            bodies: shells
                .volumes
                .iter()
                .filter(|volume| **volume > 0.0)
                .count(),
            euler: solid.positions().len() as i64 - solid.triangles().len() as i64 / 2,
            volume: result.volume(),
            points: result.positions.iter().step_by(step).copied().collect(),
        };
        ensure((found.volume - volume).abs() <= 1e-6 * volume, || {
            format!(
                "{name}: the volume is {} where {volume} is right",
                found.volume
            )
        })?;
        ensure((found.bodies, found.euler) == (bodies, euler), || {
            format!(
                "{name}: {} bodies and the characteristic {}",
                found.bodies, found.euler
            )
        })?;
        if let Some(known) = known {
            let known = known
                .get(name)
                .ok_or_else(|| format!("{name}: no result is stored"))?;
            ensure(
                (found.bodies, found.euler) == (known.bodies, known.euler),
                || format!("{name}: the topology differs from the native one"),
            )?;
            let apart = deviation(&known.points, &result)?;
            ensure(apart <= tolerance * result.diagonal(), || {
                format!("{name}: {apart} from the native result")
            })?;
        }
        results.insert(name.to_owned(), found);
    }
    // An open surface is no solid, and the kernel has to say so.
    let open = Mesh::inferred(
        vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![[0, 1, 2]],
    );
    let block = cuboid([0.0; 3], [1.0; 3]);
    ensure(
        combine(BooleanOperation::Union, &block, &open).is_err(),
        || "an open surface is accepted".to_owned(),
    )?;
    let solid = Solid::round(&block, &Counter::new());
    told(solid).map(|_| results)
}

/// A kernel for plane polygons, whichever build it is.
pub trait Polygons {
    /// Combines two sets.
    ///
    /// # Errors
    /// Returns the kernel's refusal.
    fn combine(
        &self,
        operation: Operation,
        subjects: &Paths,
        clips: &Paths,
    ) -> Result<Paths, Refusal>;

    /// Moves a boundary.
    ///
    /// # Errors
    /// Returns the kernel's refusal.
    fn offset(&self, paths: &Paths, by: f64, join: Join) -> Result<Paths, Refusal>;
}

impl Polygons for clipper_adapter::Clipper {
    fn combine(
        &self,
        operation: Operation,
        subjects: &Paths,
        clips: &Paths,
    ) -> Result<Paths, Refusal> {
        Self::combine(self, operation, subjects, clips)
    }

    fn offset(&self, paths: &Paths, by: f64, join: Join) -> Result<Paths, Refusal> {
        Self::offset(self, paths, by, join)
    }
}

/// The Rust port `clipper2-rust`, which would replace the C++ library on a target that cannot build it (`A-135`).
pub struct Port;

fn to_port(paths: &Paths) -> Paths64 {
    let path = |path: &Vec<[i64; 2]>| -> Path64 {
        path.iter().map(|[x, y]| Point64::new(*x, *y)).collect()
    };
    paths.iter().map(path).collect()
}

fn from_port(paths: &Paths64) -> Paths {
    let path = |path: &Path64| path.iter().map(|point| [point.x, point.y]).collect();
    paths.iter().map(path).collect()
}

impl Polygons for Port {
    fn combine(
        &self,
        operation: Operation,
        subjects: &Paths,
        clips: &Paths,
    ) -> Result<Paths, Refusal> {
        let operation = match operation {
            Operation::Intersection => ClipType::Intersection,
            Operation::Union => ClipType::Union,
            Operation::Difference => ClipType::Difference,
        };
        let (subjects, clips) = (to_port(subjects), to_port(clips));
        Ok(from_port(&boolean_op_64(
            operation,
            FillRule::NonZero,
            &subjects,
            &clips,
        )))
    }

    fn offset(&self, paths: &Paths, by: f64, join: Join) -> Result<Paths, Refusal> {
        let (kind, miter_limit, arc_tolerance) = match join {
            Join::Round(tolerance) => (JoinType::Round, 2.0, tolerance),
            Join::Miter(limit) => (JoinType::Miter, limit, 0.0),
        };
        let paths = to_port(paths);
        let moved = inflate_paths_64(
            &paths,
            by,
            kind,
            EndType::Polygon,
            miter_limit,
            arc_tolerance,
        );
        Ok(from_port(&moved))
    }
}

/// Whether the Rust port passes the same fixtures on the target of this build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    /// The package.
    pub package: String,
    /// Whether it passes.
    pub passes: bool,
    /// The first fixture that it gets wrong.
    pub reason: Option<String>,
}

impl std::fmt::Display for Statement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let verdict = if self.passes { "passes" } else { "fails" };
        write!(f, "{} {verdict} the offset fixtures", self.package)?;
        self.reason
            .iter()
            .try_for_each(|reason| write!(f, ": {reason}"))
    }
}

/// Runs the Rust port through the fixtures. A failure is a finding for the report, and no fault of this build.
#[must_use]
pub fn port_statement() -> Statement {
    let ended = offsets(&Port);
    Statement {
        package: "clipper2-rust 2.0.4".to_owned(),
        passes: ended.is_ok(),
        reason: ended.err(),
    }
}

/// Twice the area of polygons, where holes count as negative.
fn doubled_area(paths: &Paths) -> f64 {
    let area = |path: &Vec<[i64; 2]>| {
        let next = path.iter().cycle().skip(1);
        let turns = path.iter().zip(next).map(|(a, b)| {
            i128::from(a[0]) * i128::from(b[1]) - i128::from(a[1]) * i128::from(b[0])
        });
        turns.sum::<i128>() as f64
    };
    paths.iter().map(area).sum()
}

fn rectangle([x, y]: [i64; 2], [a, b]: [i64; 2]) -> Vec<[i64; 2]> {
    vec![[x, y], [x + a, y], [x + a, y + b], [x, y + b]]
}

/// Runs every fixture of plane polygons.
///
/// # Errors
/// Names the first fixture that the kernel gets wrong.
pub fn offsets(kernel: &impl Polygons) -> Checked {
    /// How far a chord of a round corner may lie from its arc.
    const CHORD: f64 = 2.0;
    let unit = 10_000_i64;
    let (long, wide, by) = (100_000_i64, 60_000_i64, 5000.0);
    let block = vec![rectangle([0, 0], [long, wide])];
    let mut frame = block.clone();
    let mut hole = rectangle([2 * unit, 2 * unit], [6 * unit, 2 * unit]);
    hole.reverse();
    frame.push(hole);
    let (area, edge) = ((long * wide) as f64, (2 * (long + wide)) as f64);
    let hole_edge = 16.0 * unit as f64;
    let angle = vec![vec![
        [0, 0],
        [long, 0],
        [long, unit],
        [unit, unit],
        [unit, wide],
        [0, wide],
    ]];
    let angle_area = (long * unit + (wide - unit) * unit) as f64;
    let quarter = std::f64::consts::FRAC_PI_4;
    let square = by * by;
    let moves: [(&str, &Paths, f64, Join, f64, usize); 8] = [
        (
            "a block grown with points",
            &block,
            by,
            Join::Miter(2.0),
            area + edge * by + 4.0 * square,
            1,
        ),
        (
            "a block grown with arcs",
            &block,
            by,
            Join::Round(CHORD),
            area + edge * by + 4.0 * quarter * square,
            1,
        ),
        (
            "a block shrunk",
            &block,
            -by,
            Join::Miter(2.0),
            area - edge * by + 4.0 * square,
            1,
        ),
        (
            "a block shrunk to nothing",
            &block,
            -31_000.0,
            Join::Miter(2.0),
            0.0,
            0,
        ),
        (
            "a frame grown",
            &frame,
            by,
            Join::Miter(2.0),
            area - 12e8 + (edge + hole_edge) * by + 4.0 * square - 4.0 * square,
            2,
        ),
        (
            "a frame whose hole closes",
            &frame,
            1.1 * unit as f64,
            Join::Miter(2.0),
            area + edge * 11_000.0 + 4.0 * 121e6,
            1,
        ),
        (
            "an angle grown",
            &angle,
            by,
            Join::Miter(2.0),
            angle_area + edge * by + 4.0 * square,
            1,
        ),
        (
            "an angle grown with arcs",
            &angle,
            by,
            Join::Round(CHORD),
            angle_area + edge * by + 5.0 * quarter * square - square,
            1,
        ),
    ];
    for (name, paths, by, join, wanted, count) in moves {
        let moved = kernel
            .offset(paths, by, join)
            .map_err(|error| format!("{name}: {error}"))?;
        let found = doubled_area(&moved) / 2.0;
        // Each corner is rounded to whole numbers, and each arc is made of chords.
        let slack = edge
            + hole_edge
            + if matches!(join, Join::Round(_)) {
                edge * CHORD / 4.0
            } else {
                0.0
            };
        ensure((found - wanted).abs() <= slack, || {
            format!("{name}: the area is {found} where {wanted} is right")
        })?;
        ensure(moved.len() == count, || {
            format!("{name}: {} outlines where {count} are right", moved.len())
        })?;
    }

    let other = vec![rectangle([long / 2, wide / 2], [long, wide])];
    let shared = area / 4.0;
    let across = vec![rectangle([4 * unit, -unit], [2 * unit, wide + 2 * unit])];
    let sums: [(&str, Operation, &Paths, &Paths, f64, usize); 5] = [
        (
            "two blocks joined",
            Operation::Union,
            &block,
            &other,
            2.0 * area - shared,
            1,
        ),
        (
            "what two blocks share",
            Operation::Intersection,
            &block,
            &other,
            shared,
            1,
        ),
        (
            "a block less another",
            Operation::Difference,
            &block,
            &other,
            area - shared,
            1,
        ),
        (
            "a block cut in two",
            Operation::Difference,
            &block,
            &across,
            area - (2 * unit * wide) as f64,
            2,
        ),
        (
            "a frame less a bar",
            Operation::Difference,
            &frame,
            &across,
            area - 12e8 - (2 * unit * (wide - 2 * unit)) as f64,
            2,
        ),
    ];
    for (name, operation, subjects, clips, wanted, count) in sums {
        let found = kernel
            .combine(operation, subjects, clips)
            .map_err(|error| format!("{name}: {error}"))?;
        let area = doubled_area(&found) / 2.0;
        ensure(area == wanted && found.len() == count, || {
            format!(
                "{name}: {} outlines with the area {area} where {wanted} is right",
                found.len()
            )
        })?;
    }
    Ok(())
}
