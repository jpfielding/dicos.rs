use super::{config, encode_integer, CodecError};
use crate::img::Image;

/// Encode gray, gray-alpha, RGB or RGBA at 8, 10, 12 or 16 bits.
/// Each color sample differs by at most `max_error` input code values,
/// including colors under transparent pixels. Straight alpha stays exact.
/// Set `max_error` to zero for lossless encoding.
pub fn encode_jpeg_xl_near_lossless<const N: usize>(
    image: &Image<[u16; N]>,
    bits: u16,
    max_error: u16,
) -> Result<Vec<u8>, CodecError> {
    let (width, height) = (image.width(), image.height());
    let samples = super::checked_samples(image, bits)?;
    // jixel 0.5.16 skips its color quantizer for high-depth grayscale.
    // Apply the same odd grid here, leaving every alpha sample untouched.
    let mut gray;
    let samples = if N <= 2 && bits > 8 && max_error != 0 {
        gray = samples.to_vec();
        let error = u32::from(max_error);
        let step = 2 * error + 1;
        let peak = (1u32 << bits) - 1;
        for value in gray.iter_mut().step_by(N) {
            *value = (((u32::from(*value) + error) / step * step).min(peak)) as u16;
        }
        &gray
    } else {
        samples
    };
    let options = config(100)
        .with_lossless(true)
        .with_fill_invisible(false)
        .with_near_lossless(max_error);
    encode_integer(samples, width, height, N, bits, &options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::JpegXlDecoder;

    fn check<const N: usize>(bits: u16) {
        let peak = (1u32 << bits) - 1;
        let pixels = (0..23 * 11u32)
            .map(|i| {
                std::array::from_fn(|c| {
                    if N % 2 == 0 && c == N - 1 && i % 7 == 0 {
                        0
                    } else {
                        ((i * (997 + c as u32 * 102) + c as u32 * 13) & peak) as u16
                    }
                })
            })
            .collect();
        let image = Image::<[u16; N]>::from_data(23, 11, pixels).unwrap();
        for k in [0, 3, u16::MAX] {
            let data = encode_jpeg_xl_near_lossless(&image, bits, k).unwrap();
            let planes = JpegXlDecoder::new(&data).unwrap().planar_frame(0).unwrap();
            assert_eq!(planes.len(), N);
            #[cfg(feature = "jpeg-xl-reference-decode")]
            let reference = crate::decode_jpeg_xl_rgba(&data, 0).unwrap();
            for (c, plane) in planes.iter().enumerate() {
                let alpha = N % 2 == 0 && c == N - 1;
                #[cfg(feature = "jpeg-xl-reference-decode")]
                {
                    let channel = if alpha { 3 } else { c };
                    for (pixel, source) in reference.data().iter().zip(image.data()) {
                        let decoded = (pixel[channel] * peak as f32).round() as u16;
                        assert!(decoded.abs_diff(source[c]) <= if alpha { 0 } else { k },
                            "reference {N} channels {bits} bits k={k} c={c} got={decoded} expected={}", source[c]);
                    }
                }
                let error = plane
                    .data()
                    .iter()
                    .zip(image.data())
                    .map(|(&v, p)| ((v * peak as f32).round() as u16).abs_diff(p[c]))
                    .max()
                    .unwrap();
                assert!(
                    error <= if alpha { 0 } else { k },
                    "{N} channels {bits} bits k={k} c={c} error={error}"
                );
                if k == 3 && !alpha {
                    assert!(error > 0, "unchanged {N} channels {bits} bits c={c}");
                }
            }
        }
    }

    #[test]
    fn bounded_color_and_exact_alpha() {
        for bits in [8, 10, 12, 16] {
            check::<1>(bits);
            check::<2>(bits);
            check::<3>(bits);
            check::<4>(bits);
        }
    }

    #[test]
    fn reject_invalid_input() {
        assert!(encode_jpeg_xl_near_lossless(&Image::new(2, 2, [256]), 8, 1).is_err());
        assert!(encode_jpeg_xl_near_lossless(&Image::new(2, 2, [1]), 9, 1).is_err());
        assert!(encode_jpeg_xl_near_lossless(&Image::new(2, 2, [1; 5]), 8, 1).is_err());
    }
}
