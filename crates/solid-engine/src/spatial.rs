//! A tree of bounds over the faces of a mesh, which finds what a face, a ray, or a point is near to without looking at every face.

use crate::predicates::Point;
use crate::vector::{
    Vector, add, centre, cross, dot, length, nearest_on_triangle, normal, scale, solid_angle, sub,
};
use crate::work::{EngineError, room};

/// The largest number of faces in a leaf.
const LEAF: usize = 4;

/// The bounds of some faces: the lowest and the highest corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    /// The lowest corner.
    pub low: Point,
    /// The highest corner.
    pub high: Point,
}

impl Bounds {
    /// The bounds of three stored points, exactly.
    #[must_use]
    pub fn of(corners: [Point; 3]) -> Self {
        let [a, b, c] = corners;
        Self {
            low: std::array::from_fn(|axis| a[axis].min(b[axis]).min(c[axis])),
            high: std::array::from_fn(|axis| a[axis].max(b[axis]).max(c[axis])),
        }
    }

    /// Bounds that hold three points in working precision.
    #[must_use]
    pub fn around(corners: [Vector; 3]) -> Self {
        let near = Self::of(corners.map(|corner| corner.map(|part| part as f32)));
        Self {
            low: near.low.map(f32::next_down),
            high: near.high.map(f32::next_up),
        }
    }

    fn join(self, other: Self) -> Self {
        Self {
            low: std::array::from_fn(|axis| self.low[axis].min(other.low[axis])),
            high: std::array::from_fn(|axis| self.high[axis].max(other.high[axis])),
        }
    }

    /// Whether the two share a point.
    #[must_use]
    pub fn overlap(&self, other: &Self) -> bool {
        (0..3).all(|axis| self.low[axis] <= other.high[axis] && other.low[axis] <= self.high[axis])
    }

    fn distance_squared(&self, point: Vector) -> f64 {
        let mut sum = 0.0;
        for axis in 0..3 {
            let below = f64::from(self.low[axis]) - point[axis];
            let above = point[axis] - f64::from(self.high[axis]);
            let outside = below.max(above).max(0.0);
            sum += outside * outside;
        }
        sum
    }

    /// Where a line enters and leaves, by the parameter of its direction.
    fn span(&self, origin: Vector, direction: Vector) -> Option<[f64; 2]> {
        let mut span = [f64::NEG_INFINITY, f64::INFINITY];
        for axis in 0..3 {
            let (low, high) = (f64::from(self.low[axis]), f64::from(self.high[axis]));
            // The margin covers the rounding of the division, so no face is passed by.
            let margin = (high - low + low.abs().max(high.abs())) * 1e-12;
            let (low, high) = (low - margin - origin[axis], high + margin - origin[axis]);
            if direction[axis] == 0.0 {
                if low > 0.0 || high < 0.0 {
                    return None;
                }
                continue;
            }
            let (a, b) = (low / direction[axis], high / direction[axis]);
            span = [span[0].max(a.min(b)), span[1].min(a.max(b))];
        }
        (span[0] <= span[1]).then_some(span)
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Bounds,
    /// The first face of a leaf in the order of the tree, or the right child. The left child follows its parent.
    first: u32,
    /// The number of faces of a leaf, or zero.
    faces: u32,
}

/// The tree.
#[derive(Clone, Debug)]
pub struct Tree {
    nodes: Vec<Node>,
    order: Vec<u32>,
    bounds: Vec<Bounds>,
}

/// Where a line meets a face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// How far along the direction.
    pub at: f64,
    /// The face.
    pub face: u32,
}

/// What lies nearest to a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Near {
    /// The squared distance.
    pub squared: f64,
    /// The face.
    pub face: u32,
}

