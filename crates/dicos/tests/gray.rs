use dicos::{parse, tag, transfer, write, Dataset, GrayImage, Vr};

const SYNTAXES: &[&str] = &[
    transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    transfer::DEFLATED_EXPLICIT_VR,
    transfer::DEFLATED_IMAGE_FRAME,
    transfer::ENCAPSULATED_UNCOMPRESSED,
    #[cfg(feature = "rle")]
    transfer::RLE_LOSSLESS,
];

fn roundtrip(ds: &Dataset) -> Dataset {
    let mut file = Vec::new();
    write(&mut file, ds).unwrap();
    parse(file.as_slice()).unwrap()
}

#[test]
fn monochrome_storage_and_signed_precision() {
    for &uid in SYNTAXES {
        let mut ds = Dataset::new();
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
        for bits in [1, 2, 7, 8, 9, 12, 15, 16] {
            let max = u16::MAX >> (16 - bits);
            let a = GrayImage::from_data(3, 3, vec![0, max, 0, max, 0, 0, max, 0, max]).unwrap();
            let b = GrayImage::new(3, 3, max);
            ds.set_gray_frames(&[a.clone(), b.clone()], bits, uid)
                .unwrap();
            if ds.is_encapsulated() {
                ds.set_extended_offsets().unwrap();
            }
            let parsed = roundtrip(&ds);
            assert_eq!(parsed.gray_frame(0).unwrap(), a, "{uid} {bits}");
            assert_eq!(parsed.gray_frame(1).unwrap(), b);
            assert!(parsed.gray_frame(2).is_err());
            assert!(parsed.gray32_frame(0).is_err());
            assert_eq!(
                parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some("MONOCHROME1")
            );
            assert_eq!(
                parsed.bits_allocated(),
                Some(if bits == 1 {
                    1
                } else {
                    bits.next_multiple_of(8)
                })
            );
            let min = i16::MIN >> (16 - bits);
            let values = [min, -1, 0, !min];
            let img = GrayImage::from_data(2, 2, values.to_vec()).unwrap();
            ds.set_signed_gray_frames(&[img], bits, uid).unwrap();
            let parsed = roundtrip(&ds);
            assert_eq!(parsed.pixel_representation(), Some(1));
            assert_eq!(
                parsed.gray_frame(0).unwrap().data(),
                values.map(|v| v as u16)
            );
        }
    }
}

#[test]
fn full_range_wide_frames() {
    let syntaxes = SYNTAXES.iter().copied();
    #[cfg(feature = "jpeg2k")]
    let syntaxes = syntaxes.chain([transfer::JPEG_2000_LOSSLESS]);
    for uid in syntaxes {
        let mut ds = Dataset::new();
        let frame = GrayImage::from_data(3, 1, vec![0x01234567, 0x89abcdef, u32::MAX]).unwrap();
        ds.set_gray32_frames(&[frame.clone(), GrayImage::new(3, 1, 0)], uid)
            .unwrap();
        let parsed = roundtrip(&ds);
        assert_eq!(parsed.gray32_frame(0).unwrap(), frame);
        assert_eq!(parsed.gray32_frame(1).unwrap().data(), [0; 3]);
        assert!(parsed.gray_frame(0).is_err());
        let values = [i32::MIN, -1, 0, i32::MAX];
        ds.set_signed_gray32_frames(&[GrayImage::from_data(4, 1, values.to_vec()).unwrap()], uid)
            .unwrap();
        let parsed = roundtrip(&ds);
        assert_eq!(parsed.pixel_representation(), Some(1));
        assert_eq!(
            parsed.gray32_frame(0).unwrap().data(),
            values.map(|v| v as u32)
        );
    }
}

#[test]
fn legacy_high_bit_and_atomic_validation() {
    let mut ds = Dataset::new();
    let uid = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    ds.set_gray_frames(&[GrayImage::new(1, 1, 0xefff)], 16, uid)
        .unwrap();
    ds.put_u16(tag::BITS_STORED, Vr::US, 12);
    ds.put_u16(tag::HIGH_BIT, Vr::US, 13);
    assert_eq!(ds.gray_frame(0).unwrap().data(), [0xbff]);
    ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
    assert_eq!(ds.gray_frame(0).unwrap().data(), [0xfbff]);
    ds.put_u16(tag::HIGH_BIT, Vr::US, 10);
    assert!(ds.gray_frame(0).is_err());
    let before = ds.clone();
    assert!(ds.set_gray_frames(&[], 8, uid).is_err());
    assert!(ds
        .set_gray_frames(&[GrayImage::new(1, 1, 2)], 1, uid)
        .is_err());
    assert!(ds
        .set_signed_gray_frames(&[GrayImage::new(1, 1, -2049)], 12, uid)
        .is_err());
    assert!(ds
        .set_signed_gray_frames(&[GrayImage::new(1, 1, 128)], 8, uid)
        .is_err());
    assert!(ds
        .set_gray_frames(&[GrayImage::new(1, 1, 1)], 17, uid)
        .is_err());
    assert!(ds
        .set_gray32_frames(&[GrayImage::new(1, 1, 1)], transfer::JPEG_BASELINE)
        .is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "rle")]
