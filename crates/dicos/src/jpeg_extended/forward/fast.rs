//! Scaled Arai–Agui–Nakajima transform with eight fractional bits.
//! The scalar fast transform truncates each rotation before the next sum.
use crate::jpeg_extended::native_decode::fast::SCALE;

fn pass([a, b, c, d, e, f, g, h]: [i32; 8]) -> [i32; 8] {
    let outer = (a + h) + (d + e);
    let inner = (b + g) + (c + f);
    let diff = (a + h) - (d + e);
    let diagonal = ((diff + (b + g) - (c + f)) * 181) >> 8;

    let low = (d - e) + (c - f);
    let high = (b - g) + (a - h);
    let mid = (((c - f) + (b - g)) * 181) >> 8;
    let common = ((low - high) * 98) >> 8;
    let u = common + ((low * 139) >> 8);
    let v = common + ((high * 334) >> 8);
    let plus = a - h + mid;
    let minus = a - h - mid;
    [
        outer + inner,
        plus + v,
        diff + diagonal,
        minus - u,
        outer - inner,
        minus + u,
        diff - diagonal,
        plus - v,
    ]
}

/// Centered 8- or 12-bit input, natural order. The AAN output scale
/// includes a factor of eight, reducing the table shift from 14 to 11.
pub(super) fn quantize(samples: &[i32; 64], quant: &[u16; 64]) -> [i32; 64] {
    let mut rows = [[0; 8]; 8];
    for (row, src) in rows.iter_mut().zip(samples.chunks_exact(8)) {
        *row = pass(std::array::from_fn(|i| src[i]));
    }
    let mut result = [0; 64];
    for x in 0..8 {
        let column = pass(rows.map(|row| row[x]));
        for (y, value) in column.into_iter().enumerate() {
            let i = y * 8 + x;
            let divisor = ((i64::from(quant[i]) * SCALE[i] + 1024) >> 11).max(1) as i32;
            result[i] = value.signum() * ((value.abs() + divisor / 2) / divisor);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::quantize;

    #[test]
    fn signed_dc_rounds_away_from_zero() {
        for v in [-1, 1] {
            let out = quantize(&[v; 64], &[16; 64]);
            assert_eq!(out[0], v);
            assert_eq!(out[1..], [0; 63]);
        }
    }

    #[test]
    fn scalar_cjpeg_coefficients() {
        // libjpeg-turbo 3.2.1, JSIMD_FORCENONE=1 cjpeg -dct fast -quality 100
        // -precision 8 or 12, extracted with jpeg_read_coefficients.
        for (bits, expected) in [
            (
                8,
                [
                    -152, 60, 140, 8, -104, 29, -191, -35, 11, -130, -71, 13, -52, -58, -13, 21,
                    -69, 3, -35, 72, 142, -77, -39, -98, -167, -3, -191, -6, -88, 40, 89, 40, -96,
                    38, 69, -9, -32, -46, 83, -28, -59, 129, 100, 107, -99, -18, 8, -37, -83, 40,
                    82, -39, -98, -19, 118, 19, 100, -44, 3, 17, -48, 10, 32, -6,
                ],
            ),
            (
                12,
                [
                    -1912, 93, 1566, -1328, 248, -259, 1110, 510, -442, -2066, 924, 357, -2025,
                    -1245, 1114, 404, -1808, -172, 207, -728, 0, -144, 483, 237, -682, -1275, -111,
                    -628, 1781, 1997, -3298, -458, -1536, 310, -410, 1372, 0, 272, -1024, -504,
                    -1878, -1954, -558, 150, 1189, -558, 3566, 168, -1624, 402, -483, 1747, 0, 385,
                    -1448, -712, -1924, 708, -2379, -1452, -448, -557, -893, -331,
                ],
            ),
        ] {
            let input = std::array::from_fn(|i| {
                ((i * 73 + i * i * 31 + 27) % (1 << bits)) as i32 - (1 << (bits - 1))
            });
            assert_eq!(quantize(&input, &[1; 64]), expected);
        }
    }
}
