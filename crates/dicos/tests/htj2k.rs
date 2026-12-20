#![cfg(feature = "htj2k")]
use dicos::{
    codec_registry::{codec_by_name, codec_for_transfer_syntax, sniff_codec},
    tag,
    transfer::{HTJ2K, HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL},
    Dataset, GrayImage, RgbImage32, Vr,
};

#[test]
fn ht_registry_decodes_packet_profiles_without_part1_registration() {
    assert_eq!(
        codec_for_transfer_syntax(dicos::transfer::JPEG_2000_LOSSLESS).is_some(),
        cfg!(feature = "jpeg2k-decode")
    );

    let codec = codec_for_transfer_syntax(HTJ2K_LOSSLESS).unwrap();
    let samples: Vec<u16> = (0..999).map(|i| ((i * 47) % 4096) as u16).collect();
    let mut ds = Dataset::new();
    ds.set_gray_frames(&[GrayImage::new(37, 27, 0)], 12, HTJ2K_LOSSLESS)
        .unwrap();
    for profile in 0..5 {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.high_throughput = true;
        opts.num_decomp_levels = 2;
        opts.precision = 12;
        match profile {
            0 => opts.preview_layers = vec![8, 4],
            1 => opts.packet_headers = jpeg2k::PacketHeaders::Main,
            2 => opts.packet_headers = jpeg2k::PacketHeaders::TilePart,
            3 => opts.regions_of_interest.push(jpeg2k::RegionOfInterest {
                x: 3..19,
                y: 8..25,
                component: None,
            }),
            _ => opts.ht_block_coding = jpeg2k::HtBlockCoding::Mixed,
        }
        let mut data = Vec::new();
        jpeg2k::encode(&samples, 37, 27, &opts, &mut data).unwrap();
        assert_eq!(codec.decode(&data, 37, 27).unwrap().data(), samples);
        ds.insert(dicos::Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            dicos::Value::PixelData(dicos::PixelData::encapsulated(vec![data], vec![])),
        ));
        assert_eq!(ds.gray_frame(0).unwrap().data(), samples);
        let preview = ds.gray_frame_reduced(0, 1).unwrap();
        assert_eq!((preview.width(), preview.height()), (19, 14));
    }
}

#[test]
fn registry_and_progressive_headers() {
    for (name, uid) in [
        ("htj2k", HTJ2K_LOSSLESS),
        ("htj2k-signed", HTJ2K_LOSSLESS),
        ("htj2k-rpcl", HTJ2K_LOSSLESS_RPCL),
        ("htj2k-rpcl-signed", HTJ2K_LOSSLESS_RPCL),
    ] {
        let codec = codec_by_name(name).unwrap();
        assert_eq!(codec.transfer_syntax_uid(), uid);
        let image =
            GrayImage::from_data(131, 127, (0..131 * 127).map(|i| (i * 127) as u16).collect())
                .unwrap();
        let mut bytes = vec![];
        codec.encode(&image, &mut bytes).unwrap();
        // SIZ starts immediately after SOC. Ssiz is the first component field.
        assert_eq!(bytes[42] & 128 != 0, name.ends_with("-signed"));
        assert_eq!(sniff_codec(&bytes).unwrap().transfer_syntax_uid(), HTJ2K);
        assert_eq!(
            codec_for_transfer_syntax(uid)
                .unwrap()
                .decode(&bytes, 131, 127)
                .unwrap(),
            image
        );
        assert!(codec.decode(&bytes, 127, 131).is_err());
        assert!(codec.decode(&bytes[..bytes.len() - 2], 131, 127).is_err());
        let rpcl = codec_for_transfer_syntax(HTJ2K_LOSSLESS_RPCL).unwrap();
        if uid == HTJ2K_LOSSLESS_RPCL {
            let tlm = bytes.windows(2).position(|m| m == [0xff, 0x55]).unwrap();
            bytes[tlm + 1] = 0x64;
        }
        assert!(rpcl.decode(&bytes, 131, 127).is_err());
    }
}
#[test]
fn signed_gray_and_wide_color() {
    for uid in [HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL, HTJ2K] {
        let mut ds = Dataset::new();
        ds.set_signed_gray_frames(
            &[GrayImage::new(7, 9, -2048), GrayImage::new(7, 9, 2047)],
            12,
            uid,
        )
        .unwrap();
        let mut bytes = vec![];
        assert!(dicos::write_fragmented(&mut bytes, &ds, 32).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, &ds).unwrap();
        let mut parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.gray_frame(0).unwrap(),
            GrayImage::new(7, 9, (-2048i16) as u16)
        );
        assert_eq!(parsed.gray_frame(1).unwrap(), GrayImage::new(7, 9, 2047));
        assert_eq!(
            parsed.gray_frame_reduced(0, 2).unwrap(),
            GrayImage::new(2, 3, (-2048i16) as u16)
        );
        assert!(parsed.gray_frame_reduced(0, 255).is_err());
        parsed.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);
        assert!(parsed.gray_frame(0).is_err());
        let image = RgbImage32::from_data(2, 1, vec![[0, u32::MAX, 123], [1 << 31, 4, 1]]).unwrap();
        ds.set_rgb32_frames(std::slice::from_ref(&image), uid)
            .unwrap();
        assert_eq!(ds.rgb32_frame(0).unwrap(), image);
        ds.set_signed_gray32_frames(&[GrayImage::new(1, 1, i32::MIN)], uid)
            .unwrap();
        assert_eq!(ds.gray32_frame(0).unwrap().data(), &[1 << 31]);
    }
}

