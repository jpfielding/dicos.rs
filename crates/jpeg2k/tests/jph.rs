#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar, decode_planar64, decode_rgb, decode_rgba, encode_jp2_planar,
    encode_jp2_planar64, encode_jp2_rgba, ComponentPlane, DecodeOptions, Jp2ColorSpace,
    Jpeg2kOptions, PlanarImage,
};

fn encoding() -> Jpeg2kOptions {
    let mut o = Jpeg2kOptions::default();
    o.high_throughput = true;
    o.num_decomp_levels = 0;
    o.precision = 8;
    o
}

fn decoding() -> DecodeOptions {
    let mut o = DecodeOptions::default();
    o.high_throughput = true;
    o
}

fn field(data: &[u8], name: &[u8; 4]) -> usize {
    data.windows(4).position(|v| v == name).unwrap() + 4
}

#[test]
fn rgba_layout_and_brand() {
    let pixels = [[12, 7, 1, 2], [0, 234, 56, 255]];
    let mut out = Vec::new();
    encode_jp2_rgba(&pixels, 2, 1, &encoding(), &mut out).unwrap();
    assert_eq!(&out[16..32], b"ftypjph \0\0\0\0jph ");
    assert_eq!(decode_rgba(&out, 2, 1, decoding()).unwrap(), pixels);
    assert!(decode_rgba(&out, 2, 1, DecodeOptions::default()).is_err());
    assert!(decode_rgb(&out, 2, 1, decoding()).is_err());
    for end in 0..out.len() {
        assert!(decode_planar(&out[..end], decoding()).is_err(), "{end}");
    }
    let ihdr = field(&out, b"ihdr");
    let cdef = field(&out, b"cdef");
    for i in [
        20,
        27,
        28,
        ihdr + 3,
        ihdr + 7,
        ihdr + 9,
        ihdr + 10,
        ihdr + 11,
        cdef + 5,
        cdef + 25,
    ] {
        let mut bad = out.clone();
        bad[i] ^= 1;
        assert!(decode_planar(&bad, decoding()).is_err(), "offset {i}");
    }
    // A JPH file can have multiple contiguous codestream boxes.
    let extra = out[field(&out, b"jp2c") - 8..].to_vec();
    out.extend_from_slice(&extra);
    assert_eq!(decode_rgba(&out, 2, 1, decoding()).unwrap(), pixels);
}

#[test]
fn signed_application_planes_are_not_assumed_to_be_color() {
    let image = PlanarImage {
        width: 3,
        height: 1,
        origin: (5, 7),
        components: vec![
            ComponentPlane {
                width: 3,
                height: 1,
                sampling: (1, 1),
                precision: 36,
                signed: true,
                samples: vec![(-19i64) as u64, 0, 1 << 34],
            },
            ComponentPlane {
                width: 3,
                height: 1,
                sampling: (1, 1),
                precision: 12,
                signed: false,
                samples: vec![0, 1024, 4095],
            },
        ],
    };
    let mut data = vec![];
    assert!(encode_jp2_planar64(
        &image,
        Jp2ColorSpace::Unspecified,
        &Jpeg2kOptions::default(),
        &mut data
    )
    .is_err());
    assert!(data.is_empty());
    encode_jp2_planar64(&image, Jp2ColorSpace::Unspecified, &encoding(), &mut data).unwrap();
    assert_eq!(decode_planar64(&data, decoding()).unwrap(), image);
    assert!(jpeg2k::decode_rgba64(&data, 0, 0, decoding()).is_err());
    assert!(!data.windows(4).any(|v| v == b"cdef"));
    let bpcc = field(&data, b"bpcc");
    assert_eq!(&data[bpcc..bpcc + 2], &[0xa3, 11]);
    for (i, bit) in [(bpcc, 128), (field(&data, b"ihdr") + 12, 1)] {
        let mut bad = data.clone();
        bad[i] ^= bit;
        assert!(decode_planar64(&bad, decoding()).is_err());
    }
}

#[test]
fn parameterized_color() {
    let mut data = cicp_pixel(8, [12, 34, 56], (1, 13, 0, true));
    let image = decode_planar(&data, decoding()).unwrap();
    let colr = field(&data, b"colr");
    assert_eq!(&data[colr..colr + 10], &[5, 0, 0, 0, 1, 0, 13, 0, 0, 128]);
    assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [[12, 34, 56]]);
    data[colr + 6] = 16; // PQ needs a different display transform.
    assert_eq!(decode_planar(&data, decoding()).unwrap(), image);
    assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
    data[colr + 9] |= 1;
    assert!(decode_planar(&data, decoding()).is_err());
}

