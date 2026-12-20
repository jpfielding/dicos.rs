#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

// The second frame is regular Modular, one extra, two Over modes,
// duration one, last and unnamed. Restoration begins at bit 35.
// Keep the frame's entropy data and byte-aligned TOC sizes intact.
fn filter(bytes: &[u8], gabor: bool, iterations: u8) -> Vec<u8> {
    let image = jxl_oxide::JxlImage::builder().read(bytes).unwrap();
    let start = image.frame_offset(1).unwrap();
    let mut header =
        u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap()) & 0xffff_ffff_ffff;
    assert_eq!(header >> 35, 0);
    header |= u64::from(gabor) << 36;
    // When Gabor is enabled, leave its custom-weights flag clear.
    let epf = 37 + usize::from(gabor);
    header |= u64::from(iterations) << epf;
    // Nonzero EPF iterations require two zero custom flags and a
    // binary16 Modular sigma of 8.0 before the remaining zero fields.
    let len = if iterations > 0 {
        header |= 0x4800u64 << (epf + 4);
        8
    } else {
        6
    };
    let mut result = bytes.to_vec();
    result.splice(
        start..start + 6,
        header.to_le_bytes()[..len].iter().copied(),
    );
    result
}

fn animation(colors: usize) -> Vec<u8> {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 3,
        ..Default::default()
    }];
    let mut bg = vec![GrayImage::new(7, 19, 32u32); colors];
    bg.push(GrayImage::new(1, 3, 255));
    let mut fg: Vec<_> = (0..colors)
        .map(|c| {
            let samples = (0..7 * 19u32)
                .map(|i| 80 + c as u32 * 28 + (i * (17 + c as u32) + i * i * 3) % 11)
                .collect();
            GrayImage::from_data(7, 19, samples).unwrap()
        })
        .collect();
    fg.push(GrayImage::from_data(1, 3, vec![127, 219, 165]).unwrap());
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let top = JpegXlLayer {
        planes: &fg,
        blend: Over {
            alpha: 0,
            clamp: true,
        },
        info: 1u32.into(),
        ..base
    };
    let container = timing
        .encode_layers((7, 19), &[base, top], depth, &extras)
        .unwrap();
    let start = container.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    container[start..].to_vec()
}

#[test]
fn restoration_precedes_blending_with_singleton_alpha() {
    for colors in [1, 3] {
        let input = animation(colors);
        let plain = JpegXlDecoder::new_checked(&input)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        for (gabor, iters) in [(true, 0), (false, 1), (false, 2), (false, 3), (true, 2)] {
            let bytes = filter(&input, gabor, iters);
            let case = format!("colors={colors} gabor={gabor} iters={iters}");
            let parsed = jxl_oxide::JxlImage::builder()
                .read(bytes.as_slice())
                .unwrap();
            let filters = &parsed.frame(1).unwrap().header().restoration_filter;
            assert_eq!(filters.gab.enabled(), gabor);
            assert_eq!(filters.epf.enabled(), iters != 0);
            #[cfg(feature = "jpeg-xl-reference")]
            let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
            let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
            let actual = decoder.rgba_frame(0).unwrap();
            let planes = decoder.planar_frame(0).unwrap();
            assert!(
                actual
                    .data()
                    .iter()
                    .zip(plain.data())
                    .any(|(p, q)| (p[0] - q[0]).abs() > 1e-5),
                "{case} had no effect"
            );
            for (i, p) in actual.data().iter().enumerate() {
                for c in 0..3 {
                    assert_eq!(p[c], planes[c % colors].data()[i]);
                }
                assert_eq!(p[3], 1.);
                #[cfg(feature = "jpeg-xl-reference")]
                for (a, b) in p.iter().zip(reference.data()[i]) {
                    assert!((a - b).abs() < 1e-5, "{case} pixel {i}: {a} != {b}");
                }
            }
        }
    }
}
