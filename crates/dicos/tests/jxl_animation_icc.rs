#![cfg(feature = "jpeg-xl")]

use dicos::{
    img::Image, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlFrameInfo, JpegXlModularOptions,
};

fn check(profile: &[u8], channels: usize) {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 30000,
        ticks_per_second_denominator: 1001,
        loop_count: 3,
    };
    let depth = JpegXlBitDepth::IntegerSample {
        bits_per_sample: 12,
    };
    let black = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Black,
        bit_depth: depth,
        ..Default::default()
    }];
    let extras = if channels == 4 { &black[..] } else { &[] };
    let samples = [0, 3071].map(|start| {
        (0..channels)
            .map(|c| {
                let values = (0..13 * 5)
                    .map(|i| (start + c as u32 * 701 + i * 101) % 4096)
                    .collect();
                Image::from_data(13, 5, values).unwrap()
            })
            .collect::<Vec<_>>()
    });
    let frames = [
        (
            &samples[0][..],
            JpegXlFrameInfo {
                name: "first",
                duration_ticks: 1,
                timecode: 1,
            },
        ),
        (
            &samples[1][..],
            JpegXlFrameInfo {
                name: "second",
                duration_ticks: 3,
                timecode: 2,
            },
        ),
    ];
    let opts = JpegXlModularOptions {
        icc: Some(profile),
        ..Default::default()
    };
    let data = opts
        .encode_animation(timing, &frames, depth, extras)
        .unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.original_icc(), Some(profile));
    assert_eq!(decoder.animation(), Some(timing));
    assert_eq!(decoder.frame_count(), frames.len());
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_frames(&data, 0..frames.len()).unwrap();
    for (index, &(planes, info)) in frames.iter().enumerate() {
        assert_eq!(decoder.frame_info(index), Some(info));
        let actual = decoder.planar_frame(index).unwrap();
        assert_eq!(actual.len(), channels);
        for (c, expected) in planes.iter().enumerate() {
            assert_eq!(actual[c].data().len(), expected.data().len());
            for (i, &value) in expected.data().iter().enumerate() {
                assert_eq!((actual[c].data()[i] * 4095.).round() as u32, value);
                #[cfg(feature = "jpeg-xl-reference")]
                {
                    // The reference RGBA conversion does not expose native CMY.
                    let sample = match (channels, c) {
                        (4, 3) => reference[index].extras[0].data()[i],
                        (4, _) => continue,
                        _ => reference[index].rgba.data()[i][c],
                    };
                    assert_eq!((sample * 4095.).round() as u32, value);
                }
            }
        }
    }
}

#[test]
fn gray_and_rgb_animations_keep_profiles_and_frame_metadata() {
    use jxl_color::{icc::colour_encoding_to_icc, EnumColourEncoding, RenderingIntent};
    let intent = RenderingIntent::Relative;
    check(
        &colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(intent)),
        1,
    );
    check(
        &colour_encoding_to_icc(&EnumColourEncoding::srgb(intent)),
        3,
    );
}

#[test]
#[ignore = "requires libjxl cmyk_layers profile"]
fn cmyk_animation_preserves_native_ink_planes() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let file = std::fs::read(root.join("jxl/cmyk_layers.jxl")).unwrap();
    let original = JpegXlDecoder::new(&file).unwrap();
    check(original.original_icc().unwrap(), 4);
}
