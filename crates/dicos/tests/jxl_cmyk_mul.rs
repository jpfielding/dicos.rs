#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Multiply, Replace},
    JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlLayer,
};
use jxl_oxide_common::Bundle;

fn raw(data: &[u8]) -> &[u8] {
    &data[data.windows(4).position(|w| w == b"jxlc").unwrap() + 4..]
}
fn header_len(raw: &[u8]) -> usize {
    let mut bits = jxl_bitstream::Bitstream::new(raw);
    jxl_oxide::ImageHeader::parse(&mut bits, ()).unwrap();
    bits.num_read_bits()
}

#[test]
#[ignore = "requires libjxl cmyk_layers profile"]
fn cmyk_clamps_foreground() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let file = std::fs::read(root.join("jxl/cmyk_layers.jxl")).unwrap();
    let profile = raw(&file);
    let mut bits = jxl_bitstream::Bitstream::new(profile);
    assert!(jxl_oxide::ImageHeader::parse(&mut bits, ())
        .unwrap()
        .metadata
        .colour_encoding
        .want_icc());
    let start = bits.num_read_bits();
    jxl_color::icc::read_icc(&mut bits).unwrap();
    let end = bits.num_read_bits();
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Thermal,
        bit_depth: depth,
        ..Default::default()
    }];
    let planes = |v: [f32; 4]| v.map(|x| GrayImage::new(2, 2, x.to_bits()));
    let bg = planes([0.25, 0.5, 2., 0.75]);
    let fg = planes([1.5, -0.5, 0.25, 1.5]);
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for clamp in [false, true] {
        let op = Multiply { clamp };
        let top = JpegXlLayer {
            planes: &fg,
            blend: op,
            extra_blends: &[op],
            info: 1.into(),
            ..base
        };
        let data = timing
            .encode_layers((2, 2), &[base, top], depth, &extras)
            .unwrap();
        let stream = raw(&data);
        let n = header_len(stream);
        // Thermal and Black share a six-bit type field. Preserve frame bytes.
        let mut header: Vec<_> = (0..n).map(|i| stream[i / 8] >> (i % 8) & 1).collect();
        assert_eq!(&header[n - 23..n - 17], &[0, 1, 0, 0, 1, 0]);
        header[n - 23..n - 17].copy_from_slice(&[0, 1, 0, 1, 0, 0]);
        // Replace default sRGB with explicit ICC RGB and copy the coded profile.
        header.splice(n - 5..n - 4, [0, 1, 0, 0]);
        header.extend((start..end).map(|i| profile[i / 8] >> (i % 8) & 1));
        let mut out: Vec<u8> = header
            .chunks(8)
            .map(|row| row.iter().enumerate().fold(0, |a, (i, v)| a | (v << i)))
            .collect();
        out.extend_from_slice(&stream[n.div_ceil(8)..]);
        let primary = JpegXlDecoder::new_checked(&out).unwrap();
        assert_eq!(
            primary.extra_channels()[0].ty,
            JpegXlExtraChannelType::Black
        );
        assert_eq!(
            primary.original_icc(),
            JpegXlDecoder::new(&file).unwrap().original_icc()
        );
        let planes = primary.planar_frame(0).unwrap();
        let expected = if clamp {
            [0.25, 0., 0.5, 0.75]
        } else {
            [0.375, -0.25, 0.5, 1.125]
        };
        for (p, v) in planes.iter().zip(expected) {
            assert_eq!(p.data(), &[v; 4]);
        }
        let frame = dicos::decode_jpeg_xl_frame(&out, 0).unwrap();
        assert_eq!(
            frame.rgba.data(),
            &[[expected[0], expected[1], expected[2], 1.]; 4]
        );
        assert_eq!(frame.extras[0].data(), &[expected[3]; 4]);
    }
}