#[cfg(feature = "icc")]
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_jph_and_ht_codestreams() {
    use std::{env, fs, path::PathBuf};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").expect("ISO files directory"));
    for profile in 0..=1 {
        let root = files.join(format!("htj2k_bsets_profile{profile}"));
        let mut count = 0;
        for set in fs::read_dir(root).unwrap() {
            let set = set.unwrap();
            if !set.file_type().unwrap().is_dir() {
                continue;
            }
            for entry in fs::read_dir(set.path()).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|ext| ext == "j2k") {
                    decode_planar(&fs::read(&path).unwrap(), decoding())
                        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    count += 1;
                }
            }
        }
        assert_eq!(count, [30, 10][profile]);
    }

    // Each set lists the supplied bit budgets in increasing order. Only
    // the last file in each set should match the full reference.
    for id in 1..=10 {
        let budgets: &[u8] = match id {
            6 => &[11, 15],
            7 => &[11, 15, 19],
            8 => &[11],
            _ => &[11, 12],
        };
        for &bits in budgets {
            let path = files.join(format!("testfiles_jph/file{id}_b{bits}.jph"));
            let bytes = fs::read(path).unwrap();
            let image = decode_planar(&bytes, decoding()).unwrap();
            if Some(&bits) != budgets.last() {
                continue;
            }
            if id == 10 {
                assert_eq!(image.components.len(), 5);
                for (i, plane) in image.components.iter().enumerate() {
                    let pgm =
                        fs::read(files.join(format!("reference_jph/jph_10_{i}.pgm"))).unwrap();
                    let samples = pgm.strip_prefix(b"P5\n256 256\n255\n").unwrap();
                    assert!(
                        plane
                            .samples
                            .iter()
                            .copied()
                            .eq(samples.iter().copied().map(u16::from)),
                        "plane {i}"
                    );
                }
            } else {
                let jp2 = fs::read(files.join(format!("testfiles_jp2/file{id}.jp2"))).unwrap();
                assert!(
                    image == decode_planar(&jp2, Default::default()).unwrap(),
                    "file{id} planes"
                );
                assert!(
                    decode_rgb(&bytes, 0, 0, decoding()).unwrap()
                        == decode_rgb(&jp2, 0, 0, Default::default()).unwrap(),
                    "file{id} RGB"
                );
            }
        }
    }
}

fn cicp_pixel(bits: u8, values: [u16; 3], codes: (u16, u16, u16, bool)) -> Vec<u8> {
    let (primaries, transfer, matrix, full_range) = codes;
    let image = PlanarImage {
        width: 1,
        height: 1,
        origin: (0, 0),
        components: values
            .map(|v| ComponentPlane {
                width: 1,
                height: 1,
                precision: bits,
                signed: false,
                sampling: (1, 1),
                samples: vec![v],
            })
            .into(),
    };
    let mut data = Vec::new();
    encode_jp2_planar(
        &image,
        Jp2ColorSpace::Cicp {
            primaries,
            transfer,
            matrix,
            full_range,
        },
        &encoding(),
        &mut data,
    )
    .unwrap();
    assert_eq!(decode_planar(&data, decoding()).unwrap(), image);
    data
}

