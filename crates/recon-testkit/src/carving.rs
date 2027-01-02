//! Checks of carving, of the primary view, and of what decides whether a set is carved.

use core_contracts::artefact::ContentAddress;
use measured_recon::camera::Camera;
use measured_recon::hull::{Carving, Eligibility, Field, Posed, Sight, bounds, carve, diagonal};
use measured_recon::linear::{Vector, scale};
use measured_recon::silhouette::{Candidate, Mask, primary_view};
use measured_recon::work::Work;

use crate::scene::{self, Solid, around, mask, outside_hull, percentile, surface};
use crate::{Checked, Counter, ensure, told};

/// The size of the rendered photos.
pub const SIZE: [usize; 2] = [640, 480];

/// Eight cameras around an object, high and low.
#[must_use]
pub fn cameras() -> Vec<Camera> {
    let mut all = around(4, 90.0, 20.0, 260.0, 960.0, SIZE);
    all.extend(around(4, 90.0, 50.0, 260.0, 960.0, SIZE));
    all
}

/// Carves the hull of a rendered solid.
///
/// # Errors
/// Returns why it cannot be carved.
pub fn hull(solid: Solid, cameras: &[Camera], steps: usize, work: &dyn Work) -> Checked<Field> {
    let sights = cameras
        .iter()
        .map(|camera| Sight::new(*camera, &mask(solid, camera, SIZE), work));
    let sights: Vec<Sight> = told(sights.collect())?;
    let bounds = told(bounds(&sights, work))?;
    told(carve(
        &Carving {
            sights: &sights,
            depths: &[],
            bounds,
            steps,
        },
        work,
    ))
}

/// The carved hull lies within `tolerance` of the exact one, as a share of the object's diagonal, in both directions, and is the same on a second run.
///
/// # Errors
/// Returns how far it is off.
pub fn matches_exact_hull(tolerance: f64) -> Checked {
    let cameras = cameras();
    let field = hull(scene::block, &cameras, 96, &Counter::new())?;
    let size = diagonal(&[[-30.0, -22.0, -18.0], [30.0, 22.0, 31.0]]);
    let places = surface(&field);
    let every = places.len().div_ceil(1500);
    let there = places
        .iter()
        .step_by(every)
        .map(|place| outside_hull(scene::block, &cameras, place).abs());
    let there = percentile(there.collect()) / size;
    // From the middle outwards, the exact hull ends where the way out first clears the solid in some view.
    let back = (0..600).map(|index| {
        let along = spiral(index, 600);
        let (mut low, mut high) = (0.0, 80.0);
        for _ in 0..40 {
            let middle = f64::midpoint(low, high);
            let inside = outside_hull(scene::block, &cameras, &scale(&along, middle)) < 0.0;
            if inside { low = middle } else { high = middle }
        }
        field
            .at(&scale(&along, low))
            .map_or(f64::INFINITY, f64::abs)
    });
    let back = percentile(back.collect()) / size;
    ensure(there <= tolerance && back <= tolerance, || {
        format!("the hull is {there:.5} and {back:.5} of the diagonal off")
    })?;
    let again = hull(scene::block, &cameras, 96, &Counter::new())?;
    ensure(again == field, || {
        "a second run gave another hull".to_owned()
    })
}

/// Directions spread evenly over a ball.
#[must_use]
pub fn spiral(index: usize, count: usize) -> Vector {
    let height = 1.0 - (2.0 * index as f64 + 1.0) / count as f64;
    let turn = index as f64 * 2.399_963_229_728_653;
    let across = (1.0 - height * height).sqrt();
    [across * turn.cos(), across * turn.sin(), height]
}

fn photo(byte: u8, posed: bool, has_axis: bool, mask: &Mask) -> Candidate {
    Candidate {
        image: ContentAddress::from_digest([byte; 32]),
        posed,
        has_axis,
        closed: mask.is_closed(),
        share: mask.share(),
    }
}

/// A mask with a filled rectangle.
fn rectangle(size: [usize; 2], from: [usize; 2], to: [usize; 2]) -> Mask {
    let [width, height] = size;
    let inside = (0..width * height).map(|at| {
        let (x, y) = (at % width, at / width);
        (from[0]..to[0]).contains(&x) && (from[1]..to[1]).contains(&y)
    });
    Mask {
        width,
        height,
        inside: inside.collect(),
    }
}

/// The primary view is the one that `A-066` defines.
///
/// # Errors
/// Names the first set for which it is not.
pub fn primary_views(eligibility: &Eligibility) -> Checked {
    let small = rectangle([100, 100], [40, 40], [60, 60]);
    let large = rectangle([100, 100], [20, 20], [80, 80]);
    let touching = rectangle([100, 100], [0, 10], [90, 90]);
    let below = rectangle([100, 100], [10, 30], [90, 100]);
    // More pixels than `large`, and a smaller share.
    let fine = rectangle([400, 400], [100, 100], [220, 220]);
    let empty = rectangle([100, 100], [0, 0], [0, 0]);
    let cases: [(&str, Vec<Candidate>, usize); 9] = [
        (
            "the largest touches the border",
            vec![
                photo(1, true, false, &touching),
                photo(2, true, false, &small),
            ],
            1,
        ),
        (
            "the largest touches the lower border",
            vec![photo(1, true, false, &below), photo(2, true, false, &small)],
            1,
        ),
        (
            "the most pixels are a smaller share",
            vec![photo(1, true, false, &fine), photo(2, true, false, &large)],
            1,
        ),
        (
            "a larger one has only an axis",
            vec![photo(1, false, true, &large), photo(2, true, false, &small)],
            1,
        ),
        (
            "a larger one has nothing",
            vec![
                photo(1, false, false, &large),
                photo(2, false, true, &small),
            ],
            1,
        ),
        (
            "none has a pose or an axis",
            vec![
                photo(1, false, false, &small),
                photo(2, false, false, &large),
            ],
            1,
        ),
        (
            "a tie",
            vec![photo(9, true, false, &large), photo(3, true, false, &large)],
            1,
        ),
        (
            "every one touches the border",
            vec![
                photo(1, true, false, &below),
                photo(2, true, false, &touching),
            ],
            1,
        ),
        (
            "one is empty",
            vec![
                photo(1, true, false, &empty),
                photo(2, true, false, &touching),
            ],
            1,
        ),
    ];
    for (name, photos, expected) in cases {
        let found = primary_view(&photos);
        ensure(found == Some(expected), || format!("{name}: {found:?}"))?;
    }
    ensure(primary_view(&[]).is_none(), || {
        "a set without photos has a primary view".to_owned()
    })?;
    // A set of the last kind but one is not carved.
    let posed = |closed: bool| -> Vec<Posed> {
        cameras()
            .into_iter()
            .map(|camera| Posed {
                camera,
                error: Some(0.5),
                closed,
            })
            .collect()
    };
    ensure(eligibility.check(&posed(true)).is_ok(), || {
        "a good set is refused".to_owned()
    })?;
    ensure(eligibility.check(&posed(false)).is_err(), || {
        "a set whose silhouettes touch the border is carved".to_owned()
    })
}
