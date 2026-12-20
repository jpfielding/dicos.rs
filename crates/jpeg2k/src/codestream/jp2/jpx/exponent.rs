//! Shared-exponent channels (T.801 Table M.35bis).

/// Reconstruct the native channel value, before color conversion.
pub(super) fn reconstruct(mantissa: i64, exponent: i64) -> f32 {
    // V = mantissa × 2^(exponent − 136). Below −52 even a 38-bit
    // mantissa gives less than half the least f32 subnormal. At 264
    // every nonzero mantissa overflows. Clamping keeps the power of
    // two finite and normal in f64, including for a zero mantissa.
    let power = exponent.clamp(-52, 264) - 136;
    let scale = f64::from_bits(((power + 1023) as u64) << 52);
    // The product is exact in f64. Round only once, including at ties.
    (mantissa as f64 * scale) as f32
}

#[cfg(test)]
mod tests {
    use super::reconstruct;

    #[test]
    fn shared_exponent_scaling_and_rounding() {
        assert_eq!(reconstruct(128, 129), 1.);
        assert_eq!(reconstruct(-3, 135), -1.5);
        assert_eq!(reconstruct((1 << 24) + 1, 112), 1.);
        assert_eq!(
            reconstruct((1 << 24) + 3, 112).to_bits(),
            1f32.to_bits() + 2
        );
        assert_eq!(reconstruct((1 << 38) - 1, 98), 1.);
        assert_eq!(reconstruct(-(1 << 37), 99), -1.);
    }

    #[test]
    fn subnormal_ties_and_signed_zero() {
        assert_eq!(reconstruct(1, -13).to_bits(), 1);
        assert_eq!(reconstruct(1, -14).to_bits(), 0);
        assert_eq!(reconstruct(3, -14).to_bits(), 2);
        assert_eq!(reconstruct((1 << 38) - 1, -52).to_bits(), 0);
        // Rounding this mantissa to f32 before scaling would give zero.
        assert_eq!(reconstruct((1 << 37) + 1, -51).to_bits(), 1);
        assert_eq!(reconstruct(-1, -(1 << 37)).to_bits(), (-0f32).to_bits());
        assert_eq!(reconstruct((1 << 24) - 1, -14), f32::MIN_POSITIVE);
    }

    #[test]
    fn overflow_boundary_and_large_unsigned_exponent() {
        assert_eq!(reconstruct((1 << 24) - 1, 240), f32::MAX);
        assert_eq!(reconstruct((1 << 25) - 1, 239), f32::INFINITY);
        assert_eq!(reconstruct(-1, 264), f32::NEG_INFINITY);
        assert_eq!(reconstruct(1, (1 << 38) - 1), f32::INFINITY);
        assert_eq!(reconstruct(0, (1 << 38) - 1), 0.);
    }
}
