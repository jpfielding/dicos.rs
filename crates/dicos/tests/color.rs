use dicos::{tag, transfer, Dataset, Element, PixelData, RgbImage, Value, Vr};

#[test]
fn rgb_frames_round_trip_at_multiple_precisions() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS_RPCL,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ] {
        for bits in [8u16, 12, 16] {
            let max = u16::MAX >> (16 - bits);
            let first = RgbImage::from_data(
                35,
                33,
                (0..35 * 33)
                    .map(|i| {
                        [
                            i as u16 & max,
                            max - (i as u16 & max),
                            (i * 41) as u16 & max,
                        ]
                    })
                    .collect(),
            )
            .unwrap();
            let frames = [first, RgbImage::new(35, 33, [max, 0, 1])];
            let mut ds = Dataset::new();
            ds.set_rgb_frames(&frames, bits, uid).unwrap();
            let mut bytes = Vec::new();
            dicos::write(&mut bytes, &ds).unwrap();
            let (parsed, warnings) = dicos::parse_with_warnings(bytes.as_slice()).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(parsed.transfer_syntax().uid(), uid);
            assert_eq!(parsed.bits_allocated(), Some(bits.next_multiple_of(8)));
            assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(bits));
            assert_eq!(parsed.get_u16(tag::HIGH_BIT), Some(bits - 1));
            for (i, frame) in frames.iter().enumerate() {
                assert_eq!(&parsed.rgb_frame(i).unwrap(), frame, "{uid} frame {i}");
            }
            assert!(parsed.rgb_frame(2).is_err());
        }
    }
}

#[test]
fn one_bit_color_uses_byte_cells() {
    use transfer::*;
    let frames = [
        RgbImage::from_data(
            5,
            3,
            (0..15).map(|v| [v & 1, v >> 1 & 1, v >> 2 & 1]).collect(),
        )
        .unwrap(),
        RgbImage::new(5, 3, [1, 0, 1]),
    ];
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        ENCAPSULATED_UNCOMPRESSED,
        DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "rle")]
        RLE_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        JPEG_2000_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        JPEG_2000_MC_LOSSLESS,
        #[cfg(feature = "htj2k")]
        HTJ2K_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
            .unwrap();
        for ybr in [false, true] {
            if ybr {
                ds.set_ybr_full_frames(&frames, 1, uid)
            } else {
                ds.set_rgb_frames(&frames, 1, uid)
            }
            .unwrap_or_else(|e| panic!("{uid}: {e}"));
            let mut bytes = vec![];
            dicos::write_dicos(&mut bytes, &ds).unwrap_or_else(|e| panic!("{uid}: {e}"));
            let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
            assert_eq!(parsed.bits_allocated(), Some(8));
            assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(1));
            assert_eq!(parsed.get_u16(tag::HIGH_BIT), Some(0));
            for (i, frame) in frames.iter().enumerate() {
                let decoded = if ybr {
                    parsed.ybr_frame(i)
                } else {
                    parsed.rgb_frame(i)
                };
                assert_eq!(&decoded.unwrap(), frame, "{uid} frame {i}");
            }
        }
        let before = ds.clone();
        assert!(ds
            .set_rgb_frames(&[RgbImage::new(1, 1, [0, 2, 1])], 1, uid)
            .is_err());
        assert!(ds.set_rgb_frames(&frames, 0, uid).is_err());
        assert_eq!(ds, before);
    }
}

#[test]
fn one_bit_planar_and_packed_color_preserve_component_order() {
    let uid = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    let frames = [RgbImage::from_data(2, 1, vec![[0, 1, 0], [1, 1, 0]]).unwrap()];
    let mut ds = Dataset::new();
    ds.set_planar_rgb_frames(&frames, 1, uid).unwrap();
    assert_eq!(
        ds.pixel_data().unwrap().native_frame(0).unwrap(),
        [0, 1, 1, 1, 0, 0]
    );
    assert_eq!(ds.rgb_frame(0).unwrap(), frames[0]);
    ds.set_planar_ybr_full_frames(&frames, 1, uid).unwrap();
    assert_eq!(ds.ybr_frame(0).unwrap(), frames[0]);
    ds.set_ybr_full_422_frames(&frames, 1, uid).unwrap();
    assert_eq!(
        ds.pixel_data().unwrap().native_frame(0).unwrap(),
        [0, 1, 1, 0]
    );
    assert_eq!(ds.ybr_frame(0).unwrap(), frames[0]);
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
#[test]
fn one_bit_reversible_color_transform() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.precision = 1;
    opts.multi_component_transform = true;
    opts.num_decomp_levels = 2;
    opts.tile_width = 11;
    opts.tile_height = 9;
    let frame = RgbImage::from_data(
        19,
        13,
        (0..247).map(|v| [v & 1, v >> 1 & 1, v >> 2 & 1]).collect(),
    )
    .unwrap();
    for ht in [false, true] {
        if (ht && !cfg!(feature = "htj2k")) || (!ht && !cfg!(feature = "jpeg2k")) {
            continue;
        }
        opts.high_throughput = ht;
        let mut ds = Dataset::new();
        ds.set_jpeg2k_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
            .unwrap();
        assert_eq!(
            ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_RCT")
        );
        assert_eq!(ds.rgb_frame(0).unwrap(), frame);
        if std::env::var_os("DICOS_INTEROP").is_some() {
            let dir =
                std::env::temp_dir().join(format!("dicos-one-bit-{}-{ht}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
            std::fs::write(dir.join("color.j2k"), data).unwrap();
            let output = std::process::Command::new("opj_decompress")
                .current_dir(&dir)
                .args(["-i", "color.j2k", "-o", "plane.pgx"])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            for c in 0..3 {
                let bytes = std::fs::read(dir.join(format!("plane_{c}.pgx"))).unwrap();
                let plane = bytes.strip_prefix(b"PG ML + 1 19 13\n").unwrap();
                assert!(
                    plane
                        .iter()
                        .copied()
                        .map(u16::from)
                        .eq(frame.data().iter().map(|p| p[c])),
                    "HT={ht} channel {c}"
                );
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn color_precision_below_codec_minimum_is_rejected() {
    let frames = [RgbImage::new(3, 2, [1, 0, 1])];
    let mut ds = Dataset::new();
    for uid in [
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        transfer::JPEG_LS_LOSSLESS,
        transfer::JPEG_LOSSLESS_ARITHMETIC,
        transfer::JPEG_XL_LOSSLESS,
    ] {
        assert!(ds.set_rgb_frames(&frames, 1, uid).is_err(), "{uid}");
        assert_eq!(ds, Dataset::new());
    }
}

#[test]
fn validate_layout_and_leave_dataset_intact_on_encode_failure() {
    let mut ds = Dataset::new();
    let rgb = RgbImage::new(2, 1, [1000, 0, 255]);
    let uid = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    ds.set_rgb_frames(std::slice::from_ref(&rgb), 16, uid)
        .unwrap();
    let before = ds.clone();
    assert!(ds.set_rgb_frames(&[rgb], 8, uid).is_err());
    assert_eq!(ds, before);
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 2);
    assert!(ds.rgb_frame(0).is_err());
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
    ds.put_u16(tag::COLUMNS, Vr::US, 3);
    assert!(ds.rgb_frame(0).is_err());
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL_422");
    assert!(ds.rgb_frame(0).is_err());
}

#[test]
fn planar_and_subsampled_native_frames() {
    let mut ds = Dataset::new();
    ds.set_rgb_frames(
        &[RgbImage::new(2, 1, [0, 0, 0])],
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::native_single(vec![1, 2, 3, 4, 5, 6])),
    ));
    assert_eq!(ds.rgb_frame(0).unwrap().data(), &[[1, 3, 5], [2, 4, 6]]);
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL_422");
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::native_single(vec![76, 100, 85, 255])),
    ));
    assert_eq!(
        ds.rgb_frame(0).unwrap().data(),
        &[[254, 0, 0], [255, 24, 24]]
    );
}

