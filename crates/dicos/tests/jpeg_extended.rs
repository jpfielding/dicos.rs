#![cfg(feature = "jpeg-extended")]
use dicos::{
    codec_registry::{codec_by_name, decode_frame, decode_frame_sniffed, sniff_codec},
    img::Image,
    jpeg_extended::{
        decode_cmyk, decode_pair, decode_rgb, encode_cmyk, encode_pair, encode_rgb, CmykColor,
        Color,
    },
    tag,
    transfer::JPEG_EXTENDED,
    Dataset, GrayImage, RgbImage, Vr,
};

#[test]
fn monochrome_frames_preserve_layout_and_use_sof1() {
    for bits in [8u8, 12] {
        let high = (1u16 << bits) - 1;
        let frames = [
            GrayImage::new(17, 23, high - 17),
            GrayImage::new(17, 23, 19),
        ];
        let mut ds = Dataset::new();
        ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
        if bits == 12 {
            ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
        }
        ds.set_jpeg_extended_frames(&frames, bits, 90).unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let ds = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(ds.transfer_syntax().uid(), JPEG_EXTENDED);
        assert_eq!(
            ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some(if bits == 12 {
                "MONOCHROME1"
            } else {
                "MONOCHROME2"
            })
        );
        assert_eq!(ds.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
        assert_eq!(ds.number_of_frames(), 2);
        assert_eq!(ds.bits_allocated(), Some(if bits == 12 { 16 } else { 8 }));
        assert_eq!(ds.get_u16(tag::BITS_STORED), Some(u16::from(bits)));
        assert_eq!(ds.get_u16(tag::HIGH_BIT), Some(u16::from(bits - 1)));
        assert_eq!(ds.get_u16(tag::SAMPLES_PER_PIXEL), Some(1));
        assert_eq!(ds.pixel_representation(), Some(0));
        assert!(!ds.contains(tag::PLANAR_CONFIGURATION));
        for (i, frame) in frames.iter().enumerate() {
            let data = ds.pixel_data().unwrap().encapsulated_frame(i).unwrap();
            assert_eq!(
                sniff_codec(data).unwrap().transfer_syntax_uid(),
                JPEG_EXTENDED
            );
            #[cfg(feature = "color-jpeg")]
            assert!(decode_frame(data, 17, 23, dicos::transfer::JPEG_BASELINE).is_err());
            let pixels = decode_frame(data, 17, 23, JPEG_EXTENDED).unwrap();
            assert_eq!(pixels.len(), 17 * 23);
            assert!(pixels
                .iter()
                .zip(frame.data())
                .all(|(a, b)| a.abs_diff(*b) <= 1));
            assert_eq!(pixels, decode_frame_sniffed(data, 17, 23).unwrap());
            assert!(decode_frame(data, 23, 17, JPEG_EXTENDED).is_err());
            assert!(decode_frame(&data[..data.len() / 2], 17, 23, JPEG_EXTENDED).is_err());
        }
    }
}

#[test]
fn precision_and_quality_failures_are_atomic() {
    let mut ds = Dataset::new();
    let frames = [GrayImage::new(1, 1, 255), GrayImage::new(1, 1, 256)];
    ds.set_jpeg_extended_frames(&frames, 12, 80).unwrap();
    let before = ds.clone();
    for (bits, quality) in [(8, 90), (10, 90), (16, 100), (12, 0), (12, 101)] {
        assert!(ds.set_jpeg_extended_frames(&frames, bits, quality).is_err());
        assert_eq!(ds, before);
    }
    let codec = codec_by_name("jpeg-extended").unwrap();
    let mut out = Vec::new();
    assert!(codec.encode(&GrayImage::new(1, 1, 4096), &mut out).is_err());
    assert!(out.is_empty());
    codec.encode(&frames[1], &mut out).unwrap();
    assert_eq!(codec.decode(&out, 1, 1).unwrap().data(), &[256]);
}

#[cfg(feature = "color-jpeg")]
#[test]
fn baseline_input_is_accepted_by_extended_receiver() {
    let mut bytes = vec![];
    codec_by_name("jpeg-baseline")
        .unwrap()
        .encode(&GrayImage::new(11, 7, 128), &mut bytes)
        .unwrap();
    assert_eq!(
        decode_frame(&bytes, 11, 7, JPEG_EXTENDED).unwrap(),
        vec![128; 77]
    );
}

/// Requires libjpeg-turbo 3.x with 12-bit support.
#[test]
fn compare_with_libjpeg_turbo() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    fn run(name: &str, args: &[&str], bytes: &[u8]) -> Vec<u8> {
        let mut child = Command::new(name)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{name} failed");
        output.stdout
    }
    for bits in [8u8, 12] {
        let max = (1u16 << bits) - 1;
        let image = RgbImage::from_data(
            19,
            13,
            (0..19 * 13u16)
                .map(|i| {
                    [
                        i.wrapping_mul(137) & max,
                        i.wrapping_mul(811) & max,
                        max - i,
                    ]
                })
                .collect(),
        )
        .unwrap();
        // Adobe CMYK stores complemented samples. With no K, djpeg's
        // RGB output is the complement of the decoded C, M and Y inks.
        let inks = Image::from_data(
            19,
            13,
            image.data().iter().map(|&[c, m, y]| [c, m, y, 0]).collect(),
        )
        .unwrap();
        for mode in [
            CmykColor::Cmyk,
            CmykColor::Ycck444,
            CmykColor::Ycck422,
            CmykColor::Ycck420,
            CmykColor::Ycck440,
            CmykColor::Ycck411,
            CmykColor::Ycck441,
        ] {
            let bytes = encode_cmyk(&inks, bits, 100, JPEG_EXTENDED, mode).unwrap();
            let decoded = decode_cmyk(&bytes, 19, 13).unwrap();
            let mut ppm = format!("P6\n19 13\n{max}\n").into_bytes();
            for &[c, m, y, k] in decoded.data() {
                assert_eq!(k, 0);
                for v in [c, m, y] {
                    if bits == 8 {
                        ppm.push((max - v) as u8);
                    } else {
                        ppm.extend_from_slice(&(max - v).to_be_bytes());
                    }
                }
            }
            let reference = run("djpeg", &["-dct", "int"], &bytes);
            assert!(
                ppm == reference,
                "{bits} {mode:?} {:?} != {:?}",
                &ppm[..25],
                &reference[..25]
            );
        }
        for (color, _) in COLORS {
            let bytes = encode_rgb(&image, bits, 92, color).unwrap();
            let reference = run("djpeg", &["-dct", "int"], &bytes);
            let header = format!("P6\n19 13\n{max}\n");
            let pixels = reference.strip_prefix(header.as_bytes()).unwrap();
            let decoded = decode_rgb(&bytes, 19, 13).unwrap();
            let mut actual = Vec::new();
            for &v in decoded.data().iter().flatten() {
                if bits == 8 {
                    actual.push(u8::try_from(v).unwrap());
                } else {
                    actual.extend_from_slice(&v.to_be_bytes());
                }
            }
            assert!(actual == pixels, "{bits} {color:?} differs from djpeg");
        }
        for (color, sampling) in COLORS {
            let photo = match color {
                Color::Rgb => "RGB",
                Color::Ycbcr444 => "YBR_FULL",
                _ => "YBR_FULL_422",
            };
            let max = (1u16 << bits) - 1;
            let mut ppm = format!("P6\n19 13\n{max}\n").into_bytes();
            let start = ppm.len();
            for i in 0..19 * 13 * 3 {
                let v = (i as u16).wrapping_mul(113) & max;
                if bits == 8 {
                    ppm.push(v as u8);
                } else {
                    ppm.extend_from_slice(&v.to_be_bytes());
                }
            }
            let precision = bits.to_string();
            if photo == "RGB" {
                let lossless = run("cjpeg", &["-precision", &precision, "-lossless", "4"], &ppm);
                let decoded = decode_rgb(&lossless, 19, 13).unwrap();
                assert!(decoded
                    .data()
                    .iter()
                    .flatten()
                    .copied()
                    .enumerate()
                    .all(|(i, v)| v == ((i as u16).wrapping_mul(113) & max)));
            }
            let mut args = vec!["-precision", &precision, "-quality", "7", "-restart", "1B"];
            let factors = format!("{}x{},1x1,1x1", sampling >> 4, sampling & 15);
            if photo == "RGB" {
                args.push("-rgb");
            } else {
                args.extend(["-sample", &factors]);
            }
            let encoded = run("cjpeg", &args, &ppm);
            assert_eq!(
                sniff_codec(&encoded).unwrap().transfer_syntax_uid(),
                JPEG_EXTENDED
            );
            let sof = encoded.windows(2).position(|p| p == [0xff, 0xc1]).unwrap();
            assert_eq!(encoded[sof + 4], bits);
            assert_eq!(encoded[sof + 11], sampling);
            let reference = run("djpeg", &["-dct", "int"], &encoded);
            assert_eq!(reference.len(), ppm.len());
            assert_eq!(&reference[..start], &ppm[..start]);
            let mut ds = color_dataset(encoded, bits, photo);
            let rgb = ds.rgb_frame(0).unwrap();
            for (v, bytes) in rgb
                .data()
                .iter()
                .flatten()
                .zip(reference[start..].chunks_exact(if bits == 8 { 1 } else { 2 }))
            {
                let expected = if bits == 8 {
                    u16::from(bytes[0])
                } else {
                    u16::from_be_bytes([bytes[0], bytes[1]])
                };
                assert!(
                    v.abs_diff(expected) <= u16::from(photo != "RGB"),
                    "{color:?} {bits}: {v} vs {expected}"
                );
            }
            ds.put_u16(tag::BITS_STORED, Vr::US, 7);
            assert!(ds.rgb_frame(0).is_err());
        }
    }
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let samples: Vec<_> = (0..39 * 27u32)
            .map(|i| ((i * 119 + i * i * 3) as u16) & max)
            .collect();
        let pgm = |pixels: &[u16]| {
            let mut data = format!("P5\n39 27\n{max}\n").into_bytes();
            for &v in pixels {
                if bits == 8 {
                    data.push(v as u8);
                } else {
                    data.extend_from_slice(&v.to_be_bytes());
                }
            }
            data
        };
        use dicos::transfer::*;
        let img = GrayImage::from_data(39, 27, samples).unwrap();
        let precision = bits.to_string();
        for uid in [
            JPEG_EXTENDED,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            let mut args = vec!["-precision", &precision, "-quality", "7", "-restart", "2B"];
            if matches!(
                uid,
                JPEG_EXTENDED_ARITHMETIC
                    | JPEG_SPECTRAL_SELECTION_ARITHMETIC
                    | JPEG_FULL_PROGRESSION_ARITHMETIC
            ) {
                args.push("-arithmetic");
            }
            if matches!(
                uid,
                JPEG_FULL_PROGRESSION | JPEG_FULL_PROGRESSION_ARITHMETIC
            ) {
                args.push("-progressive");
            }
            if matches!(
                uid,
                JPEG_SPECTRAL_SELECTION | JPEG_SPECTRAL_SELECTION_ARITHMETIC
            ) {
                args.extend([
                    "-scans",
                    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/spectral.scans"),
                ]);
            }
            let encoded = run("cjpeg", &args, &pgm(img.data()));
            let mut ds = Dataset::new();
            ds.set_jpeg_dct_frames(std::slice::from_ref(&img), bits, 92, uid)
                .unwrap();
            let ours = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
            use dicos::jpeg_markers::{read_quantization_tables, visit_scans};
            let mut options = dicos::jpeg_extended::DctOptions::new(bits, 92);
            options.restart_interval = 2;
            let table = read_quantization_tables(&encoded).unwrap()[0].unwrap();
            options.quant_tables = Some([table; 2]);
            let custom = options.encode_gray(&img, uid).unwrap();
            assert_eq!(read_quantization_tables(&custom).unwrap()[0], Some(table));
            for data in [encoded.as_slice(), custom.as_slice()] {
                visit_scans(data, |scan| {
                    assert_eq!(scan.restart_interval, 2);
                    assert_eq!(scan.components().len(), 1);
                    assert!(scan.entropy.windows(2).any(|w| w == [255, 208]));
                })
                .unwrap();
            }
            for data in [encoded.as_slice(), ours, custom.as_slice()] {
                assert_eq!(sniff_codec(data).unwrap().transfer_syntax_uid(), uid);
                let actual = decode_frame(data, 39, 27, uid).unwrap();
                let expected = run("djpeg", &["-dct", "int"], data);
                assert!(
                    pgm(&actual) == expected,
                    "{uid} {bits}-bit samples disagree with djpeg"
                );
            }
        }
    }
}