#[test]
fn lossy_metadata_and_quality_are_checked() {
    let mut ds = Dataset::new();
    let gray = [GrayImage::new(31, 27, 2017)];
    ds.set_htj2k_lossy_gray_frames(&gray, 12, 90).unwrap();
    assert_eq!(
        ds.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
        Some("ISO_15444_15")
    );
    assert!(ds
        .gray_frame(0)
        .unwrap()
        .data()
        .iter()
        .all(|&v| v.abs_diff(2017) <= 3));
    let before = ds.clone();
    assert!(ds.set_htj2k_lossy_gray_frames(&gray, 12, 0).is_err());
    assert_eq!(ds, before);
    let rgb = [dicos::RgbImage::new(37, 29, [45, 111, 192])];
    ds.set_htj2k_lossy_rgb_frames(&rgb, 8, 90).unwrap();
    assert_eq!(
        ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_ICT")
    );
    assert_eq!(ds.transfer_syntax().uid(), HTJ2K);
    let image = ds.rgb_frame(0).unwrap();
    assert!(
        image
            .data()
            .iter()
            .flatten()
            .zip(rgb[0].data().iter().flatten())
            .all(|(v, expected)| v.abs_diff(*expected) <= 3),
        "{:?}",
        image.data()[0]
    );
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, HTJ2K_LOSSLESS);
    assert!(ds.rgb_frame(0).is_err());
}

