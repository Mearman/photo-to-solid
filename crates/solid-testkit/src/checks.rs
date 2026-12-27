//! The checks that the native and the WebAssembly suite share.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::{ExportFormat, Verdict};
use core_contracts::schema::GatePredicate;
use serde::{Deserialize, Serialize};
use solid_engine::components::RayCastAnalyser;
use solid_engine::export::write_file;
use solid_engine::gate::{Judgement, judge};
use solid_engine::mesh::{Mesh, Solid};
use solid_engine::predicates::faces_meet;
use solid_engine::repair::{Method, revoxelise};
use solid_engine::settings::SolidLimits;
use solid_engine::spatial::{Bounds, Tree};
use solid_engine::stage::{Batches, SolidStage, write_solid};

use crate::context::{Memory, finish};
use crate::exact::Numbers;
use crate::shapes::{ball, both, cuboid, inside_out, moved, prism, refined, round_outline};
use crate::{Checked, Counter, ensure};

/// The chunk size of the shipped store.
pub const CHUNK: usize = 1 << 22;

/// The text of an engine error.
pub fn told<T, E: std::fmt::Display>(result: Result<T, E>) -> Checked<T> {
    result.map_err(|error| error.to_string())
}

/// The default fourth stage.
#[must_use]
pub fn stage(limits: &SolidLimits) -> SolidStage {
    SolidStage {
        compiler: None,
        solver: None,
        composer: None,
        limits: *limits,
        analyser: Rc::new(RayCastAnalyser { limits: *limits }),
    }
}

/// Surroundings at the lowest memory tier, as a constrained host has them.
#[must_use]
pub fn constrained() -> Memory {
    Memory::new(MemoryTier::Minimum, QualityTier::Balanced, CHUNK)
}

/// Rounds and judges a mesh that starts at the origin.
///
/// # Errors
/// Returns the engine's refusal.
pub fn judged(mesh: &Mesh, limits: &SolidLimits) -> Checked<(Solid, Judgement)> {
    let solid = told(Solid::round(mesh, &Counter::new()))?;
    let batch = Batches::of(MemoryTier::Minimum).pairs;
    let judgement = told(judge(&solid, &limits.gate, batch, &Counter::new()))?;
    Ok((solid, judgement))
}

/// The predicates that a judgement names.
#[must_use]
pub fn failed(judgement: &Judgement) -> BTreeSet<GatePredicate> {
    judgement
        .defects
        .iter()
        .map(|defect| defect.predicate)
        .collect()
}

/// A flat sheet of two faces.
fn sheet([x, y]: [f64; 2], [a, b]: [f64; 2]) -> Mesh {
    let positions = vec![
        [x, y, 0.0],
        [x + a, y, 0.0],
        [x + a, y + b, 0.0],
        [x, y + b, 0.0],
    ];
    Mesh::inferred(positions, vec![[0, 1, 2], [0, 2, 3]])
}

/// The shape with its second and third axes exchanged and its faces looking the way they did.
fn upright(mesh: &Mesh) -> Mesh {
    let mut turned = mesh.clone();
    turned
        .positions
        .iter_mut()
        .for_each(|[_, y, z]| (*y, *z) = (-*z, *y));
    turned
}

/// Cuts the edge between two vertices at `point`, in both faces that share it.
fn cut_edge(mesh: &Mesh, [a, b]: [u32; 2], point: [f64; 3]) -> Mesh {
    let mut cut = mesh.clone();
    let new = cut.positions.len() as u32;
    cut.positions.push(point);
    let mut faces = Vec::new();
    for face in &mesh.triangles {
        match (0..3).find(|at| {
            [face[*at], face[(at + 1) % 3]] == [a, b] || [face[*at], face[(at + 1) % 3]] == [b, a]
        }) {
            Some(at) => {
                let [from, to, other] = [face[at], face[(at + 1) % 3], face[(at + 2) % 3]];
                faces.extend([[from, new, other], [new, to, other]]);
            }
            None => faces.push(*face),
        }
    }
    Mesh::inferred(cut.positions, faces)
}

/// Splits one face in three at `point`.
fn cut_face(mesh: &Mesh, face: usize, point: [f64; 3]) -> Mesh {
    let mut cut = mesh.clone();
    let new = cut.positions.len() as u32;
    cut.positions.push(point);
    let [a, b, c] = cut.triangles[face];
    cut.triangles[face] = [a, b, new];
    cut.triangles.extend([[b, c, new], [c, a, new]]);
    Mesh::inferred(cut.positions, cut.triangles)
}