fn color_dataset(data: Vec<u8>, bits: u8, photo: &str) -> Dataset {
    use dicos::{Element, PixelData, Value};
    let mut ds = Dataset::new();
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, JPEG_EXTENDED);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
    for (key, value) in [
        (tag::ROWS, 13),
        (tag::COLUMNS, 19),
        (tag::SAMPLES_PER_PIXEL, 3),
        (tag::PLANAR_CONFIGURATION, 0),
        (tag::BITS_ALLOCATED, u16::from(bits.next_multiple_of(8))),
        (tag::BITS_STORED, u16::from(bits)),
    ] {
        ds.put_u16(key, Vr::US, value);
    }
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(vec![data], vec![])),
    ));
    ds
}

#[test]
fn extended_color_respects_photometric_interpretation() {
    for bits in [8, 12] {
        let source = [17u16, 77, 230];
        let bytes = encode_rgb(&RgbImage::new(19, 13, source), bits, 100, Color::Rgb).unwrap();
        if bits == 8 {
            let mut baseline = bytes.clone();
            let sof = baseline.windows(2).position(|p| p == [0xff, 0xc1]).unwrap();
            baseline[sof + 1] = 0xc0;
            let rgb = color_dataset(baseline, bits, "RGB").rgb_frame(0).unwrap();
            assert!(rgb.data().iter().all(|p| p == &source));
        }
        assert!(decode_frame(&bytes, 19, 13, JPEG_EXTENDED).is_err());
        let ds = color_dataset(bytes, bits, "RGB");
        let mut file = Vec::new();
        dicos::write(&mut file, &ds).unwrap();
        let rgb = dicos::parse(file.as_slice()).unwrap().rgb_frame(0).unwrap();
        assert!(rgb.data().iter().all(|p| p == &source));
    }
}