#[test]
fn palette_bounds_and_malformed_segments() {
    let mut ds = Dataset::new();
    ds.put_u16(tag::ROWS, Vr::US, 1);
    ds.put_u16(tag::COLUMNS, Vr::US, 4);
    ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
    ds.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, 1);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "PALETTE COLOR");
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::native_single(vec![0, 2, 3, 255])),
    ));
    for i in 1..=3 {
        ds.insert(Element::new(
            dicos::Tag::new(0x28, 0x1100 + i),
            Vr::US,
            Value::U16s(vec![2, 2, 16]),
        ));
        ds.insert(Element::new(
            dicos::Tag::new(0x28, 0x1220 + i),
            Vr::OW,
            Value::Bytes(vec![0, 0, 1, 0, 10, 0, 1, 0, 1, 0, 20, 0]),
        ));
    }
    assert_eq!(
        ds.rgb_frame(0).unwrap().data(),
        &[[10; 3], [10; 3], [20; 3], [20; 3]]
    );
    ds.insert(Element::new(
        tag::SEGMENTED_GREEN_PALETTE_COLOR_LUT_DATA,
        Vr::OW,
        Value::Bytes(vec![0, 0, 255, 255]),
    ));
    assert!(ds.rgb_frame(0).is_err());
}

#[test]
fn rgb32_preserves_all_four_bytes_per_channel() {
    use dicos::RgbImage32;
    let frames = [
        RgbImage32::from_data(2, 1, vec![[0x01020304, 0x80000001, u32::MAX], [1, 2, 3]]).unwrap(),
        RgbImage32::new(2, 1, [0x12345678, 0xabcdef01, 0]),
    ];
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        ds.set_rgb32_frames(&frames, uid).unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let (mut ds, warnings) = dicos::parse_with_warnings(bytes.as_slice()).unwrap();
        assert!(warnings.is_empty());
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(&ds.rgb32_frame(i).unwrap(), f);
        }
        assert!(ds.rgb_frame(0).is_err());
        assert!(ds.rgb32_frame(2).is_err());
        ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
        assert!(ds.rgb32_frame(0).is_err());
    }
}

#[cfg(any(feature = "jpeg2k", feature = "jpegls"))]
#[test]
fn rgb_compressed_layouts_preserve_edge_pixels() {
    let frames = [RgbImage::from_data(
        73,
        69,
        (0..73 * 69).map(|i| [i, i * 3, 65535 - i]).collect(),
    )
    .unwrap()];
    let mut ds = Dataset::new();
    #[cfg(feature = "jpegls")]
    for mode in [
        dicos::JpegLsInterleaveMode::Line,
        dicos::JpegLsInterleaveMode::Sample,
    ] {
        ds.set_jpegls_rgb_frames(&frames, 16, mode).unwrap();
        assert!(ds.rgb_frame(0).unwrap() == frames[0]);
    }
    #[cfg(feature = "jpeg2k")]
    {
        ds.set_jpeg2k_rgb_frames(&frames, 16, 35, 33).unwrap();
        assert!(ds.rgb_frame(0).unwrap() == frames[0]);

        let mut opts = dicos::Jpeg2kOptions::default();
        opts.tile_width = 35;
        opts.tile_height = 33;
        opts.packet_headers = dicos::Jpeg2kPacketHeaders::Main;
        opts.preview_layers = vec![19, 6];
        opts.regions_of_interest
            .push(dicos::Jpeg2kRegionOfInterest {
                x: 15..39,
                y: 12..40,
                component: None,
            });
        opts.component_coding[2] = Some(dicos::Jpeg2kComponentCoding {
            num_decomp_levels: 2,
            precinct_exponents: vec![(2, 2), (3, 3), (4, 4)],
            ..opts.default_coding()
        });
        opts.multi_component_transform = true;
        ds.set_jpeg2k_rgb_frames_with_options(&frames, &opts)
            .unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_2000_LOSSLESS);
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_RCT")
        );
        assert!(parsed.rgb_frame(0).unwrap() == frames[0]);
    }
}

#[cfg(feature = "jpegls")]
#[test]
fn jpegls_near_lossless_sets_uid_and_bounds_error() {
    let frame = RgbImage::from_data(
        19,
        13,
        (0..19 * 13u16)
            .map(|i| [i, 4095 - i, (i * 79) & 4095])
            .collect(),
    )
    .unwrap();
    let mut ds = Dataset::new();
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(12);
    opts.interleave_mode = dicos::JpegLsInterleaveMode::Sample;
    opts.restart_interval_rows = 3;
    opts.defer_height = true;
    opts.near = 2;
    ds.set_jpegls_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
        .unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(
        parsed.transfer_syntax().uid(),
        transfer::JPEG_LS_NEAR_LOSSLESS
    );
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    let decoded = parsed.rgb_frame(0).unwrap();
    assert!(decoded
        .data()
        .iter()
        .flatten()
        .zip(frame.data().iter().flatten())
        .all(|(x, y)| x.abs_diff(*y) <= 2));
    opts.precision = None;
    let before = ds.clone();
    assert!(ds
        .set_jpegls_rgb_frames_with_options(&[frame], &opts)
        .is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "color-jpeg")]
#[test]
fn baseline_rgb_is_explicitly_lossy() {
    let frames = [
        RgbImage::new(32, 15, [23, 122, 205]),
        RgbImage::new(32, 15, [200, 7, 38]),
    ];
    let mut ds = Dataset::new();
    ds.set_jpeg_baseline_rgb_frames(&frames, 90).unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_FULL_422")
    );
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_BASELINE);
    for (i, frame) in frames.iter().enumerate() {
        let got = parsed.rgb_frame(i).unwrap();
        assert!(got
            .data()
            .iter()
            .flatten()
            .zip(frame.data().iter().flatten())
            .all(|(x, y)| x.abs_diff(*y) <= 4));
    }
    let before = ds.clone();
    assert!(ds.set_jpeg_baseline_rgb_frames(&frames, 101).is_err());
    assert!(ds
        .set_jpeg_baseline_rgb_frames(&[RgbImage::new(3, 4, [256, 0, 0])], 90)
        .is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "color-jpeg")]
#[test]
fn baseline_grayscale_registry() {
    use dicos::codec_registry::{codec_by_name, decode_frame, decode_frame_sniffed};
    let codec = codec_by_name("jpeg-baseline").unwrap();
    let mut bytes = Vec::new();
    let frame = dicos::GrayImage::new(17, 23, 157);
    codec.encode(&frame, &mut bytes).unwrap();
    let pixels = decode_frame(&bytes, 17, 23, transfer::JPEG_BASELINE).unwrap();
    assert_eq!(pixels.len(), 17 * 23);
    assert!(pixels.iter().all(|v| v.abs_diff(157) <= 1));
    assert_eq!(decode_frame_sniffed(&bytes, 17, 23).unwrap(), pixels);
    assert!(codec.decode(&bytes, 23, 17).is_err());
    assert!(codec
        .encode(&dicos::GrayImage::new(1, 1, 256), &mut Vec::new())
        .is_err());
}

#[cfg(feature = "jpeg2k")]
#[test]
fn jpeg2000_scalar_frame_metadata_and_signed_samples() {
    use dicos::{GrayImage, Jpeg2kOptions, Jpeg2kQuantization::*, Jpeg2kQuantizationStep};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.signed = true;
    opts.num_decomp_levels = 2;
    opts.quantization = ScalarExpounded(vec![Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 512,
    }]);
    let frame = GrayImage::from_data(
        32,
        24,
        (0..768).map(|i| ((i * 43 % 4096) - 2048) as u16).collect(),
    )
    .unwrap();
    let mut ds = Dataset::new();
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    let mut invalid = frame.clone();
    invalid.set_pixel(1, 1, 2048);
    assert!(ds
        .set_jpeg2k_frames(&[frame.clone(), invalid], &opts)
        .is_err());
    assert!(ds.pixel_data().is_none());
    assert!(ds.get_string(tag::LOSSY_IMAGE_COMPRESSION).is_none());
    ds.set_jpeg2k_frames(&[frame.clone(), frame.clone()], &opts)
        .unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let mut parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.pixel_representation(), Some(1));
    assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(12));
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("MONOCHROME1")
    );
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_2000);
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    for index in 0..2 {
        let data = parsed
            .pixel_data()
            .unwrap()
            .encapsulated_frame(index)
            .unwrap();
        let samples =
            dicos::codec_registry::decode_frame(data, 32, 24, transfer::JPEG_2000).unwrap();
        assert!(samples
            .iter()
            .zip(frame.data())
            .all(|(&v, &w)| (v as i16).abs_diff(w as i16) <= 8));
        assert!(
            dicos::codec_registry::decode_frame(data, 32, 24, transfer::JPEG_2000_LOSSLESS)
                .is_err()
        );
    }
    opts.quantization = Reversible;
    parsed.set_jpeg2k_frames(&[frame], &opts).unwrap();
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_2000_LOSSLESS);
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
}