#[test]
fn cicp_sdr_reference_vectors() {
    // Colour Science 0.4.7 YCbCr_to_RGB, inverse OETF, matrix_RGB_to_RGB
    // with BT.709 output primaries and sRGB encoding. Round at output depth.
    for (code, expected) in [
        (4, [211, 95, 120]),
        (5, [187, 97, 121]),
        (6, [180, 100, 121]),
        (7, [180, 100, 121]),
        (8, [204, 90, 120]),
        (9, [219, 77, 122]),
        (10, [255, 0, 130]),
        (11, [193, 91, 121]),
        (12, [197, 91, 121]),
        (22, [186, 101, 121]),
    ] {
        let data = cicp_pixel(8, [184, 97, 121], (code, 13, 0, true));
        assert_eq!(
            decode_rgb(&data, 0, 0, decoding()).unwrap(),
            [expected],
            "primaries {code}"
        );
    }
    for (code, expected) in [
        (1, [31, 140, 215]),
        (4, [7, 129, 211]),
        (5, [1, 106, 200]),
        (6, [31, 140, 215]),
        (7, [34, 141, 215]),
        (8, [71, 188, 234]),
        (9, [31, 89, 178]),
        (10, [14, 67, 162]),
        (14, [31, 140, 215]),
        (15, [31, 140, 215]),
    ] {
        let data = cicp_pixel(8, [16, 128, 210], (1, code, 0, true));
        assert_eq!(
            decode_rgb(&data, 0, 0, decoding()).unwrap(),
            [expected],
            "transfer {code}"
        );
    }
    for (code, floor) in [(9, 25), (10, 10)] {
        let data = cicp_pixel(8, [16, 235, 0], (1, code, 0, false));
        assert_eq!(
            decode_rgb(&data, 0, 0, decoding()).unwrap(),
            [[floor, 255, floor]]
        );
    }
    // Negative blue and above-unity red/blue must survive until the
    // BT.2020 to BT.709 conversion, since they affect in-gamut channels.
    for (code, shadows, highlights) in [
        (11, [217, 40, 0], [255, 103, 255]),
        (12, [218, 41, 0], [255, 103, 255]),
        (13, [208, 0, 0], [255, 76, 255]),
    ] {
        for (input, expected) in [([86, 73, 180], shadows), ([180, 185, 197], highlights)] {
            let data = cicp_pixel(8, input, (9, code, 9, false));
            assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [expected]);
        }
    }
    for (matrix, full, expected) in [
        (1, false, [202, 108, 61]),
        (1, true, [191, 108, 67]),
        (4, false, [193, 101, 64]),
        (5, false, [193, 101, 64]),
        (6, true, [183, 103, 70]),
        (7, false, [202, 109, 62]),
        (9, false, [197, 102, 60]),
        (9, true, [186, 103, 67]),
    ] {
        let data = cicp_pixel(8, [123, 98, 171], (1, 13, matrix, full));
        assert_eq!(
            decode_rgb(&data, 0, 0, decoding()).unwrap(),
            [expected],
            "matrix {matrix}, full {full}"
        );
    }
    for (input, expected) in [
        ([440, 560, 457], [290, 528, 597]),
        ([512; 3], [570; 3]),
        ([64, 512, 512], [0; 3]),
        ([940, 512, 512], [1023; 3]),
    ] {
        let data = cicp_pixel(10, input, (9, 14, 9, false));
        assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [expected]);
    }
}

#[test]
fn cicp_adapts_source_white_and_decodes_cinema_xyz() {
    // Colour Science 0.4.7 XYZ_to_RGB with Bradford adaptation to BT.709.
    for code in [4, 8, 10, 11] {
        let data = cicp_pixel(16, [39012; 3], (code, 13, 0, true));
        assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [[39012; 3]]);
    }
    // eotf_DCDM divided by the 48 cd/m² reference white, then sRGB encoding.
    let data = cicp_pixel(12, [2100, 2200, 2400], (10, 17, 0, true));
    assert_eq!(
        decode_rgb(&data, 0, 0, decoding()).unwrap(),
        [[1515, 2174, 2312]]
    );
    assert_eq!(
        decode_rgba(&data, 0, 0, decoding()).unwrap(),
        [[1515, 2174, 2312, 4095]]
    );
}

