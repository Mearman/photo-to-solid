//! Shapes with known measures.

use std::collections::BTreeMap;

use solid_engine::mesh::Mesh;
use solid_engine::vector::{Vector, add, scale, unit};

/// Twice the signed area of a triangle in the plane.
fn turn([ax, ay]: [f64; 2], [bx, by]: [f64; 2], [cx, cy]: [f64; 2]) -> f64 {
    (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
}

/// The triangles inside an anticlockwise outline without crossings, by cutting off one ear after another.
fn filled(outline: &[[f64; 2]]) -> Vec<[u32; 3]> {
    let mut left: Vec<usize> = (0..outline.len()).collect();
    let mut triangles = Vec::new();
    while left.len() > 3 {
        let count = left.len();
        let ear = (0..count).find(|at| {
            let [a, b, c] = [
                left[(at + count - 1) % count],
                left[*at],
                left[(at + 1) % count],
            ];
            let [p, q, r] = [outline[a], outline[b], outline[c]];
            let holds = |point: [f64; 2]| {
                turn(p, q, point) >= 0.0 && turn(q, r, point) >= 0.0 && turn(r, p, point) >= 0.0
            };
            let mut others = left.iter().filter(|other| ![a, b, c].contains(other));
            turn(p, q, r) > 0.0 && !others.any(|other| holds(outline[*other]))
        });
        // An outline without crossings always has an ear.
        let Some(at) = ear else { break };
        let corners = [
            left[(at + count - 1) % count],
            left[at],
            left[(at + 1) % count],
        ];
        triangles.push(corners.map(|corner| corner as u32));
        left.remove(at);
    }
    if let [a, b, c] = left[..] {
        triangles.push([a as u32, b as u32, c as u32]);
    }
    triangles
}

/// A solid between two copies of an outline, one at each height. The outline runs anticlockwise and does not cross itself.
#[must_use]
pub fn prism(outline: &[[f64; 2]], low: f64, high: f64) -> Mesh {
    let count = outline.len() as u32;
    let ring = |z: f64| outline.iter().map(move |[x, y]| [*x, *y, z]);
    let positions = ring(low).chain(ring(high)).collect();
    let mut triangles = Vec::new();
    for [a, b, c] in filled(outline) {
        triangles.push([a, c, b]);
        triangles.push([count + a, count + b, count + c]);
    }
    for at in 0..count {
        let next = (at + 1) % count;
        triangles.push([at, next, count + next]);
        triangles.push([at, count + next, count + at]);
    }
    Mesh::inferred(positions, triangles)
}

/// A box from one corner with the given sides.
#[must_use]
pub fn cuboid([x, y, z]: Vector, [a, b, c]: Vector) -> Mesh {
    let outline = [[x, y], [x + a, y], [x + a, y + b], [x, y + b]];
    prism(&outline, z, z + c)
}

/// The two shapes in one mesh, with vertices of their own.
#[must_use]
pub fn both(first: &Mesh, second: &Mesh) -> Mesh {
    let mut joined = first.clone();
    let shift = first.positions.len() as u32;
    joined.positions.extend(&second.positions);
    let moved = second.triangles.iter();
    joined
        .triangles
        .extend(moved.map(|face| face.map(|vertex| vertex + shift)));
    joined.measured.extend(&second.measured);
    joined
}

/// The shape with its faces turned inside out.
#[must_use]
pub fn inside_out(mesh: &Mesh) -> Mesh {
    let mut turned = mesh.clone();
    turned.triangles.iter_mut().for_each(|face| face.swap(1, 2));
    turned
}

/// The shape somewhere else.
#[must_use]
pub fn moved(mesh: &Mesh, by: Vector) -> Mesh {
    let mut moved = mesh.clone();
    moved
        .positions
        .iter_mut()
        .for_each(|point| *point = add(*point, by));
    moved
}

/// The shape without the faces that `drop` chooses by index.
#[must_use]
pub fn without(mesh: &Mesh, drop: impl Fn(usize) -> bool) -> Mesh {
    let mut left = mesh.clone();
    let kept = |face: &usize| !drop(*face);
    left.triangles = (0..mesh.triangles.len())
        .filter(kept)
        .map(|face| mesh.triangles[face])
        .collect();
    left.measured = (0..mesh.triangles.len())
        .filter(kept)
        .map(|face| mesh.measured[face])
        .collect();
    left
}

/// The same surface with every face cut into four, `times` over.
#[must_use]
pub fn refined(mesh: &Mesh, times: usize) -> Mesh {
    let mut fine = mesh.clone();
    for _ in 0..times {
        let mut middles: BTreeMap<[u32; 2], u32> = BTreeMap::new();
        let mut positions = fine.positions.clone();
        let mut triangles = Vec::with_capacity(fine.triangles.len() * 4);
        let mut measured = Vec::with_capacity(fine.triangles.len() * 4);
        for (face, [a, b, c]) in fine.triangles.iter().enumerate() {
            let mut middle = |from: u32, to: u32| {
                *middles
                    .entry([from.min(to), from.max(to)])
                    .or_insert_with(|| {
                        let ends = add(positions[from as usize], positions[to as usize]);
                        positions.push(scale(ends, 0.5));
                        positions.len() as u32 - 1
                    })
            };
            let (ab, bc, ca) = (middle(*a, *b), middle(*b, *c), middle(*c, *a));
            triangles.extend([[*a, ab, ca], [ab, *b, bc], [ca, bc, *c], [ab, bc, ca]]);
            measured.extend([fine.measured[face]; 4]);
        }
        fine = Mesh {
            positions,
            triangles,
            measured,
        };
    }
    fine
}

/// A ball round the origin: an octahedron whose faces are cut `times` over and pushed out.
#[must_use]
pub fn ball(radius: f64, times: usize) -> Mesh {
    let positions = vec![
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let triangles = vec![
        [0, 2, 4],
        [2, 1, 4],
        [1, 3, 4],
        [3, 0, 4],
        [2, 0, 5],
        [1, 2, 5],
        [3, 1, 5],
        [0, 3, 5],
    ];
    let mut ball = refined(&Mesh::inferred(positions, triangles), times);
    for point in &mut ball.positions {
        *point = scale(unit(*point).unwrap_or(*point), radius);
    }
    ball
}

/// A regular outline round the origin with the given number of corners.
#[must_use]
pub fn round_outline(radius: f64, corners: usize) -> Vec<[f64; 2]> {
    let corner = |at: usize| {
        let angle = at as f64 * std::f64::consts::TAU / corners as f64;
        [radius * angle.cos(), radius * angle.sin()]
    };
    (0..corners).map(corner).collect()
}

/// An outline swept along the second axis: each corner gives the first and the third coordinate. The outline runs anticlockwise when the second axis points away from the viewer.
#[must_use]
pub fn swept(outline: &[[f64; 2]], low: f64, high: f64) -> Mesh {
    let mut swept = prism(outline, low, high);
    // The quarter turn about the first axis takes the third axis to the negative second one.
    for point in &mut swept.positions {
        *point = [point[0], low + high - point[2], point[1]];
    }
    swept
}
