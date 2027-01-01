//! Solids given by equations, and what a camera sees of them.

use measured_recon::camera::Camera;
use measured_recon::hull::{DepthMap, Field};
use measured_recon::linear::{Vector, add, cross, dot, norm, scale, subtract, transpose, unit};
use measured_recon::silhouette::Mask;

/// A solid by its distance: negative inside, and never larger than the way to the surface.
pub type Solid = fn(&Vector) -> f64;

/// A box of 60 by 44 by 36 with a ball that bulges out of its top, 100 along the diagonal of its bounds within a few units.
#[must_use]
pub fn block(point: &Vector) -> f64 {
    let q = [
        point[0].abs() - 30.0,
        point[1].abs() - 22.0,
        point[2].abs() - 18.0,
    ];
    let outside = norm(&q.map(|part| part.max(0.0)));
    let within = q[0].max(q[1]).max(q[2]).min(0.0);
    let ball = norm(&subtract(point, &[-8.0, 4.0, 18.0])) - 13.0;
    (outside + within).min(ball)
}

/// The radius of the bowl, and of its cavity.
pub const BOWL: [f64; 2] = [30.0, 24.0];

/// Half a ball with a round cavity that opens upwards. No silhouette from the side shows the cavity.
#[must_use]
pub fn bowl(point: &Vector) -> f64 {
    let far = norm(point);
    (far - BOWL[0]).max(point[2]).max(BOWL[1] - far)
}

/// The bowl without its cavity, which is what silhouettes from the side leave.
#[must_use]
pub fn filled_bowl(point: &Vector) -> f64 {
    (norm(point) - BOWL[0]).max(point[2])
}

/// A camera at a place that looks at another, with the third axis upwards in its image.
#[must_use]
pub fn looking(from: Vector, at: Vector, focal: f64, size: [usize; 2]) -> Camera {
    let ahead = unit(&subtract(&at, &from));
    let right = unit(&cross(&ahead, &[0.0, 0.0, 1.0]));
    let rotation = [right, cross(&ahead, &right), ahead];
    let moved = measured_recon::linear::apply(&rotation, &from);
    Camera {
        rotation,
        translation: moved.map(|part| -part),
        focal,
        centre: size.map(|side| side as f64 / 2.0),
    }
}

/// Cameras on a circle around the origin, `height` degrees above it, each `step` degrees after the last.
#[must_use]
pub fn around(
    count: usize,
    step: f64,
    height: f64,
    distance: f64,
    focal: f64,
    size: [usize; 2],
) -> Vec<Camera> {
    let place = |index: usize| {
        let (turn, up) = ((index as f64 * step).to_radians(), height.to_radians());
        [
            distance * up.cos() * turn.cos(),
            distance * up.cos() * turn.sin(),
            distance * up.sin(),
        ]
    };
    (0..count)
        .map(|index| looking(place(index), [0.0; 3], focal, size))
        .collect()
}

/// How far along a ray of length one the solid begins, or `None` where the ray misses it.
#[must_use]
pub fn hit(solid: Solid, from: &Vector, along: &Vector) -> Option<f64> {
    let mut far = 0.0;
    for _ in 0..400 {
        let near = solid(&add(from, &scale(along, far)));
        if near < 1e-7 {
            return Some(far);
        }
        far += near;
        if far > 2000.0 {
            return None;
        }
    }
    // A ray that creeps along the surface touches it.
    Some(far)
}

/// The least distance of the solid from a whole ray, which is negative where the ray passes through it.
#[must_use]
pub fn clearance(solid: Solid, from: &Vector, along: &Vector, reach: f64) -> f64 {
    let steps = 600;
    let at = |far: f64| solid(&add(from, &scale(along, far)));
    let mut best = (f64::INFINITY, 0.0);
    for step in 0..=steps {
        let far = reach * f64::from(step) / f64::from(steps);
        let near = at(far);
        if near < best.0 {
            best = (near, far);
        }
    }
    // The least value lies within a step of the least sample.
    let width = reach / f64::from(steps);
    let (mut low, mut high) = (best.1 - width, best.1 + width);
    for _ in 0..50 {
        let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
        if at(a) < at(b) { high = b } else { low = a }
    }
    at(f64::midpoint(low, high)).min(best.0)
}

/// The direction from a camera through a place of its image, of length one.
#[must_use]
pub fn ray(camera: &Camera, pixel: [f64; 2]) -> Vector {
    let [x, y] = camera.normalise(&pixel);
    unit(&measured_recon::linear::apply(
        &transpose(&camera.rotation),
        &[x, y, 1.0],
    ))
}

/// The outward normal of a solid at a place of its surface.
#[must_use]
pub fn normal(solid: Solid, at: &Vector) -> Vector {
    let slope = [0, 1, 2].map(|axis| {
        let shifted = |step: f64| {
            let mut moved = *at;
            moved[axis] += step;
            solid(&moved)
        };
        shifted(1e-5) - shifted(-1e-5)
    });
    unit(&slope)
}