#[cfg(feature = "jpeg2k")]
#[test]
fn jpeg2000_irreversible_rgb_component_override() {
    use dicos::{Jpeg2kOptions, Jpeg2kQuantization::ScalarDerived, Jpeg2kQuantizationStep};
    let frame = RgbImage::from_data(
        33,
        29,
        (0..33 * 29)
            .map(|i| [i % 256, (i * 7) % 256, (i * 53) % 256])
            .collect(),
    )
    .unwrap();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 3;
    opts.quantization = ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 10,
        mantissa: 512,
    });
    opts.component_coding[1] = Some(dicos::Jpeg2kComponentCoding {
        num_decomp_levels: 1,
        ..opts.default_coding()
    });
    for (mct, photo) in [(false, "RGB"), (true, "YBR_ICT")] {
        opts.multi_component_transform = mct;
        let mut ds = Dataset::new();
        ds.set_jpeg2k_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
            .unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_2000);
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some(photo)
        );
        assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
        let actual = parsed.rgb_frame(0).unwrap();
        assert!(actual
            .data()
            .iter()
            .flatten()
            .zip(frame.data().iter().flatten())
            .all(|(a, b)| a.abs_diff(*b) <= 6));
    }
}

#[cfg(feature = "jpegls")]
#[test]
fn jpegls_rgb_transfer_syntax_accounts_for_later_scans() {
    use dicos::{JpegLsEncodeOptions, JpegLsInterleaveMode::*, JpegLsScanSpec};
    let frame = RgbImage::from_data(11, 7, (0..77).map(|i| [i, 2 * i, 255 - i]).collect()).unwrap();
    let mut ds = Dataset::new();
    let mut opts = JpegLsEncodeOptions::default();
    opts.precision = Some(8);
    opts.scans = vec![
        JpegLsScanSpec {
            point_transform: 0,
            components: vec![1],
            interleave_mode: Planar,
            near: 0,
        },
        JpegLsScanSpec {
            point_transform: 0,
            components: vec![2, 0],
            interleave_mode: Line,
            near: 3,
        },
    ];
    ds.set_jpegls_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
        .unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_LS_NEAR_LOSSLESS);
    assert_eq!(ds.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    let decoded = ds.rgb_frame(0).unwrap();
    for (src, dst) in frame.data().iter().zip(decoded.data()) {
        assert_eq!(src[1], dst[1]);
        assert!(src[0].abs_diff(dst[0]) <= 3 && src[2].abs_diff(dst[2]) <= 3);
    }
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        dicos::Vr::UI,
        transfer::JPEG_LS_LOSSLESS,
    );
    assert!(ds.rgb_frame(0).is_err());
    opts.scans[1].near = 0;
    opts.scans[1].point_transform = 2;
    ds.set_jpegls_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
        .unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_LS_NEAR_LOSSLESS);
    for (src, dst) in frame.data().iter().zip(ds.rgb_frame(0).unwrap().data()) {
        assert_eq!(*dst, [src[0] & !3, src[1], src[2] & !3]);
    }
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
    assert!(ds.rgb_frame(0).is_err());
    opts.near = 7;
    opts.point_transform = 1;
    opts.scans[1].point_transform = 0;
    use dicos::JpegLsEntropyCoding::{Arithmetic, ExtendedGolomb, Golomb};
    opts.scan_coding = vec![Golomb, Golomb];
    opts.component_ids = b"RGB".to_vec();
    ds.set_jpegls_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
        .unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_LS_LOSSLESS);
    assert_eq!(ds.rgb_frame(0).unwrap(), frame);
    let stored = ds.jpegls_frame(0).unwrap();
    assert_eq!(stored.image().scan_coding, opts.scan_coding);
    assert_eq!(stored.image().component_ids, opts.component_ids);
    assert_eq!(stored.image().scans, opts.scans);
    for method in [Arithmetic, ExtendedGolomb] {
        opts.scan_coding[1] = method;
        assert!(ds
            .set_jpegls_rgb_frames_with_options(std::slice::from_ref(&frame), &opts)
            .is_err());
        assert_eq!(ds.rgb_frame(0).unwrap(), frame);
    }
}

#[cfg(any(feature = "jpegli", feature = "color-jpeg"))]
#[test]
fn sampled_lossless_ybr_in_part10() {
    let mut opts = jpegli::EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 1;
    let planes = [
        jpegli::Component {
            id: 1,
            sampling: (2, 1),
            samples: vec![11, 22, 33, 44, 55, 66, 77, 88],
        },
        jpegli::Component {
            id: 2,
            sampling: (1, 1),
            samples: vec![128; 4],
        },
        jpegli::Component {
            id: 3,
            sampling: (1, 1),
            samples: vec![128; 4],
        },
    ];
    let mut encoded = Vec::new();
    jpegli::encode_planes(&planes, 4, 2, &opts, &mut encoded).unwrap();
    let mut ds = Dataset::new();
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
    );
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL_422");
    for (key, value) in [
        (tag::ROWS, 2),
        (tag::COLUMNS, 4),
        (tag::SAMPLES_PER_PIXEL, 3),
        (tag::PLANAR_CONFIGURATION, 0),
        (tag::BITS_ALLOCATED, 8),
        (tag::BITS_STORED, 8),
        (tag::HIGH_BIT, 7),
        (tag::PIXEL_REPRESENTATION, 0),
    ] {
        ds.put_u16(key, Vr::US, value);
    }
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(vec![encoded], vec![])),
    ));
    let mut file = Vec::new();
    dicos::write(&mut file, &ds).unwrap();
    let parsed = dicos::parse(file.as_slice()).unwrap();
    let rgb = parsed.rgb_frame(0).unwrap();
    let expected: Vec<_> = planes[0].samples.iter().map(|&v| [v; 3]).collect();
    assert_eq!(rgb.data(), expected);

    let mut general = Vec::new();
    opts.predictor = 4;
    jpegli::encode_planes(&planes, 4, 2, &opts, &mut general).unwrap();
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(vec![general], vec![])),
    ));
    assert!(ds
        .ybr_frame(0)
        .unwrap_err()
        .to_string()
        .contains("predictor"));
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LOSSLESS);
    assert_eq!(ds.rgb_frame(0).unwrap(), rgb);
}

#[cfg(feature = "jpeg2k")]
#[test]
fn wide_jpeg2000_transformed_rgb() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.multi_component_transform = true;
    opts.tile_width = 7;
    opts.tile_height = 5;
    opts.num_decomp_levels = 2;
    for bits in [17, 24, 25, 32] {
        opts.precision = bits;
        let max = u32::MAX >> (32 - bits);
        let image = dicos::RgbImage32::from_data(
            13,
            9,
            (0..117u32)
                .map(|i| [max - i, i * 101, max & i.wrapping_mul(0x823abcde)])
                .collect(),
        )
        .unwrap();
        let mut ds = Dataset::new();
        ds.set_jpeg2k_rgb32_frames(std::slice::from_ref(&image), &opts)
            .unwrap();
        assert_eq!(
            ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_RCT")
        );
        let mut file = Vec::new();
        dicos::write(&mut file, &ds).unwrap();
        let mut parsed = dicos::parse(file.as_slice()).unwrap();
        assert_eq!(
            parsed.bits_allocated(),
            Some(if bits > 24 { 32 } else { 24 })
        );
        assert_eq!(parsed.rgb32_frame(0).unwrap(), image);
        parsed.put_u16(tag::BITS_STORED, Vr::US, 16);
        parsed.put_u16(tag::HIGH_BIT, Vr::US, 15);
        assert!(parsed.rgb32_frame(0).is_err());
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn forty_bit_jpeg2000_rgb_allocation() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.multi_component_transform = true;
    let mut ds = Dataset::new();
    for precision in [33, 36, 38] {
        opts.precision = precision;
        let half = 1_u64 << (precision - 1);
        let frame = dicos::RgbImage64::from_data(
            9,
            7,
            (0..63u64)
                .map(|i| [half - i, half + (i << 22), half])
                .collect(),
        )
        .unwrap();
        ds.set_jpeg2k_rgb64_frames(std::slice::from_ref(&frame), &opts)
            .unwrap();
        let mut file = Vec::new();
        dicos::write(&mut file, &ds).unwrap();
        let mut parsed = dicos::parse(file.as_slice()).unwrap();
        assert_eq!(parsed.bits_allocated(), Some(40));
        assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(precision.into()));
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_RCT")
        );
        assert_eq!(parsed.rgb64_frame(0).unwrap(), frame);
        assert!(parsed.rgb32_frame(0).is_err());
        assert!(parsed.gray64_frame(0).is_err());
        parsed.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
        assert!(parsed.rgb64_frame(0).is_err());
    }
}