#[test]
fn cicp_constant_luminance_and_derived_matrices() {
    // Colour Science 0.4.7 YcCbcCrc_to_RGB for BT.2020. For derived
    // matrices use the source RGB-to-XYZ Y row before white adaptation.
    let first = [125, 98, 171];
    let second = [128, 162, 104];
    // At 16 bits the derived BT.709 weights differ measurably from
    // the rounded coefficients of matrix 1.
    for (primaries, matrix, expected) in [
        (1, 12, [52428, 28372, 16331]),
        (1, 13, [45236, 28827, 15633]),
        (4, 12, [57930, 25126, 14119]),
        (4, 13, [48804, 26832, 13403]),
        (8, 12, [56977, 25497, 13070]),
        (8, 13, [48282, 27192, 12808]),
        (10, 12, [65535, 0, 16571]),
        (10, 13, [65535, 0, 16571]),
        (11, 12, [55156, 26811, 12817]),
        (11, 13, [47294, 27916, 12451]),
        (12, 12, [55710, 26398, 13011]),
        (12, 13, [47518, 27691, 12520]),
    ] {
        let data = cicp_pixel(16, first.map(|v| v << 8), (primaries, 13, matrix, false));
        assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [expected]);
    }
    let data = cicp_pixel(16, first.map(|v| v << 8), (11, 17, 13, false));
    assert_eq!(
        decode_rgb(&data, 0, 0, decoding()).unwrap(),
        [[45508, 24734, 8021]]
    );
    for (codes, a, b) in [
        ((9, 14, 10, false), [214, 109, 65], [0, 154, 203]),
        ((1, 13, 11, false), [224, 127, 59], [75, 130, 211]),
        ((1, 13, 11, true), [210, 125, 66], [79, 128, 199]),
        ((12, 13, 12, false), [217, 103, 51], [72, 138, 207]),
        ((12, 13, 12, true), [204, 104, 59], [78, 134, 196]),
        ((12, 13, 13, false), [185, 108, 49], [62, 137, 188]),
        ((12, 13, 13, true), [176, 109, 57], [69, 134, 179]),
        ((1, 13, 13, false), [176, 112, 61], [81, 135, 185]),
    ] {
        for (input, expected) in [(first, a), (second, b)] {
            let data = cicp_pixel(8, input, codes);
            assert_eq!(
                decode_rgb(&data, 0, 0, decoding()).unwrap(),
                [expected],
                "{codes:?} {input:?}"
            );
        }
    }
}

#[test]
fn cicp_range_and_unknown_display_transforms() {
    for bits in [8, 10, 12, 16] {
        let shift = bits - 8;
        let max = ((1u32 << bits) - 1) as u16;
        let data = cicp_pixel(bits, [16 << shift, 235 << shift, max], (1, 13, 0, false));
        assert_eq!(
            decode_rgb(&data, 0, 0, decoding()).unwrap(),
            [[0, max, max]]
        );
        let data = cicp_pixel(
            bits,
            [max / 3, 128 << shift, 128 << shift],
            (1, 13, 1, true),
        );
        assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [[max / 3; 3]]);
    }
    for codes in [
        (2, 13, 1, true),
        (9, 16, 9, false),
        (9, 18, 9, true),
        (1, 13, 2, true),
        (9, 14, 3, false),
    ] {
        let data = cicp_pixel(8, [90, 128, 128], codes);
        assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
    }
    let data = cicp_pixel(7, [64; 3], (1, 13, 1, false));
    assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
}

#[test]
fn cicp_subsampled_chroma_and_opacity_keep_their_own_scales() {
    let plane = |precision, dx, samples| ComponentPlane {
        width: 2 / u32::from(dx),
        height: 1,
        sampling: (dx, 1),
        precision,
        signed: false,
        samples,
    };
    let image = PlanarImage {
        width: 2,
        height: 1,
        origin: (0, 0),
        components: vec![
            plane(10, 1, vec![64, 940]),
            plane(8, 2, vec![128]),
            plane(8, 2, vec![128]),
            plane(8, 1, vec![0, 255]),
        ],
    };
    let color = Jp2ColorSpace::Cicp {
        primaries: 1,
        transfer: 13,
        matrix: 1,
        full_range: false,
    };
    let mut bytes = vec![];
    encode_jp2_planar(&image, color, &encoding(), &mut bytes).unwrap();
    assert_eq!(decode_planar(&bytes, decoding()).unwrap(), image);
    assert!(decode_rgb(&bytes, 0, 0, decoding()).is_err());
    assert_eq!(
        decode_rgba(&bytes, 0, 0, decoding()).unwrap(),
        [[0; 4], [1023; 4]]
    );
    // Cdef Type 2 associates premultiplied color with the opacity channel.
    let alpha = field(&bytes, b"cdef") + 2 + 3 * 6;
    bytes[alpha + 3] = 2;
    assert_eq!(
        decode_rgba(&bytes, 0, 0, decoding()).unwrap(),
        [[0; 4], [1023; 4]]
    );
}