/// The mask of a solid. A pixel is inside if the ray through its middle meets the solid.
#[must_use]
pub fn mask(solid: Solid, camera: &Camera, [width, height]: [usize; 2]) -> Mask {
    let from = camera.position();
    let inside = |at: usize| {
        let pixel = [(at % width) as f64 + 0.5, (at / width) as f64 + 0.5];
        hit(solid, &from, &ray(camera, pixel)).is_some()
    };
    Mask {
        width,
        height,
        inside: (0..width * height).map(inside).collect(),
    }
}

/// The depths of a solid along the camera's axis, zero where nothing is seen.
#[must_use]
pub fn depths(solid: Solid, camera: &Camera, [width, height]: [usize; 2]) -> DepthMap {
    let from = camera.position();
    let depth = |at: usize| {
        let along = ray(
            camera,
            [(at % width) as f64 + 0.5, (at / width) as f64 + 0.5],
        );
        hit(solid, &from, &along).map_or(0.0, |far| far * dot(&along, &camera.direction())) as f32
    };
    DepthMap {
        camera: *camera,
        width,
        height,
        depths: (0..width * height).map(depth).collect(),
    }
}

/// Smooth noise that is the same on every host: whole numbers mixed for each corner of a cell, and blended between them.
fn noise(at: &Vector) -> f64 {
    let low = at.map(f64::floor);
    let part: Vector = std::array::from_fn(|axis| {
        let own = at[axis] - low[axis];
        own * own * (3.0 - 2.0 * own)
    });
    let mut sum = 0.0;
    for corner in 0..8i64 {
        let step = [corner & 1, corner >> 1 & 1, corner >> 2];
        let mut mixed = 0x9E37_79B9_7F4A_7C15u64;
        for axis in 0..3 {
            let cell = low[axis] as i64 + step[axis];
            mixed = (mixed ^ cell as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed ^= mixed >> 29;
        }
        let weight: f64 = (0..3)
            .map(|k| if step[k] == 1 { part[k] } else { 1.0 - part[k] })
            .product();
        sum += weight * (mixed >> 40) as f64 / f64::from(1 << 24);
    }
    sum
}

/// The brightness of a painted surface, from 0 to 1, with detail of several sizes.
#[must_use]
pub fn paint(at: &Vector) -> f64 {
    let octaves = [
        (0.11, 0.2),
        (0.23, 0.2),
        (0.51, 0.2),
        (1.03, 0.2),
        (2.05, 0.2),
    ];
    let sum: f64 = octaves
        .iter()
        .map(|(size, weight)| weight * noise(&scale(at, *size)))
        .sum();
    ((sum - 0.5) * 3.0 + 0.5).clamp(0.02, 0.98)
}

/// A photograph of a painted solid before a plain background, as brightness from 0 to 1. Each pixel is the mean of nine rays.
#[must_use]
pub fn photograph(solid: Solid, camera: &Camera, [width, height]: [usize; 2]) -> Vec<f32> {
    let from = camera.position();
    let pixel = |at: usize| {
        let sum: f64 = (0..9)
            .map(|sub| {
                let place = [
                    (at % width) as f64 + (f64::from(sub % 3) + 0.5) / 3.0,
                    (at / width) as f64 + (f64::from(sub / 3) + 0.5) / 3.0,
                ];
                let along = ray(camera, place);
                hit(solid, &from, &along).map_or(0.5, |far| paint(&add(&from, &scale(&along, far))))
            })
            .sum();
        (sum / 9.0) as f32
    };
    (0..width * height).map(pixel).collect()
}

/// How far a point lies outside the exact hull of a solid for some cameras, or inside it as a negative number: the most by which a ray to it clears the solid.
#[must_use]
pub fn outside_hull(solid: Solid, cameras: &[Camera], point: &Vector) -> f64 {
    let own = cameras.iter().map(|camera| {
        let way = subtract(point, &camera.position());
        // The ray clears the solid somewhere else than at the point, so the distance there grows with the way.
        clearance(solid, &camera.position(), &unit(&way), 2.0 * norm(&way))
    });
    own.fold(f64::NEG_INFINITY, f64::max)
}

/// Places where a field is zero, found on the edges of its grid.
#[must_use]
pub fn surface(field: &Field) -> Vec<Vector> {
    let [nx, ny, nz] = field.size;
    let mut places = Vec::new();
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let own = field.values[(k * ny + j) * nx + i];
                for (axis, next) in [[i + 1, j, k], [i, j + 1, k], [i, j, k + 1]]
                    .into_iter()
                    .enumerate()
                {
                    if next[axis] >= field.size[axis] {
                        continue;
                    }
                    let other = field.values[(next[2] * ny + next[1]) * nx + next[0]];
                    if (own < 0.0) != (other < 0.0) {
                        let share = f64::from(own) / (f64::from(own) - f64::from(other));
                        let mut place = field.point([i, j, k]);
                        place[axis] += share * field.spacing;
                        places.push(place);
                    }
                }
            }
        }
    }
    places
}

/// The 95th percentile of some deviations.
#[must_use]
pub fn percentile(mut numbers: Vec<f64>) -> f64 {
    numbers.sort_unstable_by(f64::total_cmp);
    let place = (numbers.len() * 95 / 100).min(numbers.len().saturating_sub(1));
    numbers.get(place).copied().unwrap_or(f64::INFINITY)
}
