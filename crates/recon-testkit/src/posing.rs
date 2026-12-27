//! Checks of pose and depth priors on a bowl whose cavity no silhouette shows.

use measured_recon::camera::Camera;
use measured_recon::hull::{Eligibility, Field};
use measured_recon::linear::{Vector, add, dot, multiply, norm, rotation, scale};
use measured_recon::priors::{DepthVerdict, SensorDepth};
use measured_recon::registration::View;
use measured_recon::silhouette::Mask;
use measured_recon::small_set::{Carved, PoseSource, SmallSet};
use measured_recon::support::SupportLimits;
use measured_recon::tracks::Matches;

use crate::carving::spiral;
use crate::scene::{self, BOWL, around, depths, hit, mask, normal, percentile, surface};
use crate::{Checked, Counter, ensure, told};

/// The size of the photos, and that of the depth images, which sensors give more coarsely.
const SIZE: [usize; 2] = [480, 360];
const DEPTH: [usize; 2] = [240, 180];
/// The diagonal of the bounds of the bowl.
const DIAGONAL: f64 = 90.0;

/// The thresholds that a check runs with.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// Those of carving.
    pub eligibility: Eligibility,
    /// Those of the support test, with the depth as a share of the diagonal.
    pub support: SupportLimits,
}

/// A bowl seen by eight cameras, with exact features and priors.
#[derive(Clone, Debug)]
pub struct Bowl {
    /// The cameras.
    pub cameras: Vec<Camera>,
    /// The views with features at places of the bowl.
    pub views: Vec<View>,
    /// Their matches.
    pub matches: Vec<Matches>,
    /// The masks.
    pub masks: Vec<Mask>,
    /// A depth image of each view.
    pub depths: Vec<SensorDepth>,
}

/// Places on the bowl's outside, in its cavity, and on its rim.
fn places() -> Vec<Vector> {
    let ball = |radius: f64, count: usize| {
        (0..count)
            .map(move |at| scale(&spiral(at, 2 * count), radius))
            .filter(|at| at[2] < 0.0)
    };
    let mut all: Vec<Vector> = ball(BOWL[0], 260).collect();
    all.extend(spiral_below(BOWL[1], 260));
    all.extend((0..60).map(|at| {
        let turn = f64::from(at) * 0.55;
        [27.0 * turn.cos(), 27.0 * turn.sin(), 0.0]
    }));
    all
}

/// Places on the lower half of a ball.
fn spiral_below(radius: f64, count: usize) -> impl Iterator<Item = Vector> {
    (0..2 * count)
        .map(move |at| scale(&spiral(at, 2 * count), radius))
        .filter(|at| at[2] < -0.5)
}

impl Bowl {
    /// Renders the scene.
    #[must_use]
    pub fn new() -> Self {
        let mut cameras = around(4, 90.0, 25.0, 170.0, 640.0, SIZE);
        cameras.extend(around(4, 90.0, 62.0, 170.0, 640.0, SIZE));
        let mut places = places();
        places.extend(spiral_below(BOWL[0], 260));
        // A feature is the number of its place, seen or not, and a match joins two views that see it.
        let seen: Vec<Vec<bool>> = cameras
            .iter()
            .map(|camera| {
                let from = camera.position();
                let sees = |place: &Vector| {
                    let way = add(place, &from.map(|part| -part));
                    let far = norm(&way);
                    {
                        // No feature is found where the surface is seen at a slant, since it looks different from every side.
                        let slant = -dot(&way, &normal(scene::bowl, place)) / far;
                        slant > 0.35
                            && hit(scene::bowl, &from, &scale(&way, 1.0 / far))
                                .is_some_and(|own| (own - far).abs() < 0.05)
                    }
                };
                places.iter().map(sees).collect()
            })
            .collect();
        let views = cameras.iter().map(|camera| View {
            size: SIZE.map(|side| side as u32),
            focal: camera.focal,
            centre: camera.centre,
            features: places
                .iter()
                .map(|place| camera.project(place).unwrap_or_default())
                .collect(),
        });
        let views = views.collect();
        let mut matches = Vec::new();
        for one in 0..cameras.len() {
            for two in one + 1..cameras.len() {
                let both = (0..places.len()).filter(|at| seen[one][*at] && seen[two][*at]);
                let pairs: Vec<_> = both.map(|at| [at as u32; 2]).collect();
                if pairs.len() >= 15 {
                    matches.push(Matches {
                        views: [one, two],
                        pairs,
                    });
                }
            }
        }
        let share = DEPTH[0] as f64 / SIZE[0] as f64;
        let depth = |(view, camera): (usize, &Camera)| {
            let coarse = Camera {
                focal: camera.focal * share,
                centre: camera.centre.map(|part| part * share),
                ..*camera
            };
            SensorDepth {
                view,
                map: depths(scene::bowl, &coarse, DEPTH),
            }
        };
        Self {
            masks: cameras
                .iter()
                .map(|camera| mask(scene::bowl, camera, SIZE))
                .collect(),
            depths: cameras.iter().enumerate().map(depth).collect(),
            cameras,
            views,
            matches,
        }
    }