#[test]
fn rle_segments_must_match_metadata() {
    let mut ds = Dataset::new();
    ds.set_gray_frames(&[GrayImage::new(1, 1, 1)], 16, transfer::RLE_LOSSLESS)
        .unwrap();
    ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
    ds.put_u16(tag::BITS_STORED, Vr::US, 8);
    ds.put_u16(tag::HIGH_BIT, Vr::US, 7);
    assert!(ds.gray_frame(0).is_err());
}

#[cfg(feature = "rle")]
#[test]
fn rle_keeps_stored_values_and_planar_order() {
    for bits in [8, 16, 32] {
        for planar in [0, 1] {
            let mut ds = Dataset::new();
            if bits == 32 {
                let rgb = dicos::RgbImage32::from_data(
                    3,
                    1,
                    vec![[0, 0x01020304, u32::MAX], [1, 2, 3], [4, 5, 6]],
                )
                .unwrap();
                ds.set_rgb32_frames(&[rgb], transfer::EXPLICIT_VR_LITTLE_ENDIAN)
                    .unwrap();
            } else {
                let rgb = dicos::RgbImage::from_data(3, 1, vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]])
                    .unwrap();
                ds.set_rgb_frames(&[rgb], bits, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
                    .unwrap();
                ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
            }
            ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, planar);
            let original = ds.clone();
            ds.compress_rle().unwrap();
            ds.set_extended_offsets().unwrap();
            let mut parsed = roundtrip(&ds);
            if bits == 32 {
                assert_eq!(
                    parsed.rgb32_frame(0).unwrap(),
                    original.rgb32_frame(0).unwrap()
                );
            } else {
                assert_eq!(parsed.rgb_frame(0).unwrap(), original.rgb_frame(0).unwrap());
            }
            parsed.decompress_rle().unwrap();
            assert_eq!(parsed.pixel_data(), original.pixel_data());
            assert_eq!(parsed.get_u16(tag::PLANAR_CONFIGURATION), Some(planar));
            assert!(!parsed.contains(tag::EXTENDED_OFFSET_TABLE));
        }
    }
}

#[cfg(feature = "rle")]
#[test]
fn rle_binary_and_late_frame_error() {
    let frames = [GrayImage::new(5, 3, 1), GrayImage::new(5, 3, 0)];
    let mut ds = Dataset::new();
    ds.set_gray_frames(&frames, 1, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let original = ds.clone();
    ds.compress_rle().unwrap();
    let mut parsed = roundtrip(&ds);
    parsed.decompress_rle().unwrap();
    assert_eq!(parsed.pixel_data(), original.pixel_data());
    let dicos::Value::PixelData(dicos::PixelData::Encapsulated { frames, .. }) =
        &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
    else {
        panic!()
    };
    frames[1].truncate(10);
    let before = ds.clone();
    assert!(ds.decompress_rle().is_err());
    assert_eq!(ds, before);
}

#[test]
fn word_swap_is_explicit_and_reversible() {
    let mut ds = Dataset::new();
    ds.set_gray_frames(
        &[GrayImage::new(2, 1, 0)],
        16,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    assert!(ds.swap_32bit_pixel_words().is_err());
    ds.set_gray32_frames(
        &[GrayImage::new(1, 1, 0x12345678)],
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let before = ds.clone();
    ds.swap_32bit_pixel_words().unwrap();
    assert_eq!(ds.gray32_frame(0).unwrap().data(), [0x56781234]);
    ds.swap_32bit_pixel_words().unwrap();
    assert_eq!(ds, before);
}

#[cfg(feature = "jpeg2k")]
#[test]
fn wide_jpeg2000_gray_metadata_and_signed_values() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.signed = true;
    opts.precision = 24;
    let mut ds = Dataset::new();
    let image =
        GrayImage::from_data(2, 2, vec![(-8388608i32) as u32, 0, u32::MAX, 8388607]).unwrap();
    ds.set_jpeg2k_gray32_frames(std::slice::from_ref(&image), &opts)
        .unwrap();
    let mut parsed = roundtrip(&ds);
    assert_eq!(parsed.bits_allocated(), Some(24));
    assert_eq!(parsed.gray32_frame(0).unwrap(), image);
    parsed.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);
    assert!(parsed.gray32_frame(0).is_err());

    opts.precision = 23;
    assert!(ds
        .set_jpeg2k_gray32_frames(std::slice::from_ref(&image), &opts)
        .is_err());
    assert_eq!(ds.gray32_frame(0).unwrap(), image);
}

#[cfg(feature = "jpeg2k")]
#[test]
fn forty_bit_allocation_preserves_signed_frames_and_rejects_mismatch() {
    let mut ds = Dataset::new();
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.precision = 38;
    opts.signed = true;
    opts.num_decomp_levels = 0;
    let limit = (1_i64 << 37) - 1;
    let words = [-limit, -1, 0, limit].map(|n| n as u64);
    let frames = [
        GrayImage::from_data(2, 2, words.to_vec()).unwrap(),
        GrayImage::new(2, 2, limit as u64),
    ];
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    ds.set_jpeg2k_gray64_frames(&frames, &opts).unwrap();
    assert!(ds
        .set_jpeg2k_gray64_frames(&[GrayImage::new(1, 1, 1 << 37)], &opts)
        .is_err());
    let mut parsed = roundtrip(&ds);
    assert_eq!(parsed.bits_allocated(), Some(40));
    assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(38));
    assert_eq!(parsed.get_u16(tag::HIGH_BIT), Some(37));
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("MONOCHROME1")
    );
    for (i, f) in frames.iter().enumerate() {
        assert_eq!(&parsed.gray64_frame(i).unwrap(), f)
    }
    assert!(parsed.gray64_frame(2).is_err());
    assert!(parsed.gray32_frame(0).is_err());
    assert!(parsed.rgb64_frame(0).is_err());
    parsed.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);
    assert!(parsed.gray64_frame(0).is_err());
}

