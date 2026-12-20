#![cfg(feature = "encode")]
use jpegls::{
    decode_image, decode_region_into, decode_region_into_u8, encode_image, encode_sampled_image,
    EncodeOptions, InterleaveMode::*, Region,
};

const CROP: Region = Region {
    x: 1,
    y: 1,
    width: 6,
    height: 4,
};

fn sampled() -> Vec<u8> {
    let mut bytes = vec![];
    // Native dimensions are 7x5 and 5x4.
    let samples: Vec<_> = (0..55).collect();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    encode_sampled_image(&samples, 7, 5, &[(3, 3), (2, 2)], &opts, &mut bytes).unwrap();
    bytes
}

#[test]
fn fractional_sampling_keeps_frame_phase_and_padding() {
    let bytes = sampled();
    for layout in [Planar, Line, Sample] {
        let (stride, rows) = if layout == Planar { (8, 8) } else { (14, 4) };
        // No trailing padding on the final row.
        let mut expected = vec![255; stride * rows - 2];
        for y in 0..4 {
            for x in 0..6 {
                let a = (y + 1) * 7 + x + 1;
                let b = 35 + (y + 1) * 2 / 3 * 5 + (x + 1) * 2 / 3;
                let (i, j) = match layout {
                    Planar => (y * stride + x, (y + 4) * stride + x),
                    Line => (y * stride + x, y * stride + 6 + x),
                    Sample => (y * stride + x * 2, y * stride + x * 2 + 1),
                };
                expected[i] = a as u8;
                expected[j] = b as u8;
            }
        }
        let mut actual = vec![255; expected.len()];
        decode_region_into_u8(&bytes, CROP, &mut actual, stride, layout).unwrap();
        assert_eq!(actual, expected, "{layout:?}");
    }
}

#[test]
fn interleaved_scans_match_reconstructed_samples_across_restarts() {
    let samples: Vec<_> = (0..105).map(|i| (i * 359) % 4096).collect();
    for mode in [Line, Sample] {
        for (arithmetic, near) in [(false, 3), (true, 0)] {
            if arithmetic && !cfg!(feature = "part2") {
                continue;
            }
            let mut opts = EncodeOptions::default();
            opts.precision = Some(12);
            opts.interleave_mode = mode;
            opts.restart_interval_rows = 2;
            opts.arithmetic = arithmetic;
            opts.near = near;
            let mut bytes = vec![];
            encode_image(&samples, 7, 5, 3, &opts, &mut bytes).unwrap();
            let full = decode_image(&bytes).unwrap();
            let mut actual = [u16::MAX; 72];
            decode_region_into(&bytes, CROP, &mut actual, 6, Planar).unwrap();
            for (row, source) in actual.chunks_exact(6).zip(
                full.samples
                    .chunks_exact(35)
                    .flat_map(|p| p.chunks_exact(7).skip(1)),
            ) {
                assert_eq!(row, &source[1..]);
            }
            let mut narrow = [99; 72];
            assert!(decode_region_into_u8(&bytes, CROP, &mut narrow, 6, Planar).is_err());
            assert_eq!(narrow, [99; 72]);
        }
    }
}

#[test]
fn invalid_requests_leave_destination_untouched() {
    let bytes = sampled();
    let mut output = [81; 48];
    for region in [
        Region { width: 0, ..CROP },
        Region { height: 0, ..CROP },
        Region { x: 2, ..CROP },
        Region { y: 2, ..CROP },
        Region {
            x: u32::MAX,
            ..CROP
        },
        Region {
            height: u32::MAX,
            ..CROP
        },
    ] {
        assert!(decode_region_into(&bytes, region, &mut output, 12, Sample).is_err());
        assert_eq!(output, [81; 48]);
    }
    for stride in [0, 11, usize::MAX] {
        assert!(decode_region_into(&bytes, CROP, &mut output, stride, Line).is_err());
    }
    assert!(decode_region_into(&bytes, CROP, &mut output[..47], 12, Sample).is_err());
    assert!(decode_region_into(&bytes[..bytes.len() - 2], CROP, &mut output, 6, Planar).is_err());
    assert_eq!(output, [81; 48]);
}

