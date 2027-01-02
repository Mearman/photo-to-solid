//! Fillets and chamfers on a mesh (`A-148`): each run of chosen edges becomes one closed cutter or filler, which the solid kernel takes away or adds.
//!
//! Supported are edges between two planes, and circular edges between surfaces round one axis whose sides are straight: planes across the axis, cylinders, and cones. A run may turn a corner where its edges bound one common face. Anything else fails with its reason, which the compiler reports as the feature's own failure (`A-023`).

use std::collections::{BTreeMap, BTreeSet};

use core_contracts::schema::BooleanOperation;
use solid_engine::mesh::Mesh;
use solid_engine::vector::{
    Vector, add, cross, distance, dot, length, nearest_on_triangle, normal, scale, sub, unit,
};

use crate::edges::{Edge, EdgeShape, along, nearest};
use crate::settings::CadLimits;
use crate::surface::{Surface, swept_arc, swept_line};
use crate::turn::{Fineness, angle_between, cos_sin, divided};

/// What replaces an edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blend {
    /// An arc of this radius.
    Round(f64),
    /// A flat that starts at this distance along both faces.
    Flat(f64),
}

/// A solid that turns an edge into its blend.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    /// Whether it is taken away or added.
    pub operation: BooleanOperation,
    /// Its closed mesh.
    pub mesh: Mesh,
    /// The surfaces that the blend declares, each with the number of the given point whose edge it lies along.
    pub surfaces: Vec<(Surface, usize)>,
}

/// The declared surface on which each triangle of a mesh lies: the nearest one within `reach` whose normal there has at least this cosine with the triangle's.
#[must_use]
pub fn classify(mesh: &Mesh, surfaces: &[Surface], reach: f64, cosine: f64) -> Vec<Option<u32>> {
    let faces = (0..mesh.triangles.len()).map(|face| {
        let corners = mesh.corners(face);
        let facing = unit(normal(corners));
        let centre = scale(add(add(corners[0], corners[1]), corners[2]), 1.0 / 3.0);
        let mut best: Option<(f64, u32)> = None;
        for (index, surface) in surfaces.iter().enumerate() {
            let (middle, grows) = surface.offset(centre);
            if middle.abs() > reach {
                continue;
            }
            let far = corners
                .iter()
                .map(|corner| surface.offset(*corner).0.abs())
                .fold(middle.abs(), f64::max);
            let aligned = facing.is_none_or(|facing| dot(facing, grows).abs() >= cosine);
            if far <= reach && aligned && best.is_none_or(|(least, _)| far < least) {
                best = Some((far, index as u32));
            }
        }
        best.map(|(_, index)| index)
    });
    faces.collect()
}

/// A run of mesh edges between the same two surfaces.
#[derive(Clone)]
struct Chain {
    /// The vertices in order. The last one is the first again where the chain is closed.
    vertices: Vec<u32>,
    /// The surfaces to the left and to the right, seen from outside.
    sides: [u32; 2],
    convex: bool,
}

impl Chain {
    fn closed(&self) -> bool {
        self.first() == self.last()
    }

    fn first(&self) -> u32 {
        self.vertices[0]
    }

    fn last(&self) -> u32 {
        self.vertices[self.vertices.len() - 1]
    }

    fn reversed(&self) -> Self {
        Self {
            vertices: self.vertices.iter().rev().copied().collect(),
            sides: [self.sides[1], self.sides[0]],
            convex: self.convex,
        }
    }

    /// The same chain in the direction that starts at `vertex`.
    fn starting(&self, vertex: u32) -> Self {
        if self.first() == vertex {
            self.clone()
        } else {
            self.reversed()
        }
    }
}

/// One sharp edge of a mesh, by the vertex where it ends.
struct Sharp {
    to: u32,
    sides: [u32; 2],
    convex: bool,
}

/// The sharp edges of a mesh.
struct Net<'a> {
    mesh: &'a Mesh,
    surfaces: &'a [Surface],
    classes: Vec<Option<u32>>,
    chains: Vec<Chain>,
    /// The faces round each vertex of a chain.
    fans: BTreeMap<u32, Vec<u32>>,
}

