//! DCMTK +w6 compatibility for 16-bit lossless JPEG.

/// Interpret each neighbor as a signed short before arithmetic promotion,
/// as in DCMTK's PREDICTOR4A through PREDICTOR7A. Only the reconstructed
/// sample wraps to 16 bits. The caller handles scan and row boundaries.
pub(crate) fn predict(left: u16, above: u16, diagonal: u16, predictor: u8) -> i32 {
    let [a, b, c] = [left, above, diagonal].map(|word| i32::from(word as i16));
    match predictor {
        4 => a + b - c,
        5 => a + ((b - c) >> 1),
        6 => b + ((a - c) >> 1),
        7 => (a + b) >> 1,
        _ => unreachable!("legacy prediction only applies to predictors 4–7"),
    }
}

#[cfg(test)]
mod tests {
    use super::predict;

    #[test]
    fn arithmetic_promotes_before_subtracting() {
        assert_eq!(predict(0x8000, 0x8000, 0x7fff, 4), -98303);
        assert_eq!(predict(9, 0x8000, 0x7fff, 5), 9 - 32768);
        assert_eq!(predict(0x7fff, 9, 0x8000, 6), 9 + 32767);
    }

    #[test]
    fn negative_odd_values_round_down() {
        assert_eq!(predict(1, 0xffff, 0, 5), 0);
        assert_eq!(predict(0xffff, 1, 0, 6), 0);
        assert_eq!(predict(0x8000, 0x7fff, 0, 7), -1);
    }
}
