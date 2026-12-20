//! Accurate integer FDCT. Transpose the inverse Loeffler butterflies
//! and retain 13 fractional bits until the end of each pass.

fn pass([a, b, c, d, e, f, g, h]: [i64; 8], shift: u32) -> [i64; 8] {
    let round = |v: i64| (v + (1 << (shift - 1))) >> shift;
    let lo = a + h + d + e;
    let hi = b + g + c + f;
    let u = a + h - d - e;
    let v = b + g - c - f;
    let rotate = (u + v) * 4433;

    let [p, q, r, s] = [a - h, b - g, c - f, d - e];
    let common = (p + q + r + s) * 9633;
    let outer = (p + s) * 7373;
    let inner = (q + r) * 20995;
    let left = common - (p + r) * 3196;
    let right = common - (q + s) * 16069;
    [
        round((lo + hi) << 13),
        round(left + p * 12299 - outer),
        round(rotate + u * 6270),
        round(right + q * 25172 - inner),
        round((lo - hi) << 13),
        round(left + r * 16819 - inner),
        round(rotate - v * 15137),
        round(right + s * 2446 - outer),
    ]
}

pub(super) fn quantize(samples: &[i32; 64], quant: &[u16; 64], precision: u8) -> [i32; 64] {
    // Keep one fewer fractional bit between passes at 12-bit precision.
    let extra = if precision == 8 { 2 } else { 1 };
    let rows: [[i64; 8]; 8] = std::array::from_fn(|y| {
        pass(
            std::array::from_fn(|x| i64::from(samples[8 * y + x])),
            13 - extra,
        )
    });
    let mut block = [0; 64];
    for x in 0..8 {
        let column = pass(rows.map(|row| row[x]), 13 + extra);
        for (y, value) in column.into_iter().enumerate() {
            let i = 8 * y + x;
            // Fold the two-dimensional transform scale into quantization
            // to avoid rounding twice. Half steps round away from zero.
            let divisor = 8 * i64::from(quant[i]);
            block[i] = (value.signum() * ((value.abs() + divisor / 2) / divisor)) as i32;
        }
    }
    block
}

#[cfg(test)]
mod tests {
    use super::quantize;
    #[test]
    fn dc_ties_round_away_from_zero() {
        for level in [-1, 1] {
            let mut expected = [0; 64];
            expected[0] = level;
            assert_eq!(quantize(&[level; 64], &[16; 64], 8), expected);
        }
    }
    #[test]
    fn scalar_reference() {
        // libjpeg-turbo 3.2.1 cjpeg -dct int -quality 100, SIMD disabled.
        // Read the single grayscale block with jpeg_read_coefficients.
        for (bits, expected) in [
            (
                8,
                [
                    -152, 60, 135, 7, -104, 27, -177, -32, 11, -127, -68, 13, -51, -60, -12, 22,
                    -66, 3, -36, 71, 136, -74, -41, -102, -159, -3, -187, -6, -84, 37, 87, 45, -96,
                    38, 66, -9, -32, -44, 77, -25, -57, 133, 97, 101, -95, -18, 8, -43, -77, 40,
                    87, -39, -91, -17, 100, 15, 91, -42, 4, 20, -43, 11, 26, -10,
                ],
            ),
            (
                12,
                [
                    -1912, 93, 1498, -1270, 248, -249, 1025, 464, -438, -2017, 893, 355, -2009,
                    -1283, 1113, 404, -1730, -167, 212, -710, 0, -141, 512, 249, -653, -1273, -108,
                    -623, 1703, 1887, -3234, -520, -1536, 308, -392, 1312, 0, 261, -946, -461,
                    -1792, -2017, -543, 139, 1138, -559, 3138, 200, -1500, 402, -512, 1715, 0, 341,
                    -1236, -602, -1744, 704, -2482, -1678, -400, -644, -743, -545,
                ],
            ),
        ] {
            let samples = std::array::from_fn(|i| {
                ((i * 73 + i * i * 31 + 27) % (1 << bits)) as i32 - (1 << (bits - 1))
            });
            assert_eq!(quantize(&samples, &[1; 64], bits), expected);
        }
    }
}