#[test]
fn bt2100_linear_hdr_reference_vectors() {
    // Colour Science 0.4.7, YCbCr_to_RGB with BT.2020 weights or
    // ICtCp_to_RGB (BT.2100-2), and the corresponding PQ or HLG EOTF.
    for (transfer, matrix, full, expected) in [
        (16, 0, false, [103.377077, 144.781907, 86.113211]),
        (16, 0, true, [92.698470, 123.992267, 79.187300]),
        (16, 9, false, [79.375948, 108.306874, 191.145678]),
        (16, 9, true, [73.435148, 96.588889, 159.545929]),
        (16, 14, false, [95.011942, 102.797723, 135.005313]),
        (16, 14, true, [86.056483, 92.298767, 117.371764]),
        // Solve H.273 (17–19, 85–87) with ST 2084 between the two solves.
        (16, 15, false, [117.674038, 89.764020, 119.291392]),
        (16, 15, true, [104.042574, 81.909012, 105.200395]),
        (18, 0, false, [54.609894, 63.002734, 50.731920]),
        (18, 0, true, [51.631505, 58.217978, 48.454875]),
        (18, 9, false, [48.204976, 54.668455, 70.119610]),
        (18, 9, true, [46.268110, 51.692703, 64.001585]),
        (18, 14, false, [50.142246, 53.331685, 66.015590]),
        (18, 14, true, [47.992514, 50.644278, 60.811146]),
    ] {
        let data = cicp_pixel(10, [512, 542, 496], (9, transfer, matrix, full));
        let image = jpeg2k::decode_jph_hdr(&data, Default::default()).unwrap();
        assert_eq!((image.width, image.height, image.origin), (1, 1, (0, 0)));
        assert_eq!(image.pixels[0][3], 1.);
        for (actual, target) in image.pixels[0].into_iter().zip(expected) {
            assert!(
                (f64::from(actual) - target).abs() < 0.0001,
                "transfer={transfer} matrix={matrix} full={full}: {actual} vs {target}"
            );
        }
        assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
    }
}

#[test]
fn hdr_reconstructs_source_color_before_bt2020_display() {
    // Colour Science 0.4.7, PQ EOTF or inverse HLG OETF, RGB_to_RGB
    // (Bradford), then the HLG OOTF in BT.2020. For matrices 10 and 13
    // use H.273 equations 66–75 with the source transfer function.
    for (primaries, transfer, matrix, expected) in [
        (1, 16, 0, [116.263234, 141.254333, 91.559817]),
        (1, 18, 0, [57.255356, 62.337617, 51.920649]),
        (12, 16, 0, [110.778732, 142.155768, 87.124986]),
        (12, 18, 0, [56.099277, 62.473550, 50.949626]),
        (11, 16, 12, [89.641129, 105.266460, 188.452965]),
        (11, 18, 12, [50.360656, 54.011288, 69.656908]),
        (9, 16, 1, [77.949376, 105.543212, 189.567571]),
        (9, 18, 1, [47.760473, 53.987333, 69.721262]),
        (9, 16, 8, [60.719731, 144.781907, 88.113989]),
        (9, 18, 8, [43.516490, 62.409018, 50.720230]),
        (9, 16, 10, [73.003455, 113.124971, 126.481265]),
        (9, 18, 10, [46.704717, 55.417494, 63.010052]),
        (9, 16, 13, [73.003455, 113.124972, 126.481004]),
        (9, 18, 13, [46.704715, 55.417484, 63.009938]),
        (12, 16, 13, [82.899447, 109.531872, 123.722838]),
        (12, 18, 13, [49.013782, 54.635134, 61.725656]),
    ] {
        let data = cicp_pixel(10, [512, 542, 496], (primaries, transfer, matrix, false));
        let image = jpeg2k::decode_jph_hdr(&data, decoding()).unwrap();
        for (actual, target) in image.pixels[0].into_iter().zip(expected) {
            assert!(
                (f64::from(actual) - target).abs() < 0.0001,
                "{primaries}/{transfer}/{matrix}: {actual} vs {target}"
            );
        }
        assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
    }
}

#[test]
fn hdr_preserves_p3_red_until_output_and_reverses_integer_lifting() {
    let render = |data: Vec<u8>| jpeg2k::decode_jph_hdr(&data, decoding()).unwrap().pixels[0];
    let red = render(cicp_pixel(10, [1023, 0, 0], (12, 16, 0, true)));
    assert_eq!(
        red,
        [7538.330343617216_f64, 457.438489653584, 0., 1.].map(|v| v as f32)
    );
    for transfer in [16, 18] {
        for full in [false, true] {
            for (matrix, bits) in [(16, 10), (17, 9)] {
                // RGB = [89,127,105], Co = -16, t = 97, Cg = 30, Y = 112.
                let lifted = cicp_pixel(
                    bits,
                    [112, (1 << (bits - 1)) + 30, (1 << (bits - 1)) - 16],
                    (9, transfer, matrix, full),
                );
                let rgb = cicp_pixel(8, [89, 127, 105], (9, transfer, 0, full));
                assert_eq!(render(lifted), render(rgb));
            }
        }
    }
    let shallow = cicp_pixel(9, [112, 286, 240], (9, 16, 16, false));
    assert!(jpeg2k::decode_jph_hdr(&shallow, decoding()).is_err());
}

