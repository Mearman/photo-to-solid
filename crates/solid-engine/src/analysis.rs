//! The printability report (`A-013`): wall thickness by ray casting (`A-138`), overhang, bodies, stability, and build volume.

use core_contracts::artefact::ArtefactRef;
use core_contracts::names::Verdict;
use core_contracts::schema::{
    self, Metric, OverhangZone, PrintabilityReport, PrinterThresholds, WallSampling,
};

use crate::gate::Shells;
use crate::mesh::Solid;
use crate::settings::SolidLimits;
use crate::spatial::{Hit, Tree};
use crate::vector::{
    Vector, add, centre, cross, distance, dot, length, normal, pieces, scale, sub, towards, unit,
};
use crate::work::{EngineError, Work, filled, finish_unit, room};

/// The number of faces that are looked at in one work unit, outside the measurement of walls.
pub const FACE_BATCH: usize = 1 << 18;

/// No neighbour.
const NONE: u32 = u32::MAX;

/// Measures a solid that lies in its build orientation. Its coordinates are millimetres if it is `calibrated`. `batch` bounds the thickness samples between two reports of progress, never their spacing.
///
/// Told to stop, it gives a report whose wall thickness is `incomplete`.
///
/// # Errors
/// Returns the host's refusal, or [`EngineError::Stopped`] if it was stopped before the walls.
pub fn analyse(
    name: ArtefactRef<schema::Mesh>,
    solid: &Solid,
    calibrated: bool,
    thresholds: &PrinterThresholds,
    limits: &SolidLimits,
    batch: usize,
    work: &dyn Work,
) -> Result<PrintabilityReport, EngineError> {
    let faces = solid.triangles().len();
    let mut corners: Vec<[Vector; 3]> = room(faces)?;
    corners.extend((0..faces).map(|face| solid.corners(face).map(|corner| corner.map(f64::from))));
    let points = corners.iter().flatten();
    let extent = points.fold([0.0_f64; 3], |extent, point| {
        std::array::from_fn(|axis| extent[axis].max(point[axis]))
    });
    let plate = limits.contact_epsilon * length(extent);
    let contact = |face: usize| corners[face].iter().all(|corner| corner[2] <= plate);
    let beside = neighbours(solid)?;

    let zones = overhang(&corners, &beside, thresholds.overhang_max, contact, work)?;
    let shells = Shells::of(solid)?;
    let stability = stability(solid, &shells, &corners, contact)?;
    finish_unit(work)?;
    let bodies = stability.len();
    let least = stability.iter().copied().fold(90.0, f64::min);

    let judged = |passes: bool, value: f64| Metric {
        verdict: if passes { Verdict::Pass } else { Verdict::Fail },
        value: Some(value),
    };
    let blocked = || Metric {
        verdict: Verdict::BlockedUncalibrated,
        value: None,
    };
    let share = zones.iter().map(|zone| zone.share).sum::<f64>();
    let fills = (0..3).map(|axis| extent[axis] / thresholds.build_volume[axis]);
    let fill = fills.fold(0.0, f64::max);
    let (wall_thickness, wall_sampling) = if calibrated {
        let walls = Walls {
            corners: &corners,
            beside: &beside,
            tree: Tree::over(corners.iter().copied())?,
            least: thresholds.wall_min,
        };
        let (metric, sampling) = walls.measure(limits.wall_spacing_max, batch, work)?;
        (metric, Some(sampling))
    } else {
        (blocked(), None)
    };
    Ok(PrintabilityReport {
        solid: name,
        wall_thickness,
        wall_sampling,
        overhang: judged(zones.is_empty(), share),
        overhang_zones: zones,
        bodies: judged(bodies <= thresholds.components_max as usize, bodies as f64),
        enclosed_voids: (shells.volumes.len() - bodies) as u64,
        stability: judged(least >= thresholds.topple_min, least),
        body_stability: stability,
        build_volume: if calibrated {
            judged(fill <= 1.0, fill)
        } else {
            blocked()
        },
        notices: Vec::new(),
    })
}

