//! Conversion between FP16 and FP32, which stable Rust does not offer.

/// Widens an FP16 number, given as its bits.
#[must_use]
#[inline]
pub const fn widen(bits: u16) -> f32 {
    let sign = (bits as u32 & 0x8000) << 16;
    let exponent = (bits as u32 >> 10) & 0x1f;
    let fraction = bits as u32 & 0x3ff;
    let magnitude = match exponent {
        // A subnormal number is a multiple of 2^-24.
        0 => {
            return f32::from_bits(
                sign | (fraction as f32 * f32::from_bits(0x3380_0000)).to_bits(),
            );
        }
        0x1f => 0x7f80_0000 | fraction << 13,
        _ => (exponent + 112) << 23 | fraction << 13,
    };
    f32::from_bits(sign | magnitude)
}

/// Rounds an FP32 number to the nearest FP16 one, ties to even, and returns its bits. A number beyond the range becomes infinite.
#[must_use]
pub const fn narrow(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    let magnitude = bits & 0x7fff_ffff;
    if magnitude > 0x7f80_0000 {
        return sign | 0x7e00;
    }
    if magnitude >= 0x4780_0000 {
        return sign | 0x7c00;
    }
    let (kept, shift) = if magnitude < 0x3880_0000 {
        let shift = 126 - (magnitude >> 23);
        if shift > 24 {
            return sign;
        }
        (magnitude & 0x007f_ffff | 0x0080_0000, shift)
    } else {
        (magnitude - 0x3800_0000, 13)
    };
    let rounded = kept >> shift;
    let rest = kept & ((1 << shift) - 1);
    let half = 1 << (shift - 1);
    let up = rest > half || (rest == half && rounded & 1 == 1);
    sign | (rounded + up as u32) as u16
}
