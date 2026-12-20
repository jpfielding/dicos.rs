#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    img::Image, jpeg_xl_gain_map, with_jpeg_xl_codestream_box, with_jpeg_xl_parts,
    JpegXlColorEncoding, JpegXlDecoder, JpegXlGainMap, JpegXlGainMapFloats, JpegXlGainMapMetadata,
    JpegXlPerceptual,
};

#[test]
fn lossless_maps_survive_reframing_without_changing_base_pixels() {
    let base = Image::from_data(
        37,
        29,
        (0..37 * 29u16)
            .map(|i| [i % 256, i * 23 % 256, i * 51 % 256])
            .collect(),
    )
    .unwrap();
    let writer = || JpegXlPerceptual::new(91).unwrap();
    let plain = writer().encode(&base, 8).unwrap();
    assert!(jpeg_xl_gain_map(&plain).unwrap().is_none());
    let render = |bytes: &[u8]| JpegXlDecoder::new(bytes).unwrap().rgba_frame(0).unwrap();
    let expected = render(&plain);

    for (channels, peak) in [(1, 255u16), (3, 4095)] {
        let values = JpegXlGainMapFloats {
            max: if channels == 1 { [2.; 3] } else { [2., 3., 4.] },
            alternate_hdr_headroom: 4.,
            ..Default::default()
        };
        let metadata = JpegXlGainMapMetadata::from_floats(&values).unwrap();
        let serialized = metadata.to_metadata().unwrap();
        let pixels: Vec<u16> = (0..11 * 7 * channels)
            .map(|i| (i as u16 * 173) & peak)
            .collect();
        let map = if channels == 1 {
            JpegXlGainMap::gray8(pixels.iter().map(|&v| v as u8).collect(), 11, 7, metadata)
        } else {
            JpegXlGainMap::rgb16(pixels.clone(), 12, 11, 7, metadata)
        }
        .with_lossless(true)
        .with_alternate_color_encoding(JpegXlColorEncoding::bt2020_pq());
        let encoded = writer()
            .with_gain_map(map)
            .unwrap()
            .encode(&base, 8)
            .unwrap();
        let parts = with_jpeg_xl_parts(&encoded, 17).unwrap();
        let joined = with_jpeg_xl_codestream_box(&parts).unwrap();
        let original = jpeg_xl_gain_map(&encoded).unwrap().unwrap();
        assert_eq!(original.metadata, serialized);
        assert_eq!(original.iso_metadata().unwrap().to_floats(), values);
        assert_eq!(
            original.alternate_color().unwrap().unwrap().cicp(),
            Some([9, 16, 0, 1])
        );
        assert!(original.compressed_icc.is_empty());
        for bytes in [&encoded, &parts, &joined] {
            assert_eq!(render(bytes), expected);
            let bundle = jpeg_xl_gain_map(bytes).unwrap().unwrap();
            assert_eq!(bundle.metadata, original.metadata);
            assert_eq!(bundle.color_encoding, original.color_encoding);
            assert_eq!(bundle.codestream, original.codestream);
        }

        let check = |image: Image<[f32; 4]>| {
            assert_eq!((image.width(), image.height()), (11, 7));
            for (rgb, source) in image.data().iter().zip(pixels.chunks_exact(channels)) {
                for c in 0..3 {
                    assert_eq!(
                        (rgb[c] * f32::from(peak)).round() as u16,
                        source[c % channels]
                    );
                }
                assert_eq!(rgb[3], 1.);
            }
        };
        check(render(original.codestream));
        #[cfg(feature = "jpeg-xl-reference")]
        check(dicos::decode_jpeg_xl_rgba(original.codestream, 0).unwrap());
    }
}

#[test]
fn base_layouts_keep_the_attached_map() {
    let map = JpegXlGainMap::gray8(vec![43; 8 * 8], 8, 8, Default::default()).with_lossless(true);
    let encoder = JpegXlPerceptual::new(92)
        .unwrap()
        .with_gain_map(map)
        .unwrap();
    let check = |bytes: Vec<u8>| {
        let bundle = jpeg_xl_gain_map(&bytes).unwrap().expect("missing gain map");
        let image = JpegXlDecoder::new(bundle.codestream)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        assert_eq!((image.width(), image.height()), (8, 8));
        assert!(image.data().iter().all(|p| (p[0] * 255.).round() == 43.));
    };
    for bits in [8, 10, 12, 16] {
        check(encoder.encode(&Image::new(17, 11, [23]), bits).unwrap());
        check(
            encoder
                .encode(&Image::new(17, 11, [23, 174]), bits)
                .unwrap(),
        );
        check(
            encoder
                .encode(&Image::new(17, 11, [23, 99, 72]), bits)
                .unwrap(),
        );
        check(
            encoder
                .encode(&Image::new(17, 11, [23, 99, 72, 174]), bits)
                .unwrap(),
        );
    }
    for bits in [16, 32] {
        check(
            encoder
                .encode_float(&Image::new(17, 11, [0.3]), bits)
                .unwrap(),
        );
        check(
            encoder
                .encode_float(&Image::new(17, 11, [0.3, 0.2, 0.8]), bits)
                .unwrap(),
        );
        check(
            encoder
                .encode_float(&Image::new(17, 11, [0.3, 0.2, 0.8, 0.4]), bits)
                .unwrap(),
        );
    }
}