#[test]
fn grayscale_and_palette_lossless_precision() {
    use dicos::Palette;
    let palette = Palette {
        first: 1,
        bits: 8,
        entries: vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]],
    };
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpeg-extended")]
        transfer::JPEG_LOSSLESS_ARITHMETIC,
        #[cfg(feature = "jpeg-extended")]
        transfer::JPEG_LOSSLESS_HIERARCHICAL,
        #[cfg(feature = "jpeg-extended")]
        transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ] {
        for bits in 1..=16 {
            if bits == 1
                && matches!(
                    uid,
                    transfer::JPEG_LOSSLESS
                        | transfer::JPEG_LOSSLESS_FIRST_ORDER
                        | transfer::JPEG_LOSSLESS_ARITHMETIC
                        | transfer::JPEG_LOSSLESS_HIERARCHICAL
                        | transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC
                        | transfer::JPEG_LS_LOSSLESS
                )
            {
                continue;
            }
            let max = u16::MAX >> (16 - bits);
            let frames = [
                GrayImage::from_data(3, 1, vec![0, 1, max]).unwrap(),
                GrayImage::new(3, 1, max / 2),
            ];
            let mut ds = Dataset::new();
            ds.set_palette_frames(&frames, bits, &palette, uid).unwrap();
            let parsed = roundtrip(&ds);
            assert_eq!(parsed.bits_allocated(), Some(bits.next_multiple_of(8)));
            assert_eq!(parsed.palette().unwrap(), palette);
            for (i, frame) in frames.iter().enumerate() {
                assert_eq!(&parsed.palette_indices(i).unwrap(), frame, "{uid} {bits}");
            }
            assert!(parsed.gray_frame(0).is_err());
            let last = if bits == 1 { [1, 2, 3] } else { [7, 8, 9] };
            assert_eq!(
                parsed.rgb_frame(0).unwrap().data(),
                [[1, 2, 3], [1, 2, 3], last]
            );
            let min = i16::MIN >> (16 - bits);
            let samples = [min, -1, 0, !min];
            ds.set_signed_gray_frames(
                &[GrayImage::from_data(2, 2, samples.to_vec()).unwrap()],
                bits,
                uid,
            )
            .unwrap();
            let parsed = roundtrip(&ds);
            assert!(parsed.palette().is_err());
            assert!(parsed.palette_indices(0).is_err());
            assert_eq!(
                parsed.gray_frame(0).unwrap().data(),
                samples.map(|v| v as u16),
                "{uid} {bits}"
            );
        }
    }
}

