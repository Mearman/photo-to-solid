//! Solidifying repair (`A-042`, `A-139`): the input is measured on a grid, turned into a closed field by winding number or flood fill, and extracted again.

use std::cell::OnceCell;

use crate::extraction::{CORNERS, MARGIN, Marcher};
use crate::mesh::{Mesh, NumberMap};
use crate::provenance;
use crate::settings::SolidLimits;
use crate::spatial::{Moments, Tree};
use crate::vector::{
    Vector, add, centre, cross, distance, dot, length, nearest_on_triangle, normal, pieces, scale,
    sub, towards,
};
use crate::work::{EngineError, Work, filled, finish_unit, room};

/// How inside is told from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Inside is where the surface winds round more than half a time. It closes openings, and needs faces that look one way.
    WindingNumber,
    /// Inside is what cannot be reached from outside without crossing the surface. It needs no orientation, and closes no opening.
    FloodFill,
}

/// What repair made.
#[derive(Clone, Debug, PartialEq)]
pub struct Repaired {
    /// The new surface with its tags.
    pub mesh: Mesh,
    /// The method that the input allowed.
    pub method: Method,
    /// A point of the input that can be reached from outside and lies farther from the new surface than repair may move it.
    pub moved: Option<Vector>,
}

/// The largest number of samples of a repair grid.
const SAMPLES_MAX: usize = 1 << 28;

/// The number of samples along each side of a block, which is the piece in which distances are stored.
const BLOCK: usize = 8;

/// The number of faces, blocks of samples, or pieces of the surface that make one work unit.
pub const REPAIR_BATCH: usize = 1 << 14;

/// Repairs a mesh. It uses winding numbers if the faces can be made to look one way, and flood fill otherwise.
///
/// # Errors
/// Returns [`EngineError::Input`] for a mesh without a surface or one that repair leaves without a solid, or the refusal of the host or of `work`.
pub fn repair(
    input: &Mesh,
    limits: &SolidLimits,
    work: &dyn Work,
) -> Result<Repaired, EngineError> {
    input.check()?;
    let reach = limits.repair_deviation_max * input.diagonal();
    let welded = weld(input, limits.gate.edge_min * input.diagonal())?;
    let oriented = orient(&welded)?;
    let (surface, method) = match &oriented {
        Some(oriented) => (oriented, Method::WindingNumber),
        None => (&welded, Method::FloodFill),
    };
    let mut mesh = revoxelise(surface, method, reach, work)?;
    let moved = moved_too_far(&welded, &mesh, reach, work)?;
    let spacing = limits.support_depth_max * input.diagonal();
    provenance::carry(input, &mut mesh, spacing, reach, work)?;
    Ok(Repaired {
        mesh,
        method,
        moved,
    })
}

/// Turns a surface into the boundary of a closed field on a grid of the given spacing. The faces of the result are `inferred`.
///
/// # Errors
/// As for [`repair`].
pub fn revoxelise(
    surface: &Mesh,
    method: Method,
    spacing: f64,
    work: &dyn Work,
) -> Result<Mesh, EngineError> {
    let grid = Grid::round(surface, spacing, 0.0)?;
    let distances = Distances::measure(surface, &grid, grid.spacing * CELL_DIAGONAL, work)?;
    match method {
        Method::WindingNumber => {
            let corners = |face: u32| surface.corners(face as usize);
            let tree = Tree::over((0..surface.triangles.len()).map(|face| surface.corners(face)))?;
            let moments = tree.moments(corners)?;
            let winding = Winding {
                surface,
                tree,
                moments,
                known: NumberMap::default(),
            };
            surface_of(&grid, &distances, winding, work)
        }
        Method::FloodFill => {
            let reached = Reached::flood(&grid, &Walls::raise(surface, &grid, work)?, work)?;
            surface_of(&grid, &distances, Filled(&reached), work)
        }
    }
}