#[test]
fn conflicting_gray_precision_does_not_truncate_decoded_samples() {
    let mut ds = Dataset::new();
    ds.set_jpeg_extended_frames(&[GrayImage::new(8, 8, 3000)], 12, 95)
        .unwrap();
    assert_eq!(ds.gray_frame(0).unwrap().data(), [3000; 64]);
    ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
    ds.put_u16(tag::BITS_STORED, Vr::US, 8);
    ds.put_u16(tag::HIGH_BIT, Vr::US, 7);
    assert!(ds.gray_frame(0).is_err());
}

const COLORS: [(Color, u8); 9] = [
    (Color::Rgb, 0x11),
    (Color::Ycbcr444, 0x11),
    (Color::Ycbcr422, 0x21),
    (Color::Ycbcr420, 0x22),
    (Color::Ycbcr440, 0x12),
    (Color::Ycbcr411, 0x41),
    (Color::Ycbcr441, 0x14),
    (Color::Ycbcr410, 0x42),
    (Color::Ycbcr24, 0x24),
];

#[test]
fn standalone_color_sampling_and_precision() {
    for bits in [8, 12] {
        let pixel = [13, (1 << bits) - 1, 91];
        for (color, sampling) in COLORS {
            for (w, h) in [(1, 1), (19, 13)] {
                let image = RgbImage::new(w, h, pixel);
                let data = encode_rgb(&image, bits, 100, color).unwrap();
                let start = data.windows(2).position(|v| v == [0xff, 0xc1]).unwrap();
                assert_eq!(data[start + 4], bits);
                assert_eq!(data[start + 9], 3);
                assert_eq!(data[start + 11], sampling);
                assert_eq!(data[start + 14], 0x11);
                assert_eq!(data[start + 17], 0x11);
                let decoded = decode_rgb(&data, w, h).unwrap();
                assert!(
                    decoded
                        .data()
                        .iter()
                        .all(|p| p.iter().zip(pixel).all(|(a, b)| a.abs_diff(b) <= 1)),
                    "{bits} {color:?} {:?}",
                    decoded.data()[0]
                );
                assert!(decode_rgb(&data, w + 1, h).is_err());
                assert!(decode_rgb(&data[..start], w, h).is_err());
            }
        }
    }
}

