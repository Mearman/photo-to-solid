//! Arithmetic that decides a sign without doubt.
//!
//! A [`Formula`] is written once and evaluated twice at most: first in [`Approx`], which carries a bound on its own rounding error, and only if that bound leaves the sign open in [`Expansion`], which is exact.

use std::cmp::Ordering;

/// The arithmetic that a formula needs.
pub trait Real: Sized {
    /// The number `value`, exactly.
    fn of(value: f64) -> Self;
    /// The sum.
    fn plus(&self, other: &Self) -> Self;
    /// The difference.
    fn minus(&self, other: &Self) -> Self;
    /// The product.
    fn times(&self, other: &Self) -> Self;
}

/// A polynomial of coordinates whose sign answers a geometric question.
pub trait Formula {
    /// Its value in the arithmetic `R`.
    fn value<R: Real>(&self) -> R;
}

/// The exact sign of a formula: how its value compares with zero.
#[must_use]
pub fn sign(formula: &impl Formula) -> Ordering {
    let approx: Approx = formula.value();
    approx
        .sign()
        .unwrap_or_else(|| formula.value::<Expansion>().sign())
}

/// Twice the largest relative error of one rounding, so that it also covers the rounding of the error bound itself.
const ROUNDING: f64 = f64::EPSILON;

/// A rounded value with a bound on its distance from the exact one.
#[derive(Clone, Copy, Debug)]
pub struct Approx {
    value: f64,
    error: f64,
}

impl Approx {
    /// The sign, if the error cannot change it.
    #[must_use]
    pub fn sign(self) -> Option<Ordering> {
        if self.value.abs() > self.error {
            return self.value.partial_cmp(&0.0);
        }
        (self.error == 0.0 && self.value == 0.0).then_some(Ordering::Equal)
    }

    fn with(value: f64, error: f64) -> Self {
        Self {
            value,
            error: (error + value.abs() * ROUNDING) * (1.0 + 8.0 * ROUNDING),
        }
    }
}

impl Real for Approx {
    fn of(value: f64) -> Self {
        Self { value, error: 0.0 }
    }

    fn plus(&self, other: &Self) -> Self {
        Self::with(self.value + other.value, self.error + other.error)
    }

    fn minus(&self, other: &Self) -> Self {
        Self::with(self.value - other.value, self.error + other.error)
    }

    fn times(&self, other: &Self) -> Self {
        Self::with(
            self.value * other.value,
            self.value.abs() * other.error
                + other.value.abs() * self.error
                + self.error * other.error,
        )
    }
}

/// An exact number as a sum of `f64` parts that do not overlap, from the smallest to the largest, none of them zero.
///
/// This is the arithmetic of Shewchuk's "Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates". It is exact as long as no part leaves the range of `f64`, which [`crate::mesh::Solid`] ensures for coordinates.
#[derive(Clone, Debug, Default)]
pub struct Expansion(Vec<f64>);

/// The rounded sum and its error.
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let b_part = sum - a;
    let a_part = sum - b_part;
    (sum, (a - a_part) + (b - b_part))
}

/// The upper and the lower half of the digits of `a`.
fn split(a: f64) -> (f64, f64) {
    const SPLITTER: f64 = 134_217_729.0;
    let scaled = SPLITTER * a;
    let high = scaled - (scaled - a);
    (high, a - high)
}

/// The rounded product and its error.
fn two_product(a: f64, b: f64) -> (f64, f64) {
    let product = a * b;
    let ((a_high, a_low), (b_high, b_low)) = (split(a), split(b));
    let rest = product - a_high * b_high - a_low * b_high - a_high * b_low;
    (product, a_low * b_low - rest)
}

impl Expansion {
    /// Adds one number.
    pub fn grow(&mut self, value: f64) {
        let mut carry = value;
        let mut kept = 0;
        for index in 0..self.0.len() {
            let (sum, rest) = two_sum(carry, self.0[index]);
            carry = sum;
            if rest != 0.0 {
                self.0[kept] = rest;
                kept += 1;
            }
        }
        self.0.truncate(kept);
        if carry != 0.0 {
            self.0.push(carry);
        }
    }

    /// How the number compares with zero.
    #[must_use]
    pub fn sign(&self) -> Ordering {
        // The largest part outweighs all others together.
        match self.0.last() {
            Some(largest) if *largest > 0.0 => Ordering::Greater,
            Some(_) => Ordering::Less,
            None => Ordering::Equal,
        }
    }
}

impl Real for Expansion {
    fn of(value: f64) -> Self {
        let mut number = Self::default();
        number.grow(value);
        number
    }

    fn plus(&self, other: &Self) -> Self {
        let mut sum = self.clone();
        other.0.iter().for_each(|part| sum.grow(*part));
        sum
    }

    fn minus(&self, other: &Self) -> Self {
        let mut difference = self.clone();
        other.0.iter().for_each(|part| difference.grow(-*part));
        difference
    }

    fn times(&self, other: &Self) -> Self {
        let mut product = Self::default();
        for a in &self.0 {
            for b in &other.0 {
                let (high, low) = two_product(*a, *b);
                product.grow(low);
                product.grow(high);
            }
        }
        product
    }
}
