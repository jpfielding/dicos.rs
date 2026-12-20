//! Scaled Arai–Agui–Nakajima DCT with floating-point butterflies.
//! The per-frequency normalization is folded into the quantization step.

// sqrt(2) cos(k pi/16) for k > 0, rounded to nine decimal places to
// match the scalar cjpeg divisor construction.
const SCALE: [f64; 8] = [
    1.,
    1.387039845,
    1.306562965,
    1.175875602,
    1.,
    0.785694958,
    0.541196100,
    0.275899379,
];

fn transform(x: [f32; 8]) -> [f32; 8] {
    let [a, b, c, d] = std::array::from_fn(|i| x[i] + x[7 - i]);
    let [e, f, g, h] = std::array::from_fn(|i| x[i] - x[7 - i]);
    let dc = a + d;
    let mid = b + c;
    let edge = a - d;
    let even = ((b - c) + edge) * std::f32::consts::FRAC_1_SQRT_2;

    let left = h + g;
    let right = f + e;
    let shared = (left - right) * 0.382_683_43;
    let low = right * SCALE[2] as f32 + shared;
    let high = left * SCALE[6] as f32 + shared;
    let odd = (g + f) * std::f32::consts::FRAC_1_SQRT_2;
    [
        dc + mid,
        (e + odd) + low,
        edge + even,
        (e - odd) - high,
        dc - mid,
        (e - odd) + high,
        edge - even,
        (e + odd) - low,
    ]
}

pub(super) fn quantize(samples: &[i32; 64], quant: &[u16; 64]) -> [i32; 64] {
    let rows: [[f32; 8]; 8] =
        std::array::from_fn(|y| transform(std::array::from_fn(|x| samples[y * 8 + x] as f32)));
    let mut block = [0; 64];
    for x in 0..8 {
        let column = transform(std::array::from_fn(|y| rows[y][x]));
        for y in 0..8 {
            let i = y * 8 + x;
            let divisor = f64::from(quant[i]) * SCALE[y] * SCALE[x] * 8.;
            let value = column[y] * divisor.recip() as f32;
            // Shift the full 12-bit coefficient range into positive values
            // before truncating. The addition itself must round in f32.
            block[i] = (value + 16384.5) as i32 - 16384;
        }
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_ties_round_up() {
        for (level, expected) in [(-1, 0), (1, 1), (-3, -1), (3, 2)] {
            let mut block = [0; 64];
            block[0] = expected;
            assert_eq!(quantize(&[level; 64], &[16; 64]), block);
        }
    }

    #[test]
    fn scalar_cjpeg_coefficients() {
        // libjpeg-turbo 3.2.1, JSIMD_FORCENONE=1, -dct float -quality 100.
        for (bits, expected) in [
            (
                8,
                [
                    -152, 60, 135, 7, -104, 27, -177, -32, 11, -127, -68, 13, -51, -60, -12, 22,
                    -66, 3, -36, 70, 136, -74, -41, -102, -159, -3, -186, -6, -84, 37, 87, 45, -96,
                    38, 66, -9, -32, -44, 76, -25, -57, 133, 97, 101, -95, -18, 8, -43, -76, 40,
                    87, -39, -91, -17, 100, 15, 90, -42, 4, 20, -43, 11, 26, -10,
                ],
            ),
            (
                12,
                [
                    -1912, 93, 1498, -1270, 248, -249, 1025, 464, -438, -2017, 893, 355, -2009,
                    -1283, 1112, 404, -1730, -167, 212, -710, 0, -141, 512, 249, -653, -1273, -108,
                    -623, 1703, 1887, -3234, -520, -1536, 308, -392, 1312, 0, 261, -946, -461,
                    -1792, -2017, -544, 139, 1138, -559, 3138, 200, -1500, 402, -512, 1714, 0, 341,
                    -1236, -602, -1744, 704, -2482, -1678, -400, -644, -743, -545,
                ],
            ),
        ] {
            let samples = std::array::from_fn(|i| {
                let i = i as i32;
                (i * 73 + i * i * 31 + 27) % (1 << bits) - (1 << (bits - 1))
            });
            assert_eq!(quantize(&samples, &[1; 64]), expected);
        }
    }
}
