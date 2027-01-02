//! Removes the faces without area that a Boolean leaves where two dense surfaces cross.
//!
//! No vertex is added. The surface moves by no more than the longest edge that is closed, which is below what tessellation may be off by.

use std::collections::{BTreeMap, BTreeSet};

use crate::mesh::Mesh;
use crate::settings::GateLimits;
use crate::vector::{Vector, cross, distance, length, sub};
use crate::work::{EngineError, Work, finish_unit};

/// The most passes over the mesh. Each pass removes what the one before has brought next to another sliver.
const PASSES: usize = 24;

/// How many times the gate's smallest area a face has to have to be left alone, since rounding for a file changes it.
const AREA_ROOM: f64 = 100.0;

/// The longest edge, as a share of the diagonal, that is closed to remove a flat face. It is half of what tessellation may be off by.
const CLOSED: f64 = 5e-5;

/// Twice the area of a face as a vector.
fn doubled([a, b, c]: [Vector; 3]) -> Vector {
    cross(sub(b, a), sub(c, a))
}

/// The edges of a closed mesh by their ends, each with the face that runs along it.
fn owners(triangles: &[[u32; 3]]) -> BTreeMap<(u32, u32), usize> {
    let mut owners = BTreeMap::new();
    for (face, corners) in triangles.iter().enumerate() {
        for side in 0..3 {
            owners.insert((corners[side], corners[(side + 1) % 3]), face);
        }
    }
    owners
}

/// The mesh without faces whose height is below the smallest edge that the gate allows: a short edge is closed, and the long edge of a flat face is turned to the other two corners round it. A step that would leave the surface no two-manifold is not taken, and the gate judges what stays.
///
/// # Errors
/// Returns that the work was stopped.
pub fn tidy(mesh: &Mesh, limits: &GateLimits, work: &dyn Work) -> Result<Mesh, EngineError> {
    let mut positions = mesh.positions.clone();
    let mut triangles = mesh.triangles.clone();
    let reach = limits.edge_min * mesh.diagonal();
    // Twice the smallest edge leaves room for the rounding of the file.
    let short = 2.0 * reach;
    // Rounding moves a corner by up to a ten-millionth of the size, and a face this flat could turn over.
    let flat = 0.4 * reach;
    let small = 2.0 * AREA_ROOM * limits.area_min * mesh.diagonal().powi(2);
    // Edges of flat faces that no turned edge can remove.
    let mut wanted: BTreeSet<(u32, u32)> = BTreeSet::new();
    let far = CLOSED * mesh.diagonal();
    for _ in 0..PASSES {
        let mut changed = false;
        // Short edges first: both ends become one vertex.
        let mut target: Vec<u32> = (0..positions.len() as u32).collect();
        let mut held = vec![false; positions.len()];
        let mut around: Vec<Vec<u32>> = vec![Vec::new(); positions.len()];
        for [a, b, c] in &triangles {
            around[*a as usize].extend([*b, *c]);
            around[*b as usize].extend([*c, *a]);
            around[*c as usize].extend([*a, *b]);
        }
        for ring in &mut around {
            ring.sort_unstable();
            ring.dedup();
        }
        for corners in &triangles {
            for side in 0..3 {
                let (a, b) = (corners[side], corners[(side + 1) % 3]);
                let (one, two) = (a as usize, b as usize);
                let apart = distance(positions[one], positions[two]);
                if a > b || !(apart < short || wanted.contains(&(a, b))) {
                    continue;
                }
                let near = || around[one].iter().chain(&around[two]);
                // The two ends may share only the corners opposite the edge, and nothing nearby has moved in this pass.
                let shared = around[one]
                    .iter()
                    .filter(|other| around[two].binary_search(other).is_ok());
                if shared.count() == 2 && !near().any(|other| held[*other as usize]) {
                    target[two] = a;
                    for other in near() {
                        held[*other as usize] = true;
                    }
                    changed = true;
                }
            }
        }
        if changed {
            triangles = triangles
                .iter()
                .map(|corners| corners.map(|corner| target[corner as usize]))
                .filter(|[a, b, c]| a != b && b != c && c != a)
                .collect();
        }
        wanted.clear();
        // Then flat faces: their long edge is replaced by the one across it.
        let edges = owners(&triangles);
        let mut used = vec![false; triangles.len()];
        // Two turned edges in one pass must not become the same one.
        let mut made: BTreeSet<(u32, u32)> = BTreeSet::new();
        for face in 0..triangles.len() {
            if used[face] {
                continue;
            }
            let at = |corner: u32| positions[corner as usize];
            let corners = triangles[face];
            let sides: [f64; 3] = std::array::from_fn(|side| {
                distance(at(corners[side]), at(corners[(side + 1) % 3]))
            });
            let Some(side) = (0..3).max_by(|a, b| sides[*a].total_cmp(&sides[*b])) else {
                continue;
            };
            let twice = length(doubled(corners.map(at)));
            let height = twice / sides[side].max(f64::MIN_POSITIVE);
            if height >= flat && twice >= small {
                continue;
            }
            let (a, b, c) = (
                corners[side],
                corners[(side + 1) % 3],
                corners[(side + 2) % 3],
            );
            let mut close = || {
                let Some(least) = (0..3).min_by(|a, b| sides[*a].total_cmp(&sides[*b])) else {
                    return;
                };
                if sides[least] < far {
                    let ends = [corners[least], corners[(least + 1) % 3]];
                    wanted.insert((ends[0].min(ends[1]), ends[0].max(ends[1])));
                }
            };
            let Some(&other) = edges.get(&(b, a)) else {
                continue;
            };
            if used[other] || other == face {
                continue;
            }
            let Some(&d) = triangles[other]
                .iter()
                .find(|corner| **corner != a && **corner != b)
            else {
                continue;
            };
            let across = (c.min(d), c.max(d));
            let there = edges.contains_key(&(c, d)) || edges.contains_key(&(d, c));
            if there || made.contains(&across) {
                close();
                continue;
            }
            let normal = doubled(triangles[other].map(at));
            let turned = [[c, a, d], [c, d, b]];
            let keeps = |corners: [u32; 3]| {
                let own = doubled(corners.map(at));
                let along: f64 = (0..3).map(|axis| own[axis] * normal[axis]).sum();
                along >= 0.0
            };
            if turned.into_iter().all(keeps) {
                triangles[face] = turned[0];
                triangles[other] = turned[1];
                used[face] = true;
                used[other] = true;
                made.insert(across);
                changed = true;
            } else {
                close();
            }
        }
        finish_unit(work)?;
        if !changed && wanted.is_empty() {
            break;
        }
    }
    // Vertices that no face uses go, and the others keep their order.
    let mut kept = vec![u32::MAX; positions.len()];
    for corner in triangles.iter().flatten() {
        kept[*corner as usize] = 0;
    }
    let mut next = 0;
    let mut at = 0;
    positions.retain(|_| {
        let own = kept[at] != u32::MAX;
        if own {
            kept[at] = next;
            next += 1;
        }
        at += 1;
        own
    });
    for corners in &mut triangles {
        *corners = corners.map(|corner| kept[corner as usize]);
    }
    Ok(Mesh::inferred(positions, triangles))
}
