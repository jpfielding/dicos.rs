#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

fn fixture() -> (Vec<u8>, usize) {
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
        dim_shift: 2,
        ..Default::default()
    }];
    let mut background = vec![GrayImage::new(3, 11, 32u32); 3];
    background.push(GrayImage::new(1, 3, 255));
    let mut foreground: Vec<_> = (0..3u32)
        .map(|c| {
            let values = (0..33u32)
                .map(|i| 3 + 7 * c + ((i * 7 + c * 5) % 13))
                .collect();
            GrayImage::from_data(3, 11, values).unwrap()
        })
        .collect();
    foreground[2] = GrayImage::new(3, 11, 16);
    foreground.push(GrayImage::from_data(1, 3, vec![64, 213, 127]).unwrap());
    let base = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let top = JpegXlLayer {
        planes: &foreground,
        blend: Over {
            alpha: 0,
            clamp: true,
        },
        info: 1u32.into(),
        ..base
    };
    let bytes = timing
        .encode_layers((3, 11), &[base, top], depth, &extras)
        .unwrap();
    let start = bytes.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    let data = bytes[start..].to_vec();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap();
    (data, parsed.frame_offset(1).unwrap())
}

#[test]
fn modular_ycbcr_conversion_precedes_alpha_blending() {
    let (mut input, offset) = fixture();
    for gabor in [false, true] {
        // The original six-byte header has two Over modes, a one-tick
        // duration and no name. Enable default Gabor weights at bit 36.
        let mut header =
            u64::from_le_bytes(input[offset..offset + 8].try_into().unwrap()) & 0xffff_ffff_ffff;
        header |= u64::from(gabor) << 36;
        input[offset..offset + 6].copy_from_slice(&header.to_le_bytes()[..6]);
        let original = JpegXlDecoder::new_checked(&input)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        // Toggle do_ycbcr after the two zero flag bits. Three new two-bit
        // zero fields specify full-rate Cb, Y and Cr. The TOC moves one byte.
        assert_eq!(header & 127, 8);
        let shifted = (header & 63) | 64 | ((header & !127) << 6);
        let mut data = input.clone();
        data.splice(
            offset..offset + 6,
            shifted.to_le_bytes()[..7].iter().copied(),
        );
        let parsed = jxl_oxide::JxlImage::builder()
            .read(data.as_slice())
            .unwrap();
        assert!(parsed.frame(1).unwrap().header().do_ycbcr);
        assert_eq!(
            parsed
                .frame(1)
                .unwrap()
                .header()
                .restoration_filter
                .gab
                .enabled(),
            gabor
        );
        #[cfg(feature = "jpeg-xl-reference")]
        let reference = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
        let decoder = JpegXlDecoder::new_checked(&data).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        let rgba = decoder.rgba_frame(0).unwrap();
        for (i, pixel) in rgba.data().iter().enumerate() {
            // The control image blends the three planes without conversion.
            // Cr is constant 16 over background 32 even after Gabor filtering,
            // which gives us the effective alpha at each sample.
            let [cb, y, cr, _] = original.data()[i];
            let alpha = (32. - cr * 255.) / 16.;
            let luma = y + alpha * 128. / 255.;
            let bg = (1. - alpha) * 32. / 255.;
            let check = |actual: f32, target: f32| {
                assert!(
                    (actual - target).abs() < 1e-5,
                    "{i} gabor={gabor}: {actual} != {target}"
                )
            };
            check(pixel[0], luma + 1.402 * (cr - bg));
            check(
                pixel[1],
                luma - (0.299 * 1.402 * (cr - bg) + 0.114 * 1.772 * (cb - bg)) / 0.587,
            );
            check(pixel[2], luma + 1.772 * (cb - bg));
            check(pixel[3], 1.);
            for c in 0..4 {
                check(pixel[c], planes[c].data()[i]);
                #[cfg(feature = "jpeg-xl-reference")]
                check(pixel[c], reference.data()[i][c]);
            }
        }
    }
}
