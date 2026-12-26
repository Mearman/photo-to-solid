//! Every predicate of the gate against rational arithmetic, on inputs for which plain `f64` gives the wrong sign.

use std::cmp::Ordering;

use num_rational::BigRational;
use solid_engine::number::{Formula, Real, sign};
use solid_engine::predicates::{
    EdgeLength, FaceArea, NormalProduct, Orientation2, Orientation3, Point, TurnSquared,
    volume_above,
};

use crate::{Checked, ensure};

/// Plain `f64`, as a careless predicate would use it.
struct Plain(f64);

impl Real for Plain {
    fn of(value: f64) -> Self {
        Self(value)
    }

    fn plus(&self, other: &Self) -> Self {
        Self(self.0 + other.0)
    }

    fn minus(&self, other: &Self) -> Self {
        Self(self.0 - other.0)
    }

    fn times(&self, other: &Self) -> Self {
        Self(self.0 * other.0)
    }
}

/// Exact fractions from another library than the engine's own arithmetic.
struct Fraction(BigRational);

impl Real for Fraction {
    fn of(value: f64) -> Self {
        // Every finite number is a fraction, and the cases hold no other.
        Self(BigRational::from_float(value).unwrap_or_default())
    }

    fn plus(&self, other: &Self) -> Self {
        Self(&self.0 + &other.0)
    }

    fn minus(&self, other: &Self) -> Self {
        Self(&self.0 - &other.0)
    }

    fn times(&self, other: &Self) -> Self {
        Self(&self.0 * &other.0)
    }
}

fn of_fraction(value: &BigRational) -> Ordering {
    value.cmp(&BigRational::default())
}

/// The same numbers on every run.
pub struct Numbers(u64);

impl Numbers {
    /// Starts a sequence.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number from zero to one (the generator is SplitMix64).
    pub fn share(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// The next point in the unit cube.
    pub fn point(&mut self) -> [f64; 3] {
        [self.share(), self.share(), self.share()]
    }
}

/// How often plain arithmetic was wrong about one formula.
#[derive(Default)]
struct Score {
    cases: u32,
    misled: u32,
}

impl Score {
    fn test(&mut self, name: &str, formula: &impl Formula) -> Checked {
        let truth = of_fraction(&formula.value::<Fraction>().0);
        let plain = formula.value::<Plain>().0.total_cmp(&0.0);
        self.cases += 1;
        self.misled += u32::from(plain != truth);
        let own = sign(formula);
        ensure(own == truth, || {
            format!(
                "{name}: {own:?} where fractions give {truth:?}, in case {}",
                self.cases
            )
        })
    }

