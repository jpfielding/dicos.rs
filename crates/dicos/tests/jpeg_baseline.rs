#![cfg(feature = "color-jpeg")]

use dicos::{
    codec_registry::sniff_codec, transfer::JPEG_BASELINE, Dataset, GrayImage, JpegBaselineColor,
    RgbImage,
};

fn assert_baseline(ds: &Dataset, quality: u8) {
    let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert_eq!(ds.transfer_syntax().uid(), JPEG_BASELINE);
    assert_eq!(
        sniff_codec(data).map(|codec| codec.transfer_syntax_uid()),
        Some(JPEG_BASELINE),
        "quality {quality}"
    );
}

#[test]
fn restart_bands_match_uninterrupted_scan() {
    // 33 x 33 grayscale MCUs exceed oxiarc's 256-MCU parallel threshold.
    let pixels = (0..257 * 259)
        .map(|i| ((i * 37 + i / 257) % 256) as u16)
        .collect();
    let gray = [GrayImage::from_data(257, 259, pixels).unwrap()];
    let decode = |rows| {
        let mut opts = dicos::JpegBaselineOptions::new(90);
        opts.restart_rows = rows;
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_frames_with_options(&gray, &opts)
            .unwrap();
        ds.gray_frame(0).unwrap()
    };
    assert_eq!(decode(1), decode(0));
}

#[test]
fn subsampled_restart_bands_match_uninterrupted_scan() {
    use dicos::{JpegBaselineOptions, JpegBaselineSampling};

    // 17 x 17 MCUs at 4:2:0. Both edges are partial, and the 17th
    // row forms a short final interval when restarting every two rows.
    let pixels = (0..257 * 259)
        .map(|i| {
            let (x, y) = (i % 257, i / 257);
            [x + 3 * y, 17 * x + y, 5 * x + 11 * y].map(|v| (v % 256) as u16)
        })
        .collect();
    let frames = [RgbImage::from_data(257, 259, pixels).unwrap()];
    let decode = |rows| {
        let mut opts = JpegBaselineOptions::new(90);
        opts.sampling = JpegBaselineSampling::S420;
        opts.restart_rows = rows;
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_rgb_frames_with_options(&frames, JpegBaselineColor::YbrFull422, &opts)
            .unwrap();
        let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let markers = frame
            .windows(2)
            .filter(|m| m[0] == 0xff && (0xd0..=0xd7).contains(&m[1]))
            .count();
        assert_eq!(markers, if rows == 0 { 0 } else { 8 });
        ds.rgb_frame(0).unwrap()
    };
    assert_eq!(decode(2), decode(0));
}

#[test]
fn every_quality_emits_baseline_gray() {
    let gray = GrayImage::new(9, 7, 42);
    for quality in 1..=100 {
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_frames(std::slice::from_ref(&gray), quality)
            .unwrap();
        assert_baseline(&ds, quality);
        assert_eq!(ds.gray_frame(0).unwrap().num_pixels(), 63);
    }
}

#[test]
fn every_quality_emits_baseline_color() {
    let frame = RgbImage::new(9, 7, [42, 119, 233]);
    for color in [JpegBaselineColor::Rgb, JpegBaselineColor::YbrFull422] {
        for quality in 1..=100 {
            let mut ds = Dataset::new();
            ds.set_jpeg_baseline_rgb_frames_with_color(
                std::slice::from_ref(&frame),
                quality,
                color,
            )
            .unwrap();
            assert_baseline(&ds, quality);
            assert_eq!(ds.rgb_frame(0).unwrap().num_pixels(), 63);
        }
    }
}

fn jpeg_tool(program: &str, args: &[&str], data: &[u8]) -> Vec<u8> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    output.stdout
}

