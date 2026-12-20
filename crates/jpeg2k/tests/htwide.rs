#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]
use jpeg2k::{
    decode_planar64, encode_gray64, DecodeOptions, HtBlockCoding, Jpeg2kOptions, ProgressionOrder,
};

fn options() -> DecodeOptions {
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    opts
}

#[test]
fn wide_signed_and_unsigned() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    for precision in 32..=38 {
        o.precision = precision;
        for signed in [true, false] {
            o.signed = signed;
            for levels in [0, 3] {
                o.num_decomp_levels = levels;
                let half = 1i64 << (precision - 1);
                let offset = if signed { 0 } else { half };
                let pixels: Vec<_> = (0..67 * 37)
                    .map(|i| (offset + ((i * 7931648291) % (half / 2)) - half / 4) as u64)
                    .collect();
                let mut data = Vec::new();
                encode_gray64(&pixels, 67, 37, &o, &mut data).unwrap();
                assert!(decode_planar64(&data, DecodeOptions::default()).is_err());
                let result = decode_planar64(&data, options()).unwrap();
                let plane = &result.components[0];
                assert_eq!((plane.precision, plane.signed), (precision, signed));
                for (i, (&x, &y)) in plane.samples.iter().zip(&pixels).enumerate() {
                    assert_eq!(x, y, "{precision} {signed} {levels} {i}");
                }
            }
        }
    }
}

#[test]
fn openjpeg_reads_cleanup() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    compare_openjpeg(133, 71, false, None);
    use jpeg2k::PacketHeaders;
    for headers in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        compare_openjpeg(133, 71, false, Some(headers));
    }
    // OpenJPEG 2.5.4 can read the first cleanup of a single-block
    // multilayer stream. It rejects later HT sets.
    compare_openjpeg(31, 23, true, None);
}