#[test]
fn hdr_peak_black_and_layout_checks() {
    let hlg = cicp_pixel(10, [721; 3], (9, 18, 0, false)); // 75% of [64,940]
    let pq = cicp_pixel(10, [940; 3], (9, 16, 0, false));
    for (peak, expected) in [
        (200, 57.403384),
        (400, 101.458246),
        (1000, 203.152146),
        (2000, 343.497143),
        (4000, 559.357451),
    ] {
        let mut opts = decoding();
        opts.hlg_peak_nits = std::num::NonZeroU16::new(peak);
        let pixel = jpeg2k::decode_jph_hdr(&hlg, opts).unwrap().pixels[0];
        assert!((f64::from(pixel[0]) - expected).abs() < 0.0001);
        assert_eq!(
            jpeg2k::decode_jph_hdr(&pq, opts).unwrap().pixels[0],
            [10000., 10000., 10000., 1.]
        );
        for (transfer, matrix) in [(16, 14), (18, 14), (16, 15)] {
            let black = cicp_pixel(10, [64, 512, 512], (9, transfer, matrix, false));
            assert_eq!(
                jpeg2k::decode_jph_hdr(&black, opts).unwrap().pixels[0],
                [0., 0., 0., 1.]
            );
        }
    }
    for codes in [
        (1, 13, 0, true),
        (2, 16, 0, true),
        (1, 16, 14, false),
        (1, 16, 15, false),
        (9, 18, 15, true),
        (9, 18, 2, true),
    ] {
        let data = cicp_pixel(10, [512; 3], codes);
        assert!(jpeg2k::decode_jph_hdr(&data, decoding()).is_err());
    }
    let mut opts = decoding();
    opts.max_samples = Some(3);
    assert!(jpeg2k::decode_jph_hdr(&hlg, opts).is_err());
    opts.max_samples = Some(4);
    opts.expected_layout = Some((2, 1, 3));
    assert!(jpeg2k::decode_jph_hdr(&hlg, opts).is_err());
    assert!(jpeg2k::decode_jph_hdr(&hlg[field(&hlg, b"jp2c")..], decoding()).is_err());
}

#[test]
fn hdr_unpremultiplies_before_pq_and_preserves_alpha_precision() {
    let mut bytes = vec![];
    let image = PlanarImage {
        width: 2,
        height: 1,
        origin: (3, 5),
        components: [10, 10, 10, 8]
            .map(|precision| ComponentPlane {
                width: 2,
                height: 1,
                sampling: (1, 1),
                precision,
                signed: false,
                samples: vec![0, if precision == 8 { 85 } else { 341 }],
            })
            .into(),
    };
    encode_jp2_planar(
        &image,
        Jp2ColorSpace::Cicp {
            primaries: 9,
            transfer: 16,
            matrix: 0,
            full_range: true,
        },
        &encoding(),
        &mut bytes,
    )
    .unwrap();
    let alpha = field(&bytes, b"cdef") + 2 + 3 * 6;
    bytes[alpha + 3] = 2;
    let hdr = jpeg2k::decode_jph_hdr(&bytes, decoding()).unwrap();
    assert_eq!(hdr.origin, (3, 5));
    assert_eq!(hdr.pixels, [[0.; 4], [10000., 10000., 10000., 1. / 3.]]);
    assert_eq!(decode_planar(&bytes, decoding()).unwrap(), image);
}

#[test]
fn cicp_ycgco_rounded_and_limited() {
    for (codes, full, expected) in [
        ([100, 110, 151], true, [141, 82, 95]),
        ([128, 0, 255], true, [255, 0, 129]),
        ([16, 128, 128], false, [0; 3]),
        ([235, 128, 128], false, [255; 3]),
        ([115, 112, 152], false, [162, 97, 106]),
    ] {
        let data = cicp_pixel(8, codes, (1, 13, 8, full));
        assert_eq!(decode_rgb(&data, 0, 0, decoding()).unwrap(), [expected]);
    }
    for (bits, matrix, full) in [(8, 16, false), (8, 17, false), (2, 16, true), (1, 17, true)] {
        let data = cicp_pixel(bits, [0; 3], (1, 13, matrix, full));
        assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
    }
}