const UNDECLARED: &str = "an edge lies on a surface that no feature declares";
const NO_DIRECTION: &str = "an edge has no direction";
const CORNER: &str = "a mesh cannot round or bevel two edges across this corner";

impl<'a> Net<'a> {
    fn of(
        mesh: &'a Mesh,
        surfaces: &'a [Surface],
        reach: f64,
        limits: &CadLimits,
    ) -> Result<Self, String> {
        let [slack, _] = cos_sin(limits.tess_angle_max);
        let [blunt, _] = cos_sin(2.0 * limits.tess_angle_max);
        let classes = classify(mesh, surfaces, reach, slack);
        let mut sides: BTreeMap<(u32, u32), usize> = BTreeMap::new();
        for (face, [a, b, c]) in mesh.triangles.iter().enumerate() {
            for side in [(*a, *b), (*b, *c), (*c, *a)] {
                sides.insert(side, face);
            }
        }
        let facing: Vec<_> = (0..mesh.triangles.len())
            .map(|face| unit(normal(mesh.corners(face))).unwrap_or([0.0; 3]))
            .collect();
        // Each sharp edge by its start, once in each direction.
        let mut from: BTreeMap<u32, Vec<Sharp>> = BTreeMap::new();
        for ((a, b), left) in &sides {
            let Some(right) = sides.get(&(*b, *a)) else {
                return Err("the part is not closed".to_owned());
            };
            let [here, there] = [facing[*left], facing[*right]];
            if dot(here, there) >= blunt {
                continue;
            }
            let [Some(on_left), Some(on_right)] = [classes[*left], classes[*right]] else {
                return Err(UNDECLARED.to_owned());
            };
            let course = sub(mesh.positions[*b as usize], mesh.positions[*a as usize]);
            from.entry(*a).or_default().push(Sharp {
                to: *b,
                sides: [on_left, on_right],
                convex: dot(cross(here, there), course) > 0.0,
            });
        }
        let place = |vertex: u32| mesh.positions[vertex as usize];
        // The vertex to which an edge between `sides` goes on after it has come from `before` to `at`.
        let onward = |before: u32, at: u32, sides: [u32; 2]| {
            let [first, second] = from.get(&at)?.as_slice() else {
                return None;
            };
            let (back, next) = if first.to == before {
                (first, second)
            } else {
                (second, first)
            };
            let course = [
                sub(place(at), place(before)),
                sub(place(next.to), place(at)),
            ]
            .map(unit);
            let straight = matches!(course, [Some(a), Some(b)] if dot(a, b) >= blunt);
            let same = next.sides == sides && back.sides == [sides[1], sides[0]];
            (straight && same).then_some(next.to)
        };
        let mut used: BTreeSet<(u32, u32)> = BTreeSet::new();
        let mut chains = Vec::new();
        // Chains with ends first, and then the closed ones that are left.
        for closed in [false, true] {
            for (start, edges) in &from {
                for edge in edges {
                    let goes_on = edges
                        .iter()
                        .any(|other| onward(other.to, *start, edge.sides) == Some(edge.to));
                    if used.contains(&(*start, edge.to)) || (!closed && goes_on) {
                        continue;
                    }
                    let mut vertices = vec![*start, edge.to];
                    while let [.., before, at] = vertices[..]
                        && at != *start
                        && let Some(then) = onward(before, at, edge.sides)
                    {
                        vertices.push(then);
                    }
                    for pair in vertices.windows(2) {
                        used.extend([(pair[0], pair[1]), (pair[1], pair[0])]);
                    }
                    chains.push(Chain {
                        vertices,
                        sides: edge.sides,
                        convex: edge.convex,
                    });
                }
            }
        }
        let mut fans: BTreeMap<u32, Vec<u32>> =
            from.keys().map(|vertex| (*vertex, Vec::new())).collect();
        for (face, corners) in mesh.triangles.iter().enumerate() {
            for corner in corners {
                if let Some(fan) = fans.get_mut(corner) {
                    fan.push(face as u32);
                }
            }
        }
        Ok(Self {
            mesh,
            surfaces,
            classes,
            chains,
            fans,
        })
    }

