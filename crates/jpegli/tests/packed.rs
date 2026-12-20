#![cfg(feature = "encode")]
use jpegli::{encode_rgb, encode_with_options, EncodeOptions, PackedRgb, Region, RgbFormat};

#[test]
fn packed_rows_match_rgb_stream_and_preserve_padding() {
    use RgbFormat::*;
    for bits in [2, 7, 8, 12, 16] {
        let mut opts = EncodeOptions::default();
        opts.precision = bits;
        opts.restart_interval_rows = 1;
        opts.defer_height = true;
        let max = u16::MAX >> (16 - bits);
        let rgb = [[0, 1, max], [max, 2, 0], [1, max, 2], [2, 0, 3]];
        let mut reference = Vec::new();
        encode_rgb(&rgb, 2, 2, &opts, &mut reference).unwrap();
        for format in [Rgb, Bgr, Rgba, Bgra, Argb, Abgr] {
            let channels = if matches!(format, Rgb | Bgr) { 3 } else { 4 };
            let layout = PackedRgb {
                format,
                stride: 2 * channels + 1,
                bottom_up: true,
            };
            let pack = |alpha| {
                let mut rows = Vec::new();
                for i in [2, 3, 0, 1] {
                    let [r, g, b] = rgb[i];
                    match format {
                        Rgb => rows.extend([r, g, b]),
                        Bgr => rows.extend([b, g, r]),
                        Rgba => rows.extend([r, g, b, alpha]),
                        Bgra => rows.extend([b, g, r, alpha]),
                        Argb => rows.extend([alpha, r, g, b]),
                        Abgr => rows.extend([alpha, b, g, r]),
                    }
                    if i == 3 {
                        rows.push(123);
                    }
                }
                rows
            };
            let mut data = Vec::new();
            layout
                .encode(&pack(u16::MAX - 1), (2, 2), &opts, &mut data)
                .unwrap();
            assert_eq!(data, reference);
            assert_eq!(layout.required_samples(2, 2), Some(4 * channels + 1));
            let mut output = vec![123; 4 * channels + 1];
            layout
                .decode_sv1_into(&data, (2, 2), None, &mut output)
                .unwrap();
            assert_eq!(output, pack(max));
            if bits <= 8 {
                data.clear();
                let bytes: Vec<_> = pack(254).into_iter().map(|v| v as u8).collect();
                layout.encode_u8(&bytes, (2, 2), &opts, &mut data).unwrap();
                assert_eq!(data, reference);
                let mut decoded = vec![123; bytes.len()];
                layout
                    .decode_sv1_into_u8(&data, (2, 2), None, &mut decoded)
                    .unwrap();
                assert!(decoded.into_iter().map(u16::from).eq(output));
            }
        }
    }
}

#[test]
fn crop_replicates_gray_and_preserves_destination_on_error() {
    let mut opts = EncodeOptions::default();
    opts.precision = 6;
    opts.predictor = 4;
    let mut data = Vec::new();
    encode_with_options(&[1, 2, 3, 4, 5, 6, 7, 8, 9], 3, 3, &opts, &mut data).unwrap();
    let layout = PackedRgb {
        format: RgbFormat::Argb,
        stride: 0,
        bottom_up: true,
    };
    let crop = Some(Region {
        x: 1,
        y: 1,
        width: 1,
        height: 2,
    });
    let mut bytes = [99; 9];
    let mut wide = [99; 9];
    assert!(layout
        .decode_sv1_into_u8(&data, (3, 3), crop, &mut bytes)
        .is_err());
    assert!(layout
        .decode_sv1_into(&data, (3, 3), crop, &mut wide)
        .is_err());
    assert!(layout
        .decode_into(&data, (3, 3), crop, &mut wide[..7])
        .is_err());
    assert!(layout
        .decode_into_u8(&data[..data.len() - 4], (3, 3), crop, &mut bytes)
        .is_err());
    assert_eq!(bytes, [99; 9]);
    assert_eq!(wide, [99; 9]);
    layout
        .decode_into_u8(&data, (3, 3), crop, &mut bytes)
        .unwrap();
    layout.decode_into(&data, (3, 3), crop, &mut wide).unwrap();
    assert_eq!(bytes, [63, 8, 8, 8, 63, 5, 5, 5, 99]);
    assert_eq!(bytes.map(u16::from), wide);
}

#[test]
fn invalid_precision_stride_and_capacity_fail_before_writes() {
    let opts = EncodeOptions::default();
    let layout = PackedRgb::default();
    let mut data = Vec::new();
    assert!(layout
        .encode_u8(&[0; 12], (2, 2), &opts, &mut data)
        .is_err());
    assert!(layout.encode(&[0; 11], (2, 2), &opts, &mut data).is_err());
    for stride in [5, usize::MAX] {
        let bad = PackedRgb { stride, ..layout };
        assert!(bad.encode(&[0; 12], (2, 2), &opts, &mut data).is_err());
    }
    assert!(data.is_empty());
    encode_rgb(&[[0; 3]; 4], 2, 2, &opts, &mut data).unwrap();
    let mut bytes = [19; 12];
    assert!(layout
        .decode_into_u8(&data, (2, 2), None, &mut bytes)
        .is_err());
    assert_eq!(bytes, [19; 12]);
    let mut wide = [19; 12];
    for stride in [5, usize::MAX] {
        let bad = PackedRgb { stride, ..layout };
        assert!(bad.decode_into(&data, (2, 2), None, &mut wide).is_err());
    }
    assert_eq!(wide, [19; 12]);
}

#[test]
fn fractional_rgb_crop_keeps_frame_phase_in_bottom_up_rows() {
    let planes = [(3, 2), (2, 1), (1, 1)]
        .into_iter()
        .enumerate()
        .map(|(i, sampling)| jpegli::Component {
            id: b"RGB"[i],
            sampling,
            samples: (0..[99, 40, 20][i]).map(|k| k + 100 * i as u16).collect(),
        })
        .collect::<Vec<_>>();
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 1;
    let mut jpeg = Vec::new();
    jpegli::encode_planes(&planes, 11, 9, &opts, &mut jpeg).unwrap();
    let layout = PackedRgb {
        format: RgbFormat::Abgr,
        bottom_up: true,
        stride: 0,
    };
    let crop = Region {
        x: 1,
        y: 1,
        width: 7,
        height: 3,
    };
    let mut bytes = [0; 84];
    layout
        .decode_sv1_into_u8(&jpeg, (11, 9), Some(crop), &mut bytes)
        .unwrap();
    for (i, pixel) in bytes.chunks_exact(4).enumerate() {
        let x = i % 7 + 1;
        let y = 3 - i / 7;
        let r = y * 11 + x;
        let g = 100 + y / 2 * 8 + (2 * x + 1) / 3;
        let b = 200 + y / 2 * 4 + (2 * x + 1) / 6;
        assert_eq!(pixel, [255, b as u8, g as u8, r as u8]);
    }
}