    fn close(&self, name: &str) -> Checked {
        ensure(self.misled > 0, || {
            format!(
                "{name}: no case misleads plain arithmetic, so {} cases prove nothing",
                self.cases
            )
        })
    }
}

/// The neighbours of a number, which hold the tie that rounding hides.
fn close_to(value: f64) -> impl Iterator<Item = f64> {
    (-3_i64..=3).map(move |step| f64::from_bits(value.to_bits().wrapping_add_signed(step)))
}

fn stored(point: [f64; 3]) -> Point {
    point.map(|part| part as f32)
}

/// Checks every predicate.
///
/// # Errors
/// Names the first predicate that is wrong, or whose cases would not have caught plain `f64`.
pub fn exact_predicates() -> Checked {
    let mut numbers = Numbers::new(6);
    let mut scores: [Score; 7] = Default::default();
    let far = [
        (1_u64 << 40) as f64,
        -((1_u64 << 38) as f64),
        (1_u64 << 39) as f64,
    ];
    for _ in 0..200 {
        // Three points near to one line and one far away: the volume is tiny beside its terms.
        let (b, c) = (numbers.point(), numbers.point());
        let share = numbers.share();
        let d: [f64; 3] = std::array::from_fn(|axis| b[axis] + share * (c[axis] - b[axis]));
        let [a, b, c, d] = [far, b, c, d].map(stored);
        scores[0].test("the side of a plane", &Orientation3([a, b, c, d]))?;
        // Two points far out on a diagonal, and one so near to the origin that a rounded difference loses it.
        let near = stored(numbers.point().map(|part| part * 1e-6));
        let points = [[a[0]; 3], [2.0 * a[0]; 3], near];
        for axis in 0..3 {
            scores[1].test("the side of a line", &Orientation2 { points, axis })?;
            let points = [b, c, d];
            scores[1].test("the side of a line", &Orientation2 { points, axis })?;
        }

        // Limits that all but equal what is measured.
        let bounds = [[0.0; 3], stored(numbers.point().map(|part| part + 1.0))];
        let length = |a: Point, b: Point| {
            let sides = [0, 1, 2].map(|axis| f64::from(b[axis]) - f64::from(a[axis]));
            (sides[0] * sides[0] + sides[1] * sides[1] + sides[2] * sides[2]).sqrt()
        };
        let diagonal = length(bounds[0], bounds[1]);
        for limit in close_to(length(b, c) / diagonal) {
            let ends = [b, c];
            scores[2].test(
                "the length of an edge",
                &EdgeLength {
                    ends,
                    bounds,
                    limit,
                },
            )?;
        }
        let e = stored(numbers.point());
        let corners = [b, c, e];
        let normal = |[p, q, r]: [Point; 3]| {
            let [u, v] =
                [q, r].map(|to| [0, 1, 2].map(|axis| f64::from(to[axis]) - f64::from(p[axis])));
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        let size = |[x, y, z]: [f64; 3]| (x * x + y * y + z * z).sqrt();
        for limit in close_to(size(normal(corners)) / 2.0 / (diagonal * diagonal)) {
            scores[3].test(
                "the area of a face",
                &FaceArea {
                    corners,
                    bounds,
                    limit,
                },
            )?;
        }
        let faces = [corners, [c, b, stored(numbers.point())]];
        let [m, n] = faces.map(normal);
        let product = m[0] * n[0] + m[1] * n[1] + m[2] * n[2];
        for cosine in close_to(product / (size(m) * size(n))) {
            scores[4].test("the turn between two faces", &TurnSquared { faces, cosine })?;
        }
        // Two faces at a right angle: whole numbers so small that `f32` holds the first normal, along which the second face runs. The product of the normals is zero, though its terms have more digits than `f64` keeps.
        let whole =
            |point: [f64; 3], most: f64| point.map(|part| ((2.0 * part - 1.0) * most).round());
        let (along, other) = (
            whole(numbers.point(), 4000.0),
            whole(numbers.point(), 1000.0),
        );
        let upright = [[0.0; 3], stored(along), stored(other)];
        let onward: [f64; 3] = normal(upright);
        let onward = std::array::from_fn(|axis| onward[axis] + 3.0 * along[axis]);
        let level = [[0.0; 3], stored(along), stored(onward)];
        scores[5].test(
            "the product of two normals",
            &NormalProduct([upright, level]),
        )?;

        // The volume of a tetrahedron against a limit that all but equals it.
        let corner = [0.0; 3];
        let solid = [[corner, c, b], [corner, e, c], [corner, b, e], [b, c, e]];
        let six = Orientation3([corner, b, c, e]);
        let volume = six.value::<Fraction>().0;
        let solid = if of_fraction(&volume).is_gt() {
            solid
        } else {
            solid.map(|[p, q, r]| [p, r, q])
        };
        let measured = six.value::<Plain>().0.abs() / 6.0;
        for limit in close_to(measured / diagonal.powi(3)) {
            let square = |value: BigRational| &value * &value;
            let extent = [0, 1, 2].map(|axis| Fraction::of(f64::from(bounds[1][axis])).0);
            let across = extent.into_iter().map(square).sum::<BigRational>();
            let cubed = &across * &across * &across;
            let least = square(Fraction::of(limit).0 * Fraction::of(6.0).0) * cubed;
            let truth = square(volume.clone()) > least;
            let plain = measured > limit * diagonal.powi(3);
            scores[6].cases += 1;
            scores[6].misled += u32::from(plain != truth);
            let own = volume_above(|| solid.iter().copied(), bounds, limit);
            ensure(own == truth, || {
                format!("the volume of a solid: {own} where fractions give {truth}")
            })?;
        }
    }
    let names = [
        "the side of a plane",
        "the side of a line",
        "the length of an edge",
        "the area of a face",
        "the turn between two faces",
        "the product of two normals",
        "the volume of a solid",
    ];
    names
        .iter()
        .zip(&scores)
        .try_for_each(|(name, score)| score.close(name))
}