/// A plate that is closed and sound but thinner than the grid of repair, so that no repair can keep it.
fn plate() -> Mesh {
    cuboid([0.0; 3], [10.0, 10.0, 0.004])
}

/// Shapes that repair cannot save, each with a defect that it must show and the words in which the gate tells it from others of its kind.
pub fn hopeless() -> Vec<(&'static str, GatePredicate, &'static str, Mesh)> {
    let lower = plate();
    let standing = moved(&upright(&sheet([0.0, 0.0], [10.0, 10.0])), [0.0, 5.0, -5.0]);
    let mut turned = sheet([0.0, 0.0], [10.0, 10.0]);
    turned.triangles[1].swap(1, 2);
    // Three sheets that hang from one edge.
    let mut fan = sheet([0.0, 0.0], [10.0, 10.0]);
    fan.positions.extend([
        [0.0, 0.0, 10.0],
        [10.0, 0.0, 10.0],
        [0.0, -10.0, 0.0],
        [10.0, -10.0, 0.0],
    ]);
    fan.triangles
        .extend([[0, 5, 1], [0, 4, 5], [0, 7, 1], [0, 6, 7]]);
    let fan = Mesh::inferred(fan.positions, fan.triangles);
    // Two shells of a plate that meet in a single vertex.
    let mut pinched = both(&lower, &moved(&lower, [10.0, 10.0, 0.004]));
    pinched.triangles.iter_mut().flatten().for_each(|vertex| {
        if *vertex == 8 {
            *vertex = 6;
        }
    });
    vec![
        (
            "an open sheet",
            GatePredicate::Watertight,
            "edges with a single face",
            sheet([0.0, 0.0], [10.0, 10.0]),
        ),
        (
            "an edge with three faces",
            GatePredicate::TwoManifold,
            "edges with more than two faces",
            fan,
        ),
        (
            "two fans at one vertex",
            GatePredicate::TwoManifold,
            "vertices join more than one fan",
            pinched,
        ),
        (
            "neighbours that look different ways",
            GatePredicate::ConsistentlyOriented,
            "edges whose faces look different ways",
            turned,
        ),
        (
            "a plate turned inside out",
            GatePredicate::ConsistentlyOriented,
            "shells look into their material",
            inside_out(&lower),
        ),
        (
            "two sheets that cross",
            GatePredicate::NoSelfIntersection,
            "pairs of faces cross or touch",
            both(&sheet([0.0, 0.0], [10.0, 10.0]), &standing),
        ),
        (
            "two plates without clearance",
            GatePredicate::NoSelfIntersection,
            "pairs of faces cross or touch",
            both(&lower, &moved(&lower, [0.0, 0.0, 0.004])),
        ),
        (
            "an edge that is too short",
            GatePredicate::NoDegenerateElement,
            "edges are too short",
            cut_edge(&lower, [0, 1], [1e-6, 0.0, 0.0]),
        ),
        (
            "a face that is too small",
            GatePredicate::NoDegenerateElement,
            "faces are too small",
            cut_edge_face(&lower),
        ),
        (
            "two vertices in one place",
            GatePredicate::NoDegenerateElement,
            "vertices lie in the place of another",
            both(&lower, &moved(&lower, [10.0, 10.0, 0.004])),
        ),
        (
            "a fold",
            GatePredicate::NoDegenerateElement,
            "are folded onto each other",
            prism(&[[0.0, 0.0], [10.0, 0.0], [0.0, 0.005]], 0.0, 10.0),
        ),
        (
            "a solid without volume",
            GatePredicate::PositiveVolume,
            "encloses no volume",
            cuboid([0.0; 3], [10.0, 10.0, 1e-8]),
        ),
    ]
}

/// A plate with a needle of a face whose sides are all long enough.
fn cut_edge_face(plate: &Mesh) -> Mesh {
    // The face on the second axis' lowest plane that holds the edge from the origin along the first axis.
    let on_edge = |face: &[u32; 3]| {
        face.contains(&0)
            && face.contains(&1)
            && face
                .iter()
                .all(|vertex| plate.positions[*vertex as usize][1] == 0.0)
    };
    let face = plate.triangles.iter().position(on_edge).unwrap_or(0);
    cut_face(plate, face, [5.0, 0.0, 1e-11])
}