/// Rebuilds a surface as a shell with some thickness, whose inside is filled. `wall` is the thickness that the walls should have at least, where the scale is known.
///
/// # Errors
/// As for [`repair`].
pub fn thicken(
    input: &Mesh,
    limits: &SolidLimits,
    wall: Option<f64>,
    work: &dyn Work,
) -> Result<Mesh, EngineError> {
    /// The cells that the half thickness spans at least and at most.
    const CELLS: [f64; 2] = [2.0, 8.0];
    input.check()?;
    let diagonal = input.diagonal();
    let welded = weld(input, limits.gate.edge_min * diagonal)?;
    let least = 2.0 * limits.repair_deviation_max * diagonal;
    let half = (wall.unwrap_or(0.0) / 2.0).max(CELLS[0] * least);
    let grid = Grid::round(&welded, least.max(half / CELLS[1]), half)?;
    let distances = Distances::measure(&welded, &grid, half + grid.spacing * CELL_DIAGONAL, work)?;
    let shell = Shell {
        distances: &distances,
        half,
    };
    let reached = Reached::flood(&grid, &shell, work)?;
    let thickened = Thickened {
        reached: &reached,
        half,
    };
    let mut mesh = surface_of(&grid, &distances, thickened, work)?;
    let (spacing, reach) = (
        limits.support_depth_max * diagonal,
        limits.repair_deviation_max * diagonal,
    );
    provenance::carry(input, &mut mesh, spacing, reach, work)?;
    Ok(mesh)
}

/// Joins vertices within `apart` of each other, and removes faces that lose a side by it or repeat another.
///
/// # Errors
/// Returns [`EngineError::Input`] if no face is left, or the host's refusal.
pub fn weld(mesh: &Mesh, apart: f64) -> Result<Mesh, EngineError> {
    let cell = if apart > 0.0 {
        apart
    } else {
        f64::MIN_POSITIVE
    };
    let origin = mesh.bounds().map_or([0.0; 3], |[low, _]| low);
    let mut held: NumberMap<[i64; 3], Vec<u32>> = NumberMap::default();
    let mut names: Vec<u32> = room(mesh.positions.len())?;
    let mut welded = Mesh::default();
    for point in &mesh.positions {
        let place: [i64; 3] =
            std::array::from_fn(|axis| ((point[axis] - origin[axis]) / cell).floor() as i64);
        let found = (0..27).find_map(|step| {
            let beside = [
                place[0].saturating_add(step % 3 - 1),
                place[1].saturating_add(step / 3 % 3 - 1),
                place[2].saturating_add(step / 9 - 1),
            ];
            let near = |own: &&u32| distance(welded.positions[**own as usize], *point) <= apart;
            held.get(&beside)
                .and_then(|own| own.iter().find(near))
                .copied()
        });
        names.push(found.unwrap_or_else(|| {
            let name = welded.positions.len() as u32;
            welded.positions.push(*point);
            held.entry(place).or_default().push(name);
            name
        }));
    }
    let mut seen: NumberMap<[u32; 3], ()> = NumberMap::default();
    for (face, triangle) in mesh.triangles.iter().enumerate() {
        let corners = triangle.map(|vertex| names[vertex as usize]);
        let points = corners.map(|vertex| welded.positions[vertex as usize]);
        let mut sorted = corners;
        sorted.sort_unstable();
        let [a, b, c] = sorted;
        if a == b || b == c || length(normal(points)) == 0.0 || seen.insert(sorted, ()).is_some() {
            continue;
        }
        welded.triangles.push(corners);
        welded.measured.push(mesh.measured[face]);
    }
    if welded.triangles.is_empty() {
        return Err(EngineError::Input("the mesh has no surface".to_owned()));
    }
    Ok(welded)
}