fn djpeg(data: &[u8], channels: usize, samples: &[u16]) {
    let output = jpeg_tool("djpeg", &["-dct", "int"], data);
    let kind = if channels == 1 { "P5" } else { "P6" };
    let header = format!("{kind}\n33 19\n255\n");
    let reference = output.strip_prefix(header.as_bytes()).unwrap();
    assert_eq!(reference.len(), samples.len());
    let peak = reference
        .iter()
        .zip(samples)
        .map(|(&a, &b)| u16::from(a).abs_diff(b))
        .max()
        .unwrap();
    assert!(peak <= 1, "djpeg peak error {peak}");
}

#[test]
fn restart_markers_and_optimized_tables() {
    use dicos::{DicosStorage, JpegBaselineOptions};
    let gray = [GrayImage::from_data(33, 19, (0..33 * 19).map(|i| i * 7 % 256).collect()).unwrap()];
    let color = [RgbImage::from_data(
        33,
        19,
        gray[0]
            .data()
            .iter()
            .map(|&v| [v, v / 2, 255 - v])
            .collect(),
    )
    .unwrap()];
    for quality in [1, 90] {
        for layout in 0..4 {
            let mut expected = None;
            let mut standard_size = 0;
            for (restart, optimize, rows) in [
                (0, false, 0),
                (1, true, 0),
                (3, false, 0),
                (0, true, 0),
                (if layout < 2 { 5 } else { 3 }, true, 1),
            ] {
                let mut ds = Dataset::new();
                ds.set_dicos_identity(DicosStorage::Ct, "2.25.12", "2.25.13")
                    .unwrap();
                let mut opts = JpegBaselineOptions::new(quality);
                opts.optimize_huffman = optimize;
                opts.restart_interval = if rows == 0 { restart } else { 0 };
                opts.restart_rows = rows;
                match layout {
                    0 => ds.set_jpeg_baseline_frames_with_options(&gray, &opts),
                    1 => ds.set_jpeg_baseline_rgb_frames_with_options(
                        &color,
                        JpegBaselineColor::Rgb,
                        &opts,
                    ),
                    2 => ds.set_jpeg_baseline_rgb_frames_with_options(
                        &color,
                        JpegBaselineColor::YbrFull422,
                        &opts,
                    ),
                    _ => ds.set_jpeg_baseline_ybr_frames_with_options(&color, &opts),
                }
                .unwrap();
                assert_baseline(&ds, quality);
                ds.validate_dicos_file().unwrap();
                let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
                if restart == 0 {
                    if optimize {
                        assert!(data.len() < standard_size);
                    } else {
                        standard_size = data.len();
                    }
                }
                let dri = data.windows(6).find(|v| v[..4] == [0xff, 0xdd, 0, 4]);
                assert_eq!(
                    dri.map(|v| u16::from_be_bytes([v[4], v[5]])),
                    (restart != 0).then_some(restart)
                );
                let markers = data
                    .windows(2)
                    .filter(|m| m[0] == 0xff && (0xd0..=0xd7).contains(&m[1]))
                    .map(|m| m[1]);
                // 33 x 19 spans 5 x 3 grayscale/RGB or 3 x 3 YBR 4:2:2 MCUs.
                let mcus = if layout < 2 { 15 } else { 9 };
                let count = (mcus - 1u16).checked_div(restart).unwrap_or(0);
                assert!(markers.eq((0..count).map(|i| 0xd0 + i as u8 % 8)));
                let pixels = if layout == 0 {
                    ds.gray_frame(0).unwrap().into_data()
                } else {
                    ds.rgb_frame(0).unwrap().into_data().into_flattened()
                };
                if optimize && restart == 1 && std::env::var_os("DICOS_INTEROP").is_some() {
                    djpeg(data, if layout == 0 { 1 } else { 3 }, &pixels);
                }
                if let Some(reference) = &expected {
                    assert_eq!(reference, &pixels);
                } else {
                    expected = Some(pixels);
                }
            }
        }
    }
}

