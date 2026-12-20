#![cfg(feature = "jpeg-xl")]
use dicos::{GrayImage, JpegXlAnimation, JpegXlDecoder};

#[test]
fn source_geometry_and_defaults() {
    let frame = GrayImage::new(9, 5, 121u8);
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let encoded = timing.encode_gray(&[(&frame, 1), (&frame, 1)], 8).unwrap();
    let decoder = JpegXlDecoder::new(&encoded).unwrap();
    assert_eq!(decoder.orientation(), 1);
    assert_eq!(decoder.intrinsic_dimensions(), None);
    assert_eq!(decoder.preview_dimensions(), None);
    assert_eq!(decoder.tone_mapping().intensity_target, 255.);
    assert!(decoder.hdr_type().is_none());
    let start = encoded.windows(2).position(|w| w == [255, 10]).unwrap();
    let mut stream = encoded[start..].to_vec();
    // Explicit image size takes 26 bits after the signature, followed by
    // two metadata flags. Set orientation 6 and include intrinsic dimensions.
    stream[5] |= 0xd0;
    // A 56-bit SizeHeader with explicit height 10 and width 18 using
    // selectors 2 and 3 leaves all frame byte boundaries intact.
    let size = (2u64 << 1) | (9 << 3) | (3 << 24) | (17 << 26);
    stream.splice(6..6, size.to_le_bytes()[..7].iter().copied());
    let decoder = JpegXlDecoder::new(&stream).unwrap();
    assert_eq!(decoder.orientation(), 6);
    assert_eq!(decoder.intrinsic_dimensions(), Some((18, 10)));
    assert_eq!(decoder.encoded_dimensions(), (9, 5));
    assert_eq!(decoder.dimensions(), (5, 9));
}

#[cfg(feature = "jpeg-xl-encode")]
#[test]
fn hdr() {
    use dicos::{JpegXlHdrType, JpegXlPerceptual, RgbImage};
    for hlg in [false, true] {
        let encoder = JpegXlPerceptual::new(95).unwrap();
        let encoder = if hlg {
            encoder.with_hlg(1000.)
        } else {
            encoder.with_pq(1000.)
        }
        .unwrap();
        let data = encoder
            .encode(&RgbImage::new(32, 16, [32, 64, 128]), 8)
            .unwrap();
        let decoder = JpegXlDecoder::new(&data).unwrap();
        assert_eq!(decoder.tone_mapping().intensity_target, 1000.);
        assert!(matches!(
            (hlg, decoder.hdr_type()),
            (true, Some(JpegXlHdrType::Hlg)) | (false, Some(JpegXlHdrType::Pq))
        ));
    }
}

#[test]
#[ignore = "requires public JPEG XL fixtures"]
fn public_metadata() {
    let dir = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap()).join("jxl");
    for (name, size, cicp) in [
        ("bicycles", (1024, 631), Some([1, 13, 0, 1])),
        ("grayscale", (200, 200), Some([1, 8, 0, 1])),
        ("cmyk_layers", (512, 512), None),
    ] {
        let data = std::fs::read(dir.join(format!("{name}.jxl"))).unwrap();
        let decoder = JpegXlDecoder::new(&data).unwrap();
        assert_eq!(decoder.encoded_dimensions(), size);
        assert_eq!(decoder.rendered_cicp(), cicp);
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let index = dicos::JpegXlFrameIndex::new(&data).unwrap();
            let info = index.basic_info();
            assert_eq!(info.encoded_dimensions, size);
            assert_eq!(info.orientation, decoder.orientation());
            assert_eq!(info.extra_channel_count, decoder.extra_channels().len());
            assert_eq!(info.alpha_associated, decoder.alpha_associated());
            assert_eq!(
                info.tone_mapping.intensity_target,
                decoder.tone_mapping().intensity_target
            );
            assert_eq!(index.original_icc(), decoder.original_icc());
        }
    }
}
