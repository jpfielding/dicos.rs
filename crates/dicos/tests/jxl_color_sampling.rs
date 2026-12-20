#![cfg(feature = "jpeg-xl")]
use dicos::{encode_jpeg_xl_planar_with_metadata, GrayImage, JpegXlBitDepth, JpegXlDecoder};

// Extend the display dimensions without changing the stored Modular grid.
// Both dimensions use nine bits. Frame bits 7 and 8 select upsampling.
fn sampled(w: u32, h: u32, shift: u32, colors: usize, gabor: bool) -> Vec<u8> {
    let planes: Vec<_> = (0..colors)
        .map(|c| {
            let values = (0..w * h)
                .map(|i| (37 * c as u32 + 53 * if w > h { i % w } else { i / w }) % 256)
                .collect();
            GrayImage::from_data(w, h, values).unwrap()
        })
        .collect();
    let mut data = encode_jpeg_xl_planar_with_metadata(
        &planes,
        JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
        &[],
    )
    .unwrap();
    let frame = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap()
        .frame_offset(0)
        .unwrap();
    let mut header = u64::from_le_bytes(data[..8].try_into().unwrap());
    for (pos, size) in [(19, h), (33, w)] {
        assert_eq!((header >> pos) & 511, u64::from(size - 1));
        header &= !(511 << pos);
        header |= u64::from((size << shift) - 1) << pos;
    }
    data[..8].copy_from_slice(&header.to_le_bytes());
    data[frame] |= (shift as u8) << 7;
    data[frame + 1] |= (shift as u8) >> 1;
    // The unnamed still frame has its Gabor enable bit at bit 20.
    // Default weights add one zero bit within the existing TOC padding.
    if gabor {
        data[frame + 2] |= 1 << 4;
    }
    data
}

#[test]
fn singleton_color_matches_duplicated_axis() {
    for colors in [1, 3] {
        for shift in 1..=3 {
            for (vertical, gabor) in [(true, false), (false, false), (true, true), (false, true)] {
                let bytes = |short| {
                    if vertical {
                        sampled(short, 7, shift, colors, gabor)
                    } else {
                        sampled(7, short, shift, colors, gabor)
                    }
                };
                let input = bytes(1);
                let parsed = jxl_oxide::JxlImage::builder()
                    .read(input.as_slice())
                    .unwrap();
                let header = parsed.frame(0).unwrap().header();
                assert_eq!(header.upsampling, 1 << shift);
                assert_eq!(header.restoration_filter.gab.enabled(), gabor);
                let decoder = JpegXlDecoder::new_checked(&input).unwrap();
                let pixels = decoder.rgba_frame(0).unwrap();
                let expanded = JpegXlDecoder::new_checked(&bytes(2))
                    .unwrap()
                    .rgba_frame(0)
                    .unwrap();
                #[cfg(feature = "jpeg-xl-reference")]
                let reference = dicos::decode_jpeg_xl_rgba(&input, 0).unwrap();
                for (i, pixel) in pixels.data().iter().enumerate() {
                    let w = pixels.width() as usize;
                    let expected = expanded.data()[i / w * expanded.width() as usize + i % w];
                    for c in 0..4 {
                        assert!(
                            (pixel[c] - expected[c]).abs() < 1e-5,
                            "{colors} {shift} {vertical} {i} {pixel:?} {expected:?}"
                        );
                        #[cfg(feature = "jpeg-xl-reference")]
                        assert!((pixel[c] - reference.data()[i][c]).abs() < 1e-5);
                    }
                }
            }
        }
    }
}