    /// The cameras as a prior, each turned by an angle in degrees about an axis of its own.
    #[must_use]
    pub fn drifted(&self, degrees: f64) -> Vec<Option<Camera>> {
        let turned = self.cameras.iter().enumerate().map(|(at, camera)| {
            let sign = if at % 2 == 0 { degrees } else { -degrees };
            let turn = rotation(&[sign.to_radians(), 0.0, 0.0]);
            Some(Camera {
                rotation: multiply(&turn, &camera.rotation),
                translation: measured_recon::linear::apply(&turn, &camera.translation),
                ..*camera
            })
        });
        turned.collect()
    }

    /// Reconstructs with the given priors.
    ///
    /// # Errors
    /// Returns why the set is refused.
    pub fn run(
        &self,
        bounds: &Bounds,
        poses: Option<&[Option<Camera>]>,
        depths: &[SensorDepth],
        accepted: Option<f64>,
    ) -> Checked<Carved> {
        let set = SmallSet {
            views: &self.views,
            matches: &self.matches,
            masks: &self.masks,
            focal_error: None,
            poses,
            depths,
            accepted_scale: accepted,
            eligibility: bounds.eligibility,
            support: bounds.support,
            steps: 64,
        };
        told(set.reconstruct(&Counter::new()))
    }

    /// The depths times a number, plus one that shifts them all.
    #[must_use]
    pub fn changed(&self, factor: f32, shift: f32) -> Vec<SensorDepth> {
        let mut all = self.depths.clone();
        for depth in all
            .iter_mut()
            .flat_map(|depth| &mut depth.map.depths)
            .filter(|depth| **depth > 0.0)
        {
            *depth = *depth * factor + shift;
        }
        all
    }
}