#[test]
fn palette_validation_keeps_original_frames() {
    use dicos::Palette;
    let uid = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    let mut ds = Dataset::new();
    let original = Palette {
        first: 0,
        bits: 16,
        entries: vec![[0, 1, 2], [3, 4, 5]],
    };
    let frames = [GrayImage::new(1, 1, 1)];
    ds.set_palette_frames(&frames, 1, &original, uid).unwrap();
    for (bits, entries) in [
        (8, vec![]),
        (12, vec![[0; 3]]),
        (8, vec![[256; 3]]),
        (16, vec![[0; 3]; 65537]),
    ] {
        assert!(ds
            .set_palette_frames(
                &frames,
                1,
                &Palette {
                    first: 0,
                    bits,
                    entries
                },
                uid
            )
            .is_err());
    }
    assert!(ds
        .set_palette_frames(&[GrayImage::new(1, 1, 2)], 1, &original, uid)
        .is_err());
    assert!(ds
        .set_palette_frames(&frames, 8, &original, transfer::JPEG_BASELINE)
        .is_err());
    assert_eq!(ds.palette().unwrap(), original);
    assert_eq!(ds.rgb_frame(0).unwrap().data(), [[3, 4, 5]]);
    ds.get_mut(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR)
        .unwrap()
        .value = dicos::Value::U16s(vec![2, 1, 16]);
    assert!(ds.palette().is_err());
    assert!(ds.rgb_frame(0).is_err());
    assert_eq!(ds.palette_indices(0).unwrap(), frames[0]);
}

#[cfg(feature = "jpegli")]
#[test]
fn jpeg_lossless_predictors_and_transform_precision() {
    use dicos::{codec_registry, JpegLosslessEncodeOptions};
    let mut ds = Dataset::new();
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    let samples = [-2048i16, -2, 0, 2046, 142, -42, 10, 8];
    let frames = [GrayImage::from_data(4, 2, samples.to_vec()).unwrap()];
    let mut opts = JpegLosslessEncodeOptions::default();
    opts.precision = 12;
    opts.restart_interval_rows = 1;
    opts.point_transform = 1;
    for predictor in 1..=7 {
        opts.predictor = predictor;
        opts.defer_height = predictor % 2 == 0;
        ds.set_signed_jpeg_lossless_gray_frames(&frames, &opts)
            .unwrap();
        let uid = if predictor == 1 {
            transfer::JPEG_LOSSLESS_FIRST_ORDER
        } else {
            transfer::JPEG_LOSSLESS
        };
        let parsed = roundtrip(&ds);
        assert_eq!(parsed.transfer_syntax().uid(), uid);
        assert_eq!(
            codec_registry::codec_for_transfer_syntax(uid)
                .unwrap()
                .transfer_syntax_uid(),
            uid
        );
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("MONOCHROME1")
        );
        assert_eq!(
            parsed.gray_frame(0).unwrap().data(),
            samples.map(|v| v as u16)
        );
        let stream = parsed.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let sos = stream.windows(2).position(|b| b == [255, 218]).unwrap();
        assert_eq!(&stream[sos + 7..sos + 10], &[predictor, 0, 1]);
        let general = codec_registry::decode_frame(stream, 4, 2, transfer::JPEG_LOSSLESS).unwrap();
        let native = parsed.jpeg_lossless_frame(0).unwrap();
        assert_eq!(native.planes[0].samples, samples.map(|v| v as u16 & 0xfff));
        assert_eq!(native.scans[0].predictor, predictor);
        assert_eq!(native.scans[0].point_transform, 1);
        assert_eq!(
            codec_registry::decode_frame_sniffed(stream, 4, 2).unwrap(),
            general
        );
        let sv1 = codec_registry::decode_frame(stream, 4, 2, transfer::JPEG_LOSSLESS_FIRST_ORDER);
        if predictor == 1 {
            assert_eq!(sv1.unwrap(), general);
        } else {
            assert!(sv1.unwrap_err().to_string().contains("predictor"));
        }
    }
    let prior = ds.clone();
    assert!(ds
        .set_jpeg_lossless_gray_frames(&[GrayImage::new(2, 2, 2), GrayImage::new(2, 2, 3)], &opts)
        .is_err());
    assert_eq!(ds, prior);
    opts.precision = 255;
    assert!(ds
        .set_jpeg_lossless_gray_frames(&[GrayImage::new(2, 2, 2)], &opts)
        .is_err());
    assert_eq!(ds, prior);
}