    fn place(&self, vertex: u32) -> Vector {
        self.mesh.positions[vertex as usize]
    }

    fn edges(&self) -> Vec<Edge> {
        let chains = self.chains.iter().enumerate();
        let points = |chain: &Chain| chain.vertices.iter().map(|v| self.place(*v)).collect();
        chains
            .map(|(number, chain)| Edge {
                number: number as u32,
                shape: EdgeShape::Points(points(chain)),
            })
            .collect()
    }

    /// The outward normal of a facet at `vertex` that lies on the surface `class`.
    fn facet(&self, vertex: u32, class: u32) -> Result<Vector, String> {
        let fan = self.fans.get(&vertex).into_iter().flatten();
        fan.filter(|face| self.classes[**face as usize] == Some(class))
            .find_map(|face| unit(normal(self.mesh.corners(*face as usize))))
            .ok_or_else(|| UNDECLARED.to_owned())
    }

    /// The outward normal of the surface `class` at `vertex`.
    fn outward(&self, vertex: u32, class: u32) -> Result<Vector, String> {
        let (_, grows) = self.surfaces[class as usize].offset(self.place(vertex));
        // The mesh says on which side of the surface the material lies.
        let facet = self.facet(vertex, class)?;
        Ok(scale(
            grows,
            if dot(facet, grows) < 0.0 { -1.0 } else { 1.0 },
        ))
    }

    /// The axis round which a chain runs, or `None` for a straight one.
    fn axis(&self, chain: &Chain, reach: f64) -> Result<Option<(Vector, Vector)>, String> {
        let sides = chain.sides.map(|side| self.surfaces[side as usize]);
        if let [Surface::Plane { .. }, Surface::Plane { .. }] = sides {
            return Ok(None);
        }
        let round = |surface: &Surface| match *surface {
            Surface::Cylinder { point, axis, .. } => Some((point, axis)),
            Surface::Cone { tip, axis, .. } => Some((tip, axis)),
            _ => None,
        };
        let axis = sides.iter().find_map(round).filter(|(origin, axis)| {
            sides.iter().all(|surface| match *surface {
                Surface::Plane { normal, .. } => length(cross(normal, *axis)) <= SAME,
                _ => round(surface).is_some_and(|(point, along)| {
                    let arm = sub(point, *origin);
                    length(cross(along, *axis)) <= SAME && length(cross(arm, *axis)) <= reach
                }),
            })
        });
        match axis {
            Some(axis) => Ok(Some(axis)),
            None => Err(format!(
                "a mesh cannot round or bevel an edge between a {} and a {} that share no axis",
                sides[0].kind(),
                sides[1].kind()
            )),
        }
    }

    /// The direction in which a chain runs at one of its vertices.
    fn course(&self, chain: &Chain, at: usize, reach: f64) -> Result<Vector, String> {
        let course = match self.axis(chain, reach)? {
            None => unit(sub(self.place(chain.last()), self.place(chain.first()))),
            Some((origin, axis)) => {
                let near = at.min(chain.vertices.len() - 2);
                let ends = [chain.vertices[near], chain.vertices[near + 1]];
                let step = sub(self.place(ends[1]), self.place(ends[0]));
                let round = unit(cross(axis, sub(self.place(chain.vertices[at]), origin)));
                round.map(|round| scale(round, if dot(round, step) < 0.0 { -1.0 } else { 1.0 }))
            }
        };
        course.ok_or_else(|| NO_DIRECTION.to_owned())
    }
}

/// The length of the difference below which two unit vectors are the same.
const SAME: f64 = 1e-6;

/// The cross-section of an edge at one point: the edge itself, and the directions that lead away from it along either face. A point of the blend is given by its shares of both.
#[derive(Clone, Copy)]
struct Section {
    at: Vector,
    along: [Vector; 2],
}