#[test]
fn ybr_full_components_and_rgb_conversion() {
    let samples = [
        [0, 128, 128],
        [255, 128, 128],
        [76, 85, 255],
        [150, 44, 21],
        [29, 255, 107],
        [128, 255, 255],
    ];
    let expected = [
        [0, 0, 0],
        [255, 255, 255],
        [254, 0, 0],
        [0, 255, 1],
        [0, 0, 254],
        [255, 0, 255],
    ];
    let frames = [dicos::YbrImage::from_data(3, 2, samples.to_vec()).unwrap()];
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        ds.set_ybr_full_frames(&frames, 8, uid).unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_FULL")
        );
        assert_eq!(parsed.rgb_frame(0).unwrap().data(), expected, "{uid}");
        assert_eq!(parsed.ybr_frame(0).unwrap().data(), samples, "{uid}");
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn wide_ybr_full_and_contradictory_color_transform() {
    let mut ds = Dataset::new();
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.precision = 32;
    let center = 1u32 << 31;
    let frames = [dicos::YbrImage::new(
        2,
        2,
        [center, center + 100, center - 100],
    )];
    ds.set_jpeg2k_ybr32_frames(&frames, &opts).unwrap();
    assert_eq!(ds.ybr32_frame(0).unwrap(), frames[0]);
    assert_eq!(
        ds.rgb32_frame(0).unwrap().data()[0],
        [center - 140, center + 37, center + 177]
    );
    opts.precision = 38;
    let center = 1u64 << 37;
    let frames = [dicos::YbrImage::new(
        2,
        2,
        [center, center + 100, center - 100],
    )];
    ds.set_jpeg2k_ybr64_frames(&frames, &opts).unwrap();
    assert_eq!(ds.ybr64_frame(0).unwrap(), frames[0]);
    assert_eq!(
        ds.rgb64_frame(0).unwrap().data()[0],
        [center - 140, center + 37, center + 177]
    );
    let before = ds.clone();
    opts.multi_component_transform = true;
    assert!(ds.set_jpeg2k_ybr64_frames(&frames, &opts).is_err());
    assert_eq!(ds, before);
    ds.set_jpeg2k_rgb64_frames(&frames, &opts).unwrap();
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
    assert!(ds.rgb64_frame(0).is_err());
}

#[cfg(feature = "jpegls")]
#[test]
fn ybr_full_interleaved_jpeg_ls() {
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(12);
    opts.interleave_mode = dicos::JpegLsInterleaveMode::Sample;
    let frames = [dicos::YbrImage::new(4, 3, [3000, 2148, 1948])];
    let mut ds = Dataset::new();
    ds.set_jpegls_ybr_frames(&frames, &opts).unwrap();
    assert_eq!(ds.ybr_frame(0).unwrap(), frames[0]);
    assert_eq!(ds.rgb_frame(0).unwrap().data()[0], [2860, 3037, 3177]);
    opts.color_transform = dicos::JpegLsColorTransform::Hp1;
    assert!(ds.set_jpegls_ybr_frames(&frames, &opts).is_err());
}

#[test]
fn packed_ybr_422_preserves_pairs_and_frame_boundaries() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
    ] {
        let frames = [10, 20].map(|y| {
            dicos::YbrImage::from_data(
                2,
                2,
                vec![
                    [y, 2048, 2048],
                    [4000, 2048, 2048],
                    [76, 85, 255],
                    [150, 85, 255],
                ],
            )
            .unwrap()
        });
        let mut ds = Dataset::new();
        ds.set_ybr_full_422_frames(&frames, 12, uid).unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_FULL_422")
        );
        assert_eq!(parsed.get_u16(tag::SAMPLES_PER_PIXEL), Some(3));
        for (index, y) in [10, 20].into_iter().enumerate() {
            assert_eq!(parsed.ybr_frame(index).unwrap(), frames[index]);
            let decoded = parsed.rgb_frame(index).unwrap();
            assert_eq!(decoded.pixel(0, 0), [y; 3]);
            assert_eq!(decoded.pixel(1, 0), [4000; 3]);
        }
        for bad in [
            vec![[1, 2, 3]],
            vec![[1, 2, 3], [1, 2, 4]],
            vec![[1, 2, 3], [1, 4, 3]],
        ] {
            let image = dicos::YbrImage::from_data(bad.len() as u32, 1, bad).unwrap();
            assert!(ds.set_ybr_full_422_frames(&[image], 8, uid).is_err());
            assert_eq!(ds.rgb_frame(1).unwrap().pixel(0, 0), [20; 3]);
        }
    }
}

#[cfg(feature = "jpegli")]
#[test]
fn jpeg_lossless_separate_scans_and_ybr_metadata() {
    let mut opts = dicos::JpegLosslessEncodeOptions::default();
    opts.precision = 8;
    opts.separate_scans = true;
    opts.restart_interval_rows = 1;
    opts.predictor = 6;
    opts.defer_height = true;
    let frames = [RgbImage::from_data(
        2,
        2,
        vec![
            [0, 128, 128],
            [255, 128, 128],
            [76, 85, 255],
            [29, 255, 107],
        ],
    )
    .unwrap()];
    let mut ds = Dataset::new();
    ds.set_jpeg_lossless_rgb_frames(&frames, &opts).unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_LOSSLESS);
    assert_eq!(ds.rgb_frame(0).unwrap(), frames[0]);
    let stream = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert_eq!(stream.windows(2).filter(|b| *b == [255, 218]).count(), 3);
    ds.set_jpeg_lossless_ybr_frames(&frames, &opts).unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_FULL")
    );
    assert_eq!(
        parsed.rgb_frame(0).unwrap().data(),
        [[0, 0, 0], [255, 255, 255], [254, 0, 0], [0, 0, 254]]
    );
    let prior = ds.clone();
    opts.point_transform = 1;
    assert!(ds.set_jpeg_lossless_rgb_frames(&frames, &opts).is_err());
    assert_eq!(ds, prior);
}

#[cfg(any(feature = "jpegli", feature = "jpegls", feature = "jpeg2k"))]
#[test]
fn jpeg_chroma_center_uses_frame_precision() {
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
        let frame =
            dicos::YbrImage::from_data(2, 1, vec![[4095, 2048, 2048], [50, 2048, 2048]]).unwrap();
        ds.set_ybr_full_frames(&[frame], 12, uid).unwrap();
        ds.put_u16(tag::BITS_STORED, Vr::US, 10);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 9);
        assert_eq!(
            ds.rgb_frame(0).unwrap().data(),
            [[4095; 3], [50; 3]],
            "{uid}"
        );
    }
}

#[cfg(feature = "color-jpeg")]
fn check_djpeg(stream: &[u8], decoded: &RgbImage) {
    if std::env::var_os("DICOS_INTEROP").is_some() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new("djpeg")
            .args(["-dct", "int"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stream).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let header = format!("P6\n{} {}\n255\n", decoded.width(), decoded.height());
        let reference = output.stdout.strip_prefix(header.as_bytes()).unwrap();
        assert_eq!(reference.len(), decoded.num_pixels() * 3);
        assert!(decoded
            .data()
            .iter()
            .flatten()
            .zip(reference)
            .all(|(x, y)| x.abs_diff(u16::from(*y)) <= 1));
    }
}