#[cfg(feature = "jpegls")]
#[test]
fn signed_jpegls_checks_effective_shift_and_near() {
    use dicos::{JpegLsEncodeOptions, JpegLsInterleaveMode, JpegLsScanSpec};
    let mut opts = JpegLsEncodeOptions::default();
    opts.precision = Some(8);
    opts.near = 3;
    opts.restart_interval_rows = 1;
    let mut ds = Dataset::new();
    let mut scan = JpegLsScanSpec {
        components: vec![0],
        interleave_mode: JpegLsInterleaveMode::Planar,
        near: 1,
        point_transform: 2,
    };
    for (shift, near) in [(0, 3), (2, 1), (2, 0), (0, 0)] {
        if shift != 0 || near == 0 {
            scan.near = near;
            scan.point_transform = shift;
            opts.scans = vec![scan.clone()];
        }
        let margin = i16::from(near) << shift;
        let values: Vec<_> = (-128 + margin..=127 - margin).collect();
        let frame = GrayImage::from_data(2, values.len() as u32 / 2, values.clone()).unwrap();
        ds.set_signed_jpegls_gray_frames(&[frame], &opts).unwrap();
        let parsed = roundtrip(&ds);
        assert_eq!(parsed.pixel_representation(), Some(1));
        let uid = if shift == 0 && near == 0 {
            transfer::JPEG_LS_LOSSLESS
        } else {
            transfer::JPEG_LS_NEAR_LOSSLESS
        };
        assert_eq!(parsed.transfer_syntax().uid(), uid);
        assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
        let max_error = ((u16::from(near) + 1) << shift) - 1;
        for (&word, expected) in parsed.gray_frame(0).unwrap().data().iter().zip(values) {
            assert!((word as i16).abs_diff(expected) <= max_error);
        }
        if margin > 0 {
            let prior = ds.clone();
            for v in [-129 + margin, 128 - margin] {
                assert!(ds
                    .set_signed_jpegls_gray_frames(
                        &[GrayImage::new(2, 1, 0), GrayImage::new(2, 1, v)],
                        &opts
                    )
                    .is_err());
                assert_eq!(ds, prior);
            }
        }
    }
    let mut unsigned = Dataset::new();
    opts.precision = None;
    assert!(unsigned
        .set_jpegls_gray_frames(&[GrayImage::new(1, 1, 1)], &opts)
        .is_err());
    opts.precision = Some(12);
    opts.defer_height = true;
    unsigned
        .set_jpegls_gray_frames(&[GrayImage::new(2, 2, 4095)], &opts)
        .unwrap();
    assert_eq!(unsigned.gray_frame(0).unwrap().data(), [4095; 4]);
    assert!(!unsigned.contains(tag::LOSSY_IMAGE_COMPRESSION));
}

#[cfg(any(feature = "jpegli", feature = "jpegls", feature = "jpeg2k"))]
#[test]
fn jpeg_uses_frame_precision_for_signed_and_unsigned_samples() {
    const JPEG_SYNTAXES: &[&str] = &[
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ];
    for &uid in JPEG_SYNTAXES {
        let mut ds = Dataset::new();
        let values = [-2048i16, -1, 0, 2047];
        let signed = GrayImage::from_data(2, 2, values.to_vec()).unwrap();
        ds.set_signed_gray_frames(&[signed], 12, uid).unwrap();
        ds.put_u16(tag::BITS_STORED, Vr::US, 16);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 15);
        assert_eq!(
            ds.gray_frame(0).unwrap().data(),
            values.map(|v| v as u16),
            "{uid}"
        );

        let frames = [GrayImage::from_data(2, 2, vec![0, 4095, 2048, 700]).unwrap()];
        ds.set_gray_frames(&frames, 12, uid).unwrap();
        for (stored, high) in [(12, 15), (10, 9), (8, 7)] {
            ds.put_u16(tag::BITS_STORED, Vr::US, stored);
            ds.put_u16(tag::HIGH_BIT, Vr::US, high);
            assert_eq!(ds.gray_frame(0).unwrap(), frames[0], "{uid}");
        }
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
        assert!(ds.gray_frame(0).is_err(), "{uid}");
    }
}

