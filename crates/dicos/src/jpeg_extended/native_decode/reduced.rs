//! Reduced JPEG IDCT. Each basis row averages adjacent full-size samples
//! on one axis. Preserve the extra fractional bits of the summed weights
//! until rounding at the end of each pass.

const HALF: [[i64; 8]; 4] = [
    [16384, 20995, 15137, 7373, 0, -4926, -6270, -4176],
    [16384, 8697, -15137, -17799, 0, 11893, 6270, -1730],
    [16384, -8697, -15137, 17799, 0, -11893, 6270, 1730],
    [16384, -20995, 15137, -7373, 0, 4926, -6270, 4176],
];
const QUARTER: [[i64; 8]; 2] = [
    [32768, 29692, 0, -10426, 0, 6967, 0, -5906],
    [32768, -29692, 0, 10426, 0, -6967, 0, 5906],
];

pub(super) fn idct(block: &[i32; 64], quant: &[u16; 64], precision: u8, size: usize) -> [i32; 16] {
    let mut result = [0; 16];
    // Bound malformed inputs before the two matrix products.
    let dequant = |i: usize| i64::from(block[i].saturating_mul(i32::from(quant[i])));
    let (basis, bits): (&[[i64; 8]], u32) = match size {
        1 => {
            result[0] = ((dequant(0) + 4) >> 3) as i32;
            return result;
        }
        2 => (&QUARTER, 15),
        4 => (&HALF, 14),
        _ => unreachable!("invalid reduced IDCT size"),
    };
    let extra = if precision == 8 { 2 } else { 1 };
    let round = |sum: i64, shift: u32| (sum + (1 << (shift - 1))) >> shift;
    for (y, vertical) in basis.iter().enumerate() {
        let row: [i64; 8] = std::array::from_fn(|x| {
            let sum = vertical
                .iter()
                .enumerate()
                .map(|(i, w)| w * dequant(i * 8 + x))
                .sum();
            round(sum, bits - extra)
        });
        for (x, horizontal) in basis.iter().enumerate() {
            let sum = horizontal.iter().zip(row).map(|(w, v)| w * v).sum();
            result[y * size + x] =
                round(sum, bits + extra + 3).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_ac_reference() {
        // Centered libjpeg-turbo 3.2.1 outputs for this quantized block.
        let block = std::array::from_fn(|i| (i as i32 * 13 + 2) % 19 - 9);
        let quant = std::array::from_fn(|i| 1 + i as u16 % 4);
        for precision in [8, 12] {
            assert_eq!(idct(&block, &quant, precision, 1)[0], -1);
            assert_eq!(&idct(&block, &quant, precision, 2)[..4], &[0, -1, 2, -4]);
            assert_eq!(
                idct(&block, &quant, precision, 4),
                [3, -5, -7, 2, 1, 0, 0, 1, 0, 4, -3, 2, -6, 10, -11, -3]
            );
        }
    }

    #[test]
    fn dc_and_cancelled_frequencies() {
        for precision in [8, 12] {
            for size in [1, 2, 4] {
                for (dc, expected) in [(-5, -1), (-4, 0), (3, 0), (4, 1)] {
                    let mut block = [0; 64];
                    block[0] = dc;
                    block[size] = 200;
                    block[size * 8] = -100;
                    let result = idct(&block, &[1; 64], precision, size);
                    assert!(result[..size * size].iter().all(|&v| v == expected));
                }
            }
        }
    }
}
