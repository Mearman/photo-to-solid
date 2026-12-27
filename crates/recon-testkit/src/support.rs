//! Checks of the support test on surfaces whose support is known.

use measured_recon::camera::Camera;
use measured_recon::hull::DepthMap;
use measured_recon::linear::Vector;
use measured_recon::support::{Evidence, SupportLimits, Surface};
use measured_recon::tracks::Tracks;

use crate::scene::looking;
use crate::{Checked, Counter, ensure, told};

const SIZE: [usize; 2] = [200, 200];

/// Four cameras above the plate, on one side of it.
fn above() -> Vec<Option<Camera>> {
    [
        [30.0, 0.0, 200.0],
        [-30.0, 10.0, 200.0],
        [0.0, -30.0, 200.0],
        [10.0, 40.0, 200.0],
    ]
    .map(|from| Some(looking(from, [0.0; 3], 400.0, SIZE)))
    .to_vec()
}

/// A level square around the origin at a height, of two triangles for each cell, that faces up or down.
fn plate(side: f64, cells: u32, height: f64, up: bool) -> (Vec<Vector>, Vec<[u32; 3]>) {
    let step = side / f64::from(cells);
    let corners = (0..=cells).flat_map(|j| {
        (0..=cells).map(move |i| {
            [
                f64::from(i) * step - side / 2.0,
                f64::from(j) * step - side / 2.0,
                height,
            ]
        })
    });
    let mut triangles = Vec::new();
    for j in 0..cells {
        for i in 0..cells {
            let at = j * (cells + 1) + i;
            let (right, over, both) = (at + 1, at + cells + 1, at + cells + 2);
            let own = [[at, right, both], [at, both, over]];
            triangles.extend(own.map(|[a, b, c]| if up { [a, b, c] } else { [a, c, b] }));
        }
    }
    (corners.collect(), triangles)
}

/// Points on a level square, `apart` from each other.
fn spots(side: f64, apart: f64, height: f64) -> Vec<Vector> {
    let count = (side / apart).round() as i32;
    let at = |k: i32| f64::from(k) * apart - side / 2.0;
    (0..=count)
        .flat_map(|j| (0..=count).map(move |i| [at(i), at(j), height]))
        .collect()
}

/// What some points show: each is seen by the first `views` cameras, with every feature `off` pixels from where it belongs.
fn shown(
    cameras: &[Option<Camera>],
    points: &[Vector],
    views: usize,
    off: f64,
) -> (Vec<Vec<[f64; 2]>>, Tracks) {
    let mut features = vec![Vec::new(); cameras.len()];
    let mut tracks = Tracks::default();
    for (index, point) in (0u32..).zip(points) {
        let mut seen = Vec::new();
        for (view, camera) in cameras.iter().enumerate() {
            let place = camera
                .and_then(|camera| camera.project(point))
                .unwrap_or_default();
            features[view].push([place[0] + off, place[1]]);
            if view < views {
                seen.push((view, index));
            }
        }
        tracks.insert(*point, seen);
    }
    (features, tracks)
}

struct Case<'a> {
    name: &'a str,
    limits: SupportLimits,
    points: Vec<Vector>,
    views: usize,
    off: f64,
    readings: Vec<(usize, DepthMap)>,
    surface: (Vec<Vector>, Vec<[u32; 3]>),
    /// The triangles that are asked about, and whether they are measured.
    asked: std::ops::Range<usize>,
    measured: bool,
}

impl Case<'_> {
    fn run(&self) -> Checked {
        let cameras = above();
        let (features, tracks) = shown(&cameras, &self.points, self.views, self.off);
        let readings: Vec<_> = self
            .readings
            .iter()
            .map(|(view, map)| (*view, map))
            .collect();
        let evidence = Evidence::new(&cameras, &features, &tracks, &readings, self.limits);
        let surface = Surface::new(&self.surface.0, &self.surface.1);
        let tags = told(surface.measured(&evidence, &Counter::new()))?;
        let own = &tags[self.asked.clone()];
        ensure(
            !own.is_empty() && own.iter().all(|tag| *tag == self.measured),
            || {
                format!(
                    "{}: {} of {} triangles are measured",
                    self.name,
                    own.iter().filter(|tag| **tag).count(),
                    own.len()
                )
            },
        )
    }
}

/// A depth image of the plate from one camera, whose readings lie `below` it.
fn reading(view: usize, below: f64) -> (usize, DepthMap) {
    let camera = above()[view].unwrap_or_else(|| looking([0.0, 1.0, 200.0], [0.0; 3], 400.0, SIZE));
    let [width, height] = SIZE;
    let depths = (0..width * height).map(|at| {
        let pixel = [(at % width) as f64 + 0.5, (at / width) as f64 + 0.5];
        let (from, to) = (camera.position(), camera.unproject(&pixel, 1.0));
        // The depth grows with the way in proportion.
        ((from[2] + below) / (from[2] - to[2])) as f32
    });
    (
        view,
        DepthMap {
            camera,
            width,
            height,
            depths: depths.collect(),
        },
    )
}