impl Tree {
    /// Builds the tree over faces with these bounds.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub fn build(bounds: Vec<Bounds>) -> Result<Self, EngineError> {
        let mut order: Vec<u32> = room(bounds.len())?;
        order.extend(0..bounds.len() as u32);
        let mut nodes: Vec<Node> = room(bounds.len())?;
        // Each entry is a range of faces and the parent whose right child it is.
        let mut open = vec![(0..order.len(), None::<usize>)];
        while let Some((range, parent)) = open.pop() {
            if range.is_empty() {
                break;
            }
            let own = nodes.len();
            if let Some(parent) = parent {
                nodes[parent].first = own as u32;
            }
            let faces = &mut order[range.clone()];
            let first = bounds[faces[0] as usize];
            let joined = faces
                .iter()
                .fold(first, |all, face| all.join(bounds[*face as usize]));
            if faces.len() <= LEAF {
                nodes.push(Node {
                    bounds: joined,
                    first: range.start as u32,
                    faces: faces.len() as u32,
                });
                continue;
            }
            let middle = |face: u32, axis: usize| {
                let own = &bounds[face as usize];
                f64::from(own.low[axis]) + f64::from(own.high[axis])
            };
            let spread = |axis: usize| {
                let ends = faces
                    .iter()
                    .fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], face| {
                        let at = middle(*face, axis);
                        [a.min(at), b.max(at)]
                    });
                ends[1] - ends[0]
            };
            let spreads = [spread(0), spread(1), spread(2)];
            let axis = (1..3).fold(0, |best, axis| {
                if spreads[axis] > spreads[best] {
                    axis
                } else {
                    best
                }
            });
            let half = faces.len() / 2;
            faces.select_nth_unstable_by(half, |a, b| {
                middle(*a, axis).total_cmp(&middle(*b, axis)).then(a.cmp(b))
            });
            nodes.push(Node {
                bounds: joined,
                first: 0,
                faces: 0,
            });
            open.push((range.start + half..range.end, Some(own)));
            open.push((range.start..range.start + half, None));
        }
        Ok(Self {
            nodes,
            order,
            bounds,
        })
    }

    /// Builds the tree over the faces of a mesh in working precision.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub fn over(faces: impl ExactSizeIterator<Item = [Vector; 3]>) -> Result<Self, EngineError> {
        let mut bounds = room(faces.len())?;
        bounds.extend(faces.map(Bounds::around));
        Self::build(bounds)
    }

    fn leaf(&self, node: &Node) -> &[u32] {
        &self.order[node.first as usize..(node.first + node.faces) as usize]
    }

    /// Hands every pair of faces whose bounds overlap to `visit`, each once with the smaller index first, in batches of at most `batch` pairs.
    ///
    /// # Errors
    /// Returns the first error of `visit`.
    pub fn overlapping_pairs(
        &self,
        batch: usize,
        mut visit: impl FnMut(&[[u32; 2]]) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        if self.nodes.is_empty() {
            return Ok(());
        }
        let mut found: Vec<[u32; 2]> = room(batch)?;
        let mut open = vec![[0_u32, 0]];
        while let Some([a, b]) = open.pop() {
            let (left, right) = (&self.nodes[a as usize], &self.nodes[b as usize]);
            if !left.bounds.overlap(&right.bounds) {
                continue;
            }
            if left.faces > 0 && right.faces > 0 {
                for (at, first) in self.leaf(left).iter().enumerate() {
                    let start = if a == b { at + 1 } else { 0 };
                    for second in &self.leaf(right)[start..] {
                        if self.bounds[*first as usize].overlap(&self.bounds[*second as usize]) {
                            found.push([*first.min(second), *first.max(second)]);
                            if found.len() == batch {
                                visit(&found)?;
                                found.clear();
                            }
                        }
                    }
                }
            } else if a == b {
                open.extend([
                    [a + 1, a + 1],
                    [left.first, left.first],
                    [a + 1, left.first],
                ]);
            } else if left.faces == 0 {
                open.extend([[a + 1, b], [left.first, b]]);
            } else {
                open.extend([[a, b + 1], [a, right.first]]);
            }
        }
        if found.is_empty() {
            return Ok(());
        }
        visit(&found)
    }

    /// Calls `visit` with every face whose bounds a line touches between two parameters, which `visit` may narrow through its return value, the new end.
    fn along(
        &self,
        origin: Vector,
        direction: Vector,
        [start, mut end]: [f64; 2],
        mut visit: impl FnMut(u32, f64) -> f64,
    ) {
        let mut open = [0_u32; 64];
        let mut depth = usize::from(!self.nodes.is_empty());
        while depth > 0 {
            depth -= 1;
            let index = open[depth];
            let node = &self.nodes[index as usize];
            let Some([enter, leave]) = node.bounds.span(origin, direction) else {
                continue;
            };
            if enter > end || leave < start {
                continue;
            }
            if node.faces > 0 {
                for face in self.leaf(node) {
                    end = visit(*face, end);
                }
            } else {
                open[depth] = node.first;
                open[depth + 1] = index + 1;
                depth += 2;
            }
        }
    }

    /// The first face that a ray meets beyond `start`, leaving out the faces that `skip` names.
    #[must_use]
    pub fn first_hit(
        &self,
        corners: impl Fn(u32) -> [Vector; 3],
        origin: Vector,
        direction: Vector,
        start: f64,
        skip: impl Fn(u32) -> bool,
    ) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        self.along(origin, direction, [start, f64::INFINITY], |face, end| {
            if skip(face) {
                return end;
            }
            match meet(origin, direction, corners(face)) {
                Some(at)
                    if at > start
                        && best.is_none_or(|best| {
                            at < best.at || (at == best.at && face < best.face)
                        }) =>
                {
                    best = Some(Hit { at, face });
                    at
                }
                _ => end,
            }
        });
        best
    }

    /// Every face that a line meets, in the order of the line.
    #[must_use]
    pub fn all_hits(
        &self,
        corners: impl Fn(u32) -> [Vector; 3],
        origin: Vector,
        direction: Vector,
    ) -> Vec<Hit> {
        let mut hits = Vec::new();
        self.along(
            origin,
            direction,
            [f64::NEG_INFINITY, f64::INFINITY],
            |face, end| {
                if let Some(at) = meet(origin, direction, corners(face)) {
                    hits.push(Hit { at, face });
                }
                end
            },
        );
        hits.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.face.cmp(&b.face)));
        hits
    }

    /// The face nearest to `point`, if one lies within the square root of `within`.
    #[must_use]
    pub fn nearest(
        &self,
        corners: impl Fn(u32) -> [Vector; 3],
        point: Vector,
        within: f64,
    ) -> Option<Near> {
        let mut best = Near {
            squared: within,
            face: u32::MAX,
        };
        let mut open = [(0_u32, 0.0_f64); 64];
        let mut depth = 0;
        if let Some(root) = self.nodes.first() {
            open[0] = (0, root.bounds.distance_squared(point));
            depth = 1;
        }
        while depth > 0 {
            depth -= 1;
            let (index, near) = open[depth];
            if near > best.squared {
                continue;
            }
            let node = &self.nodes[index as usize];
            if node.faces > 0 {
                for face in self.leaf(node) {
                    let apart = sub(nearest_on_triangle(point, corners(*face)), point);
                    let squared = dot(apart, apart);
                    if squared < best.squared || (squared == best.squared && *face < best.face) {
                        best = Near {
                            squared,
                            face: *face,
                        };
                    }
                }
                continue;
            }
            let children = [index + 1, node.first].map(|child| {
                (
                    child,
                    self.nodes[child as usize].bounds.distance_squared(point),
                )
            });
            let [near, far] = if children[0].1 <= children[1].1 {
                children
            } else {
                [children[1], children[0]]
            };
            for child in [far, near] {
                if child.1 <= best.squared {
                    open[depth] = child;
                    depth += 1;
                }
            }
        }
        (best.face != u32::MAX).then_some(best)
    }

    /// Whether some face lies within the square root of `within` of `point`. It stops at the first one, so it looks at far fewer faces than [`Tree::nearest`].
    #[must_use]
    pub fn touches(
        &self,
        corners: impl Fn(u32) -> [Vector; 3],
        point: Vector,
        within: f64,
    ) -> bool {
        let mut open = [0_u32; 64];
        let mut depth = usize::from(!self.nodes.is_empty());
        while depth > 0 {
            depth -= 1;
            let index = open[depth];
            let node = &self.nodes[index as usize];
            if node.bounds.distance_squared(point) > within {
                continue;
            }
            if node.faces > 0 {
                let near = self.leaf(node).iter().any(|face| {
                    let apart = sub(nearest_on_triangle(point, corners(*face)), point);
                    dot(apart, apart) <= within
                });
                if near {
                    return true;
                }
            } else {
                open[depth] = node.first;
                open[depth + 1] = index + 1;
                depth += 2;
            }
        }
        false
    }
}