/// What the gate names for each hopeless shape, before and after repair has tried.
pub type Verdicts = BTreeMap<String, [Vec<GatePredicate>; 2]>;

/// Checks that each defect of `A-012` is found and that repair cannot hide it.
///
/// # Errors
/// Names the first shape whose defect is missed or that would be exported.
pub fn gate_predicates(limits: &SolidLimits) -> Checked<Verdicts> {
    let sound = cuboid([0.0; 3], [10.0; 3]);
    let (_, judgement) = judged(&sound, limits)?;
    ensure(judgement.defects.is_empty(), || {
        format!("a cube is refused: {:?}", judgement.defects)
    })?;
    let (_, judgement) = judged(&plate(), limits)?;
    ensure(judgement.defects.is_empty(), || {
        format!("a plate is refused: {:?}", judgement.defects)
    })?;
    let hollow = both(&sound, &inside_out(&cuboid([2.0; 3], [6.0; 3])));
    let (_, judgement) = judged(&hollow, limits)?;
    ensure(judgement.defects.is_empty(), || {
        format!("a void is refused: {:?}", judgement.defects)
    })?;
    let filled = both(&sound, &cuboid([2.0; 3], [6.0; 3]));
    let (_, judgement) = judged(&filled, limits)?;
    ensure(
        failed(&judgement).contains(&GatePredicate::ConsistentlyOriented),
        || "a solid inside another passes".to_owned(),
    )?;

    let mut verdicts = Verdicts::new();
    for (name, predicate, words, mesh) in hopeless() {
        let mesh = told(mesh.placed([1.0, 0.0, 0.0, 0.0], 1.0))?;
        let (_, judgement) = judged(&mesh, limits)?;
        let before = failed(&judgement);
        ensure(before.contains(&predicate), || {
            format!("{name}: the gate names only {before:?}")
        })?;
        let mut details = judgement.defects.iter().map(|defect| &defect.detail);
        ensure(details.any(|detail| detail.contains(words)), || {
            format!(
                "{name}: the gate does not say '{words}' but {:?}",
                judgement.defects
            )
        })?;
        let context = constrained();
        let settled = told(finish(stage(limits).settle(&context, &mesh))?)?;
        let after = failed(&settled.judgement);
        ensure(!after.is_empty(), || {
            format!("{name}: it would be exported")
        })?;
        verdicts.insert(name.to_owned(), [before, after].map(Vec::from_iter));
    }
    Ok(verdicts)
}

/// Every pair of faces whose bounds overlap, found by comparing all bounds with each other.
fn all_pairs(bounds: &[Bounds]) -> BTreeSet<[u32; 2]> {
    let count = bounds.len();
    let pairs = (0..count).flat_map(|a| (a + 1..count).map(move |b| [a, b]));
    let pairs = pairs.filter(|[a, b]| bounds[*a].overlap(&bounds[*b]));
    pairs.map(|pair| pair.map(|face| face as u32)).collect()
}