#[test]
fn cicp_ycgco_reversible() {
    // H.273 equations 58-61. Exercise both signs and both parities,
    // including saturated inputs and chroma with one extra bit.
    for (matrix, y_bits, c_bits, rgb_bits) in [(8, 8, 9, 8), (16, 10, 10, 8), (17, 10, 10, 9)] {
        for full_range in [true, false] {
            let max = (1i32 << rgb_bits) - 1;
            let (lo, hi) = if full_range {
                (0, max)
            } else {
                (16 << (rgb_bits - 8), 235 << (rgb_bits - 8))
            };
            let levels = [lo, lo + 1, lo + 2, (hi + lo) / 2, hi - 1, hi];
            let center = 1i32 << (c_bits - 1);
            let peak = (1i32 << c_bits) - 1;
            let mut samples = [vec![], vec![], vec![]];
            let mut expected = vec![];
            for r in levels {
                for g in levels {
                    for b in levels {
                        let co = r - b;
                        let t = b + co.div_euclid(2);
                        let cg = g - t;
                        let y = t + cg.div_euclid(2);
                        for (plane, v) in samples.iter_mut().zip([y, cg + center, co + center]) {
                            plane.push(v as u16);
                        }
                        expected.push(
                            [r, g, b]
                                .map(|v| (((v - lo) * peak + (hi - lo) / 2) / (hi - lo)) as u16),
                        );
                    }
                }
            }
            let width = expected.len() as u32;
            let mut image = PlanarImage {
                width,
                height: 1,
                origin: (0, 0),
                components: samples
                    .into_iter()
                    .zip([y_bits, c_bits, c_bits])
                    .map(|(samples, precision)| ComponentPlane {
                        width,
                        height: 1,
                        sampling: (1, 1),
                        signed: false,
                        precision,
                        samples,
                    })
                    .collect(),
            };
            let color = Jp2ColorSpace::Cicp {
                primaries: 1,
                transfer: 13,
                matrix,
                full_range,
            };
            let mut data = vec![];
            encode_jp2_planar(&image, color, &encoding(), &mut data).unwrap();
            assert_eq!(decode_planar(&data, decoding()).unwrap(), image);
            assert_eq!(
                decode_rgb(&data, 0, 0, decoding()).unwrap(),
                expected,
                "{matrix} {full_range}"
            );
            image.components[2].precision += 1;
            data.clear();
            encode_jp2_planar(&image, color, &encoding(), &mut data).unwrap();
            assert!(decode_rgb(&data, 0, 0, decoding()).is_err());
        }
    }
}