/// Turns faces so that neighbours look the same way and each shell looks outwards, or returns `None` if no choice does that.
///
/// # Errors
/// Returns the host's refusal.
pub fn orient(mesh: &Mesh) -> Result<Option<Mesh>, EngineError> {
    let count = mesh.triangles.len();
    let mut sides: Vec<(u64, u32, bool)> = room(count * 3)?;
    for (face, [a, b, c]) in mesh.triangles.iter().enumerate() {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            let edge = u64::from(*from.min(to)) << 32 | u64::from(*from.max(to));
            sides.push((edge, face as u32, from < to));
        }
    }
    sides.sort_unstable();
    let mut beside: Vec<Vec<(u32, bool)>> = room(count)?;
    beside.resize(count, Vec::new());
    for pair in sides.chunk_by(|a, b| a.0 == b.0) {
        if let [(_, a, forward), (_, b, other)] = pair {
            // Two faces that look the same way run along their common edge in opposite directions.
            let against = forward == other;
            beside[*a as usize].push((*b, against));
            beside[*b as usize].push((*a, against));
        }
    }
    let mut part = vec![u32::MAX; count];
    let mut turned = vec![false; count];
    let mut parts = 0;
    for start in 0..count {
        if part[start] != u32::MAX {
            continue;
        }
        part[start] = parts;
        let mut open = vec![start];
        while let Some(face) = open.pop() {
            for (other, against) in &beside[face] {
                let (other, wanted) = (*other as usize, turned[face] ^ against);
                if part[other] == u32::MAX {
                    part[other] = parts;
                    turned[other] = wanted;
                    open.push(other);
                } else if turned[other] != wanted {
                    return Ok(None);
                }
            }
        }
        parts += 1;
    }
    let mut result = mesh.clone();
    // The way in which more of a part's area looked is kept, so that an inner shell stays a void.
    let mut kept = vec![0.0; parts as usize];
    for face in 0..count {
        let area = length(normal(mesh.corners(face)));
        kept[part[face] as usize] += if turned[face] { -area } else { area };
    }
    for face in 0..count {
        if turned[face] ^ (kept[part[face] as usize] < 0.0) {
            result.triangles[face].swap(1, 2);
        }
    }
    face_outwards(&mut result, &part, parts as usize)?;
    // Where more than two faces share an edge, as many have to run one way as the other.
    let balance = |around: &[(u64, u32, bool)]| -> i64 {
        let ways = around.iter().map(|(edge, face, _)| {
            let [a, b, c] = result.triangles[*face as usize];
            let low = (edge >> 32) as u32;
            let high = *edge as u32;
            let forward = [(a, b), (b, c), (c, a)].contains(&(low, high));
            if forward { 1 } else { -1 }
        });
        ways.sum()
    };
    let mut around = sides.chunk_by(|a, b| a.0 == b.0);
    let balanced = around.all(|faces| faces.len() <= 2 || balance(faces) == 0);
    Ok(balanced.then_some(result))
}

/// Turns each part that looks inwards, unless it lies inside another part, where it bounds a void.
fn face_outwards(mesh: &mut Mesh, part: &[u32], parts: usize) -> Result<(), EngineError> {
    let mut faces: Vec<Vec<u32>> = room(parts)?;
    faces.resize(parts, Vec::new());
    for (face, own) in part.iter().enumerate() {
        faces[*own as usize].push(face as u32);
    }
    let volume = |mesh: &Mesh, own: &[u32]| -> f64 {
        // An open part has a volume only from some point, so its own middle is taken.
        let from = own.iter().fold([0.0; 3], |sum, face| {
            add(sum, centre(mesh.corners(*face as usize)))
        });
        let from = scale(from, 1.0 / own.len() as f64);
        own.iter()
            .map(|face| {
                let [a, b, c] = mesh.corners(*face as usize).map(|corner| sub(corner, from));
                dot(a, cross(b, c))
            })
            .sum()
    };
    let inwards: Vec<usize> = (0..parts)
        .filter(|own| volume(mesh, &faces[*own]) < 0.0)
        .collect();
    for own in inwards {
        let point = mesh.corners(faces[own][0] as usize)[0];
        let others = (0..mesh.triangles.len()).filter(|face| part[*face] as usize != own);
        let wound: f64 = others
            .map(|face| crate::vector::solid_angle(point, mesh.corners(face)))
            .sum();
        if wound.abs() < 0.5 {
            for face in &faces[own] {
                mesh.triangles[*face as usize].swap(1, 2);
            }
        }
    }
    Ok(())
}

/// The longest distance inside a cell, in units of its side.
const CELL_DIAGONAL: f64 = 1.733;

/// The grid on which a surface is measured.
struct Grid {
    origin: Vector,
    spacing: f64,
    size: [usize; 3],
}

