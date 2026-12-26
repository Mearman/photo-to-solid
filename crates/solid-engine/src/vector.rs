//! Vectors of three `f64`.

/// A point or a direction.
pub type Vector = [f64; 3];

/// The sum.
#[must_use]
pub fn add(a: Vector, b: Vector) -> Vector {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// The difference.
#[must_use]
pub fn sub(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The product with a number.
#[must_use]
pub fn scale(a: Vector, by: f64) -> Vector {
    [a[0] * by, a[1] * by, a[2] * by]
}

/// The scalar product.
#[must_use]
pub fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The vector product.
#[must_use]
pub fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The length.
#[must_use]
pub fn length(a: Vector) -> f64 {
    dot(a, a).sqrt()
}

/// The distance.
#[must_use]
pub fn distance(a: Vector, b: Vector) -> f64 {
    length(sub(a, b))
}

/// The same direction with length one, or `None` for a vector without one.
#[must_use]
pub fn unit(a: Vector) -> Option<Vector> {
    let length = length(a);
    (length > 0.0 && length.is_finite()).then(|| scale(a, 1.0 / length))
}

/// The point at `share` of the way from `a` to `b`.
#[must_use]
pub fn towards(a: Vector, b: Vector, share: f64) -> Vector {
    add(a, scale(sub(b, a), share))
}

/// The centre of a triangle.
#[must_use]
pub fn centre([a, b, c]: [Vector; 3]) -> Vector {
    scale(add(add(a, b), c), 1.0 / 3.0)
}

/// The normal of a triangle, as long as twice its area.
#[must_use]
pub fn normal([a, b, c]: [Vector; 3]) -> Vector {
    cross(sub(b, a), sub(c, a))
}

/// The point of a triangle that is nearest to `point`.
///
/// The case split over the triangle's corners, edges, and inside is the one in Ericson's "Real-Time Collision Detection", section 5.1.5.
#[must_use]
pub fn nearest_on_triangle(point: Vector, [a, b, c]: [Vector; 3]) -> Vector {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(point, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(point, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 > d3 {
        return add(a, scale(ab, d1 / (d1 - d3)));
    }
    let cp = sub(point, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 > d6 {
        return add(a, scale(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    let (along, back) = (d4 - d3, d5 - d6);
    if va <= 0.0 && along >= 0.0 && back >= 0.0 && along + back > 0.0 {
        return add(b, scale(sub(c, b), along / (along + back)));
    }
    let whole = va + vb + vc;
    if whole == 0.0 {
        return a;
    }
    add(a, add(scale(ab, vb / whole), scale(ac, vc / whole)))
}

/// The solid angle under which a triangle is seen from `point`, as a share of the whole sphere: positive if the triangle faces away from the point.
///
/// The formula is the one of Van Oosterom and Strackee, "The Solid Angle of a Plane Triangle" (1983). Its sum over a closed surface that faces outwards is one inside and zero outside.
#[must_use]
pub fn solid_angle(point: Vector, corners: [Vector; 3]) -> f64 {
    let [a, b, c] = corners.map(|corner| sub(corner, point));
    let [la, lb, lc] = [length(a), length(b), length(c)];
    let above = dot(a, cross(b, c));
    let below = la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb;
    above.atan2(below) / (2.0 * std::f64::consts::PI)
}

/// Cuts a triangle into pieces no longer than `side`, so that the box round each holds little beside it.
pub fn pieces(corners: [Vector; 3], side: f64, visit: &mut impl FnMut([Vector; 3])) {
    let mut open = vec![corners];
    while let Some([a, b, c]) = open.pop() {
        let sides = [distance(a, b), distance(b, c), distance(c, a)];
        let longest = sides[0].max(sides[1]).max(sides[2]);
        if longest <= side {
            visit([a, b, c]);
        } else if longest == sides[0] {
            let middle = towards(a, b, 0.5);
            open.extend([[a, middle, c], [middle, b, c]]);
        } else if longest == sides[1] {
            let middle = towards(b, c, 0.5);
            open.extend([[a, b, middle], [a, middle, c]]);
        } else {
            let middle = towards(c, a, 0.5);
            open.extend([[a, b, middle], [middle, b, c]]);
        }
    }
}
