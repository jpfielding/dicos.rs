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
            for (restart, optimize) in [(0, false), (1, true), (3, false), (0, true)] {
                let mut ds = Dataset::new();
                ds.set_dicos_identity(DicosStorage::Ct, "2.25.12", "2.25.13")
                    .unwrap();
                let mut opts = JpegBaselineOptions::new(quality);
                opts.optimize_huffman = optimize;
                opts.restart_interval = restart;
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
