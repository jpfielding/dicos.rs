//! Implicit-leading-bit binary channels (T.801 Table M.35bis).

/// The caller validates the layout (one sign bit, at least two exponent
/// bits, at least one fraction bit, and at most 38 bits in total).
pub(super) fn reconstruct(word: u64, precision: u8, fraction: u8) -> f32 {
    debug_assert!((4..=38).contains(&precision) && (1..=precision - 3).contains(&fraction));
    let sign = (((word >> (precision - 1)) & 1) as u32) << 31;
    let exponent_mask = (1u64 << (precision - 1 - fraction)) - 1;
    let exponent = (word >> fraction) & exponent_mask;
    let implicit = 1u64 << fraction;
    let trailing = word & (implicit - 1);
    if exponent == exponent_mask {
        // Retain high payload bits and never narrow a NaN to infinity.
        let payload = if trailing == 0 {
            0
        } else {
            ((trailing << 23 >> fraction) as u32).max(1)
        };
        return f32::from_bits(sign | 0x7f80_0000 | payload);
    }

    // Subnormals use the smallest normal exponent without the leading bit.
    let bias = (exponent_mask >> 1) as i64;
    let power = exponent.max(1) as i64 - bias - i64::from(fraction);
    let significand = if exponent == 0 {
        trailing
    } else {
        implicit | trailing
    };
    // Reuse the exact f64 scaling of shared-exponent channels, whose bias is 136.
    let value = super::exponent::reconstruct(significand as i64, power + 136);
    f32::from_bits(sign | value.to_bits())
}

#[cfg(test)]
mod tests {
    use super::reconstruct;

    #[test]
    fn every_binary16_word() {
        for word in 0..=u16::MAX {
            let expected = half::f16::from_bits(word).to_f32();
            let actual = reconstruct(u64::from(word), 16, 10);
            if expected.is_nan() {
                assert!(actual.is_nan());
                assert_eq!(actual.is_sign_negative(), expected.is_sign_negative());
            } else {
                assert_eq!(actual.to_bits(), expected.to_bits(), "{word:04x}");
            }
        }
    }

    #[test]
    fn binary32_preserves_bits_even_with_sign_extension() {
        for bits in [
            0, 1, 0x7fffff, 0x800000, 0x3f800000, 0x7f7fffff, 0x7f800000, 0x7f800001, 0x7fc00007,
        ] {
            for sign in [0, 0x80000000u32] {
                let word = bits | sign;
                assert_eq!(reconstruct(word as i32 as u64, 32, 23).to_bits(), word);
            }
        }
    }

    #[test]
    fn large_exponents_and_wide_fractions() {
        // 36 exponent bits. Both finite extremes are outside binary32 range.
        let all = (1u64 << 36) - 1;
        assert_eq!(reconstruct((all - 1) << 1, 38, 1), f32::INFINITY);
        assert_eq!(
            reconstruct((1 << 37) | 1, 38, 1).to_bits(),
            (-0f32).to_bits()
        );
        assert_eq!(reconstruct((all >> 1) << 1 | 1, 38, 1), 1.5);
        // Two exponent bits leave 35 fraction bits. A halfway value rounds
        // to even unless the least significant bit is also set.
        let halfway = (1 << 35) | (1 << 11);
        assert_eq!(reconstruct(halfway, 38, 35), 1.);
        assert_eq!(
            reconstruct(halfway + 1, 38, 35).to_bits(),
            1f32.to_bits() + 1
        );
        assert!(reconstruct((3 << 35) | 1, 38, 35).is_nan());
        // Ten exponent bits, 27 fraction bits. Round straight to subnormal.
        let tiny = (511 - 150) << 27;
        assert_eq!(reconstruct(tiny, 38, 27).to_bits(), 0);
        assert_eq!(reconstruct(tiny + 1, 38, 27).to_bits(), 1);
    }
}