impl Grid {
    /// A grid that leaves at least two cells free round everything within `margin` of the surface.
    fn round(surface: &Mesh, spacing: f64, margin: f64) -> Result<Self, EngineError> {
        /// Where the first sample lies in its cell. An odd share along each axis keeps samples off the faces of shapes with round measures.
        const SHIFT: Vector = [0.381_966, 0.414_214, 0.324_717];
        let Some([low, high]) = surface.bounds().filter(|_| spacing > 0.0) else {
            return Err(EngineError::Input("the mesh has no extent".to_owned()));
        };
        let free = margin + 3.0 * spacing;
        let size = [0, 1, 2]
            .map(|axis| ((high[axis] - low[axis] + 2.0 * free) / spacing).ceil() as usize + 2);
        let count = size
            .iter()
            .try_fold(1_usize, |count, side| count.checked_mul(*side));
        if count.is_none_or(|count| count > SAMPLES_MAX) {
            return Err(EngineError::Input(
                "the mesh needs a finer grid than repair can hold".to_owned(),
            ));
        }
        Ok(Self {
            origin: std::array::from_fn(|axis| low[axis] - free + SHIFT[axis] * spacing),
            spacing,
            size,
        })
    }

    const fn count(&self) -> usize {
        self.size[0] * self.size[1] * self.size[2]
    }

    const fn index(&self, [x, y, z]: [usize; 3]) -> usize {
        (z * self.size[1] + y) * self.size[0] + x
    }

    const fn place(&self, index: usize) -> [usize; 3] {
        let (row, x) = (index / self.size[0], index % self.size[0]);
        [x, row % self.size[1], row / self.size[1]]
    }

    fn point(&self, at: [usize; 3]) -> Vector {
        std::array::from_fn(|axis| self.origin[axis] + at[axis] as f64 * self.spacing)
    }

    /// The samples between two corners, clipped to the grid.
    fn covering(&self, low: Vector, high: Vector) -> [std::ops::RangeInclusive<usize>; 3] {
        std::array::from_fn(|axis| {
            let last = self.size[axis] as f64 - 1.0;
            let at = |value: f64| (value - self.origin[axis]) / self.spacing;
            let from = at(low[axis]).ceil().clamp(0.0, last) as usize;
            from..=at(high[axis]).floor().clamp(0.0, last) as usize
        })
    }
}

/// The distance to the surface at every sample near to it.
struct Distances {
    blocks: [usize; 3],
    /// For each block of the grid, where its distances are kept.
    table: Vec<u32>,
    kept: Vec<[f32; BLOCK * BLOCK * BLOCK]>,
}

impl Distances {
    fn measure(
        surface: &Mesh,
        grid: &Grid,
        reach: f64,
        work: &dyn Work,
    ) -> Result<Self, EngineError> {
        let blocks = grid.size.map(|side| side.div_ceil(BLOCK));
        let mut own = Self {
            blocks,
            table: filled(blocks[0] * blocks[1] * blocks[2], u32::MAX)?,
            kept: Vec::new(),
        };
        let margin = [reach; 3];
        for face in 0..surface.triangles.len() {
            pieces(surface.corners(face), 8.0 * grid.spacing, &mut |piece| {
                let [a, b, c] = piece;
                let low = std::array::from_fn(|axis| a[axis].min(b[axis]).min(c[axis]));
                let high = std::array::from_fn(|axis| a[axis].max(b[axis]).max(c[axis]));
                let [xs, ys, zs] = grid.covering(sub(low, margin), add(high, margin));
                for z in zs {
                    for y in ys.clone() {
                        for x in xs.clone() {
                            let point = grid.point([x, y, z]);
                            let apart = distance(point, nearest_on_triangle(point, piece));
                            if apart <= reach {
                                own.lower([x, y, z], apart as f32);
                            }
                        }
                    }
                }
            });
            if (face + 1) % REPAIR_BATCH == 0 {
                finish_unit(work)?;
            }
        }
        finish_unit(work)?;
        Ok(own)
    }

    fn slot(&self, at: [usize; 3]) -> (usize, usize) {
        let [bx, by, bz] = at.map(|part| part / BLOCK);
        let [x, y, z] = at.map(|part| part % BLOCK);
        (
            (bz * self.blocks[1] + by) * self.blocks[0] + bx,
            (z * BLOCK + y) * BLOCK + x,
        )
    }