#[cfg(feature = "color-jpeg")]
#[test]
fn baseline_direct_ybr_does_not_clip_through_rgb() {
    use dicos::YbrImage;
    // Both colors fall outside the RGB cube. An RGB intermediate loses chroma.
    let frames = [
        YbrImage::new(19, 13, [17, 241, 238]),
        YbrImage::new(19, 13, [241, 11, 12]),
    ];
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
        .unwrap();
    ds.set_jpeg_baseline_ybr_frames(&frames, 100).unwrap();
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_BASELINE);
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_FULL_422")
    );
    assert_eq!(parsed.get_u16(tag::PLANAR_CONFIGURATION), Some(0));
    assert_eq!(
        parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
        Some("ISO_10918_1")
    );
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(parsed.ybr_frame(index).unwrap(), *frame);
        let stream = parsed
            .pixel_data()
            .unwrap()
            .encapsulated_frame(index)
            .unwrap();
        let sof = stream.windows(2).position(|v| v == [0xff, 0xc0]).unwrap();
        assert_eq!(
            [stream[sof + 11], stream[sof + 14], stream[sof + 17]],
            [0x21, 0x11, 0x11]
        );
        check_djpeg(stream, &parsed.rgb_frame(index).unwrap());
    }
    let before = ds.clone();
    assert!(ds.set_jpeg_baseline_ybr_frames(&frames, 0).is_err());
    assert!(ds
        .set_jpeg_baseline_ybr_frames(&[YbrImage::new(2, 1, [1, 256, 2])], 90)
        .is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "color-jpeg")]
#[test]
fn baseline_direct_rgb_preserves_independent_channels() {
    use dicos::JpegBaselineColor::Rgb;
    let frames = [
        RgbImage::from_data(
            19,
            13,
            (0..19 * 13)
                .map(|i| {
                    if i % 2 == 0 {
                        [255, 0, 17]
                    } else {
                        [0, 119, 255]
                    }
                })
                .collect(),
        )
        .unwrap(),
        RgbImage::new(19, 13, [0, 255, 0]),
    ];
    let mut ds = Dataset::new();
    ds.set_jpeg_baseline_rgb_frames_with_color(&frames, 100, Rgb)
        .unwrap();
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_BASELINE);
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("RGB")
    );
    assert_eq!(parsed.get_u16(tag::PLANAR_CONFIGURATION), Some(0));
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    for (i, original) in frames.iter().enumerate() {
        let decoded = parsed.rgb_frame(i).unwrap();
        assert!(decoded
            .data()
            .iter()
            .flatten()
            .zip(original.data().iter().flatten())
            .all(|(x, y)| x.abs_diff(*y) <= 3));
        let stream = parsed.pixel_data().unwrap().encapsulated_frame(i).unwrap();
        assert!(!stream.windows(5).any(|w| w == b"JFIF\0"));
        check_djpeg(stream, &decoded);
    }
    let before = ds.clone();
    assert!(ds
        .set_jpeg_baseline_rgb_frames_with_color(&frames, 0, Rgb)
        .is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "jpegls")]
#[test]
fn jpeg_ls_scan_parameters_survive_multi_frame_part10() {
    use dicos::{JpegLsEncodeOptions, JpegLsScanParameters};
    let frames = [
        RgbImage::new(17, 11, [1, 500, 3000]),
        RgbImage::new(17, 11, [254, 655, 4095]),
    ];
    let mut opts = JpegLsEncodeOptions::default();
    opts.precision = Some(12);
    opts.scan_parameters = [(255, 31, 2), (1023, 0, 65536), (0, 64, 0)]
        .map(
            |(max_value, reset, restart_interval_rows)| JpegLsScanParameters {
                presets: dicos::JpegLsPresetParameters {
                    max_value,
                    reset,
                    ..Default::default()
                },
                restart_interval_rows,
            },
        )
        .to_vec();
    let mut ds = Dataset::new();
    ds.set_jpegls_rgb_frames_with_options(&frames, &opts)
        .unwrap();
    let mut file = Vec::new();
    dicos::write(&mut file, &ds).unwrap();
    let parsed = dicos::parse(file.as_slice()).unwrap();
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_LS_LOSSLESS);
    for (i, image) in frames.iter().enumerate() {
        let bytes = parsed.pixel_data().unwrap().encapsulated_frame(i).unwrap();
        assert_eq!(
            jpegls::decode_sampled_image(bytes).unwrap().scan_parameters,
            opts.scan_parameters
        );
        assert_eq!(&parsed.rgb_frame(i).unwrap(), image);
    }
    opts.scan_parameters[0].presets.max_value = 253;
    assert!(ds
        .set_jpegls_rgb_frames_with_options(&frames, &opts)
        .is_err());
    assert_eq!(ds.rgb_frame(1).unwrap(), frames[1]);
}

#[cfg(feature = "jpegli")]
#[test]
fn mixed_lossless_scans_choose_uid_and_preserve_each_channel() {
    use dicos::{JpegLosslessEncodeOptions, JpegLosslessScanSpec};
    let mut opts = JpegLosslessEncodeOptions::default();
    opts.precision = 12;
    opts.predictor = 7;
    opts.point_transform = 4;
    opts.scans = vec![
        JpegLosslessScanSpec {
            components: vec![1],
            predictor: 1,
            point_transform: 0,
            restart_interval_rows: 1,
        },
        JpegLosslessScanSpec {
            components: vec![0, 2],
            predictor: 6,
            point_transform: 2,
            restart_interval_rows: 0,
        },
    ];
    let mut frames = [
        RgbImage::new(13, 7, [12, 4095, 4092]),
        RgbImage::new(13, 7, [0, 1, 4]),
    ];
    let mut ds = Dataset::new();
    for (predictor, uid) in [
        (6, transfer::JPEG_LOSSLESS),
        (1, transfer::JPEG_LOSSLESS_FIRST_ORDER),
    ] {
        opts.scans[1].predictor = predictor;
        ds.set_jpeg_lossless_rgb_frames(&frames, &opts).unwrap();
        let mut sv1 = ds.clone();
        sv1.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::JPEG_LOSSLESS_FIRST_ORDER,
        );
        if predictor != 1 {
            assert!(sv1.jpeg_lossless_frame(0).is_err());
            assert!(sv1
                .rgb_frame(0)
                .unwrap_err()
                .to_string()
                .contains("predictor"));
        }
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.transfer_syntax().uid(), uid);
        for (i, frame) in frames.iter().enumerate() {
            let data = parsed.pixel_data().unwrap().encapsulated_frame(i).unwrap();
            assert_eq!(parsed.jpeg_lossless_frame(i).unwrap().scans, opts.scans);
            assert_eq!(
                dicos::codec_registry::sniff_codec(data)
                    .unwrap()
                    .transfer_syntax_uid(),
                transfer::JPEG_LOSSLESS
            );
            assert_eq!(&parsed.rgb_frame(i).unwrap(), frame);
        }
    }
    let prior = ds.clone();
    frames[1] = RgbImage::new(13, 7, [0, 1, 5]);
    assert!(ds.set_jpeg_lossless_rgb_frames(&frames, &opts).is_err());
    assert_eq!(ds, prior);
}

