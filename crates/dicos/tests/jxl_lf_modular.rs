#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer,
};

fn stream(data: Vec<u8>) -> Vec<u8> {
    if data.starts_with(&[255, 10]) {
        return data;
    }
    let pos = data.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    data[pos..].to_vec()
}

fn animation(multiply: bool) -> (Vec<u8>, Vec<u8>, usize) {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 3,
        ..Default::default()
    }];
    let planes = |size, value, alpha| {
        let mut p = vec![GrayImage::new(size, size, value); 3];
        p.push(GrayImage::new(1, 1, alpha));
        p
    };
    let a = planes(8, 10, 255);
    let b = planes(8, 220, 128);
    let base = JpegXlLayer {
        planes: &a,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 1u32.into(),
    };
    let over = JpegXlLayer {
        planes: &b,
        blend: JpegXlBlend::Over {
            alpha: 0,
            clamp: true,
        },
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let layers = if multiply {
        let plus = JpegXlLayer {
            blend: JpegXlBlend::Add,
            info: 0u32.into(),
            ..base
        };
        vec![
            base,
            plus,
            JpegXlLayer {
                blend: JpegXlBlend::Multiply { clamp: true },
                ..over
            },
        ]
    } else {
        vec![base, over]
    };
    let data = stream(
        timing
            .encode_layers((8, 8), &layers, depth, &extras)
            .unwrap(),
    );
    let at = jxl_oxide::JxlImage::builder()
        .read(&data[..])
        .unwrap()
        .frame_offset(1)
        .unwrap();
    let low = stream(
        dicos::encode_jpeg_xl_planar_with_metadata(&planes(1, 64, 255), depth, &extras).unwrap(),
    );
    let offset = jxl_oxide::JxlImage::builder()
        .read(&low[..])
        .unwrap()
        .frame_offset(0)
        .unwrap();
    // Replace the still header with a level-one Modular LF header, preserving its TOC.
    let mut lf = low[offset..].to_vec();
    lf[..4].copy_from_slice(&((1u32 << 11) | 10).to_le_bytes());
    (data, lf, at)
}

#[test]
fn interleaved_lf_frame_does_not_replace_the_canvas() {
    let (base, lf, at) = animation(false);
    let expected = JpegXlDecoder::new_checked(&base)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    for use_lf in [false, true] {
        let mut bytes = base.clone();
        if use_lf {
            // Flag 32 uses 8 more bits and omits two upsampling fields.
            let h = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
            let next = ((h & 0x0fff_ffff_f800) << 4) | (15 << 6) | 0x28;
            bytes[at..at + 6].copy_from_slice(&next.to_le_bytes()[..6]);
            assert!(JpegXlDecoder::new_checked(&bytes).is_err());
        }
        bytes.splice(at..at, lf.iter().copied());
        #[cfg(feature = "jpeg-xl-reference")]
        let peer = dicos::decode_jpeg_xl_rgba(&bytes, 1).unwrap();
        let image = jxl_oxide::JxlImage::builder().read(&bytes[..]).unwrap();
        assert_eq!(image.frame(1).unwrap().header().lf_level, 1);
        assert_eq!(
            image.frame(2).unwrap().header().flags.use_lf_frame(),
            use_lf
        );
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        assert_eq!(decoder.frame_count(), 2);
        let actual = decoder.rgba_frame(1).unwrap();
        assert_eq!(actual, expected);
        #[cfg(feature = "jpeg-xl-reference")]
        for (a, b) in actual
            .data()
            .as_flattened()
            .iter()
            .zip(peer.data().as_flattened())
        {
            assert!((a - b).abs() < 1e-5);
        }
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn low_frequency_frame_preserves_multiply_correction() {
    let (mut bytes, lf, at) = animation(true);
    bytes.splice(at..at, lf);
    let expected = 256. / 255.;
    let frame = dicos::decode_jpeg_xl_frame(&bytes, 1).unwrap();
    for &alpha in frame.extras[0].data() {
        assert!((alpha - expected).abs() < 1e-5, "alpha={alpha}");
    }
}