    fn lower(&mut self, at: [usize; 3], value: f32) {
        let (block, within) = self.slot(at);
        if self.table[block] == u32::MAX {
            self.table[block] = self.kept.len() as u32;
            self.kept.push([f32::INFINITY; BLOCK * BLOCK * BLOCK]);
        }
        let kept = &mut self.kept[self.table[block] as usize][within];
        *kept = kept.min(value);
    }

    /// The distance at a sample, or infinity if it is beyond the reach.
    fn at(&self, at: [usize; 3]) -> f64 {
        let (block, within) = self.slot(at);
        match self.table[block] {
            u32::MAX => f64::INFINITY,
            kept => f64::from(self.kept[kept as usize][within]),
        }
    }
}

/// One bit for each sample.
struct Bits(Vec<u64>);

impl Bits {
    fn new(count: usize) -> Result<Self, EngineError> {
        filled(count.div_ceil(64), 0).map(Self)
    }

    fn get(&self, index: usize) -> bool {
        self.0[index / 64] >> (index % 64) & 1 == 1
    }

    fn set(&mut self, index: usize) {
        self.0[index / 64] |= 1 << (index % 64);
    }
}

/// What stops a flood between a sample and the next one along an axis.
trait Barrier {
    /// Whether the flood cannot pass from the sample at `at` to the next one along `axis`.
    fn blocks(&self, grid: &Grid, at: [usize; 3], axis: usize) -> bool;
}

/// The steps between neighbouring samples that cross the surface.
struct Walls([Bits; 3]);

impl Walls {
    fn raise(surface: &Mesh, grid: &Grid, work: &dyn Work) -> Result<Self, EngineError> {
        /// How far beyond its edges, and beyond a sample, a face still blocks, in cells. Without it a flood could slip between two faces.
        const TIGHT: f64 = 1e-6;
        let count = grid.count();
        let mut walls = Self([Bits::new(count)?, Bits::new(count)?, Bits::new(count)?]);
        for face in 0..surface.triangles.len() {
            pieces(surface.corners(face), 8.0 * grid.spacing, &mut |piece| {
                let cells = piece.map(|corner| -> Vector {
                    std::array::from_fn(|axis| (corner[axis] - grid.origin[axis]) / grid.spacing)
                });
                let facing = normal(cells);
                for axis in 0..3 {
                    if facing[axis] == 0.0 {
                        continue;
                    }
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let ends = |along: usize| {
                        let parts = cells.map(|cell| cell[along]);
                        let low = parts[0].min(parts[1]).min(parts[2]) - TIGHT;
                        let high = parts[0].max(parts[1]).max(parts[2]) + TIGHT;
                        low.ceil() as usize..=high.floor() as usize
                    };
                    for i in ends(u) {
                        for j in ends(v) {
                            let mut line = [0.0; 3];
                            line[u] = i as f64;
                            line[v] = j as f64;
                            let share = |from: usize, to: usize| {
                                let (a, b) = (cells[from], cells[to]);
                                ((a[u] - line[u]) * (b[v] - line[v])
                                    - (a[v] - line[v]) * (b[u] - line[u]))
                                    / facing[axis]
                            };
                            let shares = [share(1, 2), share(2, 0), share(0, 1)];
                            if shares.iter().any(|share| *share < -TIGHT) {
                                continue;
                            }
                            let depth: f64 = (0..3)
                                .map(|corner| shares[corner] * cells[corner][axis])
                                .sum();
                            for near in [depth - TIGHT, depth + TIGHT] {
                                let mut at = [0; 3];
                                at[u] = i;
                                at[v] = j;
                                at[axis] = near.floor() as usize;
                                walls.0[axis].set(grid.index(at));
                            }
                        }
                    }
                }
            });
            if (face + 1) % REPAIR_BATCH == 0 {
                finish_unit(work)?;
            }
        }
        finish_unit(work)?;
        Ok(walls)
    }
}