/// The face across each edge of each face.
fn neighbours(solid: &Solid) -> Result<Vec<[u32; 3]>, EngineError> {
    let mut sides: Vec<(u64, u32, u32)> = room(solid.triangles().len() * 3)?;
    for (face, [a, b, c]) in solid.triangles().iter().enumerate() {
        for (side, (from, to)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
            let edge = u64::from(*from.min(to)) << 32 | u64::from(*from.max(to));
            sides.push((edge, face as u32, side as u32));
        }
    }
    sides.sort_unstable();
    let mut beside = filled(solid.triangles().len(), [NONE; 3])?;
    for around in sides.chunk_by(|a, b| a.0 == b.0) {
        if let [(_, a, own), (_, b, other)] = around {
            beside[*a as usize][*own as usize] = *b;
            beside[*b as usize][*other as usize] = *a;
        }
    }
    Ok(beside)
}

/// The connected parts of the faces that `chosen` marks, by the face with the smallest index in each.
fn parts(chosen: &[bool], beside: &[[u32; 3]]) -> Result<Vec<Vec<u32>>, EngineError> {
    let mut seen = filled(chosen.len(), false)?;
    let mut parts = Vec::new();
    for start in 0..chosen.len() {
        if !chosen[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut part = vec![start as u32];
        let mut next = 0;
        while let Some(face) = part.get(next).copied() {
            next += 1;
            for other in beside[face as usize] {
                if other != NONE && chosen[other as usize] && !seen[other as usize] {
                    seen[other as usize] = true;
                    part.push(other);
                }
            }
        }
        parts.push(part);
    }
    Ok(parts)
}

/// The zones that face down at more than `steepest` degrees from the vertical and do not lie on the plate.
fn overhang(
    corners: &[[Vector; 3]],
    beside: &[[u32; 3]],
    steepest: f64,
    contact: impl Fn(usize) -> bool,
    work: &dyn Work,
) -> Result<Vec<OverhangZone>, EngineError> {
    let mut hangs = filled(corners.len(), false)?;
    let mut whole = 0.0;
    for (face, own) in corners.iter().enumerate() {
        let facing = normal(*own);
        let size = length(facing);
        whole += size;
        let lean = (-facing[2] / size).clamp(-1.0, 1.0).asin().to_degrees();
        hangs[face] = lean > steepest && !contact(face);
        if (face + 1) % FACE_BATCH == 0 {
            finish_unit(work)?;
        }
    }
    finish_unit(work)?;
    let zones = parts(&hangs, beside)?.into_iter().map(|zone| {
        let mut sum = ([0.0; 3], 0.0);
        for face in zone {
            let own = corners[face as usize];
            let size = length(normal(own));
            sum = (add(sum.0, scale(centre(own), size)), sum.1 + size);
        }
        OverhangZone {
            centre: scale(sum.0, 1.0 / sum.1),
            share: sum.1 / whole,
        }
    });
    Ok(zones.collect())
}

/// The angle in degrees by which each body can be tilted before it topples, at uniform density.
fn stability(
    solid: &Solid,
    shells: &Shells,
    corners: &[[Vector; 3]],
    contact: impl Fn(usize) -> bool,
) -> Result<Vec<f64>, EngineError> {
    let count = shells.volumes.len();
    // The body that each shell belongs to: itself, or the smallest one round a void.
    let windings = shells.windings(solid);
    let body: Vec<usize> = (0..count)
        .map(|shell| {
            if shells.volumes[shell] > 0.0 {
                return shell;
            }
            let round = windings[shell].iter().filter(|(_, wound)| *wound > 0);
            let round = round.map(|(other, _)| *other as usize);
            let smallest = round.min_by(|a, b| shells.volumes[*a].total_cmp(&shells.volumes[*b]));
            smallest.unwrap_or(shell)
        })
        .collect();
    let mut moments = vec![([0.0; 3], 0.0); count];
    let mut bases: Vec<Vec<[f64; 2]>> = vec![Vec::new(); count];
    for (face, own) in corners.iter().enumerate() {
        let owner = body[shells.of_face[face] as usize];
        let [a, b, c] = *own;
        let volume = dot(a, cross(b, c));
        let moment = &mut moments[owner];
        // The tetrahedron from the origin has its centre at a quarter of the sum of its corners.
        moment.0 = add(moment.0, scale(add(add(a, b), c), volume / 4.0));
        moment.1 += volume;
        if contact(face) {
            bases[owner].extend(own.map(|[x, y, _]| [x, y]));
        }
    }
    let bodies = (0..count).filter(|shell| shells.volumes[*shell] > 0.0);
    let angles = bodies.map(|shell| {
        let (moment, volume) = moments[shell];
        toppling(scale(moment, 1.0 / volume), hull(&mut bases[shell]))
    });
    Ok(angles.collect())
}

/// Twice the signed area of a triangle in the plane.
fn turn([ax, ay]: [f64; 2], [bx, by]: [f64; 2], [cx, cy]: [f64; 2]) -> f64 {
    (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
}

/// The convex hull of points in the plane, anticlockwise (Andrew's monotone chain).
fn hull(points: &mut Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    let mut hull: Vec<[f64; 2]> = Vec::new();
    let mut chain = |points: &mut dyn Iterator<Item = [f64; 2]>| {
        let start = hull.len();
        for point in points {
            while let [.., a, b] = hull[start..] {
                if turn(a, b, point) > 0.0 {
                    break;
                }
                hull.pop();
            }
            hull.push(point);
        }
        hull.pop();
    };
    chain(&mut points.iter().copied());
    chain(&mut points.iter().rev().copied());
    hull
}

/// The smallest tilt over an edge of the base, or zero if the centre lies outside it or the base has no area.
fn toppling([x, y, height]: Vector, base: Vec<[f64; 2]>) -> f64 {
    if base.len() < 3 {
        return 0.0;
    }
    let edges = (0..base.len()).map(|at| (base[at], base[(at + 1) % base.len()]));
    let inside = edges.map(|(a, b)| turn(a, b, [x, y]) / (b[0] - a[0]).hypot(b[1] - a[1]));
    let nearest = inside.fold(f64::INFINITY, f64::min);
    if nearest <= 0.0 {
        return 0.0;
    }
    nearest.atan2(height).to_degrees()
}

/// What the measurement of walls works on.
struct Walls<'a> {
    corners: &'a [[Vector; 3]],
    beside: &'a [[u32; 3]],
    tree: Tree,
    /// The smallest wall that passes.
    least: f64,
}

impl Walls<'_> {
    /// Casts rays inwards from the middle of every piece of the surface and from close to its corners.
    fn measure(
        &self,
        spacing_max: f64,
        batch: usize,
        work: &dyn Work,
    ) -> Result<(Metric, WallSampling), EngineError> {
        /// How far from the corner of a piece towards its middle the outer samples lie.
        const CORNER: f64 = 0.01;
        let spacing = spacing_max * self.least;
        let mut sampling = WallSampling {
            samples: 0,
            spacing: 0.0,
            omitted: Vec::new(),
        };
        let mut thinnest = f64::INFINITY;
        let mut left_out: Vec<Option<Vector>> = filled(self.corners.len(), None)?;
        let mut ended = Ok(());
        'faces: for (face, corners) in self.corners.iter().enumerate() {
            let Some(facing) = unit(normal(*corners)) else {
                ended = Err(());
                break;
            };
            let mut samples = Vec::new();
            pieces(*corners, spacing, &mut |piece| {
                let [a, b, c] = piece;
                let side = distance(a, b).max(distance(b, c)).max(distance(c, a));
                let middle = centre(piece);
                samples.push((middle, side));
                // A taper is thinnest at its tip, which the middle of a piece would miss.
                samples.extend(piece.map(|corner| (towards(corner, middle, CORNER), side)));
            });
            for (point, side) in samples {
                match self.thickness(face as u32, point, facing) {
                    // A ray into a closed solid always leaves it, so a miss means that the measure failed.
                    None => {
                        ended = Err(());
                        break 'faces;
                    }
                    Some(hit)
                        if hit.at < self.least && self.tapers(face as u32, point, facing, hit) =>
                    {
                        left_out[face].get_or_insert(point);
                    }
                    Some(hit) => thinnest = thinnest.min(hit.at),
                }
                sampling.samples += 1;
                sampling.spacing = sampling.spacing.max(side);
                if sampling.samples.is_multiple_of(batch.max(1) as u64)
                    && finish_unit(work).is_err()
                {
                    ended = Err(());
                    break 'faces;
                }
            }
        }
        if ended.is_ok() {
            ended = finish_unit(work).map_err(|_| ());
        }
        let chosen: Vec<bool> = left_out.iter().map(Option::is_some).collect();
        for part in parts(&chosen, self.beside)? {
            sampling
                .omitted
                .extend(part.first().and_then(|face| left_out[*face as usize]));
        }
        let metric = match ended {
            Err(()) => Metric {
                verdict: Verdict::Incomplete,
                value: None,
            },
            // Every place tapers, so no wall stands out and none is thin.
            Ok(()) if thinnest.is_infinite() => Metric {
                verdict: Verdict::Incomplete,
                value: None,
            },
            Ok(()) => Metric {
                verdict: if thinnest >= self.least {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                value: Some(thinnest),
            },
        };
        Ok((metric, sampling))
    }

    /// Where the inward normal from a point of a face meets the surface again.
    fn thickness(&self, face: u32, point: Vector, facing: Vector) -> Option<Hit> {
        let corners = |face: u32| self.corners[face as usize];
        let inwards = scale(facing, -1.0);
        self.tree
            .first_hit(corners, point, inwards, 0.0, |other| other == face)
    }

    /// Whether a thin place is only the taper of an edge or tip, or stands out by less than the threshold: the surface joins it to the place opposite without leaving its reach, and the solid is thick enough close by.
    fn tapers(&self, face: u32, point: Vector, facing: Vector, hit: Hit) -> bool {
        self.joined(face, point, hit.face) && self.thick_beside(point, facing, hit.face)
    }

    /// Whether the part of the surface within reach of `point` that holds `from` also holds `to`.
    fn joined(&self, from: u32, point: Vector, to: u32) -> bool {
        let mut seen = vec![from];
        let mut next = 0;
        while let Some(face) = seen.get(next).copied() {
            if face == to {
                return true;
            }
            next += 1;
            let corners = self.corners[face as usize];
            for (side, other) in self.beside[face as usize].into_iter().enumerate() {
                let (a, b) = (corners[side], corners[(side + 1) % 3]);
                if other != NONE && !seen.contains(&other) && to_segment(point, a, b) <= self.least
                {
                    seen.push(other);
                }
            }
        }
        false
    }

    /// Whether the solid is thick enough along a line that is parallel to the normal and within reach.
    fn thick_beside(&self, point: Vector, facing: Vector, opposite: u32) -> bool {
        /// The number of directions in which lines are tried, beside the one in which the thickness grows fastest.
        const DIRECTIONS: usize = 16;
        let across = |vector: Vector| sub(vector, scale(facing, dot(vector, facing)));
        // Any axis that is not close to the normal gives two directions across it.
        let least = (0..3).min_by(|a, b| facing[*a].abs().total_cmp(&facing[*b].abs()));
        let mut axis = [0.0; 3];
        axis[least.unwrap_or(0)] = 1.0;
        let Some(first) = unit(across(axis)) else {
            return false;
        };
        let second = cross(facing, first);
        let grows = unit(scale(across(normal(self.corners[opposite as usize])), -1.0));
        let around = (0..DIRECTIONS).map(|step| {
            let angle = step as f64 * std::f64::consts::TAU / DIRECTIONS as f64;
            add(scale(first, angle.cos()), scale(second, angle.sin()))
        });
        let mut ways = grows.into_iter().chain(around);
        ways.any(|way| {
            [1.0, 0.5].iter().any(|share| {
                let line = add(point, scale(way, share * self.least));
                self.thick_along(line, scale(facing, -1.0))
            })
        })
    }

    /// Whether the solid is thick enough on a stretch of a line that comes within reach of its start.
    fn thick_along(&self, start: Vector, direction: Vector) -> bool {
        /// How much of the wall may be missing through rounding.
        const SLACK: f64 = 1e-9;
        let corners = |face: u32| self.corners[face as usize];
        let mut entered = None;
        for hit in self.tree.all_hits(corners, start, direction) {
            if dot(direction, normal(corners(hit.face))) < 0.0 {
                entered.get_or_insert(hit.at);
            } else if let Some(from) = entered.take()
                && hit.at - from >= self.least * (1.0 - SLACK)
                && from <= self.least
                && hit.at >= -self.least
            {
                return true;
            }
        }
        false
    }
}

/// The distance from a point to a segment.
fn to_segment(point: Vector, a: Vector, b: Vector) -> f64 {
    let way = sub(b, a);
    let whole = dot(way, way);
    if whole == 0.0 {
        return distance(point, a);
    }
    let share = (dot(sub(point, a), way) / whole).clamp(0.0, 1.0);
    distance(point, add(a, scale(way, share)))
}
