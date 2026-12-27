//! Turns profiles into closed meshes, and states the surface of every face that they declare.

use solid_engine::mesh::Mesh;
use solid_engine::vector::{Vector, add, cross, dot, length, scale, sub, unit};

use crate::profile::{Curve, Profile};
use crate::surface::{Surface, swept_arc, swept_line};
use crate::turn::{Fineness, cos_sin, divided, turned};

/// A closed solid that a profile sweeps.
#[derive(Clone, Debug, PartialEq)]
pub struct Swept {
    /// Its mesh.
    pub mesh: Mesh,
    /// The surface of each declared face: the one where the sweep starts, the one where it ends, and one for each curve.
    pub surfaces: Vec<Surface>,
}

/// The number of curves of a profile.
fn curves(profile: &Profile) -> usize {
    profile.loops.iter().map(Vec::len).sum()
}

/// The surface of each declared face of a straight sweep along the normal.
#[must_use]
pub fn extruded_surfaces(profile: &Profile, depth: f64) -> Vec<Surface> {
    let normal = profile.frame.normal;
    let start = profile.frame.origin;
    let mut surfaces = vec![Surface::Other; 2 + curves(profile)];
    surfaces[0] = Surface::Plane {
        point: start,
        normal: scale(normal, -1.0),
    };
    surfaces[1] = Surface::Plane {
        point: add(start, scale(normal, depth)),
        normal,
    };
    for (curve, number) in profile.loops.iter().flatten() {
        surfaces[2 + number] = match *curve {
            Curve::Line { from, to } => {
                unit(cross(sub(to, from), normal)).map_or(Surface::Other, |normal| Surface::Plane {
                    point: from,
                    normal,
                })
            }
            Curve::Arc { from, centre, .. } => Surface::Cylinder {
                point: centre,
                axis: normal,
                radius: length(sub(from, centre)),
            },
        };
    }
    surfaces
}

/// Sweeps a profile along its normal.
///
/// # Errors
/// Returns the reason why the profile encloses nothing.
pub fn extruded(profile: &Profile, depth: f64, fineness: &Fineness) -> Result<Swept, String> {
    let divided = profile.divide(fineness);
    let caps = divided.fill(&profile.frame)?;
    let count = divided.points.len() as u32;
    let rise = scale(profile.frame.normal, depth);
    let mut positions = divided.points.clone();
    positions.extend(divided.points.iter().map(|point| add(*point, rise)));
    let mut triangles = Vec::with_capacity(2 * caps.len() + 2 * divided.points.len());
    for [a, b, c] in caps {
        triangles.push([a, c, b]);
        triangles.push([a, b, c].map(|corner| corner + count));
    }
    for range in &divided.loops {
        for at in range.clone() {
            let next = if at + 1 == range.end {
                range.start
            } else {
                at + 1
            };
            let [a, b] = [at as u32, next as u32];
            triangles.push([a, b, b + count]);
            triangles.push([a, b + count, a + count]);
        }
    }
    Ok(Swept {
        mesh: Mesh::inferred(positions, triangles),
        surfaces: extruded_surfaces(profile, depth),
    })
}

/// An axis of revolution in space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    /// A point on it.
    pub origin: Vector,
    /// Its unit direction.
    pub direction: Vector,
}

/// The surface of each declared face of a sweep round an axis. `reach` is the distance within which two lengths are the same.
#[must_use]
pub fn revolved_surfaces(profile: &Profile, axis: &Axis, degrees: f64, reach: f64) -> Vec<Surface> {
    let mut surfaces = vec![Surface::Other; 2 + curves(profile)];
    let Axis { origin, direction } = *axis;
    if degrees < 360.0 {
        let turn = cos_sin(degrees);
        // Which way the sweep leaves the profile's plane depends on the side of the axis on which the profile lies.
        let away = profile.loops[0][0].0.middle();
        let side = dot(cross(direction, sub(away, origin)), profile.frame.normal);
        let normal = scale(profile.frame.normal, if side > 0.0 { -1.0 } else { 1.0 });
        surfaces[0] = Surface::Plane {
            point: origin,
            normal,
        };
        surfaces[1] = Surface::Plane {
            point: origin,
            normal: scale(turned(normal, [0.0; 3], direction, turn), -1.0),
        };
    }
    for (curve, number) in profile.loops.iter().flatten() {
        surfaces[2 + number] = match *curve {
            Curve::Line { from, to } => {
                let on_axis = |point: Vector| {
                    let arm = sub(point, origin);
                    length(sub(arm, scale(direction, dot(arm, direction)))) <= reach
                };
                if on_axis(from) && on_axis(to) {
                    Surface::Other
                } else {
                    swept_line(from, to, origin, direction, reach)
                }
            }
            Curve::Arc { from, centre, .. } => {
                swept_arc(centre, length(sub(from, centre)), origin, direction, reach)
            }
        };
    }
    surfaces
}

