#![cfg(feature = "jpeg-xl")]
use dicos::{
    encode_jpeg_xl_planar, GrayImage, JpegXlAlphaMode::*, JpegXlDecoder, JpegXlExtraChannelType::*,
    JpegXlRegion,
};

#[test]
fn alpha_modes_preserve_planar_samples() {
    for alpha_associated in [false, true] {
        let alpha = GrayImage::from_data(4, 1, vec![0u16, 32, 128, 255]).unwrap();
        let channel = GrayImage::from_data(4, 1, vec![0u16, 24, 42, 117]).unwrap();
        let bytes =
            encode_jpeg_xl_planar(&[channel, alpha], 8, &[Alpha { alpha_associated }]).unwrap();
        let mut decoder = JpegXlDecoder::new(&bytes).unwrap();
        let native = decoder.rgba_frame(0).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(native, decoder.rgba_frame_with_alpha(0, AsEncoded).unwrap());
        for mode in [Straight, Premultiplied] {
            let converted = decoder.rgba_frame_with_alpha(0, mode).unwrap();
            for (actual, source) in converted.data().iter().zip(native.data()) {
                assert_eq!(actual[3], source[3]);
                let expected = match (mode, alpha_associated) {
                    (Straight, true) if source[3] > 0. => source[0] / source[3],
                    (Premultiplied, false) => source[0] * source[3],
                    _ => source[0],
                };
                assert!(actual[..3].iter().all(|v| (v - expected).abs() < 1e-6));
            }
            let region = JpegXlRegion {
                x: 1,
                y: 0,
                width: 2,
                height: 1,
            };
            assert_eq!(
                decoder
                    .rgba_region_with_alpha(0, region, mode)
                    .unwrap()
                    .data(),
                &converted.data()[1..3]
            );
            #[cfg(feature = "jpeg-xl-reference")]
            {
                use jxl::api::{
                    AlphaMode, Event, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer,
                    JxlPixelFormat, ProfileLevel,
                };
                let mut options = JxlDecoderOptions::default();
                options.max_profile_level = ProfileLevel::Main10;
                options.alpha_mode = if mode == Straight {
                    AlphaMode::Unpremultiplied
                } else {
                    AlphaMode::Premultiplied
                };
                let mut reference = JxlDecoder::new(options);
                let mut data = bytes.as_slice();
                assert!(matches!(
                    reference.process(&mut data, None, None).unwrap(),
                    Event::BasicInfo
                ));
                reference
                    .set_pixel_format(JxlPixelFormat::rgba_f32(1))
                    .unwrap();
                let mut output = [[0f32; 4]; 4];
                let mut buffers = [JxlOutputBuffer::new(
                    bytemuck::cast_slice_mut(&mut output),
                    1,
                    64,
                )];
                loop {
                    match reference
                        .process(&mut data, Some(&mut buffers), None)
                        .unwrap()
                    {
                        Event::FrameHeader => (),
                        Event::FrameComplete { .. } => break,
                        _ => panic!("incomplete reference frame"),
                    }
                }
                for (v, w) in output
                    .as_flattened()
                    .iter()
                    .zip(converted.data().as_flattened())
                {
                    assert!((v - w).abs() < 1e-6, "{v} vs {w}");
                }
            }
        }
        assert_eq!(decoder.planar_frame(0).unwrap(), planes);
    }
}

#[test]
fn spot_toggle_preserves_inks() {
    let p = |v| GrayImage::new(4, 2, v);
    let data = encode_jpeg_xl_planar(
        &[p(0u16), p(255), p(0), p(255)],
        8,
        &[SpotColour {
            red: 1.,
            green: 0.,
            blue: 0.,
            solidity: 1.,
        }],
    )
    .unwrap();
    let mut decoder = JpegXlDecoder::new(&data).unwrap();
    let inks = decoder.planar_frame(0).unwrap();
    for enabled in [true, false, true] {
        let out = decoder
            .set_render_spot_colors(enabled)
            .rgba_frame(0)
            .unwrap();
        let expected = if enabled {
            [1., 0., 0., 1.]
        } else {
            [0., 1., 0., 1.]
        };
        assert_eq!(out.data(), [expected; 8]);
        assert_eq!(decoder.planar_frame(0).unwrap(), inks);
    }
}