#[test]
fn libjpeg_baseline_sampling_factors() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    use dicos::{tag, Element, PixelData, Value, Vr};
    let mut ppm = b"P6\n33 19\n255\n".to_vec();
    ppm.extend((0..33 * 19).flat_map(|i| {
        let v = (i * 7) as u8;
        [v, v / 2, 255 - v]
    }));
    let mut ds = Dataset::new();
    ds.set_jpeg_baseline_rgb_frames(&[RgbImage::new(33, 19, [0; 3])], 90)
        .unwrap();
    for sampling in ["1x1", "1x2", "2x1", "2x2", "4x1", "1x4"] {
        let data = jpeg_tool(
            "cjpeg",
            &[
                "-baseline",
                "-optimize",
                "-restart",
                "2B",
                "-sample",
                sampling,
            ],
            &ppm,
        );
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![data], vec![])),
        ));
        let actual = ds.rgb_frame(0).unwrap();
        let stream = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        djpeg(stream, 3, actual.data().as_flattened());
    }
}

#[test]
fn encoder_sampling_factors() {
    use dicos::{JpegBaselineOptions, JpegBaselineSampling::*};
    let frames = [RgbImage::from_data(
        33,
        19,
        (0..33 * 19)
            .map(|i| {
                let v = i * 7 % 256;
                [v, v / 2, 255 - v]
            })
            .collect(),
    )
    .unwrap()];
    assert_eq!(JpegBaselineOptions::default().sampling, S422);
    for (sampling, factors) in [
        (S444, 0x11),
        (S422, 0x21),
        (S420, 0x22),
        (S440, 0x12),
        (S411, 0x41),
        (S441, 0x14),
        (S410, 0x42),
        (S24, 0x24),
    ] {
        let mut opts = JpegBaselineOptions::new(90);
        opts.sampling = sampling;
        opts.optimize_huffman = true;
        opts.restart_interval = 2;
        for direct in [false, true] {
            let mut ds = Dataset::new();
            if direct {
                ds.set_jpeg_baseline_ybr_frames_with_options(&frames, &opts)
                    .unwrap();
            } else {
                ds.set_jpeg_baseline_rgb_frames_with_options(
                    &frames,
                    JpegBaselineColor::YbrFull422,
                    &opts,
                )
                .unwrap();
            }
            assert_baseline(&ds, opts.quality);
            let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
            let sof = data
                .windows(19)
                .find(|s| s[..4] == [0xff, 0xc0, 0, 17])
                .unwrap();
            assert_eq!([sof[11], sof[14], sof[17]], [factors, 0x11, 0x11]);
            let actual = ds.rgb_frame(0).unwrap();
            if std::env::var_os("DICOS_INTEROP").is_some() {
                djpeg(data, 3, actual.data().as_flattened());
            }
        }
    }
}

#[test]
fn quality_changes_quantization_and_reconstruction() {
    let pixels = (0..256).map(|i| ((i * 67 + i / 9) % 256) as u16).collect();
    let original = GrayImage::from_data(16, 16, pixels).unwrap();
    let measure = |quality| {
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_frames(std::slice::from_ref(&original), quality)
            .unwrap();
        let bytes = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let dqt = bytes.windows(2).position(|p| p == [255, 219]).unwrap();
        assert_eq!(bytes[dqt + 4], 0);
        let table_sum: u32 = bytes[dqt + 5..dqt + 69].iter().map(|&x| u32::from(x)).sum();
        let decoded = ds.gray_frame(0).unwrap();
        let error: u32 = decoded
            .data()
            .iter()
            .zip(original.data())
            .map(|(&a, &b)| u32::from(a.abs_diff(b)))
            .sum();
        (table_sum, error)
    };
    let low = measure(10);
    let high = measure(95);
    assert!(low.0 > high.0 && low.1 > high.1);
}