#[test]
fn standalone_color_rejects_invalid_input() {
    let image = RgbImage::new(1, 1, [0, 256, 0]);
    for (bits, quality) in [(8, 90), (10, 90), (12, 0), (12, 101), (32, 90)] {
        assert!(encode_rgb(&image, bits, quality, Color::Rgb).is_err());
    }
    assert!(encode_rgb(&RgbImage::new(1, 1, [4096, 0, 0]), 12, 100, Color::Ycbcr420).is_err());
    assert!(encode_rgb(&RgbImage::new(0, 1, [0; 3]), 8, 90, Color::Rgb).is_err());
}

#[test]
fn two_and_four_channel_dct_processes() {
    use dicos::transfer::*;
    for uid in [
        JPEG_BASELINE,
        JPEG_EXTENDED,
        JPEG_EXTENDED_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION,
        JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC,
    ] {
        for bits in [8, 12] {
            let max = (1u16 << bits) - 1;
            let pair = Image::new(19, 13, [13, max - 17]);
            let cmyk = Image::new(19, 13, [10, max - 13, 97, max / 2]);
            if uid == JPEG_BASELINE && bits == 12 {
                assert!(encode_pair(&pair, bits, 90, uid).is_err());
                assert!(encode_cmyk(&cmyk, bits, 90, uid, CmykColor::Cmyk).is_err());
                continue;
            }
            let data = encode_pair(&pair, bits, 100, uid).unwrap();
            assert_eq!(decode_pair(&data, 19, 13).unwrap(), pair);
            assert!(decode_cmyk(&data, 19, 13).is_err());
            assert!(decode_rgb(&data, 19, 13).is_err());
            for mode in [
                CmykColor::Cmyk,
                CmykColor::Ycck444,
                CmykColor::Ycck422,
                CmykColor::Ycck420,
                CmykColor::Ycck440,
                CmykColor::Ycck411,
                CmykColor::Ycck441,
            ] {
                let data = encode_cmyk(&cmyk, bits, 100, uid, mode)
                    .unwrap_or_else(|e| panic!("{uid} {bits} {mode:?}: {e}"));
                let actual = decode_cmyk(&data, 19, 13)
                    .unwrap_or_else(|e| panic!("{uid} {bits} {mode:?}: {e}"));
                assert!(
                    actual
                        .data()
                        .iter()
                        .flatten()
                        .zip(cmyk.data().iter().flatten())
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "{uid} {bits} {mode:?} {:?}",
                    actual.data()[0]
                );
                assert!(decode_pair(&data, 19, 13).is_err());
                assert!(decode_cmyk(&data, 18, 13).is_err());
            }
        }
    }
    assert!(encode_pair(&Image::new(1, 1, [0, 256]), 8, 90, JPEG_BASELINE).is_err());
    assert!(encode_pair(&Image::new(1, 1, [0, 0]), 8, 90, JPEG_LOSSLESS).is_err());
    assert!(encode_cmyk(
        &Image::new(1, 1, [0, 4096, 0, 0]),
        12,
        90,
        JPEG_EXTENDED,
        CmykColor::Cmyk
    )
    .is_err());
    let low = encode_cmyk(
        &Image::new(1, 1, [0; 4]),
        8,
        1,
        JPEG_BASELINE,
        CmykColor::Cmyk,
    )
    .unwrap();
    assert!(low.windows(2).any(|b| b == [0xff, 0xc0]));
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES"]
fn public_adobe_ycck() {
    let fixtures =
        std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").expect("see README"));
    let data = std::fs::read(fixtures.join("pillow/pil_sample_cmyk.jpg")).unwrap();
    // Pillow's Photoshop fixture has red in the upper left and black
    // in the lower right. APP14 inversion applies to all four channels.
    let image = decode_cmyk(&data, 100, 100).unwrap();
    let [c, m, y, k] = image.pixel(0, 0);
    assert_eq!([c, k], [0, 0]);
    assert!(m > 204 && y > 204);
    assert!(image.pixel(99, 99)[3] > 229);
    use dicos::jpeg_extended::{DctDecodeOptions, DctMethod, DctRegion};
    for method in [DctMethod::Fast, DctMethod::Float] {
        let opts = DctDecodeOptions {
            method,
            ..Default::default()
        };
        let full = opts.decode_cmyk(&data, 100, 100).unwrap();
        let region = DctRegion {
            x: 29,
            y: 33,
            width: 40,
            height: 20,
        };
        let crop = opts.decode_cmyk_region(&data, 100, 100, region).unwrap();
        for y in 0..region.height {
            for x in 0..region.width {
                assert_eq!(crop.pixel(x, y), full.pixel(x + region.x, y + region.y));
            }
        }
        // Scalar libjpeg-turbo 3.2.1 JCS_CMYK, inverted to ink amounts.
        // The fast transform differs from the accurate one by 26 on K here.
        if method == DctMethod::Fast {
            assert_eq!(full.pixel(10, 44), [16, 242, 231, 26]);
            assert_eq!(full.pixel(60, 24), [251, 209, 210, 237]);
        } else {
            for (a, b) in full.pixel(60, 24).into_iter().zip([245, 211, 210, 230]) {
                assert!(a.abs_diff(b) <= 2);
            }
        }
    }
}

#[test]
fn independent_lossless_channels() {
    for precision in 2..=16 {
        let mut opts = dicos::jpeg_extended::LosslessOptions::new(precision);
        opts.predictor = (precision % 7) as u8 + 1;
        opts.restart_rows = 2;
        let mask = u16::MAX >> (16 - precision);
        for shift in [0, 1] {
            opts.point_transform = shift;
            let values = (0..19 * 7u16).map(|i| (i.wrapping_mul(401) << shift) & mask);
            let pair = Image::from_data(19, 7, values.clone().map(|v| [0, v]).collect()).unwrap();
            let cmyk = Image::from_data(
                19,
                7,
                values
                    .map(|v| [v, 0, v.wrapping_mul(13) & mask, v.wrapping_mul(3) & mask])
                    .collect(),
            )
            .unwrap();
            assert_eq!(
                decode_pair(&opts.encode_pair(&pair).unwrap(), 19, 7).unwrap(),
                pair
            );
            assert_eq!(
                decode_cmyk(&opts.encode_cmyk(&cmyk).unwrap(), 19, 7).unwrap(),
                cmyk
            );
        }
    }
    let opts = dicos::jpeg_extended::LosslessOptions::new(12);
    assert!(opts
        .encode_cmyk(&Image::new(2, 2, [0, 0, 4096, 0]))
        .is_err());
}

#[test]
fn extended_color_preserves_spatial_gradients_but_dataset_output_is_gray_only() {
    // Cross multiple MCUs even at 4:1:1, ending on partial blocks in both axes.
    for bits in [8, 12] {
        let scale = 1u16 << (bits - 8);
        let image = RgbImage::from_data(
            67,
            35,
            (0..35u16)
                .flat_map(|y| {
                    (0..67u16).map(move |x| {
                        [16 + 3 * x, 24 + 5 * y, 230 - 2 * x - 2 * y].map(|v| v * scale)
                    })
                })
                .collect(),
        )
        .unwrap();
        for (color, _) in COLORS {
            let data = encode_rgb(&image, bits, 100, color).unwrap();
            let decoded = decode_rgb(&data, 67, 35).unwrap();
            // Four-row chroma averaging spans a steeper green gradient than
            // four-column averaging. The djpeg comparison stays exact.
            let tolerance = match color {
                Color::Rgb => 1,
                Color::Ycbcr441 | Color::Ycbcr24 => 12 * scale,
                Color::Ycbcr410 => 10 * scale,
                _ => 8 * scale,
            };
            for (i, (actual, expected)) in decoded.data().iter().zip(image.data()).enumerate() {
                assert!(
                    actual
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| a.abs_diff(*b) <= tolerance),
                    "{bits} {color:?} pixel {i}: {actual:?} vs {expected:?}"
                );
            }
            let mut ds = Dataset::new();
            assert!(ds
                .set_legacy_jpeg_rgb_frames_with_color(
                    std::slice::from_ref(&image),
                    bits,
                    100,
                    JPEG_EXTENDED,
                    color
                )
                .is_err());
            assert_eq!(ds, Dataset::new());
        }
    }
}
