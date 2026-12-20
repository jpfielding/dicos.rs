#![cfg(feature = "jpeg-xl")]

use dicos::{img::Image, JpegXlBitDepth, JpegXlDecoder, JpegXlModularOptions};

const DEPTH: JpegXlBitDepth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };

#[test]
fn orientation_reorders_pixels_but_keeps_encoded_and_intrinsic_geometry() {
    // Source rows are [1, 2, 3] and [4, 5, 6]. List the display order
    // explicitly so transposed and reflected rotations cannot cancel out.
    let orders = [
        [1, 2, 3, 4, 5, 6],
        [3, 2, 1, 6, 5, 4],
        [6, 5, 4, 3, 2, 1],
        [4, 5, 6, 1, 2, 3],
        [1, 4, 2, 5, 3, 6],
        [4, 1, 5, 2, 6, 3],
        [6, 3, 5, 2, 4, 1],
        [3, 6, 2, 5, 1, 4],
    ];
    let planes = [Image::from_data(3, 2, (1..=6).map(|v| v * 40).collect()).unwrap()];
    for (index, order) in orders.into_iter().enumerate() {
        let orientation = index as u32 + 1;
        let size = if orientation < 5 { (3, 2) } else { (2, 3) };
        for intrinsic_size in [None, Some((513, 8193))] {
            let encoded = JpegXlModularOptions {
                orientation,
                intrinsic_size,
                ..Default::default()
            }
            .encode(&planes, DEPTH, &[])
            .unwrap();
            let decoder = JpegXlDecoder::new(&encoded).unwrap();
            assert_eq!(decoder.orientation(), orientation);
            assert_eq!(decoder.intrinsic_dimensions(), intrinsic_size);
            assert_eq!(decoder.encoded_dimensions(), (3, 2));
            assert_eq!(decoder.dimensions(), size);
            let decoded = decoder.planar_frame(0).unwrap();
            let gray = &decoded[0];
            assert_eq!((gray.width(), gray.height()), size);
            let samples: Vec<_> = gray
                .data()
                .iter()
                .map(|v| (v * 255.).round() as u32)
                .collect();
            assert_eq!(samples, order.map(|v| v * 40), "orientation {orientation}");
            #[cfg(feature = "jpeg-xl-reference")]
            {
                let rgba = dicos::decode_jpeg_xl_rgba(&encoded, 0).unwrap();
                assert_eq!((rgba.width(), rgba.height()), size);
                for (p, expected) in rgba.data().iter().zip(samples) {
                    assert_eq!((p[0] * 255.).round() as u32, expected);
                }
            }
        }
    }
}

#[test]
fn rejects_invalid_orientation_and_intrinsic_size() {
    let planes = [Image::new(1, 1, 0)];
    for (orientation, intrinsic_size) in [
        (0, None),
        (9, None),
        (u32::MAX, None),
        (1, Some((0, 1))),
        (1, Some((1, 0))),
        (1, Some(((1 << 30) + 1, 1))),
        (1, Some((1, u32::MAX))),
    ] {
        assert!(
            JpegXlModularOptions {
                orientation,
                intrinsic_size,
                ..Default::default()
            }
            .encode(&planes, DEPTH, &[])
            .is_err(),
            "{orientation} {intrinsic_size:?}"
        );
    }
}

#[test]
fn rotated_cropped_layer_with_tone_and_preview() {
    use dicos::{JpegXlAnimation, JpegXlLayer};
    let mut tone = JpegXlModularOptions::default_tone_mapping();
    tone.intensity_target = 1000.;
    tone.min_nits = 0.125;
    tone.relative_to_max_display = true;
    tone.linear_below = 0.25;
    let base = [Image::new(3, 2, 0)];
    let patch = [Image::new(1, 1, 255)];
    let preview = [Image::from_data(2, 1, vec![0, 255]).unwrap()];
    let opts = JpegXlModularOptions {
        orientation: 6,
        intrinsic_size: Some((9, 6)),
        tone_mapping: Some(&tone),
        preview: Some(&preview),
        ..Default::default()
    };
    let first = JpegXlLayer {
        planes: &base,
        origin: (0, 0),
        blend: Default::default(),
        extra_blends: &[],
        references: Default::default(),
        info: 1.into(),
    };
    let last = JpegXlLayer {
        planes: &patch,
        origin: (2, 0),
        ..first
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 1,
    };
    let data = opts
        .encode_layers(timing, (3, 2), &[first, last], DEPTH, &[])
        .unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.frame_count(), 2);
    assert_eq!(decoder.dimensions(), (2, 3));
    assert_eq!(decoder.intrinsic_dimensions(), Some((9, 6)));
    let hdr = decoder.tone_mapping();
    assert_eq!(hdr.intensity_target, 1000.);
    assert_eq!(hdr.min_nits, 0.125);
    assert!(hdr.relative_to_max_display);
    assert_eq!(hdr.linear_below, 0.25);
    let last = decoder.planar_frame(1).unwrap();
    assert_eq!(last[0].data(), &[0., 0., 0., 0., 0., 1.]);
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let small = dicos::decode_jpeg_xl_preview(&data).unwrap().unwrap();
        assert_eq!((small.width(), small.height()), (1, 2));
        assert_eq!(small.data()[1], [1.; 4]);
        assert_eq!(
            dicos::decode_jpeg_xl_rgba(&data, 1).unwrap().data()[5],
            [1.; 4]
        );
    }
}