// Empirical regression bounds for the supplied lower budgets, measured
// against the highest-budget decode in the same set. These are native
// component differences, not the ISO class-1 full-budget tolerances.
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn lower_budget_reconstruction() {
    use std::{env, fs, path::PathBuf};
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let check = |path: String, full: String, peak: u64, mse: f64| {
        let read =
            |file: &str| decode_planar64(&fs::read(root.join(file)).unwrap(), decoding()).unwrap();
        let low = read(&path);
        let high = read(&full);
        assert_eq!(low.components.len(), high.components.len());
        let mut changed = false;
        for (c, (a, b)) in low.components.iter().zip(&high.components).enumerate() {
            assert_eq!(
                (a.width, a.height, a.signed, a.precision, a.sampling),
                (b.width, b.height, b.signed, b.precision, b.sampling)
            );
            assert_eq!(a.samples.len(), b.samples.len());
            let mut total = 0.;
            for (&x, &y) in a.samples.iter().zip(&b.samples) {
                let diff = (x as i64).abs_diff(y as i64);
                assert!(diff <= peak, "{path} plane {c}: peak {diff}");
                total += (diff as f64).powi(2);
            }
            let error = total / a.samples.len() as f64;
            assert!(error <= mse, "{path} plane {c}: MSE {error}");
            changed |= total > 0.;
        }
        assert!(changed, "{path} unexpectedly identical to {full}");
    };
    for (profile, mode, id, bits, full, peak, mse) in [
        (0, "ht", 2, 11, 12, 1, 0.001),
        (0, "ht", 3, 11, 14, 4, 0.109),
        (0, "ht", 4, 11, 12, 2, 0.061),
        (0, "ht", 5, 11, 12, 2, 0.00012),
        (0, "hm", 6, 11, 18, 191, 1678.),
        (0, "ht", 6, 11, 18, 2230, 49800.),
        (0, "ht", 6, 15, 18, 11, 6.66),
        (0, "ht", 7, 11, 16, 47, 18.87),
        (0, "ht", 7, 15, 16, 2, 0.048),
        (0, "ht", 8, 11, 16, 38, 35.29),
        (0, "ht", 8, 15, 16, 1, 0.00047),
        (0, "ht", 15, 11, 14, 4, 0.109),
        (1, "ht", 1, 11, 12, 1, 0.00034),
        (1, "ht", 2, 11, 12, 2, 0.061),
        (1, "ht", 3, 11, 12, 2, 0.027),
    ] {
        let file = |b| {
            format!("htj2k_bsets_profile{profile}/p{profile}_{id:02}_bset/ds{profile}_{mode}_{id:02}_b{b}.j2k")
        };
        check(file(bits), file(full), peak, mse);
    }
    for (id, bits, full, peak, mse) in [
        (1, 11, 12, 1, 0.0014),
        (2, 11, 12, 1, 0.005),
        (3, 11, 12, 1, 0.005),
        (4, 11, 12, 1, 0.00042),
        (5, 11, 12, 2, 0.0038),
        (6, 11, 15, 25, 24.31),
        (7, 11, 19, 653, 12310.),
        (7, 15, 19, 28, 32.41),
        (9, 11, 12, 1, 0.00006),
        (10, 11, 12, 2, 0.063),
    ] {
        let file = |b| format!("testfiles_jph/file{id}_b{b}.jph");
        check(file(bits), file(full), peak, mse);
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert and OpenJPEG"]
fn lower_budget_jph_native_planes() {
    use std::{env, fs, path::PathBuf, process::Command};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap()).join("testfiles_jph");
    let dir = env::temp_dir().join(format!("jph_budget_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    // File 8 has only one budget. File 7 has two reduced budgets.
    for (id, bits) in (1..=10)
        .filter(|&i| i != 8)
        .map(|i| (i, 11))
        .chain([(7, 15)])
    {
        let name = format!("file{id}_b{bits}");
        let bytes = fs::read(files.join(format!("{name}.jph"))).unwrap();
        let image = decode_planar(&bytes, decoding()).unwrap();
        // Decode the raw stream independently to avoid palette expansion
        // and automatic YCbCr conversion by the reference tool.
        let start = field(&bytes, b"jp2c");
        let len = u32::from_be_bytes(bytes[start - 8..start - 4].try_into().unwrap()) as usize;
        let end = if len == 0 {
            bytes.len()
        } else {
            start - 8 + len
        };
        fs::write(dir.join("frame.j2k"), &bytes[start..end]).unwrap();
        for (c, plane) in image.components.iter().enumerate() {
            // OpenJPEG assumes 4:2:0 means YCbCr even for a raw stream.
            let separate = id == 3;
            if c == 0 || separate {
                let mut cmd = Command::new("opj_decompress");
                cmd.current_dir(&dir)
                    .args(["-i", "frame.j2k", "-o", "frame.pgx"]);
                if separate {
                    cmd.args(["-c", &c.to_string()]);
                }
                let out = cmd.output().unwrap();
                assert!(out.status.success(), "{name}: {out:?}");
            }
            let index = if separate { 0 } else { c };
            let path = dir.join(format!("frame_{index}.pgx"));
            let pgx = fs::read(&path).unwrap();
            fs::remove_file(path).unwrap();
            let header = format!(
                "PG ML + {} {} {}\n",
                plane.precision, plane.width, plane.height
            );
            let raw = pgx.strip_prefix(header.as_bytes()).unwrap();
            let width = usize::from(plane.precision.div_ceil(8));
            assert_eq!(raw.len(), plane.samples.len() * width);
            for (index, (sample, chunk)) in plane
                .samples
                .iter()
                .zip(raw.chunks_exact(width))
                .enumerate()
            {
                let expected = if width == 1 {
                    u16::from(chunk[0])
                } else {
                    u16::from_be_bytes(chunk.try_into().unwrap())
                };
                assert_eq!(*sample, expected, "{name} component {c} sample {index}");
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