#[test]
fn explicit_quantizers_are_verbatim_in_zigzag_order() {
    use dicos::JpegBaselineOptions;
    let luma = std::array::from_fn(|i| i as u8 + 1);
    let chroma = [255; 64];
    let gray = [GrayImage::new(9, 7, 42)];
    let color = [RgbImage::new(9, 7, [42, 119, 233])];
    for layout in 0..4 {
        let encode = |quality| {
            let mut opts = JpegBaselineOptions::new(quality);
            opts.quant_tables = Some([luma, chroma]);
            let mut ds = Dataset::new();
            match layout {
                0 => ds.set_jpeg_baseline_frames_with_options(&gray, &opts),
                1 => ds.set_jpeg_baseline_rgb_frames_with_options(
                    &color,
                    JpegBaselineColor::Rgb,
                    &opts,
                ),
                2 => ds.set_jpeg_baseline_rgb_frames_with_options(
                    &color,
                    JpegBaselineColor::YbrFull422,
                    &opts,
                ),
                _ => ds.set_jpeg_baseline_ybr_frames_with_options(&color, &opts),
            }
            .unwrap();
            assert_baseline(&ds, quality);
            if layout == 0 {
                assert_eq!(ds.gray_frame(0).unwrap().num_pixels(), 63);
            } else {
                assert_eq!(ds.rgb_frame(0).unwrap().num_pixels(), 63);
            }
            ds.pixel_data()
                .unwrap()
                .encapsulated_frame(0)
                .unwrap()
                .to_vec()
        };
        let data = encode(1);
        assert_eq!(data, encode(100));
        let dqt = data.windows(2).position(|p| p == [255, 219]).unwrap();
        assert_eq!(&data[dqt + 4..dqt + 11], &[0, 1, 2, 9, 17, 10, 3]);
        assert_eq!(
            data.windows(65).any(|p| p[0] == 1 && p[1..] == chroma),
            layout >= 2
        );
    }
}

#[test]
fn invalid_explicit_quantizers_and_quality_are_rejected() {
    let gray = [GrayImage::new(8, 8, 42)];
    for (quality, invalid_slot) in [(90, Some(0usize)), (90, Some(1)), (0, None), (101, None)] {
        let mut opts = dicos::JpegBaselineOptions::new(quality);
        let mut tables = [[1; 64]; 2];
        if let Some(slot) = invalid_slot {
            tables[slot][63] = 0;
        }
        opts.quant_tables = Some(tables);
        let mut ds = Dataset::new();
        assert!(ds
            .set_jpeg_baseline_frames_with_options(&gray, &opts)
            .is_err());
        assert!(ds.pixel_data().is_none());
    }
}

#[test]
fn metadata_is_written_to_every_baseline_frame() {
    let opts = dicos::JpegBaselineOptions::default();
    let mut metadata = dicos::jpeg_markers::Metadata::new();
    metadata.add_marker(0xfe, b"frame comment").unwrap();
    let profile = vec![42; 70000];
    metadata.add_icc_profile(&profile).unwrap();
    let mut ds = Dataset::new();
    let check = |ds: &Dataset| {
        for i in 0..2 {
            assert_eq!(
                ds.jpeg_icc_profile(i).unwrap().as_deref(),
                Some(profile.as_slice())
            );
            let data = ds.pixel_data().unwrap().encapsulated_frame(i).unwrap();
            let mut comments = vec![];
            dicos::jpeg_markers::visit_markers(data, |code, body| {
                if code == 0xfe {
                    comments.push(body);
                }
            })
            .unwrap();
            assert_eq!(comments, [b"frame comment"]);
        }
    };
    let gray = [GrayImage::new(8, 8, 22), GrayImage::new(8, 8, 77)];
    ds.set_jpeg_baseline_frames_with_metadata(&gray, &opts, &metadata)
        .unwrap();
    check(&ds);
    let rgb = [
        RgbImage::new(8, 8, [22, 33, 44]),
        RgbImage::new(8, 8, [77, 88, 99]),
    ];
    ds.set_jpeg_baseline_rgb_frames_with_metadata(&rgb, JpegBaselineColor::Rgb, &opts, &metadata)
        .unwrap();
    check(&ds);
    ds.set_jpeg_baseline_ybr_frames_with_metadata(&rgb, &opts, &metadata)
        .unwrap();
    check(&ds);
}