impl Barrier for Walls {
    fn blocks(&self, grid: &Grid, at: [usize; 3], axis: usize) -> bool {
        self.0[axis].get(grid.index(at))
    }
}

/// Everything within half the thickness of a shell.
struct Shell<'a> {
    distances: &'a Distances,
    half: f64,
}

impl Barrier for Shell<'_> {
    fn blocks(&self, _: &Grid, at: [usize; 3], axis: usize) -> bool {
        let mut next = at;
        next[axis] += 1;
        self.distances.at(at) <= self.half || self.distances.at(next) <= self.half
    }
}

/// The samples that can be reached from outside.
struct Reached(Bits);

impl Reached {
    /// Floods the grid from its first corner, row by row.
    fn flood(grid: &Grid, barrier: &impl Barrier, work: &dyn Work) -> Result<Self, EngineError> {
        let mut reached = Bits::new(grid.count())?;
        let mut open = vec![[0; 3]];
        let mut rows = 0_usize;
        while let Some([start, y, z]) = open.pop() {
            if reached.get(grid.index([start, y, z])) {
                continue;
            }
            let mut from = start;
            while from > 0 && !barrier.blocks(grid, [from - 1, y, z], 0) {
                from -= 1;
            }
            let mut to = start;
            while to + 1 < grid.size[0] && !barrier.blocks(grid, [to, y, z], 0) {
                to += 1;
            }
            for x in from..=to {
                reached.set(grid.index([x, y, z]));
            }
            let mut beside = |row: Option<[usize; 2]>, wall: [usize; 2], axis: usize| {
                let Some([y, z]) = row else { return };
                let mut running = false;
                for x in from..=to {
                    let free = !barrier.blocks(grid, [x, wall[0], wall[1]], axis)
                        && !reached.get(grid.index([x, y, z]));
                    if free && !running {
                        open.push([x, y, z]);
                    }
                    // A wall along the row can part two pieces of it, so each piece gets a start of its own.
                    running = free && !(x < to && barrier.blocks(grid, [x, y, z], 0));
                }
            };
            beside(
                y.checked_sub(1).map(|y| [y, z]),
                [y.saturating_sub(1), z],
                1,
            );
            beside((y + 1 < grid.size[1]).then_some([y + 1, z]), [y, z], 1);
            beside(
                z.checked_sub(1).map(|z| [y, z]),
                [y, z.saturating_sub(1)],
                2,
            );
            beside((z + 1 < grid.size[2]).then_some([y, z + 1]), [y, z], 2);
            rows += 1;
            if rows.is_multiple_of(REPAIR_BATCH) {
                finish_unit(work)?;
            }
        }
        finish_unit(work)?;
        Ok(Self(reached))
    }
}

/// Tells inside from outside, and where between two samples the surface runs.
trait Interior {
    /// Whether a sample lies inside.
    fn inside(&mut self, grid: &Grid, at: [usize; 3]) -> bool;

    /// How far from a sample inside to one outside the surface runs, given their distances to the input.
    fn share(&mut self, grid: &Grid, ends: [[usize; 3]; 2], distances: [f64; 2], apart: f64)
    -> f64;
}

/// The share of the way at which two distances to one surface meet, if the surface can run between the two samples.
fn between(distances: [f64; 2], apart: f64) -> Option<f64> {
    let whole = distances[0] + distances[1];
    // The two distances to a surface that crosses the way sum to no more than its length. The factor allows for the rounding to `f32`.
    (whole > 0.0 && whole <= apart * 1.000_01).then(|| distances[0] / whole)
}

struct Winding<'a> {
    surface: &'a Mesh,
    tree: Tree,
    moments: Moments,
    known: NumberMap<u64, f64>,
}

impl Winding<'_> {
    fn at(&mut self, grid: &Grid, at: [usize; 3]) -> f64 {
        let (surface, tree, moments) = (self.surface, &self.tree, &self.moments);
        *self.known.entry(grid.index(at) as u64).or_insert_with(|| {
            tree.winding(
                moments,
                |face| surface.corners(face as usize),
                grid.point(at),
            )
        })
    }
}