impl Section {
    fn point(&self, [x, y]: [f64; 2]) -> Vector {
        let [left, right] = self.along;
        add(self.at, add(scale(left, x), scale(right, y)))
    }

    /// The cosine of the angle between the two faces.
    fn lean(&self) -> f64 {
        dot(self.along[0], self.along[1])
    }
}

/// Chosen chains, each going on where the one before it ends, with the number of the given point that chose it.
type Run = Vec<(Chain, usize)>;

struct Builder<'a> {
    net: Net<'a>,
    blend: Blend,
    fineness: Fineness,
    reach: f64,
    /// How far a tool passes through a face, so that no two faces coincide.
    beyond: f64,
}

/// Makes the tools that blend the edges nearest to `points`.
///
/// `surfaces` are those of every face that the part may have, and `size` is its diagonal.
///
/// # Errors
/// Returns the reason why a mesh cannot have this blend.
pub fn tools(
    mesh: &Mesh,
    surfaces: &[Surface],
    points: &[Vector],
    blend: Blend,
    limits: &CadLimits,
    size: f64,
) -> Result<Vec<Tool>, String> {
    let fineness = Fineness::new(limits.tess_chord_max, limits.tess_angle_max, size);
    // Facets lie within one chord of their surface, and what was cut into them within one more.
    let reach = 2.0 * fineness.chord;
    let net = Net::of(mesh, surfaces, reach, limits)?;
    let edges = net.edges();
    let [_, turn] = cos_sin(2.0 * limits.tess_angle_max);
    let mut chosen: BTreeMap<usize, usize> = BTreeMap::new();
    for (number, point) in points.iter().enumerate() {
        let first = nearest(&edges, *point, fineness.chord, turn)?;
        for edge in along(&edges, &[first], fineness.chord, turn) {
            chosen.entry(edge).or_insert(number);
        }
    }
    let builder = Builder {
        net,
        blend,
        fineness,
        reach,
        beyond: 20.0 * limits.edge_min * size,
    };
    let runs = builder.runs(chosen)?;
    runs.iter().map(|run| builder.tool(run)).collect()
}