fn compare_openjpeg(w: u32, h: u32, preview: bool, tiled: Option<jpeg2k::PacketHeaders>) {
    let dir = std::env::temp_dir().join(format!("rust-ht-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.precision = 12;
    if let Some(headers) = tiled {
        o.tile_width = 53;
        o.tile_height = 28;
        o.num_decomp_levels = 3;
        o.packet_headers = headers;
    }
    if preview {
        o.num_decomp_levels = 0;
        o.preview_layers = vec![6, 2];
    } else {
        o.progression = ProgressionOrder::Rpcl;
    }
    let samples: Vec<_> = (0..w * h).map(|i| u64::from((i * 997) % 4096)).collect();
    let mut data = Vec::new();
    encode_gray64(&samples, w, h, &o, &mut data).unwrap();
    std::fs::write(dir.join("test.j2k"), &data).unwrap();
    for reduce in [0, 1, 3].into_iter().filter(|&r| r <= o.num_decomp_levels) {
        let mut opts = options();
        opts.reduce = reduce;
        opts.require_rpcl = !preview;
        opts.max_layers = std::num::NonZeroU16::new(u16::from(preview));
        let plane = decode_planar64(&data, opts).unwrap().components.remove(0);
        let out = std::process::Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-l", if preview { "1" } else { "0" }])
            .args(["-i", "test.j2k", "-o", "ref.pgx", "-r", &reduce.to_string()])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("invalid tile number"),
            "{out:?}"
        );
        let pgx = std::fs::read(dir.join("ref_0.pgx")).unwrap();
        let mut lines = pgx.splitn(2, |&b| b == b'\n');
        assert_eq!(
            lines.next().unwrap(),
            format!("PG ML + 12 {} {}", plane.width, plane.height).as_bytes()
        );
        assert!(lines
            .next()
            .unwrap()
            .iter()
            .copied()
            .eq(plane.samples.iter().flat_map(|&v| (v as u16).to_be_bytes())));
        std::fs::remove_file(dir.join("ref_0.pgx")).unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ht_boundaries_and_signaling() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.precision = 38;
    o.num_decomp_levels = 0;
    let mut data = vec![];
    // The negative endpoint alone needs 38 magnitude planes. The largest
    // representable positive and negative magnitudes fit into 37.
    assert!(encode_gray64(&[0], 1, 1, &o, &mut data).is_err());
    assert!(data.is_empty());
    let pixels = [1, (1 << 38) - 1, 1 << 37];
    encode_gray64(&pixels, 3, 1, &o, &mut data).unwrap();
    assert_eq!(
        decode_planar64(&data, options()).unwrap().components[0].samples,
        pixels
    );
    for end in 0..data.len() {
        assert!(decode_planar64(&data[..end], options()).is_err(), "{end}");
    }
    let cap = data.windows(2).position(|v| v == [255, 80]).unwrap();
    let cod = data.windows(2).position(|v| v == [255, 82]).unwrap();
    for (index, mask) in [(6, 0x40), (cap + 5, 2), (cod + 12, 0x40), (cod + 12, 1)] {
        let mut bad = data.clone();
        bad[index] ^= mask;
        assert!(decode_planar64(&bad, options()).is_err(), "{index}");
    }
    let mut empty = Vec::new();
    o.preview_layers = vec![1, 1];
    assert!(encode_gray64(&pixels, 3, 1, &o, &mut empty).is_err());
    assert!(empty.is_empty());
}

#[test]
fn ht_tiles_and_precincts() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.precision = 35;
    o.num_decomp_levels = 3;
    o.preview_layers = vec![34, 17, 5, 1];
    o.tile_width = 51;
    o.tile_height = 37;
    o.image_origin = (9, 7);
    o.precinct_exponents = vec![(4, 4); 4];
    let pixels: Vec<_> = (0..165 * 79)
        .map(|i| ((1 << 34) + i * 439727) % (1 << 35))
        .collect();
    for order in [
        ProgressionOrder::Lrcp,
        ProgressionOrder::Rpcl,
        ProgressionOrder::Cprl,
    ] {
        o.progression = order;
        let mut data = Vec::new();
        encode_gray64(&pixels, 165, 79, &o, &mut data).unwrap();
        let plane = decode_planar64(&data, options())
            .unwrap()
            .components
            .remove(0);
        assert!(plane.samples == pixels);
    }
}

#[test]
fn ht_layer_prefixes() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.precision = 12;
    o.signed = true;
    o.num_decomp_levels = 0;
    o.preview_layers = vec![12, 9, 5, 1];
    let samples = [-2048i64, -1897, -2, 0, 1, 754, 2047].map(|x| x as u64);
    let mut data = Vec::new();
    encode_gray64(&samples, 7, 1, &o, &mut data).unwrap();
    let cap = data.windows(2).position(|v| v == [255, 80]).unwrap();
    assert_ne!(data[cap + 8] & 0x20, 0);
    for (layer, skip) in [12, 9, 5, 1, 0].into_iter().enumerate() {
        let mut opts = options();
        opts.max_layers = std::num::NonZeroU16::new(layer as u16 + 1);
        let image = decode_planar64(&data, opts).unwrap();
        let expected = samples.map(|x| {
            let x = x as i64;
            let value = x.abs() >> skip;
            let mid = if value == 0 { 0 } else { (1 << skip) / 2 };
            (x.signum() * ((value << skip) + mid)).clamp(-2048, 2047) as u64
        });
        assert_eq!(image.components[0].samples, expected, "layer {layer}");
    }
}