#[test]
fn resolution_requires_wavelet_data() {
    let mut ds = Dataset::new();
    let frame = GrayImage::new(17, 13, 123);
    ds.set_gray_frames(
        std::slice::from_ref(&frame),
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    assert_eq!(ds.gray_frame_reduced(0, 0).unwrap(), frame);
    assert!(ds.gray_frame_reduced(0, 1).is_err());
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
#[test]
fn reduced_signed_and_rgb_frames() {
    #[cfg(feature = "jpeg2k")]
    check(transfer::JPEG_2000_LOSSLESS);
    #[cfg(feature = "htj2k")]
    check(transfer::HTJ2K_LOSSLESS_RPCL);
    fn check(uid: &str) {
        let mut ds = Dataset::new();
        ds.set_signed_gray32_frames(&[GrayImage::new(65, 67, -1234567)], uid)
            .unwrap();
        assert_eq!(
            ds.gray32_frame_reduced(0, 2).unwrap(),
            GrayImage::new(17, 17, (-1234567i32) as u32)
        );
        ds.set_rgb32_frames(&[dicos::RgbImage32::new(65, 67, [1, 1 << 31, 999])], uid)
            .unwrap();
        assert_eq!(
            ds.rgb32_frame_reduced(0, 2).unwrap(),
            dicos::RgbImage32::new(17, 17, [1, 1 << 31, 999])
        );
        ds.set_rgb_frames(&[dicos::RgbImage::new(65, 67, [12, 35, 201])], 8, uid)
            .unwrap();
        assert_eq!(
            ds.rgb_frame_reduced(0, 2).unwrap(),
            dicos::RgbImage::new(17, 17, [12, 35, 201])
        );
        assert!(ds.rgb_frame_reduced(1, 1).is_err());
        ds.put_u16(tag::COLUMNS, Vr::US, 66);
        assert!(ds.rgb_frame_reduced(0, 2).is_err());
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn reduced_forty_bit_frames() {
    let mut ds = Dataset::new();
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.num_decomp_levels = 3;
    opts.precision = 36;
    opts.signed = true;
    let value = (-(1i64 << 34)) as u64;
    ds.set_jpeg2k_gray64_frames(&[GrayImage::new(17, 13, value)], &opts)
        .unwrap();
    assert_eq!(
        ds.gray64_frame_reduced(0, 3).unwrap(),
        GrayImage::new(3, 2, value)
    );
    opts.signed = false;
    let rgb = [1, 1 << 35, 1234];
    ds.set_jpeg2k_rgb64_frames(&[dicos::RgbImage64::new(17, 13, rgb)], &opts)
        .unwrap();
    assert_eq!(
        ds.rgb64_frame_reduced(0, 3).unwrap(),
        dicos::RgbImage64::new(3, 2, rgb)
    );
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
#[test]
fn palette_reduction_keeps_exact_labels_and_clips_only_at_lookup() {
    use dicos::Palette;
    let palette = Palette {
        first: 2,
        bits: 16,
        entries: vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]],
    };
    let frame =
        GrayImage::from_data(35, 27, (0..35 * 27).map(|i| [0, 255, 3][i % 3]).collect()).unwrap();
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS_RPCL,
    ] {
        let mut ds = Dataset::new();
        ds.set_segmented_palette_frames(std::slice::from_ref(&frame), 8, &palette, uid)
            .unwrap();
        let ds = roundtrip(&ds);
        assert_eq!(ds.palette_indices_reduced(0, 0).unwrap(), frame);
        if uid == transfer::EXPLICIT_VR_LITTLE_ENDIAN {
            assert!(ds.palette_indices_reduced(0, 1).is_err());
            assert!(ds.rgb_frame_reduced(0, 1).is_err());
            continue;
        }
        let reduced = ds.palette_indices_reduced(0, 2).unwrap();
        let rgb = ds.rgb_frame_reduced(0, 2).unwrap();
        assert_eq!((reduced.width(), reduced.height()), (9, 7));
        for y in 0..7 {
            for x in 0..9 {
                let value = frame.pixel(4 * x, 4 * y);
                assert_eq!(reduced.pixel(x, y), value);
                assert_eq!(
                    rgb.pixel(x, y),
                    palette.entries[value.saturating_sub(2).min(2) as usize]
                );
            }
        }
        assert!(ds.palette_indices_reduced(0, 33).is_err());
        assert!(ds.palette_indices_reduced(1, 1).is_err());
        assert!(ds.ybr_frame_reduced(0, 1).is_err());
    }
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
#[test]
fn tiled_palette_reduction_aligns_to_absolute_grid() {
    use dicos::{Jpeg2kOptions, Jpeg2kQuantization, Palette};
    let palette = Palette {
        first: 0,
        bits: 16,
        entries: (0..256).map(|i| [i, 255 - i, i]).collect(),
    };
    let frames = [
        GrayImage::new(35, 27, 42),
        GrayImage::from_data(
            35,
            27,
            (0..35 * 27).map(|i| (i * 71 % 256) as u16).collect(),
        )
        .unwrap(),
    ];
    for ht in [false, true] {
        if (ht && !cfg!(feature = "htj2k")) || (!ht && !cfg!(feature = "jpeg2k")) {
            continue;
        }
        let mut opts = Jpeg2kOptions::default();
        opts.high_throughput = ht;
        opts.precision = 8;
        opts.num_decomp_levels = 2;
        opts.image_origin = (3, 5);
        opts.tile_width = 19;
        opts.tile_height = 17;
        opts.preview_layers = vec![4];
        let mut ds = Dataset::new();
        ds.set_jpeg2k_palette_frames(&frames, &palette, &opts)
            .unwrap();
        let saved = roundtrip(&ds);
        let reduced = saved.palette_indices_reduced(1, 2).unwrap();
        assert_eq!((reduced.width(), reduced.height()), (9, 6));
        for y in 0..6 {
            for x in 0..9 {
                assert_eq!(reduced.pixel(x, y), frames[1].pixel(1 + 4 * x, 3 + 4 * y));
            }
        }
        assert!(saved.rgb_frame_reduced(1, 3).is_err());
        if ht {
            // Removing preview layers must preserve the sampled indices.
            opts.preview_layers.clear();
            ds.set_jpeg2k_palette_frames(&frames, &palette, &opts)
                .unwrap();
            assert_eq!(ds.palette_indices_reduced(1, 2).unwrap(), reduced);
        }
        let original = ds.clone();
        opts.signed = true;
        assert!(ds
            .set_jpeg2k_palette_frames(&frames, &palette, &opts)
            .is_err());
        opts.signed = false;
        opts.quantization = Jpeg2kQuantization::ScalarDerived(dicos::Jpeg2kQuantizationStep {
            exponent: 8,
            mantissa: 0,
        });
        assert!(ds
            .set_jpeg2k_palette_frames(&frames, &palette, &opts)
            .is_err());
        assert_eq!(ds, original);
    }
}

#[cfg(feature = "jpegli")]
#[test]
fn abbreviated_lossless_recovery_keeps_uid_and_frame_checks() {
    use dicos::{
        Element, JpegLosslessComponent, JpegLosslessEncodeOptions, JpegLosslessHuffmanTables,
        PixelData, Value,
    };
    let plane = JpegLosslessComponent {
        id: 7,
        sampling: (1, 1),
        samples: vec![1, 2, 7, 255, 33, 0],
    };
    let frame = GrayImage::from_data(3, 2, plane.samples.clone()).unwrap();
    for predictor in [1, 7] {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.22")
            .unwrap();
        let mut opts = JpegLosslessEncodeOptions::default();
        opts.precision = 8;
        opts.predictor = predictor;
        opts.optimize_huffman = true;
        opts.defer_height = true;
        ds.set_jpeg_lossless_gray_frames(std::slice::from_ref(&frame), &opts)
            .unwrap();
        ds.validate_dicos_file().unwrap();
        let (mut tables, mut data) = (vec![], vec![]);
        jpegli::encode_abbreviated(
            std::slice::from_ref(&plane),
            3,
            2,
            &opts,
            &mut tables,
            &mut data,
        )
        .unwrap();
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![data], vec![])),
        ));
        let mut installed = JpegLosslessHuffmanTables::default();
        assert!(ds.jpeg_lossless_frame(0).is_err());
        assert!(ds.jpeg_lossless_frame_with_tables(0, &installed).is_err());
        installed.install(&tables).unwrap();
        let image = ds.jpeg_lossless_frame_with_tables(0, &installed).unwrap();
        assert_eq!(image.planes, std::slice::from_ref(&plane));
        assert_eq!(image.scans[0].predictor, predictor);
        assert!(ds.jpeg_lossless_frame_with_tables(1, &installed).is_err());
        let mut file = vec![];
        assert!(dicos::write_dicos(&mut file, &ds).is_err());
        assert!(file.is_empty());
        let mut repaired = ds.clone();
        repaired.embed_jpeg_tables(0, &tables).unwrap();
        dicos::write_dicos(&mut file, &repaired).unwrap();
        let parsed = dicos::parse_dicos(file.as_slice()).unwrap();
        assert_eq!(parsed.jpeg_lossless_frame(0).unwrap(), image);
        if predictor != 1 {
            ds.put_string(
                tag::TRANSFER_SYNTAX_UID,
                Vr::UI,
                transfer::JPEG_LOSSLESS_FIRST_ORDER,
            );
            assert!(ds.jpeg_lossless_frame_with_tables(0, &installed).is_err());
        }
    }
}

