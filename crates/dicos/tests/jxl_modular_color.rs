#![cfg(feature = "jpeg-xl")]

use dicos::jpeg_xl_color::{
    ColourEncoding, ColourSpace, EnumColourEncoding, RenderingIntent, TransferFunction,
};
use dicos::{img::Image, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlModularOptions};

const DEPTH: JpegXlBitDepth = JpegXlBitDepth::IntegerSample {
    bits_per_sample: 12,
};

#[test]
fn native_colors_in_stills_and_animations() {
    let intent = RenderingIntent::Relative;
    let gray = |tf| EnumColourEncoding {
        tf,
        ..EnumColourEncoding::gray_srgb(intent)
    };
    for color in [
        gray(TransferFunction::Hlg),
        gray(TransferFunction::Pq),
        EnumColourEncoding::bt2100_pq(intent),
        EnumColourEncoding::bt2100_hlg(intent),
        EnumColourEncoding::display_p3_pq(intent),
        EnumColourEncoding::display_p3(RenderingIntent::Perceptual),
        EnumColourEncoding::srgb_linear(intent),
    ] {
        let channels = if color.colour_space == ColourSpace::Grey {
            1
        } else {
            3
        };
        let inputs = [0, 4095].map(|mask| {
            (0..channels)
                .map(|c| {
                    Image::from_data(
                        9,
                        7,
                        (0..63)
                            .map(|i| mask ^ ((i * 79 + c * 971) % 4096))
                            .collect(),
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>()
        });
        let mut tone = JpegXlModularOptions::default_tone_mapping();
        tone.intensity_target = 1000.;
        let opts = JpegXlModularOptions {
            color_encoding: Some(&color),
            tone_mapping: Some(&tone),
            ..Default::default()
        };
        let timing = JpegXlAnimation {
            ticks_per_second_numerator: 24,
            ticks_per_second_denominator: 1,
            loop_count: 0,
        };
        let frames = [(&inputs[0][..], 1.into()), (&inputs[1][..], 2.into())];
        let still = opts.encode(&inputs[0], DEPTH, &[]).unwrap();
        let anim = opts.encode_animation(timing, &frames, DEPTH, &[]).unwrap();
        for (data, count) in [(&still, 1), (&anim, 2)] {
            let decoder = JpegXlDecoder::new(data).unwrap();
            let ColourEncoding::Enum(encoded) = decoder.original_color_encoding() else {
                panic!("missing enumerated color")
            };
            assert_eq!(encoded.colour_space, color.colour_space);
            assert_eq!(encoded.white_point, color.white_point);
            assert_eq!(encoded.tf, color.tf);
            assert_eq!(encoded.primaries, color.primaries);
            assert_eq!(encoded.rendering_intent, color.rendering_intent);
            assert_eq!(decoder.frame_count(), count);
            assert!(decoder.original_icc().is_none());
            assert_eq!(decoder.tone_mapping().intensity_target, 1000.);
            for (index, planes) in inputs.iter().take(count).enumerate() {
                let actual = decoder.planar_frame(index).unwrap();
                assert_eq!(actual.len(), planes.len());
                #[cfg(feature = "jpeg-xl-reference")]
                let peer = dicos::decode_jpeg_xl_rgba(data, index).unwrap();
                for (channel, plane) in planes.iter().enumerate() {
                    for (i, &sample) in plane.data().iter().enumerate() {
                        assert_eq!(
                            (actual[channel].data()[i] * 4095.).round() as u32,
                            sample,
                            "{color:?} frame {index} plane {channel} pixel {i}"
                        );
                        #[cfg(feature = "jpeg-xl-reference")]
                        assert_eq!(
                            (peer.data()[i][channel] * 4095.).round() as u32,
                            sample,
                            "reference {color:?} frame {index} plane {channel} pixel {i}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn enumerated_colors_require_matching_planes_and_exclude_icc() {
    let rgb = EnumColourEncoding::srgb(RenderingIntent::Relative);
    let gray = EnumColourEncoding::gray_srgb(RenderingIntent::Relative);
    let icc = jxl_color::icc::colour_encoding_to_icc(&rgb);
    let planes = vec![Image::new(3, 5, 123); 3];
    for (color, profile, n) in [
        (&rgb, None, 1),
        (&gray, None, 3),
        (&rgb, Some(icc.as_slice()), 3),
    ] {
        let options = JpegXlModularOptions {
            color_encoding: Some(color),
            icc: profile,
            ..Default::default()
        };
        assert!(options.encode(&planes[..n], DEPTH, &[]).is_err());
    }
}

#[test]
fn unknown_transfer_does_not_invent_a_profile() {
    let color = EnumColourEncoding {
        tf: TransferFunction::Unknown,
        ..EnumColourEncoding::srgb(RenderingIntent::Relative)
    };
    let bytes = JpegXlModularOptions {
        color_encoding: Some(&color),
        ..Default::default()
    }
    .encode(&[10, 20, 30].map(|v| Image::new(2, 3, v)), DEPTH, &[])
    .unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert!(decoder.rendered_icc().is_empty());
    assert!(decoder.rendered_cicp().is_none());
    let planes = decoder.planar_frame(0).unwrap();
    for (plane, expected) in planes.iter().zip([10., 20., 30.]) {
        assert_eq!((plane.data()[0] * 4095.).round(), expected);
    }
}
