#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder, JpegXlLayer,
    JpegXlModularOptions,
};
use jxl_frame::header::FrameType;

#[test]
fn oversized_reference_preserves_canvas_coordinates() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let saved = [GrayImage::from_data(13, 9, (0..117u32).collect()).unwrap()];
    let overlay = [GrayImage::new(9, 6, 20)];
    for (origin, kind) in [
        ((0, 0), FrameType::ReferenceOnly),
        ((-2, -1), FrameType::RegularFrame),
    ] {
        let hidden = JpegXlLayer {
            planes: &saved,
            origin,
            blend: JpegXlBlend::Replace,
            extra_blends: &[],
            references: Default::default(),
            info: 0u32.into(),
        };
        let top = JpegXlLayer {
            planes: &overlay,
            origin: (0, 0),
            blend: JpegXlBlend::Add,
            info: 1u32.into(),
            ..hidden
        };
        let bytes = JpegXlModularOptions::default()
            .encode_layers_with_references(timing, (9, 6), &[hidden, top], depth, &[])
            .unwrap();
        let image = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let first = image.frame(0).unwrap().header();
        assert_eq!(first.frame_type, kind);
        assert_eq!((first.width, first.height), (13, 9));
        assert_eq!((first.x0, first.y0), origin);
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        assert_eq!(decoder.frame_count(), 1);
        let actual = decoder.rgba_frame(0).unwrap();
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let peer = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
            assert_eq!(peer.data().len(), actual.data().len());
            for (a, b) in peer
                .data()
                .as_flattened()
                .iter()
                .zip(actual.data().as_flattened())
            {
                assert!((a - b).abs() <= f32::EPSILON);
            }
            assert!(peer.data().iter().all(|pixel| pixel[3] == 1.));
        }
        if std::env::var_os("DICOS_JXL_INTEROP").is_some() {
            use std::{
                io::Write,
                process::{Command, Stdio},
            };
            let mut child = Command::new("djxl")
                .args(["-", "-", "--output_format=pgm"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let gray = output.stdout.strip_prefix(b"P5\n9 6\n255\n").unwrap();
            let expected: Vec<_> = actual
                .data()
                .iter()
                .map(|p| (p[0] * 255.).round() as u8)
                .collect();
            assert_eq!(gray, expected);
        }
        for (i, pixel) in actual.data().iter().enumerate() {
            let x = (i % 9) as i32 - origin.0;
            let y = (i / 9) as i32 - origin.1;
            let gray = (13 * y + x + 20) as f32 / 255.;
            for (c, expected) in [gray, gray, gray, 1.].into_iter().enumerate() {
                assert!((pixel[c] - expected).abs() < 1e-5, "{origin:?} pixel {i}");
            }
        }
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn oversized_reference_retains_alpha_depth_and_stride_padding() {
    use dicos::{JpegXlExtraChannel, JpegXlExtraChannelType as Channel};
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        Channel::Alpha {
            alpha_associated: false,
        },
        Channel::Depth,
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let saved = [12, 60, 90]
        .map(|base| GrayImage::from_data(13, 9, (0..117u32).map(|i| base + i).collect()).unwrap());
    let delta = [21, 17, 11].map(|v| GrayImage::new(9, 6, v));
    let hidden = JpegXlLayer {
        planes: &saved,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let add = JpegXlLayer {
        planes: &delta,
        blend: JpegXlBlend::Add,
        info: 1u32.into(),
        ..hidden
    };
    let layers = [hidden, add, add];
    let writer = JpegXlModularOptions::default();
    let regular = writer
        .encode_layers(timing, (9, 6), &layers, depth, &extras)
        .unwrap();
    let data = writer
        .encode_layers_with_references(timing, (9, 6), &layers, depth, &extras)
        .unwrap();
    assert_ne!(regular, data);
    let expected = dicos::decode_jpeg_xl_frames(&regular, 0..2).unwrap();
    assert_ne!(expected[0].rgba, expected[1].rgba);
    let actual = dicos::decode_jpeg_xl_frames(&data, 0..2).unwrap();
    assert_eq!(actual.len(), 2);
    let close = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} vs {b}");
    for (i, reference) in expected.iter().enumerate() {
        let single = dicos::decode_jpeg_xl_frame(&data, i).unwrap();
        let rgba = dicos::decode_jpeg_xl_rgba(&data, i).unwrap();
        let mut padded = [[-1.; 4]; 66];
        assert_eq!(
            dicos::decode_jpeg_xl_rgba_into(&data, i, &mut padded, 11).unwrap(),
            (9, 6)
        );
        for (n, row) in padded.chunks_exact(11).enumerate() {
            assert_eq!(&row[9..], &[[-1.; 4]; 2]);
            for (x, pixel) in row[..9].iter().enumerate() {
                let j = n * 9 + x;
                for sample in [
                    pixel,
                    &rgba.data()[j],
                    &single.rgba.data()[j],
                    &actual[i].rgba.data()[j],
                ] {
                    for (&a, b) in sample.iter().zip(reference.rgba.data()[j]) {
                        close(a, b);
                    }
                }
            }
        }
        for c in 0..2 {
            let channel = dicos::decode_jpeg_xl_extra_channel(&data, i, c).unwrap();
            let mut padded = [-1.; 66];
            assert_eq!(
                dicos::decode_jpeg_xl_extra_channel_into(&data, i, c, &mut padded, 11).unwrap(),
                (9, 6)
            );
            for (n, row) in padded.chunks_exact(11).enumerate() {
                assert_eq!(&row[9..], &[-1.; 2]);
                for (x, &value) in row[..9].iter().enumerate() {
                    let j = n * 9 + x;
                    for sample in [
                        value,
                        channel.data()[j],
                        single.extras[c].data()[j],
                        actual[i].extras[c].data()[j],
                    ] {
                        close(sample, reference.extras[c].data()[j]);
                    }
                }
            }
        }
    }
    assert!(dicos::decode_jpeg_xl_frames(&data, 1..3).is_err());
}