#[test]
fn openjpeg_decodes_progressive_frames() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos-htj2k-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let image = GrayImage::from_data(
        133,
        129,
        (0..133 * 129).map(|i| ((i * 997) % 4096) as u16).collect(),
    )
    .unwrap();
    let mut ds = Dataset::new();
    ds.set_gray_frames(std::slice::from_ref(&image), 12, HTJ2K_LOSSLESS_RPCL)
        .unwrap();
    let bytes = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    std::fs::write(dir.join("image.j2k"), bytes).unwrap();
    for reduce in [0, 1, 2, 5] {
        let image = ds.gray_frame_reduced(0, reduce).unwrap();
        let status = std::process::Command::new("opj_decompress")
            .args(["-r", &reduce.to_string()])
            .current_dir(&dir)
            .args(["-i", "image.j2k", "-o", "image.pgx"])
            .status()
            .unwrap();
        assert!(status.success());
        let pgx = std::fs::read(dir.join("image_0.pgx")).unwrap();
        let mut parts = pgx.splitn(2, |&b| b == b'\n');
        assert_eq!(
            parts.next().unwrap(),
            format!("PG ML + 12 {} {}", image.width(), image.height()).as_bytes()
        );
        assert!(parts.next().unwrap().iter().copied().eq(image
            .data()
            .iter()
            .copied()
            .flat_map(u16::to_be_bytes)));
        std::fs::remove_file(dir.join("image_0.pgx")).unwrap();
    }
    std::fs::remove_file(dir.join("image.j2k")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn one_bit_palette_and_raw_dataset() {
    let mut ds = Dataset::new();
    let indices = GrayImage::from_data(3, 1, vec![1, 0, 1]).unwrap();
    let palette = dicos::Palette {
        first: 0,
        bits: 16,
        entries: vec![[0, 10, 20], [30, 40, 50]],
    };
    for uid in [HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL] {
        let rgb = dicos::RgbImage::from_data(3, 1, vec![[1, 0, 1], [0, 1, 1], [0, 0, 0]]).unwrap();
        ds.set_rgb_frames(std::slice::from_ref(&rgb), 1, uid)
            .unwrap();
        assert_eq!(ds.rgb_frame(0).unwrap(), rgb);
        ds.set_palette_frames(std::slice::from_ref(&indices), 1, &palette, uid)
            .unwrap();
        assert_eq!(ds.bits_allocated(), Some(8));
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let got = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        assert_eq!(got.palette_indices(0).unwrap(), indices);
        assert_eq!(
            got.rgb_frame(0).unwrap().data(),
            &[[30, 40, 50], [0, 10, 20], [30, 40, 50]]
        );
    }
    let before = ds.clone();
    assert!(ds
        .set_palette_frames(&[indices], 1, &palette, HTJ2K)
        .is_err());
    assert_eq!(ds, before);
}

#[test]
fn reversible_transform() {
    for bits in 1..=32 {
        let mask = u32::MAX >> (32 - bits);
        let rgb = RgbImage32::from_data(
            37,
            29,
            (0u32..37 * 29)
                .map(|i| {
                    [
                        i.wrapping_mul(0x905f1293) & mask,
                        if i % 2 == 0 { mask } else { 0 },
                        i.wrapping_mul(0x31dc83) & mask,
                    ]
                })
                .collect(),
        )
        .unwrap();
        for uid in [HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL, HTJ2K] {
            let mut ds = Dataset::new();
            ds.set_htj2k_rct_frames(std::slice::from_ref(&rgb), bits, uid)
                .unwrap();
            assert_eq!(
                ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some("YBR_RCT")
            );
            let mut bytes = Vec::new();
            dicos::write(&mut bytes, &ds).unwrap();
            let mut parsed = dicos::parse(bytes.as_slice()).unwrap();
            let result = if bits <= 16 {
                parsed
                    .rgb_frame(0)
                    .unwrap()
                    .data()
                    .iter()
                    .map(|p| p.map(u32::from))
                    .collect::<Vec<_>>()
            } else {
                parsed.rgb32_frame(0).unwrap().data().to_vec()
            };
            assert!(
                rgb.data() == result,
                "{bits} {uid} {:?} {:?}",
                rgb.data()[0],
                result[0]
            );
            parsed.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
            assert!(if bits <= 16 {
                parsed.rgb_frame(0).is_err()
            } else {
                parsed.rgb32_frame(0).is_err()
            });
        }
    }
}

#[test]
fn wide_irreversible() {
    for bits in 1..=32 {
        let mut ds = Dataset::new();
        let mask = u32::MAX >> (32 - bits);
        let tol = (mask / 200).max(2);
        for v in [0, mask / 3, mask] {
            ds.set_htj2k_lossy_gray_frames(&[GrayImage::new(23, 11, v)], bits, 95)
                .unwrap();
            let a = if bits <= 16 {
                ds.gray_frame(0).unwrap().data()[0] as u32
            } else {
                ds.gray32_frame(0).unwrap().data()[0]
            };
            assert!(v.abs_diff(a) <= tol, "gray {bits} {v} {a}");
            let signed = (v as i64 - ((mask as i64 + 1) / 2)) as i32;
            ds.set_signed_htj2k_lossy_gray_frames(&[GrayImage::new(23, 11, signed)], bits, 95)
                .unwrap();
            let a = if bits <= 16 {
                ds.gray_frame(0).unwrap().data()[0] as i16 as i32
            } else {
                ds.gray32_frame(0).unwrap().data()[0] as i32
            };
            assert!(signed.abs_diff(a) <= tol, "signed {bits} {signed} {a}");
            let pixel = [mask - v, v, mask / 2];
            ds.set_htj2k_lossy_rgb_frames(&[RgbImage32::new(23, 11, pixel)], bits, 95)
                .unwrap();
            let a = if bits <= 16 {
                ds.rgb_frame(0).unwrap().data()[0].map(u32::from)
            } else {
                ds.rgb32_frame(0).unwrap().data()[0]
            };
            assert!(
                a.iter().zip(pixel).all(|(x, y)| x.abs_diff(y) <= tol),
                "rgb {bits} {pixel:?} {a:?}"
            );
        }
    }
}

#[test]
fn invalid_transform_inputs_preserve_dataset() {
    let mut ds = Dataset::new();
    let rgb = dicos::RgbImage::new(5, 3, [0, 20, 255]);
    ds.set_htj2k_rct_frames(std::slice::from_ref(&rgb), 8, HTJ2K_LOSSLESS)
        .unwrap();
    let before = ds.clone();
    assert!(ds
        .set_htj2k_rct_frames(std::slice::from_ref(&rgb), 8, dicos::transfer::JPEG_2000)
        .is_err());
    assert!(ds
        .set_htj2k_rct_frames(std::slice::from_ref(&rgb), 7, HTJ2K)
        .is_err());
    assert!(ds.set_htj2k_rct_frames(&[rgb], 17, HTJ2K).is_err());
    assert!(ds
        .set_htj2k_lossy_rgb_frames(&[dicos::img::Image::new(1, 1, [-1i16, 0, 0])], 8, 99)
        .is_err());
    assert!(ds
        .set_signed_htj2k_lossy_gray_frames(&[GrayImage::new(1, 1, -2049i16)], 12, 99)
        .is_err());
    assert!(ds
        .set_signed_htj2k_lossy_gray_frames(&[GrayImage::new(1, 1, -1i64)], 33, 99)
        .is_err());
    assert!(ds
        .set_signed_htj2k_lossy_gray_frames(&[GrayImage::new(1, 1, -1i16)], 8, 101)
        .is_err());
    assert_eq!(before, ds);
}

#[test]
fn openjpeg_decodes_transforms_and_signed_gray() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos-ht-transform-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let decode = |ds: &Dataset, channels: usize, signed: bool| {
        let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        std::fs::write(dir.join("frame.j2k"), data).unwrap();
        let output = std::process::Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "frame.j2k", "-o", "plane.pgx"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        (0..channels)
            .map(|c| {
                let path = dir.join(format!("plane_{c}.pgx"));
                let bytes = std::fs::read(&path).unwrap();
                std::fs::remove_file(path).unwrap();
                let mut parts = bytes.splitn(2, |&x| x == b'\n');
                assert_eq!(
                    parts.next().unwrap(),
                    format!("PG ML {} 12 67 35", if signed { "-" } else { "+" }).as_bytes()
                );
                let raw = parts.next().unwrap();
                assert_eq!(raw.len(), 67 * 35 * 2);
                raw.chunks_exact(2)
                    .map(|v| u16::from_be_bytes([v[0], v[1]]))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let mut ds = Dataset::new();
    let image = dicos::RgbImage::from_data(
        67,
        35,
        (0..67 * 35)
            .map(|i| [(i % 67) * 61, (i / 67) * 119, (i * 11) % 4096])
            .collect(),
    )
    .unwrap();
    for uid in [HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL, HTJ2K] {
        ds.set_htj2k_rct_frames(std::slice::from_ref(&image), 12, uid)
            .unwrap();
        for (c, p) in decode(&ds, 3, false).iter().enumerate() {
            assert!(
                p.iter().copied().eq(image.data().iter().map(|x| x[c])),
                "{uid} channel {c}"
            );
        }
    }
    ds.set_htj2k_lossy_rgb_frames(&[image], 12, 90).unwrap();
    let decoded = ds.rgb_frame(0).unwrap();
    for (c, p) in decode(&ds, 3, false).iter().enumerate() {
        let delta = p
            .iter()
            .zip(decoded.data())
            .map(|(a, b)| a.abs_diff(b[c]))
            .max()
            .unwrap();
        assert!(delta <= 2, "ICT channel {c} delta {delta}");
    }
    let gray = GrayImage::from_data(
        67,
        35,
        (0..67 * 35).map(|i| i % 67 * 61 - 2048i16).collect(),
    )
    .unwrap();
    ds.set_signed_htj2k_lossy_gray_frames(&[gray], 12, 90)
        .unwrap();
    let decoded = ds.gray_frame(0).unwrap();
    let delta = decode(&ds, 1, true)[0]
        .iter()
        .zip(decoded.data())
        .map(|(&a, &b)| (a as i16).abs_diff(b as i16))
        .max()
        .unwrap();
    assert!(delta <= 2, "signed gray delta {delta}");
    std::fs::remove_file(dir.join("frame.j2k")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn wide_ht_frames() {
    use dicos::{Jpeg2kOptions, ProgressionOrder, RgbImage64};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 2;
    opts.preview_layers = vec![17, 4];
    for bits in 33..=38 {
        opts.precision = bits;
        let mid = 1u64 << (bits - 1);
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
            .unwrap();
        let mut images = Vec::new();
        for offset in [0, 1] {
            let img = GrayImage::from_data(
                17,
                13,
                (0..221i64)
                    .map(|i| ((i - 110) * (1 << 24) + offset) as u64)
                    .collect(),
            )
            .unwrap();
            images.push(img);
        }
        opts.signed = true;
        opts.multi_component_transform = false;
        opts.progression = ProgressionOrder::Lrcp;
        ds.set_jpeg2k_gray64_frames(&images, &opts).unwrap();
        assert_eq!(ds.transfer_syntax().uid(), HTJ2K_LOSSLESS);
        assert_eq!(ds.bits_allocated(), Some(40));
        let mut bytes = Vec::new();
        dicos::write_dicos(&mut bytes, &ds).unwrap();
        let mut parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        for (i, img) in images.iter().enumerate() {
            assert_eq!(&parsed.gray64_frame(i).unwrap(), img);
        }
        parsed.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, HTJ2K_LOSSLESS_RPCL);
        assert!(parsed.gray64_frame(0).is_err());
        parsed.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            dicos::transfer::JPEG_2000_LOSSLESS,
        );
        assert!(parsed.gray64_frame(0).is_err());
        opts.signed = false;
        opts.multi_component_transform = true;
        opts.progression = ProgressionOrder::Rpcl;
        let rgb = RgbImage64::from_data(
            17,
            13,
            (0..221)
                .map(|i| [mid + i * 777, mid / 2, mid + i])
                .collect(),
        )
        .unwrap();
        ds.set_jpeg2k_rgb64_frames(std::slice::from_ref(&rgb), &opts)
            .unwrap();
        assert_eq!(ds.transfer_syntax().uid(), HTJ2K_LOSSLESS_RPCL);
        assert_eq!(
            ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_RCT")
        );
        let mut bytes = Vec::new();
        dicos::write_dicos(&mut bytes, &ds).unwrap();
        let mut parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert!(parsed.rgb64_frame(0).unwrap() == rgb);
        let reduced = parsed.rgb64_frame_reduced(0, 2).unwrap();
        assert_eq!((reduced.width(), reduced.height()), (5, 4));
        parsed.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
        assert!(parsed.rgb64_frame(0).is_err());
    }
}

#[test]
fn wide_ht_irreversible() {
    use dicos::{Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep, RgbImage64};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 38;
    opts.multi_component_transform = true;
    opts.num_decomp_levels = 2;
    opts.quantization = Jpeg2kQuantization::ScalarExpounded(vec![Jpeg2kQuantizationStep {
        exponent: 22,
        mantissa: 0,
    }]);
    let mut ds = Dataset::new();
    let image = RgbImage64::from_data(
        17,
        13,
        (0..221)
            .map(|i| [(1 << 36) + i * (1 << 26), 1 << 37, 1 << 35])
            .collect(),
    )
    .unwrap();
    ds.set_jpeg2k_rgb64_frames(std::slice::from_ref(&image), &opts)
        .unwrap();
    assert_eq!(
        ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_ICT")
    );
    assert_eq!(
        ds.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
        Some("ISO_15444_15")
    );
    assert_eq!(ds.transfer_syntax().uid(), HTJ2K);
    let decoded = ds.rgb64_frame(0).unwrap();
    let delta = decoded
        .data()
        .iter()
        .flatten()
        .zip(image.data().iter().flatten())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap();
    assert!(delta < 1 << 21, "{delta}");
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, HTJ2K_LOSSLESS);
    assert!(ds.rgb64_frame(0).is_err());
}

#[test]
fn cross_decode_32_bit_ht() {
    // Exercise both packet and transform implementations at the largest
    // precision supported by the line-based HT encoder and decoder.
    let frame = GrayImage::from_data(
        75,
        47,
        (0u32..75 * 47)
            .map(|i| i.wrapping_mul(0xaaa98143))
            .collect(),
    )
    .unwrap();
    let mut ds = Dataset::new();
    for signed in [false, true] {
        if signed {
            let input =
                GrayImage::from_data(75, 47, frame.data().iter().map(|&v| v as i32).collect())
                    .unwrap();
            ds.set_signed_gray32_frames(&[input], HTJ2K_LOSSLESS_RPCL)
                .unwrap();
        } else {
            ds.set_gray32_frames(std::slice::from_ref(&frame), HTJ2K_LOSSLESS_RPCL)
                .unwrap();
        }
        let mut decode = jpeg2k::DecodeOptions::default();
        decode.high_throughput = true;
        decode.require_rpcl = true;
        let bytes = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let decoded = jpeg2k::decode_planar64(bytes, decode).unwrap();
        assert!(ds.gray32_frame(0).unwrap() == frame);
        assert_eq!(decoded.components[0].signed, signed);
        assert!(decoded.components[0]
            .samples
            .iter()
            .map(|&v| v as u32)
            .eq(frame.data().iter().copied()));
        let mut opts = dicos::Jpeg2kOptions::default();
        opts.signed = signed;
        opts.precision = 32;
        opts.high_throughput = true;
        opts.progression = dicos::ProgressionOrder::Rpcl;
        ds.set_jpeg2k_gray32_frames(std::slice::from_ref(&frame), &opts)
            .unwrap();
        assert!(ds.gray32_frame(0).unwrap() == frame);
    }
}

#[test]
fn unsigned_32_color_keeps_high_bit() {
    let frame = RgbImage32::from_data(
        65,
        31,
        (0u32..65 * 31)
            .map(|i| [i.wrapping_mul(0xfaa01113), u32::MAX - i, i * 731])
            .collect(),
    )
    .unwrap();
    let mut ds = Dataset::new();
    let input = std::slice::from_ref(&frame);
    for transform in [false, true] {
        if transform {
            ds.set_htj2k_rct_frames(input, 32, HTJ2K_LOSSLESS).unwrap();
        } else {
            ds.set_rgb32_frames(input, HTJ2K_LOSSLESS).unwrap();
        }
        assert!(ds.rgb32_frame(0).unwrap() == frame);
        let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let mut options = jpeg2k::DecodeOptions::default();
        options.high_throughput = true;
        let planes = jpeg2k::decode_planar64(data, options).unwrap();
        assert_eq!(planes.components.len(), 3);
        for (c, p) in planes.components.iter().enumerate() {
            assert!(!p.signed);
            assert!(
                p.samples
                    .iter()
                    .copied()
                    .eq(frame.data().iter().map(|p| u64::from(p[c]))),
                "{transform} {c}"
            );
        }
    }
}

#[test]
fn ht_preview_layers() {
    use dicos::{Jpeg2kOptions, ProgressionOrder, RgbImage};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 2;
    opts.precision = 12;
    opts.progression = ProgressionOrder::Rpcl;
    opts.preview_layers = vec![11, 7, 2];
    let gray = GrayImage::from_data(23, 17, (0..391).map(|i| (i * 47) % 4096).collect()).unwrap();
    let mut ds = Dataset::new();
    ds.set_jpeg2k_frames(std::slice::from_ref(&gray), &opts)
        .unwrap();
    assert_eq!(ds.gray_frame(0).unwrap(), gray);
    assert_eq!(ds.gray_frame_reduced(0, 1).unwrap().width(), 12);
    let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    let codec = codec_for_transfer_syntax(HTJ2K_LOSSLESS_RPCL).unwrap();
    assert_eq!(codec.decode(data, 23, 17).unwrap(), gray);
    ds.put_u16(tag::BITS_STORED, Vr::US, 11);
    assert!(ds.gray_frame(0).is_err());
    let rgb = RgbImage::from_data(
        23,
        17,
        gray.data().iter().map(|&v| [v, 4095 - v, 99]).collect(),
    )
    .unwrap();
    opts.multi_component_transform = true;
    ds.set_jpeg2k_rgb_frames_with_options(std::slice::from_ref(&rgb), &opts)
        .unwrap();
    assert_eq!(ds.rgb_frame(0).unwrap(), rgb);
}

#[test]
fn ht_packet_options() {
    use dicos::{
        Jpeg2kOptions, Jpeg2kPacketHeaders, Jpeg2kQuantization, Jpeg2kQuantizationStep,
        Jpeg2kRegionOfInterest,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 12;
    opts.num_decomp_levels = 2;
    let img = GrayImage::from_data(37, 27, (0..999).map(|i| (i * 47) % 4096).collect()).unwrap();
    let mut ds = Dataset::new();
    let frames = std::slice::from_ref(&img);
    for headers in [Jpeg2kPacketHeaders::Main, Jpeg2kPacketHeaders::TilePart] {
        opts.packet_headers = headers;
        ds.set_jpeg2k_frames(frames, &opts).unwrap();
        assert_eq!(ds.gray_frame(0).unwrap(), img);
    }
    opts.packet_headers = Jpeg2kPacketHeaders::Inline;
    opts.regions_of_interest.push(Jpeg2kRegionOfInterest {
        x: 3..19,
        y: 8..25,
        component: None,
    });
    ds.set_jpeg2k_frames(frames, &opts).unwrap();
    assert_eq!(ds.gray_frame(0).unwrap(), img);
    opts.regions_of_interest.clear();
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 14,
        mantissa: 0,
    });
    ds.set_jpeg2k_frames(frames, &opts).unwrap();
    assert_eq!(ds.transfer_syntax().uid(), HTJ2K);
    let out = ds.gray_frame(0).unwrap();
    let delta = img
        .data()
        .iter()
        .zip(out.data())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(delta < 8, "{delta}");
}

#[test]
fn mixed_ht_registry_and_dataset() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.ht_block_coding = dicos::HtBlockCoding::Mixed;
    opts.num_decomp_levels = 2;
    opts.precision = 12;
    let gray = GrayImage::from_data(
        71,
        37,
        (0..2627).map(|i| ((i * 757) % 4096) as u16).collect(),
    )
    .unwrap();
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
        .unwrap();
    ds.set_jpeg2k_frames(std::slice::from_ref(&gray), &opts)
        .unwrap();
    assert_eq!(ds.transfer_syntax().uid(), HTJ2K_LOSSLESS);
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.gray_frame(0).unwrap(), gray);
    let data = parsed.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert_eq!(
        sniff_codec(data).unwrap().decode(data, 71, 37).unwrap(),
        gray
    );
    assert_eq!(parsed.gray_frame_reduced(0, 1).unwrap().width(), 36);
}