#[test]
fn ht_maxshift() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 0;
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..2,
        y: 0..1,
        component: None,
    });
    for precision in [8, 16, 24, 27] {
        o.precision = precision;
        o.preview_layers = vec![precision + 1];
        let mid = 1 << (precision - 1);
        let samples = [0, 2 * mid - 1, 1, 2 * mid - 2];
        let mut data = Vec::new();
        encode_gray64(&samples, 4, 1, &o, &mut data).unwrap();
        let cap = data.windows(2).position(|v| v == [255, 80]).unwrap();
        assert_ne!(data[cap + 8] & 0x10, 0);
        let mut preview = options();
        preview.max_layers = std::num::NonZeroU16::new(1);
        assert_eq!(
            decode_planar64(&data, preview).unwrap().components[0].samples,
            [0, 2 * mid - 1, mid, mid]
        );
        assert_eq!(
            decode_planar64(&data, options()).unwrap().components[0].samples,
            samples
        );
    }
    o.precision = 30;
    let mut data = Vec::new();
    encode_gray64(&[0, 1], 2, 1, &o, &mut data).unwrap();
    assert_eq!(
        decode_planar64(&data, options()).unwrap().components[0].samples,
        [0, 1]
    );
    data.clear();
    // The HT precision bound applies to HT blocks only.
    o.ht_block_coding = HtBlockCoding::Mixed;
    o.preview_layers = vec![31];
    encode_gray64(&[0, 1], 2, 1, &o, &mut data).unwrap();
    assert_eq!(
        decode_planar64(&data, options()).unwrap().components[0].samples,
        [0, 1]
    );
}

#[test]
fn rpcl_requires_correct_tile_lengths() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 2;
    o.progression = ProgressionOrder::Rpcl;
    let mut data = Vec::new();
    encode_gray64(&[75; 35], 7, 5, &o, &mut data).unwrap();
    let mut strict = options();
    strict.require_rpcl = true;
    decode_planar64(&data, strict).unwrap();
    let tlm = data.windows(2).position(|v| v == [255, 85]).unwrap();
    assert_eq!(&data[tlm + 2..tlm + 6], &[0, 19, 0, 0x50]);
    // A POC that switches to LRCP must not pass the RPCL profile even
    // when a single layer and component make packet order indistinguishable.
    let mut changed = data.clone();
    changed.splice(tlm..tlm, [0xff, 0x5f, 0, 9, 0, 0, 0, 1, 3, 1, 0]);
    decode_planar64(&changed, options()).unwrap();
    assert!(decode_planar64(&changed, strict).is_err());
    for offset in [4, 5, 6, 10, 11, 15, 16, 20] {
        let mut bad = data.clone();
        bad[tlm + offset] ^= 1;
        assert!(decode_planar64(&bad, strict).is_err(), "offset {offset}");
        decode_planar64(&bad, options()).unwrap();
    }
}

#[test]
fn mixed_blocks_and_quality_layers() {
    let mut o = Jpeg2kOptions::default();
    o.precision = 31;
    o.num_decomp_levels = 0;
    o.ht_block_coding = HtBlockCoding::Mixed;
    assert!(o.validate().is_err());
    o.high_throughput = true;
    o.code_block_style.bypass = true;
    assert!(o.validate().is_err());
    o.code_block_style.bypass = false;
    o.code_block_style.terminate_each_pass = true;
    assert!(o.validate().is_err());
    o.code_block_style.terminate_each_pass = false;
    let mut seed = 12345u32;
    let pixels: Vec<_> = (0..128 * 64)
        .map(|i| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            if i % 128 < 64 {
                33
            } else {
                u64::from(seed >> 1)
            }
        })
        .collect();
    for preview in [vec![], vec![24, 11, 2]] {
        o.preview_layers = preview;
        for flags in [false, true] {
            o.code_block_style.reset = flags;
            o.code_block_style.segmentation_symbols = flags;
            o.code_block_style.vertical_causal = flags;
            o.code_block_style.predictable_termination = flags;
            let mut data = Vec::new();
            encode_gray64(&pixels, 128, 64, &o, &mut data).unwrap();
            if !flags && o.preview_layers.is_empty() {
                // Same two blocks, same quantization and no extra layers.
                // A smaller stream than either uniform choice proves that
                // the writer actually used both coders in this precinct.
                for ht in [false, true] {
                    let mut uniform = o.clone();
                    uniform.ht_block_coding = HtBlockCoding::HtOnly;
                    uniform.high_throughput = ht;
                    let mut other = Vec::new();
                    encode_gray64(&pixels, 128, 64, &uniform, &mut other).unwrap();
                    assert!(
                        data.len() < other.len(),
                        "ht={ht}: {} vs {}",
                        data.len(),
                        other.len()
                    );
                }
            }
            let cap = data.windows(2).position(|v| v == [255, 80]).unwrap();
            let cod = data.windows(2).position(|v| v == [255, 82]).unwrap();
            assert_eq!(data[cap + 8] & 0xc0, 0xc0);
            assert_eq!(data[cod + 12] & 0xc0, 0xc0);
            assert!(decode_planar64(&data, options()).unwrap().components[0].samples == pixels);
            for i in 1..=o.preview_layers.len() {
                let mut opts = options();
                opts.max_layers = std::num::NonZeroU16::new(i as u16);
                let result = decode_planar64(&data, opts).unwrap();
                let bound = 1 << o.preview_layers[i - 1];
                assert!(result.components[0]
                    .samples
                    .iter()
                    .zip(&pixels)
                    .all(|(x, &y)| x.abs_diff(y) <= bound));
            }
            for (offset, mask) in [
                (cap + 8, 0x40),
                (cap + 8, 0x80),
                (cod + 12, 1),
                (cod + 12, 4),
            ] {
                let mut bad = data.clone();
                bad[offset] ^= mask;
                assert!(decode_planar64(&bad, options()).is_err());
            }
        }
    }
}

