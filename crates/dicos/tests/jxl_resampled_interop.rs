#![cfg(feature = "jpeg-xl")]

use dicos::{img::Image, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlModularOptions};
use std::{fs, process::Command};

fn djxl(bytes: &[u8], flags: &[&str]) -> Vec<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!(
        "dicos-djxl-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("input.jxl");
    let output = dir.join("output.ppm");
    fs::write(&input, bytes).unwrap();
    let result = Command::new("djxl")
        .args(flags)
        .arg(&input)
        .arg(&output)
        .output();
    // djxl numbers each displayed frame when writing an animation to PPM.
    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ppm"))
        .collect();
    files.sort();
    let pixels = files.iter().map(|p| fs::read(p).unwrap()).collect();
    fs::remove_dir_all(&dir).unwrap();
    let result = result.expect("run djxl");
    assert!(
        result.status.success(),
        "djxl failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    pixels
}

fn animation_flags() -> &'static [&'static str] {
    // Older djxl releases always wrote every frame.
    let help = Command::new("djxl")
        .args(["-v", "-v", "-h"])
        .output()
        .expect("run djxl");
    if [&help.stdout, &help.stderr]
        .iter()
        .any(|s| String::from_utf8_lossy(s).contains("--output_frames"))
    {
        &["--output_frames"]
    } else {
        &[]
    }
}

#[test]
#[ignore = "requires the reference djxl command"]
fn nearest_animation_matches_original_in_libjxl() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 25,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    // Exercise all three custom kernels, a full-resolution frame between
    // reduced frames, and cells cropped at both canvas boundaries.
    let factors = [8, 1, 2, 4];
    let (width, height) = (2053u32, 17u32);
    let samples = factors.map(|factor| {
        let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
        [0, 53, 107].map(|offset| {
            let values = (0..w * h)
                .map(|i| (i * 17 + offset + factor) % 256)
                .collect();
            Image::from_data(w, h, values).unwrap()
        })
    });
    let frames = samples
        .iter()
        .zip(factors)
        .map(|(planes, factor)| (&planes[..], 1u32.into(), factor))
        .collect::<Vec<_>>();
    let encoded = JpegXlModularOptions::default()
        .encode_animation_nearest(timing, (width, height), &frames, depth, &[])
        .unwrap();
    let rendered = djxl(&encoded, animation_flags());
    assert_eq!(rendered.len(), frames.len());
    for ((planes, _, factor), ppm) in frames.into_iter().zip(rendered) {
        let (header, rgb) = ppm.split_at(ppm.len() - (width * height * 3) as usize);
        let fields: Vec<_> = std::str::from_utf8(header)
            .unwrap()
            .split_ascii_whitespace()
            .collect();
        assert_eq!(fields, ["P6", "2053", "17", "255"]);
        for (i, pixel) in rgb.chunks_exact(3).enumerate() {
            let x = i as u32 % width / factor;
            let y = i as u32 / width / factor;
            let source = (y * planes[0].width() + x) as usize;
            for c in 0..3 {
                assert_eq!(
                    pixel[c],
                    planes[c].data()[source] as u8,
                    "{factor}x pixel {i} channel {c}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires the reference djxl command"]
fn resampled_rgb_matches_libjxl() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let flags = animation_flags();
    let factors = [1, 2, 4, 8];
    let samples = factors.map(|factor| {
        // Odd dimensions and a partial second group even at 8x.
        let (w, h) = (2053u32.div_ceil(factor), 17u32.div_ceil(factor));
        [0, 53, 107].map(|offset| {
            let samples = (0..w * h).map(|i| (i * 17 + offset) % 256).collect();
            Image::from_data(w, h, samples).unwrap()
        })
    });
    let frames = factors
        .iter()
        .enumerate()
        .map(|(i, &factor)| (&samples[i][..], 1u32.into(), factor))
        .collect::<Vec<_>>();
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 25,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let options = JpegXlModularOptions::default();
    let animation = options
        .encode_animation_resampled(timing, (2053, 17), &frames, depth, &[])
        .unwrap();
    let rendered = djxl(&animation, flags);
    assert_eq!(rendered.len(), frames.len());
    let decoder = JpegXlDecoder::new_checked(&animation).unwrap();
    for (index, ((planes, _, factor), animated)) in frames.into_iter().zip(rendered).enumerate() {
        let data = options
            .encode_resampled((2053, 17), factor, planes, depth, &[])
            .unwrap();
        let still = djxl(&data, flags);
        assert_eq!(still.len(), 1);
        let ppm = &still[0];
        assert!(ppm == &animated, "animation differs at {factor}x");
        // Split by raster length so leading whitespace-valued pixels survive.
        let (header, rgb) = ppm.split_at(ppm.len() - 2053 * 17 * 3);
        let fields: Vec<_> = std::str::from_utf8(header)
            .unwrap()
            .split_ascii_whitespace()
            .collect();
        assert_eq!(fields, ["P6", "2053", "17", "255"]);
        let actual = JpegXlDecoder::new_checked(&data)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        assert_eq!((actual.width(), actual.height()), (2053, 17));
        let frame = decoder.rgba_frame(index).unwrap();
        assert!(
            actual.data() == frame.data(),
            "Rust animation differs at {factor}x"
        );
        for (i, (pixel, expected)) in actual.data().iter().zip(rgb.chunks_exact(3)).enumerate() {
            for c in 0..3 {
                // Allow a one-code difference at a rounding boundary.
                let value = (pixel[c] * 255.0).round() as u8;
                assert!(
                    value.abs_diff(expected[c]) <= 1,
                    "{factor}x pixel {i} channel {c}: {value} vs {}",
                    expected[c]
                );
            }
        }
    }
}

#[cfg(feature = "jpeg-xl-encode")]
#[test]
#[ignore = "requires the reference djxl command"]
fn perceptual_tone_and_xmp_preserve_reference_decode() {
    let mut tone = JpegXlModularOptions::default_tone_mapping();
    tone.min_nits = 0.125;
    tone.relative_to_max_display = true;
    tone.linear_below = 0.25;
    let image = Image::from_data(16, 16, vec![[29, 39, 99]; 256]).unwrap();
    let writer = dicos::JpegXlPerceptual::new(93).unwrap();
    let plain = writer.encode(&image, 8).unwrap();
    let tagged = writer
        .with_tone_mapping(&tone)
        .unwrap()
        .with_xmp(b"<test/>")
        .unwrap()
        .encode(&image, 8)
        .unwrap();
    let expected = djxl(&plain, &[]);
    assert_eq!(expected.len(), 1);
    assert_eq!(djxl(&tagged, &[]), expected);
}

#[cfg(feature = "jpeg-xl-encode")]
#[test]
#[ignore = "requires the reference djxl command"]
fn nearest_cells_match_original_in_libjxl() {
    for factor in [2, 4, 8] {
        let pixels = (0..57 * 43)
            .map(|i| {
                let id = (i % 57) / factor + 71 * ((i / 57) / factor);
                [(id * 41 % 256) as u16; 3]
            })
            .collect();
        let image = Image::from_data(57, 43, pixels).unwrap();
        let data = dicos::encode_jpeg_xl_with_upsampling(&image, 8).unwrap();
        let files = djxl(&data, &[]);
        assert_eq!(files.len(), 1);
        let raster = &files[0][files[0].len() - 57 * 43 * 3..];
        assert!(
            raster
                .iter()
                .copied()
                .eq(image.data().as_flattened().iter().map(|&v| v as u8)),
            "{factor}x"
        );
    }
}