#[test]
fn jph_file_is_not_a_dicom_frame() {
    use dicos::{Element, PixelData, Value};
    let mut o = dicos::Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 0;
    o.precision = 36;
    let img = GrayImage::from_data(2, 1, vec![1u64, 1 << 35]).unwrap();
    let mut ds = Dataset::new();
    ds.set_jpeg2k_gray64_frames(std::slice::from_ref(&img), &o)
        .unwrap();
    let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert!(frame.starts_with(&[0xff, 0x4f]));
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.high_throughput = true;
    let native = jpeg2k::decode_planar64(frame, opts).unwrap();
    let mut jph = vec![];
    jpeg2k::encode_jp2_planar64(&native, jpeg2k::Jp2ColorSpace::Gray, &o, &mut jph).unwrap();
    assert_eq!(jpeg2k::decode_planar64(&jph, opts).unwrap(), native);
    // The grayscale registry carries 16-bit words and must not truncate.
    assert!(sniff_codec(&jph).unwrap().decode(&jph, 2, 1).is_err());
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(vec![jph], vec![])),
    ));
    assert!(ds.gray64_frame(0).is_err());
}

#[cfg(not(feature = "jpeg2k"))]
#[test]
fn wide_ht_writer_respects_independent_part1_reader() {
    use dicos::{transfer::JPEG_2000_LOSSLESS, Element, PixelData, Value};
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.precision = 36;
    opts.num_decomp_levels = 0;
    opts.high_throughput = true;
    let frames = [GrayImage::new(2, 1, 1u64 << 35)];
    let mut ds = Dataset::new();
    ds.set_jpeg2k_gray64_frames(&frames, &opts).unwrap();

    opts.high_throughput = false;
    assert!(matches!(
        ds.set_jpeg2k_gray64_frames(&frames, &opts),
        Err(dicos::DicosError::UnsupportedTransferSyntax(uid)) if uid == JPEG_2000_LOSSLESS
    ));
    assert_eq!(ds.transfer_syntax().uid(), HTJ2K_LOSSLESS);
    assert_eq!(ds.gray64_frame(0).unwrap(), frames[0]);

    let mut part1 = Vec::new();
    jpeg2k::encode_gray64(frames[0].data(), 2, 1, &opts, &mut part1).unwrap();
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, JPEG_2000_LOSSLESS);
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(vec![part1], vec![])),
    ));
    #[cfg(feature = "jpeg2k-decode")]
    assert_eq!(ds.gray64_frame(0).unwrap(), frames[0]);
    #[cfg(not(feature = "jpeg2k-decode"))]
    assert!(ds.gray64_frame(0).is_err());
}

