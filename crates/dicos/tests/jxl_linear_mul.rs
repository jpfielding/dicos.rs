#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Multiply, Replace},
    JpegXlDecoder, JpegXlLayer,
};

fn linear_rgb(clamp: bool) -> Vec<u8> {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let planes = |values: [f32; 3]| values.map(|v| GrayImage::new(2, 2, v.to_bits()));
    let bg = planes([2., 0.5, 0.25]);
    let fg = planes([0.25, 1.5, -0.5]);
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let layer = JpegXlLayer {
        planes: &fg,
        blend: Multiply { clamp },
        info: 1.into(),
        ..base
    };
    let bytes = timing
        .encode_layers((2, 2), &[base, layer], depth, &[])
        .unwrap();
    let raw = &bytes[bytes.windows(4).position(|w| w == b"jxlc").unwrap() + 4..];
    let image = jxl_oxide::JxlImage::builder().read(raw).unwrap();
    let end = image.frame_offset(0).unwrap();
    let last = (0..end * 8)
        .rev()
        .find(|&i| raw[i / 8] & (1 << (i % 8)) != 0)
        .unwrap();
    // Replace the default sRGB bit with explicit RGB, D65, sRGB primaries,
    // linear transfer (enum 8) and relative intent. Preserve the frame bytes.
    let mut bit = last - 4;
    let mut out = raw[..end].to_vec();
    out.resize(end + 2, 0);
    for (width, value) in [
        (2, 0),
        (2, 0),
        (2, 1),
        (2, 1),
        (1, 0),
        (2, 2),
        (4, 6),
        (2, 1),
        (1, 1),
        (2, 0),
        (1, 1),
    ] {
        for i in 0..width {
            let mask = 1 << (bit % 8);
            out[bit / 8] &= !mask;
            if value & (1 << i) != 0 {
                out[bit / 8] |= mask;
            }
            bit += 1;
        }
    }
    assert_eq!(out.len(), bit.div_ceil(8));
    out.extend_from_slice(&raw[end..]);
    out
}

#[test]
fn linear_rgb_clamps_foreground() {
    for clamp in [false, true] {
        let raw = linear_rgb(clamp);
        let image = jxl_oxide::JxlImage::builder().read(raw.as_slice()).unwrap();
        let jxl_color::ColourEncoding::Enum(profile) =
            &image.image_header().metadata.colour_encoding
        else {
            panic!("expected enumerated profile")
        };
        assert_eq!(profile.tf, jxl_color::TransferFunction::Linear);
        assert!(profile.is_srgb_gamut());
        let primary = JpegXlDecoder::new_checked(&raw)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        let reference = dicos::decode_jpeg_xl_rgba(&raw, 0).unwrap();
        let expected = if clamp {
            [0.5, 0.5, 0., 1.]
        } else {
            [0.5, 0.75, -0.125, 1.]
        };
        for (c, p) in primary.iter().enumerate() {
            assert_eq!(p.data(), [expected[c]; 4]);
        }
        assert_eq!(reference.data(), [expected; 4]);
    }
}