/// Sweeps a profile round an axis in its plane by `degrees`, at most a whole turn. Points of the profile within `reach` of the axis count as on it.
///
/// # Errors
/// Returns the reason why the sweep encloses no solid.
pub fn revolved(
    profile: &Profile,
    axis: &Axis,
    degrees: f64,
    fineness: &Fineness,
    reach: f64,
) -> Result<Swept, String> {
    let pieces = profile.divide(fineness);
    let caps = pieces.fill(&profile.frame)?;
    let Axis { origin, direction } = *axis;
    let across = cross(direction, profile.frame.normal);
    // Each point as its distance along the axis and its signed distance from it.
    let flat = pieces.points.iter().map(|point| {
        let arm = sub(*point, origin);
        [dot(arm, direction), dot(arm, across)]
    });
    let flat: Vec<_> = flat.collect();
    let most = flat.iter().fold(
        0.0_f64,
        |most, [_, out]| if out.abs() > most.abs() { *out } else { most },
    );
    if most.abs() <= reach {
        return Err("the profile lies on its axis".to_owned());
    }
    if flat.iter().any(|[_, out]| *out * most.signum() < -reach) {
        return Err("the profile crosses its axis".to_owned());
    }
    let outward = scale(across, most.signum());
    let whole = degrees >= 360.0;
    let end = if whole {
        outward
    } else {
        turned(outward, [0.0; 3], direction, cos_sin(degrees))
    };
    let halvings = fineness.halvings(most.abs(), degrees);
    let mut spokes = divided(outward, end, direction, degrees, halvings);
    if whole {
        spokes.pop();
    }
    let on_axis: Vec<bool> = flat.iter().map(|[_, out]| out.abs() <= reach).collect();
    let mut positions = Vec::new();
    // The vertex of each point on each spoke. A point on the axis is one vertex.
    let mut vertices = vec![Vec::with_capacity(spokes.len()); flat.len()];
    for (point, [along, out]) in flat.iter().enumerate() {
        let foot = add(origin, scale(direction, *along));
        for spoke in &spokes {
            if on_axis[point] {
                if vertices[point].is_empty() {
                    positions.push(foot);
                }
            } else {
                positions.push(add(foot, scale(*spoke, out.abs())));
            }
            vertices[point].push(positions.len() as u32 - 1);
        }
    }
    let mut triangles = Vec::new();
    let steps = if whole {
        spokes.len()
    } else {
        spokes.len() - 1
    };
    for range in &pieces.loops {
        for at in range.clone() {
            let next = if at + 1 == range.end {
                range.start
            } else {
                at + 1
            };
            if on_axis[at] && on_axis[next] {
                continue;
            }
            for step in 0..steps {
                let then = (step + 1) % spokes.len();
                let [a, b] = [vertices[at][step], vertices[next][step]];
                let [c, d] = [vertices[next][then], vertices[at][then]];
                if !on_axis[next] {
                    triangles.push([a, b, c]);
                }
                if !on_axis[at] {
                    triangles.push([a, c, d]);
                }
            }
        }
    }
    if !whole {
        let last = spokes.len() - 1;
        for [a, b, c] in caps {
            triangles.push([a, c, b].map(|corner| vertices[corner as usize][0]));
            triangles.push([a, b, c].map(|corner| vertices[corner as usize][last]));
        }
    }
    let mut mesh = Mesh::inferred(positions, triangles);
    if mesh.volume() < 0.0 {
        // The profile lies on the other side of the axis than its normal and the sweep suppose.
        for corners in &mut mesh.triangles {
            corners.swap(1, 2);
        }
    }
    Ok(Swept {
        mesh,
        surfaces: revolved_surfaces(profile, axis, degrees, reach),
    })
}