#[cfg(feature = "jpeg2k")]
#[test]
fn jpeg2000_chroma_on_offset_grid() {
    use jpeg2k::{ComponentPlane, DecodeOptions, PlanarImage};
    // Absolute x positions 1..=5. Chroma samples at 2 and 4 straddle
    // the tile boundary. The first pixel precedes the first chroma sample.
    for precision in [8u8, 24, 38] {
        let center = 1u64 << (precision - 1);
        let plane = |step: u8, samples: Vec<u64>| ComponentPlane {
            width: samples.len() as u32,
            height: 1,
            precision,
            signed: false,
            sampling: (step, 1),
            samples,
        };
        let mut image = PlanarImage {
            origin: (1, 3),
            width: 5,
            height: 1,
            components: vec![
                plane(1, vec![center; 5]),
                plane(2, vec![center, center + 10]),
                plane(2, vec![center, center - 10]),
            ],
        };
        let mut opts = dicos::Jpeg2kOptions::default();
        opts.num_decomp_levels = 0;
        opts.tile_width = 3;
        opts.tile_height = 4;
        let mut bytes = vec![];
        jpeg2k::encode_planar64(&image, &opts, &mut bytes).unwrap();
        let mut layout = DecodeOptions::default();
        layout.expected_layout = Some((5, 1, 3));
        assert!(jpeg2k::decode_planar64(&bytes, layout).is_err());
        layout.allow_subsampled_chroma = true;
        assert_eq!(jpeg2k::decode_planar64(&bytes, layout).unwrap(), image);
        layout.expected_layout = Some((4, 1, 3));
        assert!(jpeg2k::decode_planar64(&bytes, layout).is_err());

        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::JPEG_2000_LOSSLESS,
        );
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        for (key, value) in [
            (tag::ROWS, 1),
            (tag::COLUMNS, 5),
            (tag::SAMPLES_PER_PIXEL, 3),
            (tag::PLANAR_CONFIGURATION, 0),
            (tag::PIXEL_REPRESENTATION, 0),
            (
                tag::BITS_ALLOCATED,
                u16::from(precision).next_multiple_of(8),
            ),
            (tag::BITS_STORED, precision.into()),
            (tag::HIGH_BIT, u16::from(precision) - 1),
        ] {
            ds.put_u16(key, Vr::US, value);
        }
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![bytes], vec![])),
        ));
        let pixels: Vec<[u64; 3]> = match precision {
            8 => ds
                .rgb_frame(0)
                .unwrap()
                .data()
                .iter()
                .map(|p| p.map(u64::from))
                .collect(),
            24 => ds
                .rgb32_frame(0)
                .unwrap()
                .data()
                .iter()
                .map(|p| p.map(u64::from))
                .collect(),
            _ => ds.rgb64_frame(0).unwrap().into_data(),
        };
        let tint = [center - 14, center + 4, center + 18];
        assert_eq!(
            pixels,
            [[0, 2 * center - 1, 0], [center; 3], [center; 3], tint, tint]
        );

        image.components[2] = plane(1, vec![center; 5]);
        let mut bytes = vec![];
        jpeg2k::encode_planar64(&image, &opts, &mut bytes).unwrap();
        layout.expected_layout = Some((5, 1, 3));
        assert!(jpeg2k::decode_planar64(&bytes, layout).is_err());
    }
}

#[test]
fn segmented_palette_wire_layout_and_replacement() {
    let mut ds = Dataset::new();
    let frames = [dicos::GrayImage::from_data(3, 1, vec![0, 5, 255]).unwrap()];
    let palette = dicos::Palette {
        first: 2,
        bits: 8,
        entries: (0..7).map(|v| [v, 255 - v, v % 2]).collect(),
    };
    let le = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    ds.set_palette_frames(&frames, 8, &palette, le).unwrap();
    ds.set_segmented_palette_frames(&frames, 8, &palette, le)
        .unwrap();
    assert!(!ds.contains(tag::RED_PALETTE_COLOR_LUT_DATA));
    let raw = |key| ds.get(key).unwrap().value.as_bytes().unwrap();
    assert_eq!(
        raw(tag::SEGMENTED_RED_PALETTE_COLOR_LUT_DATA),
        [0, 1, 0, 1, 6, 6]
    );
    assert_eq!(
        raw(tag::SEGMENTED_GREEN_PALETTE_COLOR_LUT_DATA),
        [0, 1, 255, 1, 6, 249]
    );
    assert_eq!(
        raw(tag::SEGMENTED_BLUE_PALETTE_COLOR_LUT_DATA),
        [0, 7, 0, 1, 0, 1, 0, 1, 0, 0]
    );
    for uid in [
        le,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let decoded = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        assert_eq!(decoded.palette().unwrap(), palette);
        assert_eq!(
            decoded.rgb_frame(0).unwrap().data(),
            [[0, 255, 0], [3, 252, 1], [6, 249, 0]]
        );
    }
    ds.set_palette_frames(&frames, 8, &palette, le).unwrap();
    assert!(!ds.contains(tag::SEGMENTED_RED_PALETTE_COLOR_LUT_DATA));
    assert_eq!(ds.palette().unwrap(), palette);
}

#[test]
fn segmented_palette_maximum_size_and_length_splitting() {
    for bits in [8, 16] {
        let mask = u16::MAX >> (16 - bits);
        let palette = dicos::Palette {
            first: 0,
            bits,
            entries: (0..=u16::MAX).map(|v| [v & mask, v % 2, mask]).collect(),
        };
        let mut ds = Dataset::new();
        ds.set_segmented_palette_frames(
            &[dicos::GrayImage::new(1, 1, u16::MAX)],
            16,
            &palette,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        )
        .unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let decoded = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            decoded
                .get(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR)
                .unwrap()
                .value
                .as_u16s(),
            Some([0, 0, bits].as_slice())
        );
        assert!(decoded.palette().unwrap() == palette);
        assert_eq!(decoded.rgb_frame(0).unwrap().data(), [[mask, 1, mask]]);
    }
}

#[test]
fn legacy_word_padded_byte_palette_preserves_all_bits() {
    let mut ds = Dataset::new();
    let key = tag::RED_PALETTE_COLOR_LUT_DATA;
    let palette = dicos::Palette {
        first: 0,
        bits: 8,
        entries: vec![[0, 1, 2], [255, 4, 5], [17, 7, 8]],
    };
    ds.set_palette_frames(
        &[dicos::GrayImage::new(1, 1, 1)],
        8,
        &palette,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let padded = |hi| Element::new(key, Vr::OW, Value::Bytes(vec![0, 0, 255, hi, 17, 0]));
    ds.insert(padded(0));
    assert_eq!(ds.palette().unwrap(), palette);
    ds.insert(padded(1));
    assert!(ds.palette().is_err());
}

#[test]
fn ybr_rejects_incompatible_storage_and_rgb_input() {
    let mut ds = Dataset::new();
    let frames = [RgbImage::new(2, 2, [3, 4, 5])];
    ds.set_rgb_frames(&frames, 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    assert!(ds.ybr_frame(0).is_err());
    let before = ds.clone();
    for uid in [
        transfer::JPEG_XL,
        transfer::JPEG_XL_LOSSLESS,
        transfer::JPEG_XL_JPEG_RECOMPRESSION,
    ] {
        assert!(ds.set_ybr_full_frames(&frames, 8, uid).is_err());
        assert!(ds
            .set_ybr_full32_frames(&[dicos::YbrImage::new(2, 2, [3, 4, 5])], 24, uid)
            .is_err());
        assert_eq!(ds, before);
    }
}

#[test]
fn wide_ybr_native_integer_endpoints() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
    ] {
        for bits in 17..=64 {
            let mut ds = Dataset::new();
            let center = 1u64 << (bits - 1);
            let max = u64::MAX >> (64 - bits);
            let input = [
                [max - 1, center, center],
                [1, center - 1, center + 1],
                [center, 0, max],
            ];
            if bits <= 32 {
                let frame =
                    dicos::YbrImage::from_data(3, 1, input.map(|p| p.map(|v| v as u32)).to_vec())
                        .unwrap();
                ds.set_ybr_full32_frames(&[frame], bits, uid).unwrap();
            } else {
                let frame = dicos::YbrImage::from_data(3, 1, input.to_vec()).unwrap();
                ds.set_ybr_full64_frames(&[frame], bits, uid).unwrap();
            }
            let mut bytes = vec![];
            dicos::write(&mut bytes, &ds).unwrap();
            let r = dicos::parse(&bytes[..]).unwrap();
            if bits <= 32 {
                assert_eq!(
                    r.ybr32_frame(0).unwrap().data(),
                    input.map(|p| p.map(|v| v as u32))
                );
                assert_eq!(r.rgb32_frame(0).unwrap().data()[0], [(max - 1) as u32; 3]);
            } else {
                assert_eq!(r.ybr64_frame(0).unwrap().data(), input);
                let rgb = r.rgb64_frame(0).unwrap();
                assert_eq!(rgb.data()[0], [max - 1; 3]);
                assert_eq!(rgb.data()[1], [2, 1, 0]);
                assert_eq!(rgb.data()[2][0], max);
                assert_eq!(rgb.data()[2][2], 0);
            }
        }
    }
}