impl Default for Bowl {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the middle of the cavity is empty.
fn is_open(carved: &Carved) -> bool {
    carved
        .field
        .at(&[0.0, 0.0, -14.0])
        .is_some_and(|value| value > 0.0)
}

/// The mean distance of the carved surface from the bowl's, as a share of its diagonal.
fn error(field: &Field) -> f64 {
    let places = surface(field);
    places
        .iter()
        .map(|place| scene::bowl(place).abs())
        .sum::<f64>()
        / places.len() as f64
        / DIAGONAL
}

/// Priors that agree are used: the cavity opens without registration, also at an unknown scale, and stays filled without depth. Prints the surface error with and without each prior, exact and as wrong as the checks still let through.
///
/// # Errors
/// Names what does not hold.
pub fn used(bounds: &Bounds) -> Checked {
    let bowl = Bowl::new();
    let exact = bowl.drifted(0.0);
    let both = bowl.run(bounds, Some(&exact), &bowl.depths, Some(1.0))?;
    ensure(both.posing.source == PoseSource::Prior, || {
        "registration ran".to_owned()
    })?;
    ensure(is_open(&both), || {
        format!("the cavity is filled: {:?}", both.depths)
    })?;
    let unscaled = bowl.run(bounds, Some(&exact), &bowl.changed(0.37, 0.0), None)?;
    ensure(is_open(&unscaled), || {
        format!(
            "the cavity is filled at an unknown scale: {:?}",
            unscaled.depths
        )
    })?;
    let without = bowl.run(bounds, Some(&exact), &[], None)?;
    ensure(!is_open(&without), || {
        "the cavity is open without depth".to_owned()
    })?;
    // Registration has a frame of its own, so its surface is measured through the depth that opens it.
    let registered = bowl.run(bounds, None, &bowl.depths, None)?;
    ensure(registered.posing.source == PoseSource::Registration, || {
        "a prior was used".to_owned()
    })?;
    let half = bounds.support.depth_max * DIAGONAL / 2.0;
    let mut noisy = bowl.depths.clone();
    for (at, depth) in noisy
        .iter_mut()
        .flat_map(|depth| &mut depth.map.depths)
        .enumerate()
        .filter(|(_, depth)| **depth > 0.0)
    {
        *depth += (((at * 7919) % 1000) as f64 / 500.0 - 1.0) as f32 * half as f32;
    }
    let drift = (bounds.eligibility.reprojection_max / 2.0 / 640.0).to_degrees();
    let drifted = bowl.drifted(drift);
    let rough = bowl.run(bounds, Some(&drifted), &noisy, Some(1.0))?;
    let rough_pose = bowl.run(bounds, Some(&drifted), &[], None)?;
    let rough_depth = bowl.run(bounds, Some(&exact), &noisy, Some(1.0))?;
    println!(
        "surface error as a share of the diagonal, with exact priors: both {:.5}, pose only {:.5}",
        error(&both.field),
        error(&without.field)
    );
    println!(
        "with a pose {drift:.3} degrees off: {:.5}, with depth noise of {half:.2}: {:.5}, with both: {:.5}",
        error(&rough_pose.field),
        error(&rough_depth.field),
        error(&rough.field)
    );
    println!(
        "poses by registration: views used {:?}, depth {:?}",
        registered.used, registered.depths
    );
    ensure(rough.posing.source == PoseSource::Prior, || {
        "a pose within the bound was replaced".to_owned()
    })?;
    ensure(error(&both.field) < error(&without.field), || {
        "depth does not lower the error".to_owned()
    })?;
    ensure(error(&rough_depth.field) < error(&without.field), || {
        "rough depth does not lower the error".to_owned()
    })
}

/// The error in pixels that a drift gives, as the check of the pose prior measures it.
fn drift_error(bowl: &Bowl, degrees: f64) -> f64 {
    // The bound at which the check changes its mind.
    let (mut low, mut high) = (0.0, 100.0);
    for _ in 0..40 {
        let middle = f64::midpoint(low, high);
        let agrees = measured_recon::priors::poses_agree(
            &bowl.drifted(degrees),
            &bowl.views,
            &bowl.matches,
            middle,
        );
        if agrees { high = middle } else { low = middle }
    }
    high
}

/// Priors are used or discarded around their thresholds, at the default and at a changed value, and what is discarded removes nothing.
///
/// # Errors
/// Names what does not hold.
pub fn checked(bounds: &Bounds) -> Checked {
    let bowl = Bowl::new();
    // A drift that gives one pixel, from which others follow in proportion.
    let unit = 0.1 / drift_error(&bowl, 0.1);
    for factor in [1.0, 0.5] {
        let mut own = *bounds;
        own.eligibility.reprojection_max *= factor;
        for (share, expected) in [(0.9, PoseSource::Prior), (1.1, PoseSource::PriorReplaced)] {
            let poses = bowl.drifted(unit * own.eligibility.reprojection_max * share);
            let source = told(small(&bowl, &own, &poses).pose(&Counter::new()))?.source;
            ensure(source == expected, || {
                format!("a drift of {share} of the bound gives {source:?}")
            })?;
        }
    }
    let exact = bowl.drifted(0.0);
    let plain = bowl.run(bounds, Some(&exact), &[], None)?;
    for factor in [1.0, 2.0] {
        let mut own = *bounds;
        own.support.depth_max *= factor;
        for (share, uses) in [(0.8, true), (1.2, false)] {
            let shift =
                own.support.depth_max * measured_recon::hull::diagonal(&plain.bounds) * share;
            let carved = bowl.run(
                &own,
                Some(&exact),
                &bowl.changed(1.0, shift as f32),
                Some(1.0),
            )?;
            let used = carved
                .depths
                .iter()
                .all(|verdict| matches!(verdict, DepthVerdict::Used { .. }));
            ensure(used == uses && is_open(&carved) == uses, || {
                format!("depth {share} of the bound off: {:?}", carved.depths)
            })?;
            ensure(
                uses || carved.field == bowl.run(&own, Some(&exact), &[], None)?.field,
                || "discarded depth removed material".to_owned(),
            )?;
        }
    }
    // The error of a phone's sensor on an object of ten times its size.
    let phone = bowl.run(
        bounds,
        Some(&exact),
        &bowl.changed(1.0, 0.1 * DIAGONAL as f32),
        Some(1.0),
    )?;
    ensure(
        phone.field == plain.field
            && phone
                .depths
                .iter()
                .all(|verdict| *verdict == DepthVerdict::Disagrees),
        || format!("a phone's error: {:?}", phone.depths),
    )?;
    // Without any match, poses cannot be checked either, so the features go but the poses stay by a wide bound.
    let blind = measured_recon::priors::check_depth(
        &bowl.depths,
        &measured_recon::tracks::Tracks::default(),
        Some(1.0),
        1.0,
    );
    ensure(
        blind.maps.is_empty()
            && blind
                .verdicts
                .iter()
                .all(|verdict| *verdict == DepthVerdict::Unchecked),
        || "depth without a feature is used".to_owned(),
    )?;
    one_view(&bowl, bounds, &exact, &plain)
}

fn small<'a>(bowl: &'a Bowl, bounds: &Bounds, poses: &'a [Option<Camera>]) -> SmallSet<'a> {
    SmallSet {
        views: &bowl.views,
        matches: &bowl.matches,
        masks: &bowl.masks,
        focal_error: None,
        poses: Some(poses),
        depths: &[],
        accepted_scale: None,
        eligibility: bounds.eligibility,
        support: bounds.support,
        steps: 64,
    }
}

/// A view that disagrees with one feature goes as a whole, and a corrupt patch clear of every feature goes alone.
fn one_view(bowl: &Bowl, bounds: &Bounds, exact: &[Option<Camera>], plain: &Carved) -> Checked {
    let reach = bounds.support.depth_max * DIAGONAL;
    let near = |pixel: [f64; 2], radius: f64, depths: &mut SensorDepth, change: f32| {
        let width = depths.map.width;
        for (at, depth) in depths
            .map
            .depths
            .iter_mut()
            .enumerate()
            .filter(|(_, depth)| **depth > 0.0)
        {
            let place = [(at % width) as f64 + 0.5, (at / width) as f64 + 0.5];
            if (place[0] - pixel[0]).hypot(place[1] - pixel[1]) < radius {
                *depth += change;
            }
        }
    };
    let seen: Vec<[f64; 2]> = plain
        .posing
        .tracks
        .iter()
        .filter(|(_, track)| track.seen.contains_key(&4))
        .filter_map(|(_, track)| bowl.depths[4].map.camera.project(&track.point))
        .collect();
    // The feature with the most room around it, so that only it is disturbed.
    let room = |place: &[f64; 2]| {
        let others = seen.iter().filter(|other| *other != place);
        others
            .map(|other| (other[0] - place[0]).hypot(other[1] - place[1]))
            .fold(f64::INFINITY, f64::min)
    };
    let lonely = seen
        .iter()
        .copied()
        .max_by(|one, two| room(one).total_cmp(&room(two)))
        .ok_or("no feature is seen")?;
    let mut depths = bowl.depths.clone();
    near(lonely, 2.9, &mut depths[4], 4.0 * reach as f32);
    let carved = bowl.run(bounds, Some(exact), &depths, Some(1.0))?;
    ensure(carved.depths[4] == DepthVerdict::Disagrees, || {
        format!("the view stays: {:?}", carved.depths)
    })?;
    ensure(
        carved
            .depths
            .iter()
            .enumerate()
            .all(|(at, verdict)| at == 4 || matches!(verdict, DepthVerdict::Used { .. })),
        || format!("another view goes: {:?}", carved.depths),
    )?;
    // The place farthest from every feature that still shows the bowl.
    let map = &bowl.depths[4].map;
    let clear = (0..map.depths.len())
        .filter(|at| map.depths[*at] > 0.0)
        .map(|at| [(at % map.width) as f64 + 0.5, (at / map.width) as f64 + 0.5])
        .map(|place| {
            (
                seen.iter()
                    .map(|other| (other[0] - place[0]).hypot(other[1] - place[1]))
                    .fold(f64::INFINITY, f64::min),
                place,
            )
        })
        .max_by(|one, two| one.0.total_cmp(&two.0))
        .ok_or("the view shows nothing")?;
    ensure(clear.0 > 3.0, || {
        format!("no patch is clear of features: {}", clear.0)
    })?;
    let mut depths = bowl.depths.clone();
    near(clear.1, clear.0 - 1.6, &mut depths[4], 6.0 * reach as f32);
    let corrupt = bowl.run(bounds, Some(exact), &depths, Some(1.0))?;
    let whole = bowl.run(bounds, Some(exact), &bowl.depths, Some(1.0))?;
    let discarded = |carved: &Carved| match carved.depths[4] {
        DepthVerdict::Used { discarded } => Some(discarded),
        _ => None,
    };
    ensure(
        discarded(&corrupt) > discarded(&whole) && discarded(&whole).is_some(),
        || format!("{:?} and {:?}", corrupt.depths, whole.depths),
    )?;
    let off = surface(&corrupt.field)
        .iter()
        .map(|place| scene::bowl(place).abs())
        .collect();
    let own = surface(&whole.field)
        .iter()
        .map(|place| scene::bowl(place).abs())
        .collect();
    let (off, own) = (percentile(off), percentile(own));
    ensure(is_open(&corrupt) && off <= own + reach, || {
        format!("the patch moved the surface by {off}, and {own} without it")
    })
}