#[test]
fn htdeclared_component_override() {
    // Assemble three independent component packets with no MCT. The
    // main COD selects Part 1, while COC switches just green to HT.
    let mut o = Jpeg2kOptions::default();
    o.precision = 8;
    o.num_decomp_levels = 0;
    o.multi_component_transform = false;
    let pixels: Vec<_> = (0..19 * 13).map(|i| [i, 255 - i, i ^ 99]).collect();
    let mut data = Vec::new();
    jpeg2k::encode_rgb(&pixels, 19, 13, &o, &mut data).unwrap();
    let marker = |data: &[u8], code| data.windows(2).position(|v| v == [255, code]).unwrap();
    data.truncate(marker(&data, 0x90));
    data[6] |= 0x40;
    let cod = marker(&data, 0x52);
    data.splice(cod..cod, [255, 80, 0, 8, 0, 2, 0, 0, 0x80, 1]);
    let coc = data.len();
    data.extend_from_slice(&[255, 83, 0, 9, 1, 0, 0, 4, 4, 0x40, 1]);
    let sot = data.len();
    data.extend_from_slice(&[255, 144, 0, 10, 0, 0, 0, 0, 0, 0, 0, 1, 255, 147]);
    for c in 0..3 {
        o.high_throughput = c == 1;
        let mut gray = Vec::new();
        let plane: Vec<_> = pixels.iter().map(|p| p[c]).collect();
        jpeg2k::encode(&plane, 19, 13, &o, &mut gray).unwrap();
        data.extend_from_slice(&gray[marker(&gray, 0x93) + 2..gray.len() - 2]);
    }
    let size = (data.len() - sot) as u32;
    data[sot + 6..sot + 10].copy_from_slice(&size.to_be_bytes());
    data.extend_from_slice(&[255, 217]);
    assert_eq!(
        jpeg2k::decode_rgb(&data, 19, 13, options()).unwrap(),
        pixels
    );
    assert!(jpeg2k::decode_rgb(&data, 19, 13, DecodeOptions::default()).is_err());
    data[coc + 9] = 0xc0;
    assert!(jpeg2k::decode_rgb(&data, 19, 13, options()).is_err());
}