/// What each part of a tree contributes to a winding number when it is seen from afar.
pub struct Moments {
    /// For each node: the centre of its area, its summed normal, and how far it reaches from the centre.
    nodes: Vec<(Vector, Vector, f64)>,
}

/// How many times further away than its reach a node must be before its sum stands in for its faces.
const AFAR: f64 = 3.0;

impl Tree {
    /// Sums the faces below each node.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub fn moments(&self, corners: impl Fn(u32) -> [Vector; 3]) -> Result<Moments, EngineError> {
        let mut sums: Vec<(Vector, Vector, f64)> = room(self.nodes.len())?;
        sums.resize(self.nodes.len(), ([0.0; 3], [0.0; 3], 0.0));
        // A child has a larger index than its parent.
        for index in (0..self.nodes.len()).rev() {
            let node = &self.nodes[index];
            let mut sum = ([0.0; 3], [0.0; 3], 0.0);
            if node.faces > 0 {
                for face in self.leaf(node) {
                    let corners = corners(*face);
                    let own = scale(normal(corners), 0.5);
                    let area = length(own);
                    sum.0 = add(sum.0, scale(centre(corners), area));
                    sum.1 = add(sum.1, own);
                    sum.2 += area;
                }
            } else {
                for child in [index + 1, node.first as usize] {
                    let part = sums[child];
                    sum.0 = add(sum.0, part.0);
                    sum.1 = add(sum.1, part.1);
                    sum.2 += part.2;
                }
            }
            sums[index] = sum;
        }
        for (node, sum) in self.nodes.iter().zip(&mut sums) {
            let (low, high) = (
                node.bounds.low.map(f64::from),
                node.bounds.high.map(f64::from),
            );
            let middle = scale(add(low, high), 0.5);
            let at = if sum.2 > 0.0 {
                scale(sum.0, 1.0 / sum.2)
            } else {
                middle
            };
            let reach =
                std::array::from_fn(|axis| (at[axis] - low[axis]).max(high[axis] - at[axis]));
            *sum = (at, sum.1, length(reach));
        }
        Ok(Moments { nodes: sums })
    }

    /// How often the faces wind round `point`: one inside a closed surface that faces outwards, zero outside, and in between near an opening.
    #[must_use]
    pub fn winding(
        &self,
        moments: &Moments,
        corners: impl Fn(u32) -> [Vector; 3],
        point: Vector,
    ) -> f64 {
        let mut sum = 0.0;
        let mut open = [0_u32; 64];
        let mut depth = usize::from(!self.nodes.is_empty());
        while depth > 0 {
            depth -= 1;
            let index = open[depth];
            let node = &self.nodes[index as usize];
            let (centre, normal, reach) = moments.nodes[index as usize];
            let from = sub(centre, point);
            let squared = dot(from, from);
            if squared > (AFAR * reach) * (AFAR * reach) {
                sum += dot(normal, from) / (squared * squared.sqrt() * 4.0 * std::f64::consts::PI);
            } else if node.faces > 0 {
                let faces = self.leaf(node).iter();
                sum += faces
                    .map(|face| solid_angle(point, corners(*face)))
                    .sum::<f64>();
            } else {
                open[depth] = node.first;
                open[depth + 1] = index + 1;
                depth += 2;
            }
        }
        sum
    }
}

/// Where a line meets a triangle, by the parameter of its direction. The edges belong to the triangle, with a margin for rounding, so a line cannot slip between two faces.
#[must_use]
pub fn meet(origin: Vector, direction: Vector, [a, b, c]: [Vector; 3]) -> Option<f64> {
    /// How far outside a triangle, as a share of its size, a line still counts as meeting it.
    const MARGIN: f64 = 1e-9;
    let (ab, ac) = (sub(b, a), sub(c, a));
    let across = cross(direction, ac);
    let slope = dot(ab, across);
    if slope == 0.0 {
        return None;
    }
    let from = sub(origin, a);
    let u = dot(from, across) / slope;
    let up = cross(from, ab);
    let v = dot(direction, up) / slope;
    let inside = u >= -MARGIN && v >= -MARGIN && u + v <= 1.0 + MARGIN;
    let at = dot(ac, up) / slope;
    (inside && at.is_finite()).then_some(at)
}