impl Builder<'_> {
    /// Joins the chosen chains into runs.
    fn runs(&self, chosen: BTreeMap<usize, usize>) -> Result<Vec<Run>, String> {
        let chains = &self.net.chains;
        let mut ends: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for at in chosen.keys().filter(|at| !chains[**at].closed()) {
            for end in [chains[*at].first(), chains[*at].last()] {
                ends.entry(end).or_default().push(*at);
            }
        }
        if ends.values().any(|met| met.len() > 2) {
            return Err(
                "a mesh cannot round or bevel three edges that meet in one corner".to_owned(),
            );
        }
        let other = |vertex: u32, at: usize| {
            let met = ends.get(&vertex)?;
            met.iter().copied().find(|other| *other != at)
        };
        let mut left = chosen;
        let mut runs = Vec::new();
        while let Some((first, _)) = left.first_key_value() {
            let first = *first;
            // Walk back to where the run starts, or once round if it is closed.
            let mut at = first;
            let mut chain = chains[at].reversed();
            while let Some(next) = other(chain.last(), at).filter(|next| *next != first) {
                chain = chains[next].starting(chain.last());
                at = next;
            }
            let mut chain = chain.reversed();
            let mut run = Run::new();
            while let Some(point) = left.remove(&at) {
                let end = chain.last();
                run.push((chain.clone(), point));
                let Some(next) = other(end, at) else { break };
                chain = chains[next].starting(end);
                at = next;
            }
            if run.iter().any(|(chain, _)| chain.convex != run[0].0.convex) {
                return Err("the edges of one run turn both inwards and outwards".to_owned());
            }
            runs.push(run);
        }
        Ok(runs)
    }

    /// The section of a chain at one of its vertices, by that chain alone.
    fn section(&self, chain: &Chain, at: usize) -> Result<Section, String> {
        let vertex = chain.vertices[at];
        let course = self.net.course(chain, at, self.reach)?;
        // Seen from outside, the left face lies to the left of the course.
        let left = unit(cross(self.net.outward(vertex, chain.sides[0])?, course));
        let right = unit(cross(course, self.net.outward(vertex, chain.sides[1])?));
        let [Some(left), Some(right)] = [left, right] else {
            return Err(NO_DIRECTION.to_owned());
        };
        Ok(Section {
            at: self.net.place(vertex),
            along: [left, right],
        })
    }

    /// The distance from the edge at which the blend leaves either face, where the faces make an angle with this cosine.
    fn touch(&self, cosine: f64) -> f64 {
        match self.blend {
            Blend::Flat(length) => length,
            // The radius divided by the tangent of half the angle.
            Blend::Round(radius) => radius * (1.0 + cosine) / (1.0 - cosine * cosine).sqrt(),
        }
    }

    /// The outline of the tool in shares of a section's two directions. It starts beyond the left face, runs along the blend, and ends with the corner behind the edge.
    fn outline(&self, cosine: f64) -> Result<Vec<[f64; 2]>, String> {
        let touch = self.touch(cosine);
        let mut outline = match self.blend {
            Blend::Flat(_) => vec![[touch, 0.0], [0.0, touch]],
            Blend::Round(radius) => {
                let sine = (1.0 - cosine * cosine).sqrt();
                // In the plane of the section, with the left direction as its first axis.
                let centre = [touch, radius, 0.0];
                let on_left = [0.0, -1.0, 0.0];
                let on_right = sub([touch * cosine, touch * sine, 0.0], centre);
                let on_right = unit(on_right).ok_or(NO_DIRECTION)?;
                let round = [0.0, 0.0, 1.0];
                let degrees = angle_between(on_right, on_left, round);
                let halvings = self.fineness.halvings(radius, degrees).max(1);
                let spokes = divided(on_right, on_left, round, degrees, halvings);
                let points = spokes.iter().rev().map(|spoke| {
                    let [x, y, _] = add(centre, scale(*spoke, radius));
                    let second = y / sine;
                    [x - second * cosine, second]
                });
                points.collect()
            }
        };
        if !(touch.is_finite() && touch > 4.0 * self.beyond) {
            return Err("the blend is too small for this part".to_owned());
        }
        // The first and the last piece go on through their faces, where the tool has no other corner.
        let through = |outer: [f64; 2], inner: [f64; 2], axis: usize| -> [f64; 2] {
            let share = self.beyond / (inner[axis] - outer[axis]);
            std::array::from_fn(|part| outer[part] - (inner[part] - outer[part]) * share)
        };
        let count = outline.len();
        let first = through(outline[0], outline[1], 1);
        let last = through(outline[count - 1], outline[count - 2], 0);
        outline[0] = first;
        outline[count - 1] = last;
        outline.push([-self.beyond, -self.beyond]);
        Ok(outline)
    }

    /// The section where two chains of a run meet, on which the tools of both end.
    fn joint(&self, before: &Section, after: &Section) -> Result<Section, String> {
        let same = [0, 1].map(|side| length(sub(before.along[side], after.along[side])) <= SAME);
        let side = match same {
            [true, true] => return Ok(*before),
            [true, false] => 1,
            [false, true] => 0,
            [false, false] => return Err(CORNER.to_owned()),
        };
        let [a, b] = [before.along[side], after.along[side]];
        let shared = before.along[1 - side];
        let flat = [a, b].map(|arm| sub(arm, scale(shared, dot(arm, shared))));
        let [across, turned] = [dot(flat[0], flat[0]), dot(flat[0], flat[1])];
        // Both faces must lean alike towards the common one, or the two blends do not meet in a plane.
        if (dot(a, shared) - dot(b, shared)).abs() > SAME || across + turned <= 1e-3 {
            return Err(CORNER.to_owned());
        }
        // The direction whose share is the distance from both edges at once.
        let mean = scale(add(flat[0], flat[1]), across / (across + turned));
        let mut along = before.along;
        along[side] = add(mean, scale(shared, dot(a, shared)));
        Ok(Section {
            at: before.at,
            along,
        })
    }

    /// Where the tool ends at a free end of its run: on the face that the edge runs into or leaves through.
    fn end(
        &self,
        chain: &Chain,
        last: bool,
        section: &Section,
        outline: &[[f64; 2]],
    ) -> Result<Vec<Vector>, String> {
        let at = if last { chain.vertices.len() - 1 } else { 0 };
        let vertex = chain.vertices[at];
        let onward = self.net.course(chain, at, self.reach)?;
        let course = scale(onward, if last { 1.0 } else { -1.0 });
        let fan = self.net.fans.get(&vertex).into_iter().flatten();
        let mut ends = BTreeSet::new();
        for face in fan {
            let class = self.net.classes[*face as usize].ok_or(UNDECLARED)?;
            if !chain.sides.contains(&class) {
                ends.insert(class);
            }
        }
        let only = ends.pop_first().filter(|_| ends.is_empty());
        let only =
            only.ok_or("a mesh cannot end the blend of an edge where other than three faces meet")?;
        let Surface::Plane { .. } = self.net.surfaces[only as usize] else {
            return Err("a mesh cannot end the blend of an edge on a curved face".to_owned());
        };
        let facing = self.net.facet(vertex, only)?;
        let leaves = dot(course, facing);
        if leaves.abs() < 0.1 {
            return Err("an edge ends on a face that it hardly meets".to_owned());
        }
        // A cutter goes on into the air and a filler into the material. The other two end flush.
        let past = match (chain.convex, leaves > 0.0) {
            (true, true) => self.beyond,
            (false, false) => -self.beyond,
            _ => 0.0,
        };
        let ended = outline.iter().map(|shares| {
            let point = section.point(*shares);
            let short = dot(sub(section.at, point), facing) + past;
            add(point, scale(course, short / leaves))
        });
        Ok(ended.collect())
    }

    /// Checks that the blend starts on both faces, along each piece of the edge.
    fn fits(&self, chain: &Chain, sections: &[Section], touch: f64) -> Result<(), String> {
        for side in 0..2 {
            let faces: Vec<_> = (0..self.net.mesh.triangles.len())
                .filter(|face| self.net.classes[*face] == Some(chain.sides[side]))
                .map(|face| self.net.mesh.corners(face))
                .collect();
            let mut shares = [0.0; 2];
            shares[side] = touch;
            for pair in sections.windows(2) {
                let [a, b] = [pair[0].point(shares), pair[1].point(shares)];
                for share in [0.25, 0.5, 0.75] {
                    let point = add(a, scale(sub(b, a), share));
                    let on_face = faces.iter().any(|corners| {
                        distance(point, nearest_on_triangle(point, *corners)) <= self.reach
                    });
                    if !on_face {
                        return Err("the blend is larger than a face beside its edge".to_owned());
                    }
                }
            }
        }
        Ok(())
    }

    /// The surface of the blend along one chain, whose section this is.
    fn surface(&self, chain: &Chain, section: &Section, touch: f64) -> Result<Surface, String> {
        let axis = self.net.axis(chain, self.reach)?;
        let [a, b] = [section.point([touch, 0.0]), section.point([0.0, touch])];
        let course = unit(cross(section.along[0], section.along[1])).ok_or(NO_DIRECTION)?;
        Ok(match (self.blend, axis) {
            (Blend::Flat(_), None) => Surface::Plane {
                point: a,
                normal: unit(cross(sub(b, a), course)).ok_or(NO_DIRECTION)?,
            },
            (Blend::Flat(_), Some((origin, axis))) => swept_line(a, b, origin, axis, self.reach),
            (Blend::Round(radius), axis) => {
                let half = unit(add(section.along[0], section.along[1])).ok_or(NO_DIRECTION)?;
                // The centre lies on the bisector, straight above where the ball touches either face.
                let centre = add(section.at, scale(half, touch / dot(half, section.along[0])));
                match axis {
                    None => Surface::Cylinder {
                        point: centre,
                        axis: course,
                        radius,
                    },
                    Some((origin, axis)) => swept_arc(centre, radius, origin, axis, self.reach),
                }
            }
        })
    }

    fn tool(&self, run: &Run) -> Result<Tool, String> {
        let mut own: Vec<Vec<Section>> = Vec::new();
        for (chain, _) in run {
            let sections = (0..chain.vertices.len()).map(|at| self.section(chain, at));
            own.push(sections.collect::<Result<_, _>>()?);
        }
        let cosine = own[0][0].lean();
        if own
            .iter()
            .flatten()
            .any(|section| (section.lean() - cosine).abs() > SAME)
        {
            return Err("the angle between the faces changes along the edges".to_owned());
        }
        if cosine.abs() > 0.999 {
            return Err("the faces beside an edge hardly make a corner".to_owned());
        }
        let touch = self.touch(cosine);
        let outline = self.outline(cosine)?;
        let mut surfaces = Vec::new();
        for ((chain, number), sections) in run.iter().zip(&own) {
            let middle = &sections[chain.vertices.len() / 2];
            surfaces.push((self.surface(chain, middle, touch)?, *number));
        }
        // The two chains that meet at each joint end on one common section.
        let count = run.len();
        let closed = run[0].0.first() == run[count - 1].0.last();
        for at in 0..count {
            let next = (at + 1) % count;
            if next == 0 && !closed {
                break;
            }
            let last = own[at].len() - 1;
            let joint = self.joint(&own[at][last], &own[next][0])?;
            own[at][last] = joint;
            own[next][0] = joint;
        }
        let mut rings: Vec<Vec<Vector>> = Vec::new();
        for (index, ((chain, _), sections)) in run.iter().zip(&own).enumerate() {
            self.fits(chain, sections, touch)?;
            let free = !closed && index + 1 == count;
            for (at, section) in sections.iter().enumerate() {
                let last = at + 1 == sections.len();
                if last && !free {
                    // The next chain starts with this very section, and a closed run with its first one.
                    continue;
                }
                rings.push(if last || (at == 0 && index == 0 && !closed) {
                    self.end(chain, last, section, &outline)?
                } else {
                    outline
                        .iter()
                        .map(|shares| section.point(*shares))
                        .collect()
                });
            }
        }
        for pair in rings.windows(2) {
            let forth = |at: usize| sub(pair[1][at], pair[0][at]);
            let edge = forth(outline.len() - 1);
            if (0..outline.len()).any(|at| dot(forth(at), edge) <= 0.0) {
                return Err("the blend is larger than its edge is long".to_owned());
            }
        }
        Ok(Tool {
            operation: if run[0].0.convex {
                BooleanOperation::Difference
            } else {
                BooleanOperation::Union
            },
            mesh: loft(&rings, closed),
            surfaces,
        })
    }
}

/// A closed mesh through rings of equally many points. Every point of a ring is seen from its last one.
fn loft(rings: &[Vec<Vector>], closed: bool) -> Mesh {
    let width = rings[0].len() as u32;
    let count = rings.len() as u32;
    let mut triangles = Vec::new();
    let steps = if closed { count } else { count - 1 };
    for ring in 0..steps {
        let next = (ring + 1) % count;
        for at in 0..width {
            let side = (at + 1) % width;
            let [a, b] = [ring * width + at, ring * width + side];
            let [c, d] = [next * width + side, next * width + at];
            triangles.extend([[a, b, c], [a, c, d]]);
        }
    }
    if !closed {
        let last = (count - 1) * width;
        for at in 0..width - 2 {
            triangles.push([width - 1, at + 1, at]);
            triangles.push([last + width - 1, last + at, last + at + 1]);
        }
    }
    let mut mesh = Mesh::inferred(rings.concat(), triangles);
    if mesh.volume() < 0.0 {
        for corners in &mut mesh.triangles {
            corners.swap(1, 2);
        }
    }
    mesh
}