#[test]
fn ybr_legacy_high_bit_and_planar_storage() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        ds.set_ybr_full_frames(
            &[dicos::YbrImage::new(2, 1, [0x812b, 0xc003, 0x4001])],
            16,
            uid,
        )
        .unwrap();
        ds.put_u16(tag::BITS_STORED, Vr::US, 12);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 14);
        assert_eq!(ds.ybr_frame(0).unwrap().data(), [[37, 2048, 2048]; 2]);
        assert_eq!(ds.rgb_frame(0).unwrap().data(), [[37; 3]; 2]);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 10);
        assert!(ds.ybr_frame(0).is_err());
        ds.set_ybr_full32_frames(
            &[dicos::YbrImage::new(
                1,
                1,
                [0x81234567, 0x40000007, 0x40000007],
            )],
            32,
            uid,
        )
        .unwrap();
        ds.put_u16(tag::BITS_STORED, Vr::US, 28);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 30);
        assert_eq!(ds.rgb32_frame(0).unwrap().data(), [[0x1234567 >> 3; 3]]);
        assert_eq!(
            ds.ybr32_frame(0).unwrap().data(),
            [[0x1234567 >> 3, 1 << 27, 1 << 27]]
        );
    }
    let mut ds = Dataset::new();
    ds.set_ybr_full_frames(
        &[dicos::YbrImage::from_data(2, 1, vec![[3, 4, 128], [128, 128, 128]]).unwrap()],
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    assert_eq!(
        ds.ybr_frame(0).unwrap().data(),
        [[3, 128, 128], [4, 128, 128]]
    );
}

#[cfg(feature = "jpeg2k")]
#[test]
fn independent_ybr_across_jpeg2000_collection_frames() {
    for uid in [transfer::JPEG_2000_MC_LOSSLESS, transfer::JPEG_2000_MC] {
        let mut ds = Dataset::new();
        let frames = [10, 20, 40].map(|y| dicos::YbrImage::new(32, 32, [y, 128, 128]));
        ds.set_ybr_full_frames(&frames, 8, uid).unwrap();
        assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
        let mut bytes = vec![];
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(&bytes[..]).unwrap();
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(&parsed.ybr_frame(index).unwrap(), frame);
            assert_eq!(
                parsed.rgb_frame(index).unwrap().data()[0],
                [frame.data()[0][0]; 3]
            );
        }
        let frames = [10, 20, 40].map(|y| dicos::YbrImage::new(32, 32, [y, 1 << 19, 1 << 19]));
        ds.set_ybr_full32_frames(&frames, 20, uid).unwrap();
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(&ds.ybr32_frame(index).unwrap(), frame);
            assert_eq!(
                ds.rgb32_frame(index).unwrap().data()[0],
                [frame.data()[0][0]; 3]
            );
        }
    }
}

#[test]
fn packed_wide_ybr_roundtrips_every_cell_width() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
    ] {
        for bits in [17, 24, 25, 32, 33, 40, 47, 48, 49, 56, 63, 64] {
            let max = u64::MAX >> (64 - bits);
            let center = 1u64 << (bits - 1);
            let pixels = [1, max - 1].map(|y| {
                [
                    [y, center, center],
                    [max, center, center],
                    [0, max, 0],
                    [center, max, 0],
                ]
            });
            let mut ds = Dataset::new();
            if bits <= 32 {
                let images = pixels.map(|frame| {
                    dicos::YbrImage::from_data(2, 2, frame.map(|p| p.map(|v| v as u32)).to_vec())
                        .unwrap()
                });
                ds.set_ybr_full_422_frames_u32(&images, bits, uid).unwrap();
            } else {
                let images =
                    pixels.map(|frame| dicos::YbrImage::from_data(2, 2, frame.to_vec()).unwrap());
                ds.set_ybr_full_422_frames_u64(&images, bits, uid).unwrap();
            }
            let mut bytes = vec![];
            dicos::write(&mut bytes, &ds).unwrap();
            let parsed = dicos::parse(bytes.as_slice()).unwrap();
            assert_eq!(parsed.bits_allocated(), Some(bits.next_multiple_of(8)));
            assert_eq!(parsed.get_u16(tag::PLANAR_CONFIGURATION), Some(0));
            assert_eq!(parsed.get_u16(tag::SAMPLES_PER_PIXEL), Some(3));
            assert_eq!(
                parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some("YBR_FULL_422")
            );
            for (i, frame) in pixels.iter().enumerate() {
                if bits <= 32 {
                    assert_eq!(
                        parsed.ybr32_frame(i).unwrap().data(),
                        frame.map(|p| p.map(|v| v as u32))
                    );
                    assert_eq!(
                        parsed.rgb32_frame(i).unwrap().pixel(0, 0),
                        [frame[0][0] as u32; 3]
                    );
                } else {
                    assert_eq!(parsed.ybr64_frame(i).unwrap().data(), frame);
                    assert_eq!(parsed.rgb64_frame(i).unwrap().pixel(0, 0), [frame[0][0]; 3]);
                }
            }
        }
    }
}

#[test]
fn packed_wide_ybr_wire_order_and_invalid_layouts() {
    let uid = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    let mut ds = Dataset::new();
    let image = dicos::YbrImage::from_data(
        2,
        1,
        vec![
            [0x030201, 0x090807, 0x0c0b0a],
            [0x060504, 0x090807, 0x0c0b0a],
        ],
    )
    .unwrap();
    ds.set_ybr_full_422_frames_u32(&[image], 24, uid).unwrap();
    for syntax in [uid, transfer::EXPLICIT_VR_BIG_ENDIAN] {
        let mut bytes = vec![];
        dicos::write_dataset(&mut bytes, &ds, syntax).unwrap();
        let mut expected: Vec<u8> = (1..=12).collect();
        if syntax != uid {
            for pair in expected.chunks_exact_mut(2) {
                pair.reverse();
            }
        }
        assert!(bytes.ends_with(&expected));
        let decoded = dicos::parse_dataset(bytes.as_slice(), syntax).unwrap();
        assert_eq!(decoded.ybr32_frame(0).unwrap(), ds.ybr32_frame(0).unwrap());
    }
    let before = ds.clone();
    for (bits, samples) in [
        (33, vec![[1u64 << 33, 1, 1]; 2]),
        (64, vec![[0, 0, 0], [1, 1, 0]]),
        (64, vec![[0; 3]]),
        (32, vec![[0; 3]; 2]),
        (65, vec![[0; 3]; 2]),
    ] {
        let frame = dicos::YbrImage::from_data(samples.len() as u32, 1, samples).unwrap();
        assert!(ds.set_ybr_full_422_frames_u64(&[frame], bits, uid).is_err());
        assert_eq!(ds, before);
    }
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    assert!(ds.ybr32_frame(0).is_err());
    ds.set_ybr_full_422_frames_u64(&[dicos::YbrImage::new(2, 1, [0; 3])], 64, uid)
        .unwrap();
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    assert!(ds.ybr64_frame(0).is_err());
}

#[test]
fn planar_storage_restarts_channels_per_frame_at_all_cell_widths() {
    fn roundtrip(ds: &Dataset, photo: &str) -> Dataset {
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.get_u16(tag::PLANAR_CONFIGURATION), Some(1));
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some(photo)
        );
        parsed
    }
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
    ] {
        let mut ds = Dataset::new();
        for bits in [8, 12, 17, 32, 37, 48, 55, 64] {
            let max = u64::MAX >> (64 - bits);
            let frames = [1, 2].map(|v| [[v, 3, max], [4, max - v, 6], [max - 4, 8, 9]]);
            if bits <= 16 {
                let images = frames.map(|frame| {
                    RgbImage::from_data(3, 1, frame.map(|p| p.map(|v| v as u16)).to_vec()).unwrap()
                });
                ds.set_planar_rgb_frames(&images, bits, uid).unwrap();
                let rgb = roundtrip(&ds, "RGB");
                ds.set_planar_ybr_full_frames(&images, bits, uid).unwrap();
                let ybr = roundtrip(&ds, "YBR_FULL");
                for (i, image) in images.iter().enumerate() {
                    assert_eq!(&rgb.rgb_frame(i).unwrap(), image);
                    assert_eq!(&ybr.ybr_frame(i).unwrap(), image);
                }
            } else if bits <= 32 {
                let images = frames.map(|frame| {
                    dicos::RgbImage32::from_data(3, 1, frame.map(|p| p.map(|v| v as u32)).to_vec())
                        .unwrap()
                });
                ds.set_planar_rgb_frames(&images, bits, uid).unwrap();
                let rgb = roundtrip(&ds, "RGB");
                ds.set_planar_ybr_full_frames(&images, bits, uid).unwrap();
                let ybr = roundtrip(&ds, "YBR_FULL");
                for (i, image) in images.iter().enumerate() {
                    assert_eq!(&rgb.rgb32_frame(i).unwrap(), image);
                    assert_eq!(&ybr.ybr32_frame(i).unwrap(), image);
                }
            } else {
                let images =
                    frames.map(|frame| dicos::RgbImage64::from_data(3, 1, frame.to_vec()).unwrap());
                ds.set_planar_rgb_frames(&images, bits, uid).unwrap();
                let rgb = roundtrip(&ds, "RGB");
                ds.set_planar_ybr_full_frames(&images, bits, uid).unwrap();
                let ybr = roundtrip(&ds, "YBR_FULL");
                for (i, image) in images.iter().enumerate() {
                    assert_eq!(&rgb.rgb64_frame(i).unwrap(), image);
                    assert_eq!(&ybr.ybr64_frame(i).unwrap(), image);
                }
            }
        }
    }
}