impl Interior for Winding<'_> {
    fn inside(&mut self, grid: &Grid, at: [usize; 3]) -> bool {
        self.at(grid, at) > 0.5
    }

    fn share(
        &mut self,
        grid: &Grid,
        ends: [[usize; 3]; 2],
        distances: [f64; 2],
        apart: f64,
    ) -> f64 {
        between(distances, apart).unwrap_or_else(|| {
            // Across an opening there is no surface, and the winding number passes one half without a jump.
            let [inner, outer] = ends.map(|end| self.at(grid, end));
            (inner - 0.5) / (inner - outer)
        })
    }
}

struct Filled<'a>(&'a Reached);

impl Interior for Filled<'_> {
    fn inside(&mut self, grid: &Grid, at: [usize; 3]) -> bool {
        !self.0.0.get(grid.index(at))
    }

    fn share(&mut self, _: &Grid, _: [[usize; 3]; 2], distances: [f64; 2], apart: f64) -> f64 {
        between(distances, apart).unwrap_or(0.5)
    }
}

struct Thickened<'a> {
    reached: &'a Reached,
    half: f64,
}

impl Interior for Thickened<'_> {
    fn inside(&mut self, grid: &Grid, at: [usize; 3]) -> bool {
        !self.reached.0.get(grid.index(at))
    }

    fn share(&mut self, _: &Grid, _: [[usize; 3]; 2], [inner, outer]: [f64; 2], _: f64) -> f64 {
        let share = (self.half - inner) / (outer - inner);
        if share.is_finite() { share } else { 0.5 }
    }
}

/// Follows the boundary between inside and outside through the grid, from every cell near the input.
fn surface_of(
    grid: &Grid,
    distances: &Distances,
    mut interior: impl Interior,
    work: &dyn Work,
) -> Result<Mesh, EngineError> {
    let mut marcher = Marcher::new(grid.size);
    let mut seen = Bits::new(grid.count())?;
    let last = grid.size.map(|side| side - 1);
    let mut starts = Vec::new();
    for (block, kept) in distances.table.iter().enumerate() {
        if *kept == u32::MAX {
            continue;
        }
        let [across, up, _] = distances.blocks;
        let first = [block % across, block / across % up, block / across / up].map(|at| at * BLOCK);
        for (within, distance) in distances.kept[*kept as usize].iter().enumerate() {
            let step = [
                within % BLOCK,
                within / BLOCK % BLOCK,
                within / BLOCK / BLOCK,
            ];
            let at: [usize; 3] = std::array::from_fn(|axis| first[axis] + step[axis]);
            if distance.is_finite() && (0..3).all(|axis| at[axis] < last[axis]) {
                starts.push(grid.index(at));
            }
        }
    }
    let mut done = 0_usize;
    let mut open = Vec::new();
    for start in starts {
        open.push(start);
        while let Some(index) = open.pop() {
            if seen.get(index) {
                continue;
            }
            seen.set(index);
            let at = grid.place(index);
            let corner = |corner: usize| -> [usize; 3] {
                std::array::from_fn(|axis| at[axis] + CORNERS[corner][axis])
            };
            let inside: [bool; 8] = std::array::from_fn(|own| interior.inside(grid, corner(own)));
            marcher.cube(at, inside, |a, b| {
                let ends = [corner(a), corner(b)];
                let points = ends.map(|end| grid.point(end));
                let apart = distance(points[0], points[1]);
                let share = interior.share(grid, ends, ends.map(|end| distances.at(end)), apart);
                let share = share.clamp(MARGIN, 1.0 - MARGIN);
                (towards(points[0], points[1], share), false)
            });
            // The surface leaves the cell through every side whose corners disagree.
            for axis in 0..3 {
                for far in [false, true] {
                    let mut side = (0..8).filter(|own| (CORNERS[*own][axis] == 1) == far);
                    let first = side.next().is_some_and(|own| inside[own]);
                    if side.all(|own| inside[own] == first) {
                        continue;
                    }
                    let mut next = at;
                    if far {
                        next[axis] += 1;
                    } else if at[axis] > 0 {
                        next[axis] -= 1;
                    }
                    if next[axis] < last[axis] {
                        open.push(grid.index(next));
                    }
                }
            }
            done += 1;
            if done.is_multiple_of(REPAIR_BATCH) {
                finish_unit(work)?;
            }
        }
    }
    finish_unit(work)?;
    let mesh = marcher.finish();
    if mesh.triangles.is_empty() {
        return Err(EngineError::Input(
            "repair leaves nothing of the solid".to_owned(),
        ));
    }
    Ok(mesh)
}