#[test]
fn wide_ht_independent_ybr() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.multi_component_transform = false;
    let frames = [dicos::YbrImage::from_data(
        2,
        1,
        vec![[1u64 << 37, 17, 42], [1, 1 << 36, (1 << 38) - 1]],
    )
    .unwrap()];
    let mut ds = Dataset::new();
    ds.set_jpeg2k_ybr64_frames(&frames, &opts).unwrap();
    assert_eq!(
        ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("YBR_FULL")
    );
    assert_eq!(ds.ybr64_frame(0).unwrap(), frames[0]);
    // With no decomposition the level-shifted zero exceeds 37 magnitude planes.
    let zeros = [dicos::YbrImage::new(2, 1, [0u64; 3])];
    assert!(ds.set_jpeg2k_ybr64_frames(&zeros, &opts).is_err());
    assert_eq!(ds.ybr64_frame(0).unwrap(), frames[0]);
    opts.multi_component_transform = true;
    assert!(ds.set_jpeg2k_ybr64_frames(&frames, &opts).is_err());
    assert_eq!(ds.ybr64_frame(0).unwrap(), frames[0]);
}

#[test]
fn tiled_rpcl_with_inline_and_packed_headers() {
    use dicos::{Jpeg2kOptions, Jpeg2kPacketHeaders as Headers, ProgressionOrder};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 12;
    opts.num_decomp_levels = 2;
    opts.progression = ProgressionOrder::Rpcl;
    opts.tile_width = 33;
    opts.tile_height = 25;
    opts.image_origin = (3, 5);
    let frames = [GrayImage::from_data(
        71,
        59,
        (0..71 * 59).map(|i| ((i * 73) % 4096) as u16).collect(),
    )
    .unwrap()];
    for mode in [Headers::Inline, Headers::Main, Headers::TilePart] {
        opts.packet_headers = mode;
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
            .unwrap();
        ds.set_jpeg2k_frames(&frames, &opts).unwrap();
        assert_eq!(ds.transfer_syntax().uid(), HTJ2K_LOSSLESS_RPCL);
        let mut bytes = vec![];
        dicos::write_dicos(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(parsed.gray_frame(0).unwrap(), frames[0]);
        let reduced = parsed.gray_frame_reduced(0, 2).unwrap();
        assert_eq!((reduced.width(), reduced.height()), (18, 14));
        let data = parsed.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let tlm = data.windows(2).position(|v| v == [0xff, 0x55]).unwrap();
        let entries = if mode == Headers::Inline { 27 } else { 9 };
        assert_eq!(
            u16::from_be_bytes([data[tlm + 2], data[tlm + 3]]),
            4 + 5 * entries
        );
    }
}

#[test]
fn sniff_standalone_ht_beyond_dicom_dimensions() {
    use dicos::codec_registry::{decode_frame, decode_frame_sniffed};
    let width = 65536;
    let samples: Vec<_> = (0..width).map(|i| (i % 251) as u16).collect();
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.tile_width = 1024;
    let mut raw = Vec::new();
    jpeg2k::encode(&samples, width, 1, &opts, &mut raw).unwrap();
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = true;
    let image = jpeg2k::decode_planar(&raw, decode).unwrap();
    assert_eq!(image.components[0].samples, samples);
    let mut jph = Vec::new();
    jpeg2k::encode_jp2_planar(&image, jpeg2k::Jp2ColorSpace::Gray, &opts, &mut jph).unwrap();
    for data in [&raw, &jph] {
        assert_eq!(decode_frame_sniffed(data, width, 1).unwrap(), samples);
        assert_eq!(decode_frame_sniffed(data, 0, 0).unwrap(), samples);
        assert_eq!(decode_frame_sniffed(data, 0, 1).unwrap(), samples);
        assert!(decode_frame_sniffed(data, 0, 2).is_err());
        assert!(decode_frame_sniffed(data, u32::MAX, u32::MAX).is_err());
        assert!(decode_frame_sniffed(data, 1, width).is_err());
        assert!(decode_frame(data, width, 1, HTJ2K).is_err());
    }
}

#[test]
fn sniff_ht_raw_item_padding() {
    use dicos::codec_registry::decode_frame_sniffed;
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    let mut raw = Vec::new();
    jpeg2k::encode(&[7, 11], 2, 1, &opts, &mut raw).unwrap();
    if raw.len() % 2 == 0 {
        // Odd-sized COM before the first tile ensures a pad is required.
        let sot = raw.windows(2).position(|v| v == [0xff, 0x90]).unwrap();
        raw.splice(sot..sot, [0xff, 0x64, 0, 5, 0, 1, b'x']);
    }
    for pad in [0, 0xff] {
        let mut item = raw.clone();
        item.push(pad);
        assert_eq!(decode_frame_sniffed(&item, 2, 1).unwrap(), [7, 11]);
        item.push(pad);
        assert!(decode_frame_sniffed(&item, 2, 1).is_err());
    }
}

#[test]
fn sniff_jph_grayscale_keeps_tagged_decoding_raw() {
    use dicos::codec_registry::{decode_frame, decode_frame_sniffed};
    let mut options = jpeg2k::Jpeg2kOptions::default();
    options.high_throughput = true;
    options.num_decomp_levels = 0;
    options.precision = 12;
    let samples = vec![0, 1, 255, 4095, 4094, 3];
    let native = jpeg2k::PlanarImage {
        width: 3,
        height: 2,
        origin: (0, 0),
        components: vec![jpeg2k::ComponentPlane {
            width: 3,
            height: 2,
            sampling: (1, 1),
            precision: 12,
            signed: false,
            samples: samples.clone(),
        }],
    };
    let mut file = Vec::new();
    jpeg2k::encode_jp2_planar(&native, jpeg2k::Jp2ColorSpace::Gray, &options, &mut file).unwrap();
    let mut extended = file.clone();
    extended[12..16].copy_from_slice(&1u32.to_be_bytes());
    extended.splice(20..20, 28u64.to_be_bytes());
    for data in [&file, &extended] {
        let sniffed = sniff_codec(data).unwrap();
        assert_eq!(sniffed.transfer_syntax_uid(), HTJ2K);
        assert_eq!(decode_frame_sniffed(data, 3, 2).unwrap(), samples);
        assert!(sniffed.decode(data, 2, 3).is_err());
        assert!(sniffed.decode(&data[..data.len() - 1], 3, 2).is_err());
        for uid in [HTJ2K, HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL] {
            assert!(decode_frame(data, 3, 2, uid).is_err());
        }
    }
    // A brand in the compatibility list alone cannot select the HT decoder.
    file[20..24].copy_from_slice(b"jp2 ");
    assert_ne!(
        sniff_codec(&file).map(|c| c.transfer_syntax_uid()),
        Some(HTJ2K)
    );
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn sniff_iso_jph() {
    use dicos::codec_registry::decode_frame_sniffed;
    use std::{env, fs, path::PathBuf};
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let rgb = fs::read(root.join("testfiles_jph/file1_b12.jph")).unwrap();
    assert!(decode_frame_sniffed(&rgb, 768, 512).is_err());
    for id in [4, 9] {
        let file = fs::read(root.join(format!("testfiles_jph/file{id}_b12.jph"))).unwrap();
        let jp2 = fs::read(root.join(format!("testfiles_jp2/file{id}.jp2"))).unwrap();
        let (expected, w, h) = jpeg2k::decode(&jp2, 0, 0).unwrap();
        assert!(decode_frame_sniffed(&file, w, h).unwrap() == expected);
    }
}

#[test]
fn tile_order_override_disables_rpcl_syntax() {
    use dicos::{Jpeg2kOptions, ProgressionChange, ProgressionOrder};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.progression = ProgressionOrder::Rpcl;
    opts.tile_width = 16;
    opts.tile_height = 16;
    opts.tlm = true;
    opts.preview_layers = vec![2];
    opts.tile_progression_changes.insert(
        1,
        vec![ProgressionChange {
            resolutions: 0..2,
            components: 0..1,
            layer_end: 2,
            order: ProgressionOrder::Lrcp,
        }],
    );
    let frame = GrayImage::from_data(32, 16, (0..512).map(|i| i * 17 % 256).collect()).unwrap();
    let mut ds = Dataset::new();
    ds.set_jpeg2k_frames(std::slice::from_ref(&frame), &opts)
        .unwrap();
    assert_eq!(ds.transfer_syntax().uid(), HTJ2K_LOSSLESS);
    assert_eq!(ds.gray_frame(0).unwrap(), frame);
    let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert!(codec_for_transfer_syntax(HTJ2K_LOSSLESS_RPCL)
        .unwrap()
        .decode(data, 32, 16)
        .is_err());
}

#[test]
fn position_split_follows_each_tiles_progression() {
    use dicos::{Jpeg2kOptions, Jpeg2kTileParts, ProgressionChange, ProgressionOrder};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.tile_width = 16;
    opts.tile_height = 16;
    opts.progression = ProgressionOrder::Pcrl;
    opts.preview_layers = vec![2];
    opts.tile_parts = Jpeg2kTileParts::Position;
    opts.plm = true;
    opts.tile_progression_changes.insert(
        1,
        vec![ProgressionChange {
            resolutions: 0..2,
            components: 0..1,
            layer_end: 2,
            order: ProgressionOrder::Lrcp,
        }],
    );
    let frame = GrayImage::from_data(32, 16, (0..512).map(|i| i * 31 % 256).collect()).unwrap();
    let mut ds = Dataset::new();
    ds.set_jpeg2k_frames(std::slice::from_ref(&frame), &opts)
        .unwrap();
    assert_eq!(ds.gray_frame(0).unwrap(), frame);
    let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = true;
    let parts = jpeg2k::tile_part_index(data, decode).unwrap();
    // The same position groups both layers and resolutions only in PCRL.
    let order: Vec<_> = parts.iter().map(|p| (p.tile, p.part)).collect();
    assert_eq!(order, [(0, 0), (1, 0), (1, 1), (1, 2), (1, 3)]);
}