/// Joins two surfaces. The triangles of the second come last.
fn both(
    one: (Vec<Vector>, Vec<[u32; 3]>),
    two: (Vec<Vector>, Vec<[u32; 3]>),
) -> (Vec<Vector>, Vec<[u32; 3]>) {
    let shift = one.0.len() as u32;
    let (mut corners, mut triangles) = one;
    corners.extend(two.0);
    triangles.extend(
        two.1
            .into_iter()
            .map(|triangle| triangle.map(|corner| corner + shift)),
    );
    (corners, triangles)
}

/// Regions are tagged as `A-040` defines, around each threshold at `limits` and at changed values, whose `depth_max` is in the unit of the surface here.
///
/// # Errors
/// Names the first region with a wrong tag.
pub fn tags(limits: SupportLimits) -> Checked {
    let far = limits.depth_max;
    let base = |name| Case {
        name,
        limits,
        points: spots(24.0, 0.5 * far, 0.0),
        views: limits.views_min,
        off: 0.0,
        readings: Vec::new(),
        surface: plate(20.0, 10, 0.0, true),
        asked: 0..200,
        measured: true,
    };
    let none = |name| Case {
        points: Vec::new(),
        measured: false,
        ..base(name)
    };
    base("enough views").run()?;
    Case {
        views: limits.views_min - 1,
        measured: false,
        ..base("one view too few")
    }
    .run()?;
    let more = SupportLimits {
        views_min: limits.views_min + 1,
        ..limits
    };
    Case {
        limits: more,
        measured: false,
        ..base("one view more is asked")
    }
    .run()?;
    for factor in [1.0, 0.5] {
        let own = SupportLimits {
            reprojection_max: limits.reprojection_max * factor,
            ..limits
        };
        Case {
            limits: own,
            off: 0.95 * own.reprojection_max,
            ..base("a feature just within the error")
        }
        .run()?;
        Case {
            limits: own,
            off: 1.05 * own.reprojection_max,
            measured: false,
            ..base("a feature just beyond the error")
        }
        .run()?;
        let own = SupportLimits {
            depth_max: far * factor,
            ..limits
        };
        let points = |height: f64| spots(24.0, 0.25 * own.depth_max, height * own.depth_max);
        Case {
            limits: own,
            points: points(0.95),
            ..base("points just within reach")
        }
        .run()?;
        Case {
            limits: own,
            points: points(1.05),
            measured: false,
            ..base("points just out of reach")
        }
        .run()?;
    }
    none("nothing near it").run()?;
    Case {
        readings: vec![reading(0, 0.0)],
        measured: true,
        ..none("readings of a calibrated prior alone")
    }
    .run()?;
    // Without its own accepted scale a prior gives no readings here, which is the case above without any.
    Case {
        readings: vec![reading(0, 1.5 * far)],
        ..none("readings out of reach")
    }
    .run()?;
    // One large triangle, whose corners alone have support.
    let corners = vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [0.0, 10.0, 0.0]];
    let large = (corners.clone(), vec![[0, 1, 2]]);
    Case {
        surface: large.clone(),
        points: corners,
        asked: 0..1,
        measured: false,
        ..base("support at the corners only")
    }
    .run()?;
    Case {
        surface: large,
        asked: 0..1,
        ..base("a large triangle with support throughout")
    }
    .run()?;
    // The back of a wall that is thinner than the reach looks away from every camera.
    let wall = both(
        plate(20.0, 10, 0.0, true),
        plate(20.0, 10, -0.5 * far, false),
    );
    Case {
        surface: wall.clone(),
        ..base("the front of a thin wall")
    }
    .run()?;
    Case {
        surface: wall,
        asked: 200..400,
        measured: false,
        ..base("the back of a thin wall")
    }
    .run()?;
    // Nothing hides a single sheet, so only its direction tells that no camera sees this side of it.
    Case {
        surface: plate(20.0, 10, 0.0, false),
        measured: false,
        ..base("a sheet that looks away")
    }
    .run()?;
    // A sheet that covers a face at less than the reach hides it, although the face turns to the cameras.
    let covered = both(plate(20.0, 10, 0.0, true), plate(24.0, 12, 0.5 * far, true));
    Case {
        surface: covered.clone(),
        points: spots(28.0, 0.5 * far, 0.5 * far),
        measured: false,
        ..base("a face behind a sheet")
    }
    .run()?;
    Case {
        surface: covered,
        points: spots(28.0, 0.5 * far, 0.5 * far),
        asked: 200..488,
        ..base("the sheet before it")
    }
    .run()
}