#[test]
fn caller_budget_counts_retained_samples_and_preserves_padding() {
    use jpegls::DecodeImageOptions;
    let data = sampled();
    // Reference rectangle 6x4 projects to 5x3 in the fractional component.
    let mut options = DecodeImageOptions {
        max_decoded_bytes: 2 * (24 + 15) - 1,
    };
    let mut bytes = [255; 55];
    assert!(options
        .decode_into_u8(&data, Some(CROP), &mut bytes, 14, Sample)
        .is_err());
    assert_eq!(bytes, [255; 55]);
    options.max_decoded_bytes += 1;
    options
        .decode_lossless_into_u8(&data, Some(CROP), &mut bytes, 14, Sample)
        .unwrap();
    let mut expected = [255; 55];
    decode_region_into_u8(&data, CROP, &mut expected, 14, Sample).unwrap();
    assert_eq!(bytes, expected);
    let mut full = [123; 70];
    assert!(options
        .decode_into(&data, None, &mut full, 14, Sample)
        .is_err());
    assert_eq!(full, [123; 70]);
    options.max_decoded_bytes = 140;
    options
        .decode_lossless_into(&data, None, &mut full, 14, Sample)
        .unwrap();
    assert_eq!(full[0..2], [0, 35]);
}

#[test]
fn strict_buffer_decode_rejects_lossy_later_scans_atomically() {
    use jpegls::{DecodeImageOptions, ScanSpec};
    for (near, point_transform) in [(1, 0), (0, 1)] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.scans = (0..2)
            .map(|c| ScanSpec {
                components: vec![c],
                interleave_mode: Planar,
                near: if c == 0 { 0 } else { near },
                point_transform: if c == 0 { 0 } else { point_transform },
            })
            .collect();
        let mut data = Vec::new();
        encode_image(&(0..70).collect::<Vec<_>>(), 7, 5, 2, &opts, &mut data).unwrap();
        let options = DecodeImageOptions::default();
        let mut output = [777; 48];
        assert!(options
            .decode_lossless_into(&data, Some(CROP), &mut output, 6, Planar)
            .is_err());
        assert_eq!(output, [777; 48]);
        options
            .decode_into(&data, Some(CROP), &mut output, 6, Planar)
            .unwrap();
        assert_eq!(output[0], 8);
        let mut bytes = [255; 70];
        assert!(options
            .decode_lossless_into_u8(&data, None, &mut bytes, 14, Sample)
            .is_err());
        assert_eq!(bytes, [255; 70]);
    }
}

#[test]
#[cfg(feature = "part2")]
fn strict_region_checks_transient_error_bounds_after_crop() {
    use jpegls::{DecodeImageOptions, NearChange};
    let region = Region {
        x: 2,
        y: 0,
        width: 3,
        height: 2,
    };
    let source: Vec<u16> = (0..91).map(|i| (i * 73) % 256).collect();
    let options = DecodeImageOptions::default();
    // The first two rows are lossless. A later error bound returns to zero
    // before EOI. Arithmetic coding uses NEAR for both modes.
    for (arithmetic, near, near_run) in [(false, 0, 2), (false, 2, 0), (true, 2, 2)] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.arithmetic = arithmetic;
        opts.defer_height = true;
        opts.restart_interval_rows = 3;
        opts.near_changes = vec![
            NearChange {
                row: 4,
                near,
                near_run,
                presets: None,
            },
            NearChange {
                row: 6,
                near: 0,
                near_run: 0,
                presets: None,
            },
        ];
        let mut data = Vec::new();
        encode_image(&source, 13, 7, 1, &opts, &mut data).unwrap();
        let mut expected = [255; 7];
        options
            .decode_into_u8(&data, Some(region), &mut expected, 4, Planar)
            .unwrap();
        assert_eq!(expected, [146, 219, 36, 255, 71, 144, 217]);
        let mut bytes = [255; 7];
        let mut words = [65535; 7];
        assert!(options
            .decode_lossless_into_u8(&data, Some(region), &mut bytes, 4, Planar)
            .is_err());
        assert!(options
            .decode_lossless_into(&data, Some(region), &mut words, 4, Planar)
            .is_err());
        assert_eq!(bytes, [255; 7]);
        assert_eq!(words, [65535; 7]);
    }
}