#[test]
fn htdeclared_encode_rgb() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.precision = 8;
    o.num_decomp_levels = 2;
    o.code_block_style.terminate_each_pass = true;
    o.code_block_style.segmentation_symbols = true;
    o.ht_block_coding = HtBlockCoding::Part1Components(vec![0, 2]);
    let pixels: Vec<_> = (0..19 * 13).map(|i| [i, 255 - i, i ^ 99]).collect();
    let mut data = Vec::new();
    jpeg2k::encode_rgb(&pixels, 19, 13, &o, &mut data).unwrap();
    assert_eq!(
        jpeg2k::decode_rgb(&data, 19, 13, options()).unwrap(),
        pixels
    );
    assert_eq!(data.windows(2).filter(|v| *v == [255, 83]).count(), 2);
    if std::env::var_os("DICOS_INTEROP").is_some() {
        let dir = std::env::temp_dir().join(format!("htdeclared-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("rgb.j2k"), &data).unwrap();
        let out = std::process::Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "rgb.j2k", "-o", "rgb.ppm"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let ppm = std::fs::read(dir.join("rgb.ppm")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let expected: Vec<_> = pixels.iter().flatten().map(|&v| v as u8).collect();
        assert!(ppm.ends_with(&expected));
    }
    data.clear();
    o.ht_block_coding = HtBlockCoding::Part1Components(vec![3]);
    assert!(jpeg2k::encode_rgb(&pixels, 19, 13, &o, &mut data).is_err());
    assert!(data.is_empty());
}

#[test]
fn component_offsets_mark_heterogeneous_tiles() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.high_throughput = true;
    opts.tile_width = 1;
    let max = (1i64 << 38) - 1;
    for second in [0, max] {
        let mut data = Vec::new();
        jpeg2k::encode_component_planes(vec![vec![0, second]], 2, 1, 1, &opts, &mut data).unwrap();
        assert_eq!(&data[45..47], &[255, 0x50]);
        assert_eq!(data[53] & 8 != 0, second == max);
        let image = decode_planar64(&data, options()).unwrap();
        assert_eq!(image.components[0].samples, [0, second as u64]);
    }
}

#[test]
fn dense_maxshift_default_blocks_fit_cleanup_buffer() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 0;
    o.precision = 27;
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..64,
        y: 0..64,
        component: None,
    });
    let samples = vec![0; 64 * 64];
    let mut data = Vec::new();
    encode_gray64(&samples, 64, 64, &o, &mut data).unwrap();
    let mut limited = o.clone();
    limited.limit_ht_block_sizes();
    let mut expected = Vec::new();
    encode_gray64(&samples, 64, 64, &limited, &mut expected).unwrap();
    assert_eq!(data, expected);

    // A sparse block at the same precision still fits the requested size.
    let mut sparse = vec![1 << 26; 64 * 64];
    sparse[0] = 0;
    let mut original = Vec::new();
    encode_gray64(&sparse, 64, 64, &o, &mut original).unwrap();
    let cod = original.windows(2).position(|v| v == [255, 82]).unwrap();
    assert_eq!(&original[cod + 10..cod + 12], &[4, 4]);
    assert_eq!(
        decode_planar64(&data, options()).unwrap().components[0].samples,
        samples
    );
}

#[test]
fn maxshift_with_unused_high_planes() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 0;
    o.signed = true;
    o.precision = 38;
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..3,
        y: 0..1,
        component: None,
    });
    // 37 nominal planes plus 37 Maxshift planes, but only 56 used.
    let samples = [1 << 18, (-262_145i64) as u64, 1, (1 << 36) + 1];
    for previews in [vec![], vec![73, 40, 1]] {
        o.preview_layers = previews;
        let mut data = Vec::new();
        encode_gray64(&samples, 4, 1, &o, &mut data).unwrap();
        assert_eq!(
            decode_planar64(&data, options()).unwrap().components[0].samples,
            samples
        );
    }
    let mut data = Vec::new();
    o.tile_width = 1;
    let adapted = [1, 0, 1 << 36, (1 << 19) - 1];
    encode_gray64(&adapted, 4, 1, &o, &mut data).unwrap();
    let rgn = data.windows(2).position(|v| v == [255, 94]).unwrap();
    assert_eq!(data[rgn + 6], 19);
    assert_eq!(
        decode_planar64(&data, options()).unwrap().components[0].samples,
        adapted
    );
    data.clear();
    let err = encode_gray64(&[1, 0, 1 << 36, 1 << 19], 4, 1, &o, &mut data).unwrap_err();
    assert!(err.to_string().contains("cannot separate background"));
    assert!(data.is_empty());
}