#[cfg(all(feature = "color-jpeg", feature = "jpeg-extended"))]
#[test]
fn embed_abbreviated_dct_tables_preserves_pixels() {
    use dicos::{PixelData, Value};
    for (uid, bits) in [
        (transfer::JPEG_BASELINE, 8),
        (transfer::JPEG_EXTENDED, 8),
        (transfer::JPEG_EXTENDED, 12),
    ] {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.22")
            .unwrap();
        let pixels = (0..221).map(|i| (i * 113) % (1 << bits)).collect();
        let frame = GrayImage::from_data(17, 13, pixels).unwrap();
        let frames = [frame.clone(), frame];
        if uid == transfer::JPEG_BASELINE {
            ds.set_jpeg_baseline_frames(&frames, 91).unwrap();
        } else {
            ds.set_jpeg_extended_frames(&frames, bits, 91).unwrap();
        }
        let expected = ds.gray_frame(0).unwrap();
        let original = ds
            .pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap()
            .to_vec();
        let mut stream = vec![255, 216, 255, 254, 0, 3, 42];
        let mut image = vec![255, 216];
        let mut rest = &original[2..];
        while rest[1] != 0xda {
            let size = usize::from(u16::from_be_bytes([rest[2], rest[3]])) + 2;
            if matches!(rest[1], 0xc4 | 0xdb) {
                stream.extend(&rest[..size]);
            } else {
                image.extend(&rest[..size]);
            }
            rest = &rest[size..];
        }
        stream.extend([255, 217]);
        image.extend(rest);
        if image.len() % 2 == 1 {
            image.push(0);
        }
        ds.get_mut(tag::PIXEL_DATA).unwrap().value = Value::PixelData(PixelData::encapsulated(
            vec![image, original.clone()],
            vec![0, 123],
        ));
        let lengths = [
            (tag::EXTENDED_OFFSET_TABLE, Vr::OV),
            (tag::EXTENDED_OFFSET_TABLE_LENGTHS, Vr::OV),
            (tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH, Vr::UV),
        ];
        for (key, vr) in lengths {
            ds.insert(dicos::Element::new(key, vr, Value::Bytes(vec![0; 8])));
        }
        let dqt = stream.windows(2).position(|m| m == [255, 219]).unwrap();
        let end = dqt + 2 + usize::from(u16::from_be_bytes([stream[dqt + 2], stream[dqt + 3]]));
        let mut partial = ds.clone();
        let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
            &mut partial.get_mut(tag::PIXEL_DATA).unwrap().value
        else {
            panic!()
        };
        frames[0].splice(2..2, stream[dqt..end].iter().copied());
        if frames[0].len() % 2 == 1 && frames[0].ends_with(&[255, 217, 0]) {
            frames[0].pop();
        }
        let mut other = stream.clone();
        other[dqt + 5..end].fill(1);
        partial.embed_jpeg_tables(0, &other).unwrap();
        assert_eq!(partial.gray_frame(0).unwrap(), expected);
        let mut incomplete = stream.clone();
        incomplete.drain(dqt..end);
        let before = ds.clone();
        assert!(ds.embed_jpeg_tables(0, &incomplete).is_err());
        assert!(ds
            .embed_jpeg_tables(0, &stream[..stream.len() - 1])
            .is_err());
        assert!(ds.embed_jpeg_tables(0, &original).is_err());
        assert!(ds.embed_jpeg_tables(2, &stream).is_err());
        assert_eq!(ds, before);
        ds.embed_jpeg_tables(0, &stream).unwrap();
        let PixelData::Encapsulated { frames, offsets } = ds.pixel_data().unwrap() else {
            panic!()
        };
        assert!(offsets.is_empty());
        assert!(lengths.iter().all(|(key, _)| !ds.contains(*key)));
        assert_eq!(frames[1], original);
        assert!(frames[0].ends_with(rest));
        let repaired = ds.clone();
        ds.embed_jpeg_tables(0, &stream).unwrap();
        assert_eq!(ds, repaired);
        let mut file = vec![];
        dicos::write_dicos(&mut file, &ds).unwrap();
        let parsed = dicos::parse_dicos(file.as_slice()).unwrap();
        for index in 0..2 {
            assert_eq!(parsed.gray_frame(index).unwrap(), expected);
        }
    }
}

#[cfg(any(feature = "jpegli", feature = "jpegls"))]
#[test]
fn signed_lossless_full_words_use_stored_sign_bit() {
    for uid in [
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        let words = GrayImage::from_data(2, 2, vec![0x0800, 0x0fff, 0xf000, 0x07ff]).unwrap();
        ds.set_gray_frames(std::slice::from_ref(&words), 16, uid)
            .unwrap();
        ds.put_u16(tag::BITS_STORED, Vr::US, 12);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 11);
        assert_eq!(ds.gray_frame(0).unwrap(), words);
        ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
        assert_eq!(
            ds.gray_frame(0).unwrap().data(),
            [0xf800, 0xffff, 0, 0x07ff],
            "{uid}"
        );
    }
}
