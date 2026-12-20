//! Extended YCC (enumerated color space 24).

// Expand centered channels by the ratio of their code counts. This maps
// neutral chroma exactly to the target midpoint, unlike endpoint scaling.
// Signed luma has the same binary scale but no bias in the conversion matrix.
pub(super) fn render(
    [y, cb, cr]: [i64; 3],
    [ym, cbm, crm]: [i64; 3],
    max: i64,
    signed_y: bool,
) -> [i64; 3] {
    let expand = |v, m| v * ((max + 1) / (m + 1));
    let y = if signed_y {
        expand(y, ym) - (max + 1) / 2
    } else {
        super::scale(y, ym, max, None)
    };
    to_rgb([y, expand(cb, cbm), expand(cr, crm)], max)
}

// Match OpenJPEG 2.5.4 color_esycc_to_rgb, including single-precision
// arithmetic and rounding after the full sum. Both chroma channels arrive
// biased to the unsigned range, even if their source planes were signed.
fn to_rgb([y, cb, cr]: [i64; 3], max: i64) -> [i64; 3] {
    let midpoint = (max + 1) / 2;
    let y = y as f32;
    let cb = (cb - midpoint) as f32;
    let cr = (cr - midpoint) as f32;
    [
        y - 0.0000368 * cb + 1.40199 * cr,
        1.0003 * y - 0.344125 * cb - 0.7141128 * cr,
        0.999823 * y + 1.77204 * cb - 0.000008 * cr,
    ]
    .map(|v| ((v + 0.5) as i64).clamp(0, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_luma_and_neutral_chroma() {
        assert_eq!(render([10, 128, 8], [15, 255, 15], 255, true), [32; 3]);
        assert_eq!(render([7, 128, 8], [15, 255, 15], 255, false), [119; 3]);
        assert_eq!(render([7, 128, 8], [15, 255, 15], 255, true), [0; 3]);
    }

    // opj_compress -n 1 -mct 0 on PPM triples, then set colr to 24
    // and export PPM with opj_decompress 2.5.4.
    #[test]
    fn openjpeg_clipping_and_rounding() {
        for (input, expected) in [
            ([0, 128, 128], [0, 0, 0]),
            ([112, 128, 128], [112, 112, 112]),
            ([255, 128, 128], [255, 255, 255]),
            ([100, 30, 175], [166, 100, 0]),
            ([10, 255, 0], [0, 58, 235]),
            ([220, 255, 255], [255, 86, 255]),
            ([40, 0, 0], [0, 175, 0]),
            ([128, 127, 129], [129, 128, 126]),
        ] {
            assert_eq!(to_rgb(input, 255), expected);
        }
    }

    #[test]
    fn openjpeg_high_precision() {
        for (input, expected) in [
            ([32768, 32768, 32768], [32768, 32778, 32762]),
            ([65535, 32768, 32768], [65535, 65535, 65523]),
            ([28485, 17942, 53821], [58002, 18561, 2208]),
            ([14429, 40549, 27681], [7297, 15388, 28215]),
        ] {
            assert_eq!(to_rgb(input, 65535), expected);
        }
    }
}