#[test]
fn adaptive_shift_with_wavelet_and_block_retry() {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.signed = true;
    o.precision = 38;
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..128,
        y: 0..128,
        component: None,
    });
    let samples = vec![1 << 36; 128 * 128];
    for levels in [0, 1] {
        o.num_decomp_levels = levels;
        let mut data = Vec::new();
        encode_gray64(&samples, 128, 128, &o, &mut data).unwrap();
        assert_eq!(
            decode_planar64(&data, options()).unwrap().components[0].samples,
            samples
        );
    }
}

#[test]
fn mixed_component_maxshift_with_precinct_override() {
    use jpeg2k::{ComponentPlane, PacketHeaders::*, PlanarImage};
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 0;
    o.tile_width = 64;
    o.ht_block_coding = HtBlockCoding::Part1Components(vec![0]);
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..128,
        y: 0..64,
        component: Some(1),
    });
    let mut coding = o.default_coding();
    coding.precinct_exponents = vec![(6, 6)];
    o.component_coding[1] = Some(coding);
    let image = PlanarImage {
        width: 128,
        height: 64,
        origin: (0, 0),
        components: vec![
            ComponentPlane {
                width: 128,
                height: 64,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                samples: (0..128 * 64).map(|x| x % 256).collect(),
            },
            ComponentPlane {
                width: 128,
                height: 64,
                precision: 38,
                signed: true,
                sampling: (1, 1),
                samples: vec![1 << 36; 128 * 64],
            },
        ],
    };
    for packing in [Inline, Main, TilePart] {
        o.packet_headers = packing;
        let mut data = Vec::new();
        jpeg2k::encode_planar64(&image, &o, &mut data).unwrap();
        assert_eq!(decode_planar64(&data, options()).unwrap(), image);
    }
}

#[test]
fn adaptive_shift_with_tile_transform_override() {
    let mut o = Jpeg2kOptions::default();
    o.precision = 38;
    o.signed = true;
    o.high_throughput = true;
    o.num_decomp_levels = 1;
    o.tile_width = 8;
    o.precinct_exponents = vec![(2, 2), (3, 3)];
    o.part2_tile_transforms
        .insert(1, jpeg2k::ComponentTransform::PreviousFrame);
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..16,
        y: 0..8,
        component: None,
    });
    let planes = vec![vec![1i64 << 34; 128], vec![1i64 << 33; 128]];
    let mut data = Vec::new();
    jpeg2k::encode_component_planes(planes.clone(), 16, 8, 1, &o, &mut data).unwrap();
    let image = decode_planar64(&data, options()).unwrap();
    for (plane, component) in planes.iter().zip(image.components) {
        assert!(plane
            .iter()
            .zip(component.samples)
            .all(|(&a, b)| a as u64 == b));
    }
}

#[test]
fn mixed_maxshift_pass_budget_by_layer() {
    let mut o = Jpeg2kOptions::default();
    o.precision = 38;
    o.signed = true;
    o.high_throughput = true;
    o.ht_block_coding = HtBlockCoding::Mixed;
    o.num_decomp_levels = 0;
    o.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..64,
        y: 0..64,
        component: None,
    });
    let samples = vec![1 << 36; 64 * 64];
    for (layers, expected_shift) in [
        (vec![], 19),
        (vec![1], 19),
        (vec![55], 18),
        (vec![56], 19),
        (vec![60, 5], 23),
        (vec![60, 6], 37),
        (vec![19], 37),
    ] {
        o.preview_layers = layers;
        let mut data = Vec::new();
        encode_gray64(&samples, 64, 64, &o, &mut data).unwrap();
        let rgn = data.windows(2).position(|v| v == [255, 94]).unwrap();
        assert_eq!(data[rgn + 6], expected_shift, "{:?}", o.preview_layers);
        assert_eq!(
            decode_planar64(&data, options()).unwrap().components[0].samples,
            samples
        );
    }
}