/// Checks the test for self-intersection, and returns the number of pairs in the densest shape.
///
/// # Errors
/// Names the first case that is judged wrongly.
pub fn self_intersection(limits: &SolidLimits) -> Checked<u64> {
    let least = Batches::of(MemoryTier::Minimum).pairs;
    // Random faces, and a smooth surface whose neighbours all touch.
    let mut numbers = Numbers::new(137);
    let mut soup = Mesh::default();
    for face in 0..600 {
        let corner = numbers.point();
        for _ in 0..3 {
            let part = numbers.point();
            soup.positions
                .push(std::array::from_fn(|axis| corner[axis] + 0.2 * part[axis]));
        }
        soup.triangles.push([face * 3, face * 3 + 1, face * 3 + 2]);
        soup.measured.push(false);
    }
    for (name, mesh) in [("a soup", soup), ("a ball", moved(&ball(1.0, 3), [1.0; 3]))] {
        let solid = told(Solid::round(&mesh, &Counter::new()))?;
        let bounds: Vec<_> = (0..solid.triangles().len())
            .map(|face| Bounds::of(solid.corners(face)))
            .collect();
        let wanted = all_pairs(&bounds);
        let tree = told(Tree::build(bounds))?;
        for batch in [1, 7, least, Batches::of(MemoryTier::Full).pairs] {
            let (mut found, mut count, mut largest) = (BTreeSet::new(), 0, 0);
            told(tree.overlapping_pairs(batch, |pairs| {
                found.extend(pairs.iter().copied());
                count += pairs.len();
                largest = largest.max(pairs.len());
                Ok(())
            }))?;
            ensure(found == wanted && count == wanted.len(), || {
                format!(
                    "{name}: {count} pairs in batches of {batch}, where comparing all gives {}",
                    wanted.len()
                )
            })?;
            ensure(largest <= batch, || {
                format!("{name}: a batch of {largest} exceeds {batch}")
            })?;
            let judgement = told(judge(&solid, &limits.gate, batch, &Counter::new()))?;
            // Each crossing counts, so a pair that is passed over shows even where others cross too.
            let corners = |face: u32| solid.corners(face as usize);
            let meets = |[a, b]: &&[u32; 2]| {
                let triangles = [*a, *b].map(|face| solid.triangles()[face as usize]);
                faces_meet(triangles, [corners(*a), corners(*b)])
            };
            let crossing = wanted.iter().filter(meets).count();
            let mut found = judgement.defects.iter();
            let found = found.find(|defect| defect.predicate == GatePredicate::NoSelfIntersection);
            let stated = found.map_or("0 pairs", |defect| defect.detail.as_str());
            ensure(stated.starts_with(&format!("{crossing} pairs")), || {
                format!("{name}: {stated}, where {crossing} pairs cross")
            })?;
            ensure(judgement.tested_pairs == wanted.len() as u64, || {
                format!(
                    "{name}: the gate tests {} pairs of {}",
                    judgement.tested_pairs,
                    wanted.len()
                )
            })?;
        }
    }

    // A splinter that pierces one of many faces.
    let dense = moved(&ball(10.0, 7), [10.0; 3]);
    let (_, sound) = judged(&dense, limits)?;
    ensure(sound.defects.is_empty(), || {
        format!("the dense ball is refused: {:?}", sound.defects)
    })?;
    let at = dense.positions[dense.triangles[4321][0] as usize];
    let splinter = moved(&cuboid([-0.01; 3], [0.02; 3]), at);
    let (solid, pierced) = judged(&both(&dense, &splinter), limits)?;
    ensure(
        failed(&pierced).contains(&GatePredicate::NoSelfIntersection),
        || "the splinter in the dense ball is missed".to_owned(),
    )?;
    ensure(pierced.tested_pairs > dense.triangles.len() as u64, || {
        format!("only {} pairs were tested", pierced.tested_pairs)
    })?;
    // Stopped after its first batch of pairs, a sound solid must not pass either.
    let sound_solid = told(Solid::round(&dense, &Counter::new()))?;
    for (name, solid, units) in [("sound", &sound_solid, 4), ("pierced", &solid, 4)] {
        let stopped = told(judge(
            solid,
            &limits.gate,
            least,
            &Counter::stopping_after(units),
        ))?;
        ensure(!stopped.defects.is_empty(), || {
            format!("a check of the {name} ball that was stopped lets it pass")
        })?;
        ensure(stopped.tested_pairs < sound.tested_pairs, || {
            "the check was not stopped".to_owned()
        })?;
    }
    Ok(sound.tested_pairs)
}

/// A block with a fin that stands on it. The fin is `thick` across the first axis.
#[must_use]
pub fn finned(thick: f64) -> Mesh {
    let outline = [
        [0.0, 0.0],
        [20.0, 0.0],
        [20.0, 10.0],
        [10.0 + thick, 10.0],
        [10.0 + thick, 15.0],
        [10.0, 15.0],
        [10.0, 10.0],
        [0.0, 10.0],
    ];
    crate::shapes::swept(&outline, 0.0, 20.0)
}

