//! Accurate integer IDCT. The Loeffler factorization uses 13 fractional
//! bits and postpones the overall division by eight until the row pass.

fn pass([a, b, c, d, e, f, g, h]: [i64; 8], shift: u32) -> [i64; 8] {
    // Fold the half-unit rounding bias into the DC term, which contributes
    // with positive unit weight to every result, including negative samples.
    let dc = (a << 13) + (1 << (shift - 1));
    let low = dc + (e << 13);
    let high = dc - (e << 13);
    let rotate = (c + g) * 4433;
    let u = rotate + c * 6270;
    let v = rotate - g * 15137;
    let even = [low + u, high + v, high - v, low - u];

    let common = (b + d + f + h) * 9633;
    let outer = (b + h) * 7373;
    let inner = (d + f) * 20995;
    let left = common - (b + f) * 3196;
    let right = common - (d + h) * 16069;
    let odd = [
        left + b * 12299 - outer,
        right + d * 25172 - inner,
        left + f * 16819 - inner,
        right + h * 2446 - outer,
    ];

    let mut output = [0; 8];
    for i in 0..4 {
        output[i] = (even[i] + odd[i]) >> shift;
        output[7 - i] = (even[i] - odd[i]) >> shift;
    }
    output
}

pub(super) fn idct(block: &[i32; 64], quant: &[u16; 64], precision: u8) -> [i32; 64] {
    let extra = if precision == 8 { 2 } else { 1 };
    let mut rows = [[0; 8]; 8];
    for x in 0..8 {
        let column = std::array::from_fn(|y| {
            let i = y * 8 + x;
            // Even a broken stream must leave headroom for two rotations.
            // Valid 12-bit quantized coefficients times 16-bit steps fit i32.
            let value = i64::from(block[i]) * i64::from(quant[i]);
            value.clamp(i32::MIN.into(), i32::MAX.into())
        });
        for (row, value) in rows.iter_mut().zip(pass(column, 13 - extra)) {
            row[x] = value;
        }
    }
    let mut output = [0; 64];
    for (dst, row) in output.chunks_exact_mut(8).zip(rows) {
        for (sample, value) in dst.iter_mut().zip(pass(row, 16 + extra)) {
            *sample = value.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_rounds_ties_toward_positive_infinity() {
        for bits in [8, 12] {
            for (dc, expected) in [(-3, -1), (-1, 0), (0, 0), (1, 1), (3, 2)] {
                let mut block = [0; 64];
                block[0] = dc;
                assert_eq!(idct(&block, &[4; 64], bits), [expected; 64]);
            }
        }
    }

    #[test]
    fn horizontal_and_vertical_basis_vectors() {
        // 128 * sqrt(2) / 8 * cos((2*x+1)*pi/16), rounded.
        let wave = [22, 19, 13, 4, -4, -13, -19, -22];
        for bits in [8, 12] {
            for freq in [1, 8] {
                let mut block = [0; 64];
                block[freq] = 16;
                let mut quant = [1; 64];
                quant[freq] = 8;
                let pixels = idct(&block, &quant, bits);
                for (i, sample) in pixels.iter().enumerate() {
                    assert_eq!(*sample, wave[(i / freq) % 8]);
                }
            }
        }
    }

    #[test]
    fn extreme_inputs_saturate_without_wrapping() {
        for bits in [8, 12] {
            for value in [i32::MIN, i32::MAX] {
                assert_eq!(idct(&[value; 64], &[u16::MAX; 64], bits)[0], value);
            }
        }
    }
}
