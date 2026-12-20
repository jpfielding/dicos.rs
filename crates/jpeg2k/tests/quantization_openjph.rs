#![cfg(feature = "encode")]
//! Compare encoded step fields with OpenJPH, independent of entropy coding.
use jpeg2k::{Quantization, QuantizationStep, VisualComponent};
use std::{fs, process::Command};

fn check(rgb: bool, levels: u8, option: &str, value: f32) {
    let dir = std::env::temp_dir().join(format!("dicos-qcd-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (file, format, channels) = if rgb {
        ("in.ppm", "P6", 3)
    } else {
        ("in.pgm", "P5", 1)
    };
    let mut input = format!("{format}\n64 64\n255\n").into_bytes();
    input.resize(input.len() + 64 * 64 * channels, 128);
    fs::write(dir.join(file), input).unwrap();
    let output = Command::new("ojph_compress")
        .current_dir(&dir)
        .args(["-i", file, "-o", "out.j2c", "-num_decomps"])
        .arg(levels.to_string())
        .arg(option)
        .arg(value.to_string())
        .output();
    let data = fs::read(dir.join("out.j2c"));
    fs::remove_dir_all(&dir).unwrap();
    let output = output.expect("run ojph_compress");
    assert!(output.status.success(), "{output:?}");
    let data = data.unwrap();

    let reference = tables(&data, channels, levels);
    if option == "-qfactor" && rgb {
        assert!(reference[2].is_some() && reference[3].is_some());
        let mut options = jpeg2k::Jpeg2kOptions::default();
        options.precision = 8;
        options.num_decomp_levels = levels;
        options.guard_bits = Some(1);
        options.set_rgb_quality_factor(value).unwrap();
        for ht in [false, true] {
            if ht && !cfg!(feature = "htj2k") {
                continue;
            }
            options.high_throughput = ht;
            let mut encoded = Vec::new();
            jpeg2k::encode_rgb(&[[128; 3]; 64 * 64], 64, 64, &options, &mut encoded).unwrap();
            let actual = tables(&encoded, channels, levels);
            // A redundant QCC for luma may be omitted.
            for i in 0..=channels {
                assert_eq!(
                    actual[i].or(actual[0]),
                    reference[i].or(reference[0]),
                    "qfactor {value}, {levels} levels, HT {ht}, table {i}"
                );
            }
        }
    }

    for (table, fields) in reference.into_iter().enumerate() {
        let Some(fields) = fields else { continue };
        let index = table.saturating_sub(1);
        let steps = fields[1..]
            .chunks_exact(2)
            .map(|pair| QuantizationStep {
                exponent: pair[0] >> 3,
                mantissa: u16::from_be_bytes([pair[0], pair[1]]) & 0x7ff,
            })
            .collect();
        let actual = if option == "-qstep" {
            Quantization::from_step_size(value, levels)
        } else {
            let component = match index {
                0 => VisualComponent::Luma,
                1 => VisualComponent::Cb,
                _ => VisualComponent::Cr,
            };
            Quantization::from_quality_factor(value, 8, component, (1, 1), levels)
        };
        assert_eq!(
            actual.unwrap(),
            Quantization::ScalarExpounded(steps),
            "{file} {option} {value}, {levels} levels, component {index}"
        );
    }
}

// QCD occupies slot zero. QCC for component c occupies slot c + 1.
fn tables(data: &[u8], channels: usize, levels: u8) -> Vec<Option<&[u8]>> {
    let mut markers = &data[2..]; // skip SOC
    let mut result = vec![None; channels + 1];
    while markers[..2] != [0xff, 0x90] {
        let end = 2 + usize::from(u16::from_be_bytes([markers[2], markers[3]]));
        let (marker, rest) = markers.split_at(end);
        markers = rest;
        let (index, fields) = match marker[1] {
            0x5c => (0, &marker[4..]),
            0x5d => (usize::from(marker[4]) + 1, &marker[5..]),
            _ => continue,
        };
        assert_eq!(fields[0], 0x22);
        assert_eq!(fields.len(), 3 + 6 * usize::from(levels));
        assert!(result[index].replace(fields).is_none());
    }
    assert!(result[0].is_some());
    result
}

#[test]
fn quantization_matches_openjph() {
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_none() {
        return;
    }
    for rgb in [false, true] {
        for levels in [0, 3, 5] {
            for step in [0.00001, 0.01, 0.5] {
                check(rgb, levels, "-qstep", step);
            }
            for quality in [1., 50., 65., 80., 97., 100.] {
                check(rgb, levels, "-qfactor", quality);
            }
        }
    }
}

fn check_yuv(bits: u8, dy: u8, quality: f32) {
    let image = jpeg2k::PlanarImage {
        width: 64,
        height: 64,
        origin: (0, 0),
        components: [(1, 1), (2, dy), (2, dy)]
            .into_iter()
            .map(|sampling| {
                let width = 64 / u32::from(sampling.0);
                let height = 64 / u32::from(sampling.1);
                jpeg2k::ComponentPlane {
                    width,
                    height,
                    precision: bits,
                    signed: false,
                    sampling,
                    samples: vec![0u16; (width * height) as usize],
                }
            })
            .collect(),
    };
    let dir = std::env::temp_dir().join(format!("dicos-qcd-yuv-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let count: usize = image.components.iter().map(|c| c.samples.len()).sum();
    fs::write(
        dir.join("in.yuv"),
        vec![0; count * usize::from(bits.div_ceil(8))],
    )
    .unwrap();
    // OpenJPH disables color conversion implicitly for raw YUV.
    let output = Command::new("ojph_compress")
        .current_dir(&dir)
        .args([
            "-i",
            "in.yuv",
            "-o",
            "out.j2c",
            "-num_decomps",
            "3",
            "-dims",
            "{64,64}",
            "-num_comps",
            "3",
            "-signed",
            "false,false,false",
            "-bit_depth",
        ])
        .arg(format!("{bits},{bits},{bits}"))
        .arg("-downsamp")
        .arg(format!("{{1,1}},{{2,{dy}}},{{2,{dy}}}"))
        .arg("-qfactor")
        .arg(quality.to_string())
        .output();
    let data = fs::read(dir.join("out.j2c"));
    fs::remove_dir_all(&dir).unwrap();
    let output = output.expect("run ojph_compress");
    assert!(output.status.success(), "{output:?}");
    let data = data.unwrap();
    let reference = tables(&data, 3, 3);
    assert!(reference[2].is_some() && reference[3].is_some());
    let mut options = jpeg2k::Jpeg2kOptions::default();
    options.num_decomp_levels = 3;
    options.guard_bits = Some(1);
    options.set_ycbcr_quality_factor(quality, &image).unwrap();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        options.high_throughput = ht;
        let mut encoded = Vec::new();
        jpeg2k::encode_planar(&image, &options, &mut encoded).unwrap();
        let actual = tables(&encoded, 3, 3);
        for i in 0..=3 {
            assert_eq!(
                actual[i].or(actual[0]),
                reference[i].or(reference[0]),
                "quality {quality}, {bits} bits, chroma (2,{dy}), HT {ht}, table {i}"
            );
        }
    }
}

#[test]
fn yuv_quantization_matches_openjph() {
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        for dy in [1, 2] {
            for quality in [50., 80., 100.] {
                check_yuv(bits, dy, quality);
            }
        }
    }
}