/// Looks for a point of `input` that can be reached from outside without crossing `input` and lies farther than `reach` from `result`. Every point of each face counts, not only its corners (`A-042`).
///
/// # Errors
/// Returns the refusal of the host or of `work`.
pub fn moved_too_far(
    input: &Mesh,
    result: &Mesh,
    reach: f64,
    work: &dyn Work,
) -> Result<Option<Vector>, EngineError> {
    /// The size below which a piece is judged as a whole, in units of the reach. A piece that may lie beyond the reach counts as beyond it.
    const FINEST: f64 = 1.0 / 16.0;
    let corners = |face: u32| result.corners(face as usize);
    let tree = Tree::over((0..result.triangles.len()).map(|face| result.corners(face)))?;
    let outside = OnceCell::new();
    let mut tested = 0_usize;
    for face in 0..input.triangles.len() {
        let mut open = vec![input.corners(face)];
        while let Some(piece) = open.pop() {
            tested += 1;
            if tested.is_multiple_of(REPAIR_BATCH) {
                finish_unit(work)?;
            }
            let middle = centre(piece);
            let size = piece.map(|corner| distance(corner, middle));
            let size = size[0].max(size[1]).max(size[2]);
            // Most pieces lie close to the result, which the first face that is near enough shows.
            let left = reach - size;
            if left >= 0.0 && tree.touches(corners, middle, left * left) {
                continue;
            }
            let near = tree.touches(corners, middle, (reach + size) * (reach + size));
            // Where the whole piece lies beyond, only whether it can be reached is open, which needs no finer pieces than the grid.
            let settled = if near { FINEST } else { 1.0 };
            if size <= settled * reach {
                if outside.get().is_none() {
                    let found = Outside::of(input, reach, work)?;
                    drop(outside.set(found));
                }
                if outside
                    .get()
                    .is_some_and(|outside: &Outside| outside.sees(input, middle))
                {
                    return Ok(Some(middle));
                }
                continue;
            }
            let [a, b, c] = piece;
            let (ab, bc, ca) = (towards(a, b, 0.5), towards(b, c, 0.5), towards(c, a, 0.5));
            open.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
        }
    }
    finish_unit(work)?;
    Ok(None)
}

/// The space round a surface that can be reached from far away.
struct Outside {
    grid: Grid,
    reached: Reached,
    tree: Tree,
}

impl Outside {
    fn of(surface: &Mesh, spacing: f64, work: &dyn Work) -> Result<Self, EngineError> {
        let grid = Grid::round(surface, spacing, 0.0)?;
        let reached = Reached::flood(&grid, &Walls::raise(surface, &grid, work)?, work)?;
        let tree = Tree::over((0..surface.triangles.len()).map(|face| surface.corners(face)))?;
        Ok(Self {
            grid,
            reached,
            tree,
        })
    }

    /// Whether a point of the surface can be seen from a sample near to it that the flood reached.
    fn sees(&self, surface: &Mesh, point: Vector) -> bool {
        /// How near to its end the sight line may touch the surface, since the point lies on it.
        const END: f64 = 1e-6;
        let low = sub(point, [1.5 * self.grid.spacing; 3]);
        let high = add(point, [1.5 * self.grid.spacing; 3]);
        let [xs, ys, zs] = self.grid.covering(low, high);
        zs.into_iter().any(|z| {
            ys.clone().any(|y| {
                xs.clone().any(|x| {
                    if !self.reached.0.get(self.grid.index([x, y, z])) {
                        return false;
                    }
                    let from = self.grid.point([x, y, z]);
                    let corners = |face: u32| surface.corners(face as usize);
                    let hit = self
                        .tree
                        .first_hit(corners, from, sub(point, from), 0.0, |_| false);
                    hit.is_none_or(|hit| hit.at >= 1.0 - END)
                })
            })
        })
    }
}
