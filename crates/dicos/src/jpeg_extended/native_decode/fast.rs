//! Scaled Arai–Agui–Nakajima inverse transform. The scalar IJG fast
//! convention rounds the quantizer scales, then truncates the butterflies.

// round(2^14 * s[u] * s[v]), s[0] = 1, s[k] = sqrt(2) cos(k π/16).
#[rustfmt::skip]
pub(in crate::jpeg_extended) const SCALE: [i64; 64] = [
    16384, 22725, 21407, 19266, 16384, 12873, 8867, 4520,
    22725, 31521, 29692, 26722, 22725, 17855, 12299, 6270,
    21407, 29692, 27969, 25172, 21407, 16819, 11585, 5906,
    19266, 26722, 25172, 22654, 19266, 15137, 10426, 5315,
    16384, 22725, 21407, 19266, 16384, 12873, 8867, 4520,
    12873, 17855, 16819, 15137, 12873, 10114, 6967, 3552,
    8867, 12299, 11585, 10426, 8867, 6967, 4799, 2446,
    4520, 6270, 5906, 5315, 4520, 3552, 2446, 1247,
];

fn inverse([a, b, c, d, e, f, g, h]: [i64; 8]) -> [i64; 8] {
    let rotate = |x: i64, k: i64| (x * k) >> 8;
    let z = rotate(c - g, 362) - (c + g);
    let even = [a + e + c + g, a - e + z, a - e - z, a + e - c - g];

    let sum = b + h + f + d;
    let shared = rotate((b - h) + (f - d), 473);
    let outer = shared + rotate(f - d, -669) - sum;
    let inner = rotate((b + h) - (f + d), 362) - outer;
    let odd = [sum, outer, inner, shared - rotate(b - h, 277) - inner];
    std::array::from_fn(|i| {
        if i < 4 {
            even[i] + odd[i]
        } else {
            even[7 - i] - odd[7 - i]
        }
    })
}

pub(super) fn idct(block: &[i32; 64], quant: &[u16; 64], precision: u8) -> [i32; 64] {
    // (quantizer rounding shift, dequantization shift, output shift).
    let (q, d, out) = if precision == 8 {
        (12, 0, 5)
    } else {
        (1, 12, 4)
    };
    let mut rows = [[0; 8]; 8];
    for x in 0..8 {
        let column = std::array::from_fn(|y| {
            let i = y * 8 + x;
            let weight = (i64::from(quant[i]) * SCALE[i] + (1 << (q - 1))) >> q;
            let value = (i64::from(block[i]) * weight) >> d;
            // Leave headroom through both passes even for corrupt coefficients.
            value.clamp(-(1i64 << 40), 1i64 << 40)
        });
        for (row, v) in rows.iter_mut().zip(inverse(column)) {
            row[x] = v;
        }
    }
    let mut result = [0; 64];
    for (dst, row) in result.chunks_exact_mut(8).zip(rows) {
        for (v, sample) in dst.iter_mut().zip(inverse(row)) {
            *v = (sample >> out).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_truncates_toward_negative_infinity() {
        for precision in [8, 12] {
            let mut block = [0; 64];
            block[0] = -9;
            assert_eq!(idct(&block, &[3; 64], precision), [-4; 64]);
            block[0] = 9;
            assert_eq!(idct(&block, &[3; 64], precision), [3; 64]);
        }
    }

    #[test]
    fn horizontal_and_vertical_ac_match_scalar_djpeg() {
        // First row of an 8x8 grayscale stream with two AC coefficients,
        // generated with libjpeg-turbo 3.2.1, JSIMD_FORCENONE=1, -dct fast.
        let mut block = [0; 64];
        block[1] = 32;
        block[8] = 33;
        for (precision, expected) in [
            (8, [34, 31, 27, 20, 14, 7, 3, 0]),
            (12, [33, 31, 26, 20, 13, 7, 3, 0]),
        ] {
            assert_eq!(idct(&block, &[3; 64], precision)[..8], expected);
        }
    }

    #[test]
    fn horizontal_ac_and_extremes() {
        let mut block = [0; 64];
        block[1] = 32;
        for precision in [8, 12] {
            let pixels = idct(&block, &[1; 64], precision);
            for row in pixels.chunks_exact(8) {
                assert!(row.windows(2).all(|p| p[0] >= p[1]));
                assert!(row[0] > 0 && row[7] < 0);
            }
            for v in [i32::MIN, i32::MAX] {
                let _ = idct(&[v; 64], &[u16::MAX; 64], precision);
            }
        }
    }
}