/// Checks the measurement of walls at the constrained budget.
///
/// # Errors
/// Names the first wall that is measured wrongly.
pub fn wall_sampling(limits: &SolidLimits) -> Checked {
    let batch = Batches::of(MemoryTier::Minimum).samples;
    let report = |mesh: &Mesh, wall_min: f64, work: &Counter| {
        let context = constrained();
        let solid = told(Solid::round(mesh, &Counter::new()))?;
        let name = told(finish(write_solid(&context, &solid))?)?;
        let mut thresholds = limits.printer;
        thresholds.wall_min = wall_min;
        told(solid_engine::analysis::analyse(
            name,
            &solid,
            true,
            &thresholds,
            limits,
            batch,
            work,
        ))
    };
    let turned = |mesh: &Mesh| told(mesh.placed([0.9, 0.1, 0.3, -0.2], 1.0));
    let default = limits.printer.wall_min;
    for wall_min in [default, 1.5 * default] {
        // Walls on both sides of the threshold, as they lie and turned to no axis.
        for thick in [0.1, 0.9 * wall_min, 1.1 * wall_min, 2.0 * wall_min] {
            for mesh in [finned(thick), turned(&finned(thick))?] {
                let report = report(&mesh, wall_min, &Counter::new())?;
                let sampling = report.wall_sampling.ok_or("the report gives no samples")?;
                let found = report
                    .wall_thickness
                    .value
                    .ok_or("the report gives no thickness")?;
                ensure(
                    (found - thick).abs() <= limits.wall_error_max * wall_min,
                    || format!("a fin of {thick} is measured as {found}"),
                )?;
                let wanted = if thick < wall_min {
                    Verdict::Fail
                } else {
                    Verdict::Pass
                };
                ensure(report.wall_thickness.verdict == wanted, || {
                    format!(
                        "a fin of {thick} is judged {}",
                        report.wall_thickness.verdict
                    )
                })?;
                let widest = limits.wall_spacing_max * wall_min;
                ensure(sampling.spacing > 0.0 && sampling.spacing <= widest, || {
                    format!(
                        "the samples are {} apart, where {widest} is allowed",
                        sampling.spacing
                    )
                })?;
                // Triangles with sides of the spacing at most cover no more than this area each.
                let largest = sampling.spacing * sampling.spacing * 3.0_f64.sqrt() / 4.0;
                let faces = (0..mesh.triangles.len()).map(|face| mesh.corners(face));
                let area: f64 = faces
                    .map(|face| {
                        solid_engine::vector::length(solid_engine::vector::normal(face)) / 2.0
                    })
                    .sum();
                ensure(sampling.samples as f64 >= area / largest, || {
                    format!(
                        "{} samples cannot cover the surface at that spacing",
                        sampling.samples
                    )
                })?;
            }
        }
    }
    let whole = report(&finned(0.1), default, &Counter::new())?;
    let stopped = report(&finned(0.1), default, &Counter::stopping_after(6))?;
    ensure(
        stopped.wall_thickness.verdict == Verdict::Incomplete
            && stopped.wall_thickness.value.is_none(),
        || format!("an unfinished run gives {:?}", stopped.wall_thickness),
    )?;
    let count = |report: &core_contracts::schema::PrintabilityReport| {
        report
            .wall_sampling
            .as_ref()
            .map(|sampling| sampling.samples)
    };
    ensure(
        count(&stopped) < count(&whole) && count(&stopped) > Some(0),
        || {
            format!(
                "the unfinished run states {:?} samples of {:?}",
                count(&stopped),
                count(&whole)
            )
        },
    )
}

/// Points on the surface that each method makes, by the method's name.
pub type Surfaces = BTreeMap<String, Vec<[f64; 3]>>;

/// The spacing of the grid that the comparison of methods uses, in units of the diagonal. A coarse one keeps the stored points few and the test quick.
const COMPARED_SPACING: f64 = 1.0 / 150.0;

/// Repairs shapes by both methods, checks that each passes the gate and that both agree, and that each agrees with `known` where that is given.
///
/// # Errors
/// Names the first shape that a method spoils.
pub fn repair_methods(
    limits: &SolidLimits,
    tolerance: f64,
    known: Option<&Surfaces>,
) -> Checked<Surfaces> {
    let block = cuboid([0.0; 3], [10.0, 8.0, 6.0]);
    let shapes = [
        (
            "two blocks that cross",
            both(&block, &cuboid([5.0, 4.0, 3.0], [9.0, 7.0, 8.0])),
        ),
        (
            "a ball in a block",
            both(&block, &moved(&ball(4.0, 4), [10.0, 4.0, 3.0])),
        ),
        ("a rod", prism(&round_outline(3.0, 40), 0.0, 12.0)),
    ];
    let mut surfaces = Surfaces::new();
    for (name, mesh) in shapes {
        let diagonal = mesh.diagonal();
        let mut made = Vec::new();
        for (method, label) in [
            (Method::WindingNumber, "winding number"),
            (Method::FloodFill, "flood fill"),
        ] {
            let repaired = told(revoxelise(
                &mesh,
                method,
                COMPARED_SPACING * diagonal,
                &Counter::new(),
            ))?;
            let placed = told(repaired.placed([1.0, 0.0, 0.0, 0.0], 1.0))?;
            let (_, judgement) = judged(&placed, limits)?;
            ensure(judgement.defects.is_empty(), || {
                format!("{name} by {label}: {:?}", judgement.defects)
            })?;
            let step = (repaired.positions.len() / 400).max(1);
            let points: Vec<_> = repaired.positions.iter().step_by(step).copied().collect();
            let key = format!("{name} by {label}");
            if let Some(known) = known {
                let known = known
                    .get(&key)
                    .ok_or_else(|| format!("no native result of {key} is stored"))?;
                let apart = deviation(known, &repaired)?;
                ensure(apart <= tolerance * diagonal, || {
                    format!("{key} lies {apart} from the native result")
                })?;
            }
            surfaces.insert(key, points.clone());
            made.push((points, repaired));
        }
        if let [(first, one), (second, other)] = made.as_slice() {
            let apart = deviation(first, other)?.max(deviation(second, one)?);
            ensure(apart <= tolerance * diagonal, || {
                format!("{name}: the methods lie {apart} apart")
            })?;
        }
    }
    Ok(surfaces)
}