#[test]
fn planar_storage_packs_odd_planes_without_padding_and_rejects_invalid_inputs() {
    let mut ds = Dataset::new();
    let frames = [0u32, 27].map(|base| {
        let value = |i: u32| base * 0x010101 + i * 0x030303 + 0x030201;
        dicos::RgbImage32::from_data(
            3,
            1,
            (0..3)
                .map(|i| [value(i), value(i + 3), value(i + 6)])
                .collect(),
        )
        .unwrap()
    });
    let uid = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    ds.set_planar_rgb_frames(&frames, 24, uid).unwrap();
    let mut bytes = vec![];
    dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
    assert!(bytes.ends_with(&(1..=54).collect::<Vec<_>>()));
    ds.set_planar_ybr_full_frames(&frames, 24, transfer::ENCAPSULATED_UNCOMPRESSED)
        .unwrap();
    for i in 0..2 {
        let start = 1 + i as u8 * 27;
        assert_eq!(
            ds.pixel_data().unwrap().encapsulated_frame(i).unwrap(),
            (start..start + 27).collect::<Vec<_>>()
        );
    }
    let before = ds.clone();
    assert!(ds
        .set_planar_rgb_frames(&frames, 24, transfer::JPEG_2000_LOSSLESS)
        .is_err());
    assert!(ds.set_planar_rgb_frames(&frames, 16, uid).is_err());
    assert!(ds.set_planar_ybr_full_frames(&frames, 17, uid).is_err());
    assert!(ds
        .set_planar_rgb_frames(
            &[RgbImage::new(1, 1, [0; 3]), RgbImage::new(2, 1, [0; 3])],
            8,
            uid
        )
        .is_err());
    assert_eq!(ds, before);
    ds.set_rgb24_frames(&frames, 24, uid).unwrap();
    assert_eq!(ds.get_u16(tag::PLANAR_CONFIGURATION), Some(0));
}

#[cfg(feature = "jpegls")]
#[test]
fn jpeg_ls_native_rgb_planes_round_odd_sizes_up() {
    let mut ds = Dataset::new();
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(12);
    opts.interleave_mode = dicos::JpegLsInterleaveMode::Line;
    let sampling = [(2, 2), (1, 1), (1, 1)];
    // 5x3, 3x2 and 3x2 samples
    let a: Vec<u16> = (0..27).map(|x| x * 100).collect();
    let b: Vec<u16> = a.iter().rev().copied().collect();
    ds.set_jpegls_rgb_planes(&[&a, &b], 5, 3, sampling, &opts)
        .unwrap();
    for (i, samples) in [&a, &b].into_iter().enumerate() {
        let frame = ds.jpegls_frame(i).unwrap();
        assert_eq!(&frame.image().samples, samples);
        assert_eq!(frame.image().planes[2].offset, 21);
        assert_eq!(
            ds.rgb_frame(i).unwrap().data()[14],
            [samples[14], samples[20], samples[26]]
        );
    }
    let before = ds.clone();
    opts.near = 2;
    assert!(ds
        .set_jpegls_rgb_planes(&[&a, &b[..26]], 5, 3, sampling, &opts)
        .is_err());
    assert_eq!(ds, before);
    ds.set_jpegls_rgb_planes(&[&a, &b], 5, 3, sampling, &opts)
        .unwrap();
    let n: usize = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frames()
        .unwrap()
        .iter()
        .map(Vec::len)
        .sum();
    let ratio = ds.lossy_compression_steps().unwrap()[0].ratio.unwrap();
    assert!((ratio - 108.0 / n as f64).abs() < 1e-8);
}

#[cfg(feature = "jpegli")]
#[test]
fn jpeg_lossless_native_planes_preserve_sampling_ids_and_scan_order() {
    use dicos::{JpegLosslessComponent as Plane, JpegLosslessScanSpec as Scan};
    let mut opts = dicos::JpegLosslessEncodeOptions::default();
    opts.precision = 12;
    opts.defer_height = true;
    opts.scans = vec![
        Scan {
            components: vec![1],
            predictor: 1,
            point_transform: 0,
            restart_interval_rows: 1,
        },
        Scan {
            components: vec![0, 2],
            predictor: 4,
            point_transform: 2,
            restart_interval_rows: 0,
        },
    ];
    let planes = [
        Plane {
            id: 7,
            sampling: (2, 2),
            samples: (0..15).map(|x| x * 4).collect(),
        },
        Plane {
            id: 3,
            sampling: (1, 1),
            samples: vec![4095; 6],
        },
        Plane {
            id: 9,
            sampling: (1, 1),
            samples: (0..6).map(|x| x * 8).collect(),
        },
    ];
    let mut frames = [planes.clone(), planes];
    frames[1][0].samples.reverse();
    let mut ds = Dataset::new();
    ds.set_jpeg_lossless_rgb_planes(&frames, 5, 3, &opts)
        .unwrap();
    assert_eq!(ds.rgb_frame(0).unwrap().data()[14], [56, 4095, 40]);
    ds.set_jpeg_lossless_ybr_planes(&frames, 5, 3, &opts)
        .unwrap();
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let mut parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_FULL")
    );
    for (i, planes) in frames.iter().enumerate() {
        let native = parsed.jpeg_lossless_frame(i).unwrap();
        assert_eq!(&native.planes, planes);
        assert_eq!(native.scans, opts.scans);
        assert_eq!(native.precision, 12);
    }
    assert!(parsed.jpeg_lossless_frame(2).is_err());
    parsed.put_u16(tag::BITS_STORED, Vr::US, 11);
    assert!(parsed.jpeg_lossless_frame(0).is_err());
    let prior = ds.clone();
    frames[1][2].samples[0] = 1;
    assert!(ds
        .set_jpeg_lossless_rgb_planes(&frames, 5, 3, &opts)
        .is_err());
    frames[1][2].samples.remove(0);
    assert!(ds
        .set_jpeg_lossless_rgb_planes(&frames, 5, 3, &opts)
        .is_err());
    assert_eq!(ds, prior);
}

#[cfg(feature = "jpegli")]
#[test]
fn jpeg_lossless_color_markers_match_the_input_color_model() {
    use dicos::{JpegLosslessAdobeHeader as Adobe, JpegLosslessColorMarker as Marker};
    let mut opts = dicos::JpegLosslessEncodeOptions::default();
    opts.precision = 8;
    let frames = [RgbImage::new(2, 1, [47, 128, 130])];
    let mut ds = Dataset::new();
    opts.color_marker = Marker::Adobe(Adobe::default());
    ds.set_jpeg_lossless_rgb_frames(&frames, &opts).unwrap();
    assert_eq!(ds.rgb_frame(0).unwrap(), frames[0]);
    let prior = ds.clone();
    assert!(ds.set_jpeg_lossless_ybr_frames(&frames, &opts).is_err());
    assert_eq!(ds, prior);
    for marker in [
        Marker::Jfif(Default::default()),
        Marker::Adobe(Adobe {
            transform: 1,
            ..Default::default()
        }),
    ] {
        opts.color_marker = marker;
        ds.set_jpeg_lossless_ybr_frames(&frames, &opts).unwrap();
        assert_eq!(
            ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_FULL")
        );
        let stream = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert_eq!(
            jpegli::read_header(stream).unwrap().component_ids,
            [1, 2, 3]
        );
        let prior = ds.clone();
        assert!(ds.set_jpeg_lossless_rgb_frames(&frames, &opts).is_err());
        assert_eq!(ds, prior);
    }
}