/// The 95th percentile of the distances from points to a surface.
///
/// # Errors
/// Returns the engine's refusal.
pub fn deviation(points: &[[f64; 3]], surface: &Mesh) -> Checked<f64> {
    let tree = told(Tree::over(
        (0..surface.triangles.len()).map(|face| surface.corners(face)),
    ))?;
    let corners = |face: u32| surface.corners(face as usize);
    let near = |point: &[f64; 3]| {
        tree.nearest(corners, *point, f64::INFINITY)
            .map(|near| near.squared.sqrt())
    };
    let mut apart: Vec<f64> = points.iter().filter_map(near).collect();
    apart.sort_by(f64::total_cmp);
    let last = (apart.len() * 95).div_ceil(100).checked_sub(1);
    let at = last.and_then(|last| apart.get(last)).copied();
    at.ok_or_else(|| "there are no points to compare".to_owned())
}

/// The digests of the files that one solid gives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digests {
    /// The digest of the 3MF file.
    #[serde(rename = "3mf")]
    pub three_mf: String,
    /// The digest of the STL file.
    pub stl: String,
}

/// The solid whose files must have the stored digests: numbers of many lengths, and a void.
///
/// # Errors
/// Returns the engine's refusal.
pub fn serialised_solid() -> Checked<Solid> {
    let outer = refined(&cuboid([0.0; 3], [30.000_001, 20.123_456, 1e-3]), 2);
    let mut mesh = both(&outer, &moved(&ball(7.0, 3), [40.0, 7.0, 7.0]));
    mesh.measured
        .iter_mut()
        .step_by(3)
        .for_each(|tag| *tag = true);
    told(Solid::round(&mesh, &Counter::new()))
}

/// Writes one solid to both formats, again and into stores that differ, and returns the digests.
///
/// # Errors
/// Fails if two files of one format differ in any byte.
pub fn serialise() -> Checked<Digests> {
    let solid = serialised_solid()?;
    let write = |format: ExportFormat, chunk: usize| -> Checked<(String, Vec<u8>)> {
        let context = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, chunk);
        let stored = told(finish(write_solid(&context, &solid))?)?;
        let written = write_file(&context, format, stored, 1 << 26);
        let (address, size, facets) = told(finish(written)?)?;
        let bytes = context.bytes(address)?;
        ensure(
            size == bytes.len() as u64 && facets == solid.triangles().len() as u64,
            || "the writer states another size than it wrote".to_owned(),
        )?;
        Ok((address.to_string(), bytes))
    };
    let mut digests = Vec::new();
    for format in [ExportFormat::ThreeMf, ExportFormat::Stl] {
        let (digest, bytes) = write(format, CHUNK)?;
        let (again, _) = write(format, CHUNK)?;
        ensure(digest == again, || {
            format!("{format}: a repeat run gives another file")
        })?;
        // A store with small chunks takes each piece at once, so nothing before it can still be changed.
        let (_, streamed) = write(format, 1 << 10)?;
        ensure(bytes == streamed, || {
            format!("{format}: a destination that cannot seek gets other bytes")
        })?;
        digests.push(digest);
    }
    let [three_mf, stl] =
        <[String; 2]>::try_from(digests).map_err(|_| "two formats give two digests")?;
    Ok(Digests { three_mf, stl })
}
