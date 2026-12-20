#![cfg(feature = "jpeg2k")]
use dicos::{tag, transfer, Dataset, Element, PixelData, Value, Vr};

fn dataset(streams: Vec<Vec<u8>>, width: u16, height: u16, frames: usize, color: bool) -> Dataset {
    let mut ds = Dataset::new();
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_2000_MC);
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, frames.to_string());
    ds.put_string(
        tag::PHOTOMETRIC_INTERPRETATION,
        Vr::CS,
        if color { "RGB" } else { "MONOCHROME2" },
    );
    if color {
        ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
    }
    for (key, v) in [
        (tag::SAMPLES_PER_PIXEL, if color { 3 } else { 1 }),
        (tag::ROWS, height),
        (tag::COLUMNS, width),
        (tag::BITS_ALLOCATED, 8),
        (tag::BITS_STORED, 8),
        (tag::HIGH_BIT, 7),
        (tag::PIXEL_REPRESENTATION, 0),
    ] {
        ds.put_u16(key, Vr::US, v);
    }
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(streams, vec![])),
    ));
    ds
}

fn fragmented(ds: &Dataset, limit: usize) -> Dataset {
    let mut bytes = vec![];
    dicos::write_fragmented(&mut bytes, ds, limit).unwrap();
    dicos::parse(bytes.as_slice()).unwrap()
}

fn extract(ds: &mut Dataset, frames: &[u32]) -> Dataset {
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.1", "2.25.2")
        .unwrap();
    ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.3");
    ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.4");
    let result = ds
        .extract_frames(dicos::FrameSelection::Simple(frames), "2.25.5", "Test")
        .unwrap();
    assert_eq!(result.transfer_syntax().uid(), ds.transfer_syntax().uid());
    assert_eq!(result.number_of_frames() as usize, frames.len());
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, &result).unwrap();
    dicos::parse_dicos(bytes.as_slice()).unwrap()
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_multiframe_collections() {
    use std::{env, fs, path::PathBuf};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    for (name, color) in [("mct1", false), ("mct2", true)] {
        let stream = fs::read(files.join(format!("codestreams_extended/{name}.j2k"))).unwrap();
        let mut ds = fragmented(&dataset(vec![stream], 480, 270, 60, color), 4096);
        assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
        assert_eq!(ds.number_of_frames(), 60);
        let last: Vec<u16> = if color {
            ds.rgb_frame(59)
                .unwrap()
                .data()
                .iter()
                .flatten()
                .copied()
                .collect()
        } else {
            ds.gray_frame(59).unwrap().data().to_vec()
        };
        let selected = extract(&mut ds, &[2, 30, 60]);
        let actual: Vec<u16> = if color {
            selected
                .rgb_frame(2)
                .unwrap()
                .data()
                .iter()
                .flatten()
                .copied()
                .collect()
        } else {
            selected.gray_frame(2).unwrap().data().to_vec()
        };
        assert!(actual == last, "{name} changed reconstructed samples");
        let channels = if color { 3 } else { 1 };
        for c in 0..channels {
            // Last reconstructed frame is number 9 in the ISO reference set.
            let pgx = fs::read(files.join(format!(
                "reference_extended/{name}-{}.pgx",
                9 * channels + c
            )))
            .unwrap();
            let samples = pgx.strip_prefix(b"PG ML +8 480 270\n").unwrap();
            assert_eq!(samples.len() * channels, last.len());
            assert!(samples
                .iter()
                .zip(last[c..].iter().step_by(channels))
                .all(|(&v, &a)| a.abs_diff(v.into()) <= 1));
        }
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::JPEG_2000_MC_LOSSLESS,
        );
        if color {
            assert!(ds.rgb_frame(0).is_err());
        } else {
            assert!(ds.gray_frame(0).is_err());
        }
    }
}

#[test]
fn lossless_collections() {
    use dicos::{GrayImage, RgbImage};
    let mut ds = Dataset::new();
    for uid in [transfer::JPEG_2000_MC_LOSSLESS, transfer::JPEG_2000_MC] {
        let gray: Vec<_> = (0..259)
            .map(|i| GrayImage::from_data(3, 1, vec![0, i, 65535 - i]).unwrap())
            .collect();
        ds.set_gray_frames(&gray, 16, uid).unwrap();
        let parsed = fragmented(&ds, 32);
        assert_eq!(parsed.number_of_frames(), 259);
        assert_eq!(parsed.pixel_data().unwrap().num_frames(), 2);
        for i in [0, 1, 255, 256, 258] {
            assert_eq!(parsed.gray_frame(i).unwrap(), gray[i]);
        }
        assert!(parsed.gray_frame(259).is_err());
        let signed: Vec<_> = [i16::MIN, i16::MAX, -1]
            .into_iter()
            .map(|v| GrayImage::from_data(1, 1, vec![v]).unwrap())
            .collect();
        ds.set_signed_gray_frames(&signed, 16, uid).unwrap();
        for (i, f) in signed.iter().enumerate() {
            assert_eq!(ds.gray_frame(i).unwrap().data()[0] as i16, f.data()[0]);
        }
        let rgb: Vec<_> = (0..3)
            .map(|i| RgbImage::from_data(2, 1, vec![[i, 255 - i, 128], [100, 20, i]]).unwrap())
            .collect();
        ds.set_rgb_frames(&rgb, 8, uid).unwrap();
        let mut parsed = fragmented(&ds, 10);
        for (i, f) in rgb.iter().enumerate() {
            assert_eq!(&parsed.rgb_frame(i).unwrap(), f);
        }
        parsed.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "4");
        assert!(parsed.rgb_frame(0).is_err());
    }
}

#[test]
fn wide_collection_extremes() {
    use dicos::{GrayImage, RgbImage32};
    let mut ds = Dataset::new();
    let uid = transfer::JPEG_2000_MC_LOSSLESS;
    let gray: Vec<_> = [0, u32::MAX, 0]
        .map(|v| GrayImage::from_data(2, 1, vec![v, !v]).unwrap())
        .into();
    ds.set_gray32_frames(&gray, uid).unwrap();
    let parsed = fragmented(&ds, 2);
    for (i, f) in gray.iter().enumerate() {
        assert_eq!(&parsed.gray32_frame(i).unwrap(), f);
    }
    let signed = [i32::MIN, i32::MAX].map(|v| GrayImage::from_data(1, 1, vec![v]).unwrap());
    ds.set_signed_gray32_frames(&signed, uid).unwrap();
    for (i, f) in signed.iter().enumerate() {
        assert_eq!(ds.gray32_frame(i).unwrap().data()[0] as i32, f.data()[0]);
    }
    let rgb =
        [0, u32::MAX].map(|v| RgbImage32::from_data(2, 1, vec![[v, 0, !v], [42, v, 0]]).unwrap());
    ds.set_rgb32_frames(&rgb, uid).unwrap();
    let parsed = fragmented(&ds, 8);
    for (i, f) in rgb.iter().enumerate() {
        assert_eq!(&parsed.rgb32_frame(i).unwrap(), f);
    }
}

#[test]
fn collection_geometry_uses_logical_frames() {
    use dicos::{FrameGeometry, GeometrySpace::Volume, GrayImage};
    let mut ds = Dataset::new();
    let frames = [0, 1, 2].map(|v| GrayImage::from_data(2, 1, vec![v, v]).unwrap());
    ds.set_gray_frames(&frames, 8, transfer::JPEG_2000_MC_LOSSLESS)
        .unwrap();
    let geometry = [1., 2., 3.].map(|z| FrameGeometry {
        position: [0., 0., z],
        row_direction: [1., 0., 0.],
        column_direction: [0., 1., 0.],
        pixel_spacing: [1., 1.],
    });
    ds.set_frame_geometries(Volume, &geometry).unwrap();
    let parsed = fragmented(&ds, 20);
    assert_eq!(parsed.frame_geometry(2, Volume).unwrap(), Some(geometry[2]));
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    assert!(ds.set_frame_geometries(Volume, &geometry[..2]).is_err());
    assert!(dicos::write_fragmented(&mut vec![], &ds, 20).is_err());
}

#[test]
fn irreversible_collections_preserve_history_and_count_samples() {
    use dicos::{
        GrayImage, Jpeg2kOptions, Jpeg2kQuantization::*, Jpeg2kQuantizationStep, RgbImage,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.signed = true;
    opts.num_decomp_levels = 2;
    opts.tile_width = 9;
    opts.tile_height = 7;
    opts.quantization = ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 16,
        mantissa: 0,
    });
    let gray: Vec<_> = (0..259)
        .map(|i| {
            GrayImage::from_data(
                17,
                11,
                (0..187)
                    .map(|x| ((i * 31 + x * 23) % 4096 - 2048) as i16)
                    .collect(),
            )
            .unwrap()
        })
        .collect();
    let mut ds = Dataset::new();
    ds.set_jpeg2k_mc_gray_frames(&gray, &opts).unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_2000_MC);
    let streams = ds.pixel_data().unwrap().encapsulated_frames().unwrap();
    assert_eq!(streams.len(), 2);
    let size = streams.iter().map(Vec::len).sum::<usize>();
    let ratio = ds
        .get_string(tag::LOSSY_IMAGE_COMPRESSION_RATIO)
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!((ratio * size as f64 - 259. * 187. * 2.).abs() < 0.001);
    assert_eq!(
        ds.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
        Some("ISO_15444_1")
    );
    let mut parsed = fragmented(&ds, 128);
    let selected = extract(&mut parsed, &[1, 128, 257, 259]);
    for key in [
        tag::LOSSY_IMAGE_COMPRESSION,
        tag::LOSSY_IMAGE_COMPRESSION_METHOD,
        tag::LOSSY_IMAGE_COMPRESSION_RATIO,
    ] {
        assert_eq!(selected.get_string(key), parsed.get_string(key));
    }
    for (i, j) in [0, 127, 256, 258].into_iter().enumerate() {
        assert_eq!(
            selected.gray_frame(i).unwrap(),
            parsed.gray_frame(j).unwrap()
        );
    }

    for i in [0, 1, 127, 255, 256, 258] {
        let decoded = parsed.gray_frame(i).unwrap();
        let peak = decoded
            .data()
            .iter()
            .zip(gray[i].data())
            .map(|(&a, &b)| (a as i16).abs_diff(b))
            .max()
            .unwrap();
        assert!(peak <= 5, "gray {i}: {peak}");
    }
    parsed.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        transfer::JPEG_2000_MC_LOSSLESS,
    );
    assert!(parsed.gray_frame(0).is_err());
    assert!(parsed.validate_dicos_file().is_err());
    let rgb: Vec<_> = (0..5)
        .map(|i| {
            RgbImage::from_data(
                17,
                11,
                (0..187)
                    .map(|x| [x, 255 - x, (i * 71 + x * 11) % 256])
                    .collect(),
            )
            .unwrap()
        })
        .collect();
    opts.precision = 8;
    opts.signed = false;
    opts.quantization = ScalarExpounded(vec![Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 512,
    }]);
    ds.set_jpeg2k_mc_rgb_frames(&rgb, &opts).unwrap();
    let parsed = fragmented(&ds, 64);
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    assert_eq!(
        parsed
            .get_strs(tag::LOSSY_IMAGE_COMPRESSION_RATIO)
            .unwrap()
            .len(),
        2
    );
    for (i, expected) in rgb.iter().enumerate() {
        let image = parsed.rgb_frame(i).unwrap();
        let peak = image
            .data()
            .iter()
            .flatten()
            .zip(expected.data().iter().flatten())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(peak <= 3, "RGB {i}: {peak}");
    }
    let before = ds.clone();
    opts.multi_component_transform = true;
    assert!(ds.set_jpeg2k_mc_rgb_frames(&rgb, &opts).is_err());
    assert!(ds == before);
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn irreversible_iso_reference_planes() {
    use dicos::{GrayImage, Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep};
    use std::{env, fs, path::PathBuf};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let frames: Vec<_> = [0, 10, 11, 12, 13]
        .map(|index| {
            let pgx = fs::read(files.join(format!("reference_extended/mct1-{index}.pgx"))).unwrap();
            let samples = pgx.strip_prefix(b"PG ML +8 480 270\n").unwrap();
            GrayImage::from_data(480, 270, samples.iter().copied().map(u16::from).collect())
                .unwrap()
        })
        .into();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 4;
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 14,
        mantissa: 0,
    });
    let mut ds = Dataset::new();
    ds.set_jpeg2k_mc_gray_frames(&frames, &opts).unwrap();
    let parsed = fragmented(&ds, 4096);
    let mut peak = 0;
    let mut sum = 0u64;
    for (i, expected) in frames.iter().enumerate() {
        let actual = parsed.gray_frame(i).unwrap();
        assert_eq!(actual.data().len(), expected.data().len());
        for (&a, &b) in actual.data().iter().zip(expected.data()) {
            let diff = a.abs_diff(b);
            peak = peak.max(diff);
            sum += u64::from(diff);
        }
    }
    eprintln!("5 ISO planes: peak {peak}, absolute error sum {sum}");
    assert!(peak <= 2 && sum < 480 * 270 * 5);
}

#[test]
fn wide_irreversible_collections() {
    use dicos::{GrayImage, Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep, RgbImage32};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.num_decomp_levels = 1;
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 24,
        mantissa: 0,
    });
    let mut ds = Dataset::new();
    let rgb = [0, u32::MAX, 1 << 31]
        .map(|v| RgbImage32::from_data(4, 4, vec![[v, !v, 123456789]; 16]).unwrap());
    ds.set_jpeg2k_mc_rgb_frames(&rgb, &opts).unwrap();
    for (i, expected) in rgb.iter().enumerate() {
        let actual = ds.rgb32_frame(i).unwrap();
        for (&a, &b) in actual
            .data()
            .iter()
            .flatten()
            .zip(expected.data().iter().flatten())
        {
            assert!(a.abs_diff(b) < 1 << 18, "{a} vs {b}");
        }
    }
    opts.signed = true;
    let signed = [i32::MIN, 0, i32::MAX].map(|v| GrayImage::from_data(4, 4, vec![v; 16]).unwrap());
    ds.set_jpeg2k_mc_gray_frames(&signed, &opts).unwrap();
    for (i, expected) in signed.iter().enumerate() {
        let actual = ds.gray32_frame(i).unwrap();
        for (&a, &b) in actual.data().iter().zip(expected.data()) {
            assert!((a as i32).abs_diff(b) < 1 << 18, "{} vs {b}", a as i32);
        }
    }
}

#[test]
fn predicted_collections_reset_at_boundaries() {
    use dicos::{GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions, RgbImage32};
    let mut opts = Jpeg2kOptions::default();
    opts.part2_transform = Jpeg2kComponentTransform::PreviousFrame;
    opts.precision = 32;
    let mut ds = Dataset::new();
    let gray: Vec<_> = (0..257u32)
        .map(|i| {
            GrayImage::from_data(2, 1, vec![i, if i % 2 == 0 { 0 } else { u32::MAX }]).unwrap()
        })
        .collect();
    ds.set_jpeg2k_mc_gray_frames(&gray, &opts).unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_2000_MC_LOSSLESS);
    let parsed = fragmented(&ds, 1024);
    assert_eq!(parsed.pixel_data().unwrap().num_frames(), 2);
    for i in [0, 1, 254, 255, 256] {
        assert_eq!(parsed.gray32_frame(i).unwrap(), gray[i]);
    }
    let rgb = [0, u32::MAX, 42].map(|v| RgbImage32::from_data(1, 1, vec![[v, !v, 33]]).unwrap());
    ds.set_jpeg2k_mc_rgb_frames(&rgb, &opts).unwrap();
    let parsed = fragmented(&ds, 16);
    for (i, expected) in rgb.iter().enumerate() {
        assert_eq!(&parsed.rgb32_frame(i).unwrap(), expected);
    }
    opts.signed = true;
    let signed = [i32::MIN, i32::MAX, 0].map(|v| GrayImage::from_data(1, 1, vec![v]).unwrap());
    ds.set_jpeg2k_mc_gray_frames(&signed, &opts).unwrap();
    for (i, expected) in signed.iter().enumerate() {
        assert_eq!(
            ds.gray32_frame(i).unwrap().data()[0] as i32,
            expected.data()[0]
        );
    }
}

#[test]
fn lossy_prediction_with_explicit_zero_offsets() {
    use dicos::{
        GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions, Jpeg2kQuantization,
        Jpeg2kQuantizationStep,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.part2_transform = Jpeg2kComponentTransform::PreviousFrame;
    opts.precision = 8;
    opts.signed = true;
    opts.num_decomp_levels = 2;
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 0,
    });
    let mut ds = Dataset::new();
    let gray = [-100i16, 115, -2, 7].map(|v| GrayImage::from_data(16, 16, vec![v; 256]).unwrap());
    ds.set_jpeg2k_mc_gray_frames(&gray, &opts).unwrap();
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_2000_MC);
    let parsed = fragmented(&ds, 32);
    for (i, expected) in gray.iter().enumerate() {
        assert!(parsed
            .gray_frame(i)
            .unwrap()
            .data()
            .iter()
            .all(|&v| (v as i16).abs_diff(expected.data()[0]) <= 1));
    }
}

#[test]
fn fixed_transform_groups_and_rgb_channels() {
    use dicos::{GrayImage, Jpeg2kComponentTransform::*, Jpeg2kOptions, RgbImage};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    let rgb: Vec<_> = [0, 255, 10, 200, 30, 77]
        .map(|v| RgbImage::from_data(2, 1, vec![[v, 255 - v, 33], [19, v, 100]]).unwrap())
        .into();
    let mut ds = Dataset::new();
    for transform in [
        ReversibleMatrix(vec![1, 0, 2, 0, 2, 1, 2, 1, 0, 1, 1, -2]),
        ReversibleDependency(vec![1, 2, 2, -1, 4]),
    ] {
        opts.part2_transform = transform;
        ds.set_jpeg2k_mc_rgb_frames(&rgb, &opts).unwrap();
        assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_2000_MC_LOSSLESS);
        assert!(ds.set_jpeg2k_mc_rgb_frames(&rgb[..5], &opts).is_err());
        let parsed = fragmented(&ds, 14);
        assert_eq!(parsed.pixel_data().unwrap().num_frames(), 2);
        for (i, frame) in rgb.iter().enumerate() {
            assert_eq!(&parsed.rgb_frame(i).unwrap(), frame);
        }
    }
    let gray = [0u16, 255].map(|v| GrayImage::from_data(1, 1, vec![v]).unwrap());
    // 255 - 128 - 10*0 fits, but the reverse ordering requires 13 signed bits.
    opts.part2_transform = ReversibleDependency(vec![10, 1]);
    let reversed = [gray[1].clone(), gray[0].clone()];
    ds.set_jpeg2k_mc_gray_frames(&reversed, &opts).unwrap();
    assert_eq!(ds.gray_frame(1).unwrap(), reversed[1]);
    assert_eq!(ds.gray_frame(0).unwrap(), reversed[0]);
}

#[test]
fn invalid_fixed_transforms_preserve_dataset() {
    use dicos::{
        GrayImage, Jpeg2kComponentTransform::*, Jpeg2kOptions, Jpeg2kQuantization,
        Jpeg2kQuantizationStep,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 16;
    let frames = [65535u16, 0].map(|v| GrayImage::from_data(1, 1, vec![v]).unwrap());
    let mut ds = Dataset::new();
    for transform in [
        ReversibleMatrix(vec![1, 2, 3]),
        ReversibleMatrix(vec![1, 0, 1, 0, 1, 1]),
        ReversibleDependency(vec![1, 3]),
        ReversibleDependency(vec![i32::MAX, 1]),
    ] {
        opts.part2_transform = transform;
        assert!(ds.set_jpeg2k_mc_gray_frames(&frames, &opts).is_err());
        assert!(ds.pixel_data().is_none());
    }
    opts.part2_transform = ReversibleMatrix(vec![0, 1, 1, 0, 0, 1]);
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 0,
    });
    assert!(ds.set_jpeg2k_mc_gray_frames(&frames, &opts).is_err());
    assert!(ds.pixel_data().is_none());
}

#[test]
fn rectangular_matrix_and_fractional_prediction() {
    use dicos::{
        Jpeg2kComponentTransform::*, Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep,
        RgbImage,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.tile_width = 8;
    opts.tile_height = 8;
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 0,
    });
    let frames = [20u16, 140, 80, 200, 100, 150]
        .map(|v| RgbImage::from_data(16, 16, vec![[v, 250 - v, 32]; 256]).unwrap());
    let mut ds = Dataset::new();
    for transform in [
        IrreversibleMatrix {
            frames: 3,
            analysis: vec![1., 0., 0., 0., 1., 0.],
            synthesis: vec![1., 0., 0., 1., 0.5, 0.5],
        },
        IrreversibleMatrix {
            frames: 3,
            analysis: vec![1., 0., 0., 0., 1., 0., 0., 0., 1., 0.5, 0.5, 0.],
            synthesis: vec![1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0.5, 0.5],
        },
        IrreversibleDependency(vec![0.25, -0.5, 0.5]),
    ] {
        opts.part2_transform = transform;
        ds.set_jpeg2k_mc_rgb_frames(&frames, &opts).unwrap();
        assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_2000_MC);
        let parsed = fragmented(&ds, 46);
        assert_eq!(parsed.pixel_data().unwrap().num_frames(), 2);
        for (i, expected) in frames.iter().enumerate() {
            let actual = parsed.rgb_frame(i).unwrap();
            assert!(actual
                .data()
                .iter()
                .flatten()
                .zip(expected.data().iter().flatten())
                .all(|(a, b)| a.abs_diff(*b) <= 1));
        }
    }
}

#[test]
fn rejects_invalid_fractional_arrays() {
    use dicos::{
        GrayImage, Jpeg2kComponentTransform::*, Jpeg2kOptions, Jpeg2kQuantization,
        Jpeg2kQuantizationStep,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    let frames = [1u16, 2].map(|v| GrayImage::from_data(1, 1, vec![v]).unwrap());
    let mut ds = Dataset::new();
    opts.part2_transform = IrreversibleDependency(vec![0.5]);
    assert!(ds.set_jpeg2k_mc_gray_frames(&frames, &opts).is_err());
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 0,
    });
    for transform in [
        IrreversibleDependency(vec![f64::NAN]),
        IrreversibleDependency(vec![f64::MAX]),
        IrreversibleMatrix {
            frames: 0,
            analysis: vec![],
            synthesis: vec![],
        },
        IrreversibleMatrix {
            frames: 2,
            analysis: vec![1., 0.],
            synthesis: vec![1.],
        },
        IrreversibleMatrix {
            frames: 2,
            analysis: vec![1., 0.],
            synthesis: vec![1., f64::INFINITY],
        },
        IrreversibleMatrix {
            frames: 2,
            analysis: vec![1.; 2 * 16385],
            synthesis: vec![1.; 2 * 16385],
        },
    ] {
        opts.part2_transform = transform;
        assert!(ds.set_jpeg2k_mc_gray_frames(&frames, &opts).is_err());
        assert!(ds.pixel_data().is_none());
    }

    // A rectangular array may cross the one-byte index boundary in
    // coded space alone. Put the second sample in coded component 256.
    opts.signed = true;
    opts.num_decomp_levels = 0;
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 17,
        mantissa: 0,
    });
    let frames = [37u16, 91].map(|v| GrayImage::new(1, 1, v));
    let mut analysis = vec![0.; 514];
    let mut synthesis = analysis.clone();
    analysis[0] = 1.;
    analysis[513] = 1.;
    synthesis[0] = 1.;
    synthesis[513] = 1.;
    opts.part2_transform = IrreversibleMatrix {
        frames: 2,
        analysis,
        synthesis,
    };
    ds.set_jpeg2k_mc_gray_frames(&frames, &opts).unwrap();
    let parsed = fragmented(&ds, 4096);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(parsed.gray_frame(i).unwrap().data(), frame.data());
    }
}

#[test]
fn fragmented_collection_with_tile_local_offsets() {
    let mut options = dicos::Jpeg2kOptions::default();
    options.precision = 8;
    options.tile_width = 2;
    options.num_decomp_levels = 0;
    options.part2_transform = dicos::Jpeg2kComponentTransform::PreviousFrame;
    let mut stream = vec![];
    jpeg2k::encode_component_planes(
        vec![vec![10; 6], vec![20; 6]],
        6,
        1,
        1,
        &options,
        &mut stream,
    )
    .unwrap();
    // Change only the middle tile. Frame two predicts from the adjusted
    // first frame, so it picks up both the +2 and the +5 offsets.
    let sot = stream
        .windows(6)
        .position(|v| v == [255, 0x90, 0, 10, 0, 1])
        .unwrap();
    let offsets = [255, 0x74, 0, 12, 0, 0, 2, 1, 0, 0, 0, 130, 0, 5];
    let len =
        u32::from_be_bytes(stream[sot + 6..sot + 10].try_into().unwrap()) + offsets.len() as u32;
    stream[sot + 6..sot + 10].copy_from_slice(&len.to_be_bytes());
    stream.splice(sot + 12..sot + 12, offsets);
    let mut ds = dataset(vec![stream], 6, 1, 2, false);
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        transfer::JPEG_2000_MC_LOSSLESS,
    );
    let parsed = fragmented(&ds, 8);
    assert_eq!(
        parsed.gray_frame(0).unwrap().data(),
        &[10, 10, 12, 12, 10, 10]
    );
    assert_eq!(
        parsed.gray_frame(1).unwrap().data(),
        &[20, 20, 27, 27, 20, 20]
    );
}

#[test]
fn tile_transform_controls_group_size_in_fragmented_rgb() {
    use dicos::{
        Jpeg2kComponentTransform::*, Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep,
        RgbImage,
    };
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.tile_width = 8;
    opts.part2_transform = PreviousFrame;
    opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 15,
        mantissa: 0,
    });
    opts.part2_tile_transforms.insert(1, Wavelet);
    opts.part2_tile_transforms
        .insert(2, IrreversibleDependency(vec![0.5]));
    opts.part2_tile_transforms.insert(
        3,
        IrreversibleMatrix {
            frames: 2,
            analysis: vec![0.5, 0.5, 0.5, -0.5],
            synthesis: vec![1., 1., 1., -1.],
        },
    );
    let frames = [11u16, 233, 57, 71]
        .map(|v| RgbImage::from_data(32, 8, vec![[v, 123, 255 - v]; 256]).unwrap());
    let mut ds = Dataset::new();
    ds.set_jpeg2k_mc_rgb_frames(&frames, &opts).unwrap();
    let parsed = fragmented(&ds, 22);
    assert_eq!(parsed.pixel_data().unwrap().num_frames(), 2);
    for (i, frame) in frames.iter().enumerate() {
        let decoded = parsed.rgb_frame(i).unwrap();
        assert!(decoded
            .data()
            .iter()
            .flatten()
            .zip(frame.data().iter().flatten())
            .all(|(v, w)| v.abs_diff(*w) <= 1));
    }
    opts.part2_tile_transforms.insert(
        3,
        IrreversibleMatrix {
            frames: 2,
            analysis: vec![0.5, 0.5],
            synthesis: vec![1., 1.],
        },
    );
    let before = ds.pixel_data().cloned();
    assert!(ds.set_jpeg2k_mc_rgb_frames(&frames, &opts).is_err());
    assert_eq!(ds.pixel_data(), before.as_ref());
}

#[test]
fn dicom_writers_reject_custom_kernels_and_point_transforms() {
    let mut options = dicos::Jpeg2kOptions::default();
    options.precision = 8;
    options
        .point_transforms
        .insert(0, jpeg2k::PointTransform::SignMagnitude);
    let gray = [dicos::GrayImage::from_data(1, 1, vec![10u16]).unwrap()];
    let rgb = [dicos::RgbImage::from_data(1, 1, vec![[1, 2, 3]]).unwrap()];
    let mut local = options.clone();
    local.point_transforms.clear();
    local
        .tile_point_transforms
        .insert((0, 0), jpeg2k::PointTransform::SignMagnitude);
    let mut spatial = dicos::Jpeg2kOptions::default();
    spatial.precision = 8;
    spatial.spatial_kernel = Some(jpeg2k::WaveletKernel {
        extension: jpeg2k::WaveletExtension::Constant,
        first_odd: false,
        scale: None,
        steps: vec![jpeg2k::LiftingStep {
            offset: 0,
            shift: 1,
            residue: 1,
            taps: vec![1.],
        }],
    });
    spatial.validate().unwrap();
    let mut component = spatial.clone();
    component.part2_transform = jpeg2k::ComponentTransform::CustomWavelet {
        kernel: component.spatial_kernel.take().unwrap(),
        levels: 1,
        origin: 0,
    };
    let mut tile = component.clone();
    tile.part2_tile_transforms
        .insert(0, std::mem::take(&mut tile.part2_transform));
    for options in [options, local, spatial, component, tile] {
        let mut ds = Dataset::new();
        assert!(ds.set_jpeg2k_frames(&gray, &options).is_err());
        assert!(ds
            .set_jpeg2k_rgb_frames_with_options(&rgb, &options)
            .is_err());
        assert!(ds.set_jpeg2k_mc_gray_frames(&gray, &options).is_err());
        assert!(ds.set_jpeg2k_mc_rgb_frames(&rgb, &options).is_err());
        assert!(ds.pixel_data().is_none());
    }
}

#[test]
fn dicom_collections_reject_ht_blocks() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    let mut ds = Dataset::new();
    let frames = [1, 2].map(|v| dicos::GrayImage::new(8, 8, v as u16));
    assert!(ds.set_jpeg2k_mc_gray_frames(&frames, &opts).is_err());
    assert!(ds.pixel_data().is_none());
}

#[test]
fn partial_collections_preserve_wide_samples_and_color_space() {
    use dicos::{GrayImage, RgbImage32, YbrImage};
    let mut ds = Dataset::new();
    let uid = transfer::JPEG_2000_MC_LOSSLESS;
    let signed = [i32::MIN, 0, i32::MAX].map(|v| GrayImage::new(2, 3, v));
    ds.set_signed_gray32_frames(&signed, uid).unwrap();
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    let result = extract(&mut ds, &[1, 3]);
    assert_eq!(
        result.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("MONOCHROME1")
    );
    for (i, v) in [i32::MIN, i32::MAX].into_iter().enumerate() {
        assert_eq!(result.gray32_frame(i).unwrap().data(), [v as u32; 6]);
    }
    let rgb = [0, 3, u32::MAX].map(|v| RgbImage32::new(2, 3, [v, !v, 9]));
    ds.set_rgb32_frames(&rgb, uid).unwrap();
    let result = extract(&mut ds, &[1, 3]);
    assert_eq!(result.rgb32_frame(0).unwrap(), rgb[0]);
    assert_eq!(result.rgb32_frame(1).unwrap(), rgb[2]);
    let ybr = [0, 55, 255].map(|y| YbrImage::new(2, 3, [y, 10, 200]));
    ds.set_ybr_full_frames(&ybr, 8, uid).unwrap();
    let result = extract(&mut ds, &[2]);
    assert_eq!(result.ybr_frame(0).unwrap(), ybr[1]);
}

#[test]
fn wide_part2_cells_use_reversible_coding() {
    use dicos::{GrayImage, RgbImage64};
    for uid in [transfer::JPEG_2000_MC_LOSSLESS, transfer::JPEG_2000_MC] {
        for bits in 33..=38 {
            let max = (1u64 << bits) - 1;
            let half = 1i64 << (bits - 1);
            let mut ds = Dataset::new();
            let gray = [0, max, 1].map(|v| GrayImage::from_data(2, 1, vec![v, max - v]).unwrap());
            ds.set_gray64_frames_with_precision(&gray, bits, uid)
                .unwrap();
            assert_eq!(ds.bits_allocated(), Some(40));
            assert_eq!(
                ds.pixel_data().unwrap().num_frames(),
                if bits == 38 { 3 } else { 1 }
            );
            let result = extract(&mut ds, &[1, 2]);
            for (i, f) in gray[..2].iter().enumerate() {
                assert_eq!(&result.gray64_frame(i).unwrap(), f);
            }
            let signed = [-half, half - 1, -1].map(|v| GrayImage::new(2, 1, v));
            ds.set_signed_gray64_frames_with_precision(&signed, bits, uid)
                .unwrap();
            let result = extract(&mut ds, &[1, 2]);
            for (i, v) in [-half, half - 1].into_iter().enumerate() {
                assert_eq!(result.gray64_frame(i).unwrap().data(), [v as u64; 2]);
            }
            let rgb = [0, max, 1].map(|v| RgbImage64::new(3, 2, [v, max - v, 7]));
            ds.set_rgb64_frames_with_precision(&rgb, bits, uid).unwrap();
            let result = extract(&mut ds, &[1, 2]);
            assert_eq!(result.rgb64_frame(1).unwrap(), rgb[1]);
            ds.set_ybr_full64_frames(&rgb, bits, uid).unwrap();
            let result = extract(&mut ds, &[2, 3]);
            assert_eq!(result.ybr64_frame(0).unwrap(), rgb[1]);
        }
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_collection_split_reassembles_all_planes() {
    use std::{env, fs, path::PathBuf};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    for (name, channels) in [("mct1", 1), ("mct2", 3)] {
        let stream = fs::read(files.join(format!("codestreams_extended/{name}.j2k"))).unwrap();
        let original = jpeg2k::decode_planar(&stream, Default::default()).unwrap();
        let mut ds = dataset(vec![stream], 480, 270, 60, channels == 3);
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.1", "2.25.2")
            .unwrap();
        ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.3");
        ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.4");
        ds.put_string(tag::INSTANCE_NUMBER, Vr::IS, "1");
        ds.put_string(tag::LOSSY_IMAGE_COMPRESSION, Vr::CS, "01");
        ds.put_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::CS, "ISO_15444_1");
        ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
        let mut parts = ds
            .split_concatenation("2.25.5", &[("2.25.6", 1), ("2.25.7", 42), ("2.25.8", 17)])
            .unwrap();
        for part in &mut parts {
            let mut bytes = Vec::new();
            dicos::write_fragmented(&mut bytes, part, 4096).unwrap();
            *part = dicos::parse_dicos(bytes.as_slice()).unwrap();
        }
        parts.reverse();
        let joined = dicos::Concatenation::new(&parts)
            .unwrap()
            .reassemble()
            .unwrap();
        joined.validate_dicos_file().unwrap();
        assert_eq!(joined.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
        assert_eq!(
            joined.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
            Some("ISO_15444_1")
        );
        assert_eq!(joined.transfer_syntax().uid(), transfer::JPEG_2000_MC);
        // ISO reference file numbering follows 0,10..19,1,20..29,2,...
        let frames = std::iter::once(0)
            .chain((1..=5).flat_map(|i| (10 * i..10 * i + 10).chain([i])))
            .chain(6..10);
        let mut indices = frames.flat_map(|i| (0..channels).map(move |c| i * channels + c));
        let mut n = 0;
        for stream in joined.pixel_data().unwrap().encapsulated_frames().unwrap() {
            // Only the first grayscale part is a single logical image.
            let registry = dicos::codec_registry::decode_frame_sniffed(stream, 480, 270);
            if channels == 1 && n == 0 {
                assert!(registry.unwrap() == original.components[0].samples);
            } else {
                assert!(registry.is_err());
            }
            let mut opts = jpeg2k::DecodeOptions::default();
            opts.require_reversible = true;
            let decoded =
                jpeg2k::decode_planar(stream.strip_suffix(&[0]).unwrap_or(stream), opts).unwrap();
            for plane in decoded.components {
                assert!(
                    original.components[n].samples == plane.samples,
                    "{name} plane {n} changed"
                );
                let id = indices.next().unwrap();
                let pgx =
                    fs::read(files.join(format!("reference_extended/{name}-{id}.pgx"))).unwrap();
                let samples = pgx.strip_prefix(b"PG ML +8 480 270\n").unwrap();
                assert_eq!(plane.samples.len(), samples.len());
                assert!(
                    plane
                        .samples
                        .iter()
                        .zip(samples)
                        .all(|(&v, &r)| v.abs_diff(u16::from(r)) <= 1),
                    "{name} plane {n}"
                );
                n += 1;
            }
        }
        assert_eq!(n, 60 * channels);
    }
}

#[test]
fn registry_distinguishes_part2_collections_and_signs() {
    use dicos::{
        codec_registry::*, GrayImage, Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep,
    };
    let lossless = transfer::JPEG_2000_MC_LOSSLESS;
    let general = transfer::JPEG_2000_MC;
    let image = GrayImage::from_data(8, 8, [0x8000, 0xffff, 0, 0x7fff].repeat(16)).unwrap();
    for uid in [lossless, general] {
        let mut bytes = Vec::new();
        codec_for_transfer_syntax(uid)
            .unwrap()
            .encode(&image, &mut bytes)
            .unwrap();
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.require_reversible = true;
        let decoded = jpeg2k::decode_planar(&bytes, opts).unwrap();
        assert!(!decoded.components[0].signed);
        assert_eq!(decoded.components[0].samples, image.data());
    }
    for (name, signed) in [("jpeg-2000-mc", false), ("J2K-MC-SIGNED", true)] {
        let codec = codec_by_name(name).unwrap();
        assert_eq!(codec.transfer_syntax_uid(), lossless);
        let mut bytes = Vec::new();
        codec.encode(&image, &mut bytes).unwrap();
        assert_eq!(jpeg2k::part2_component_count(&bytes).unwrap(), 1);
        let plane = jpeg2k::decode_planar(&bytes, Default::default())
            .unwrap()
            .components
            .remove(0);
        assert_eq!(plane.signed, signed);
        assert_eq!(plane.precision, 16);
        if bytes.len() % 2 != 0 {
            bytes.push(0);
        }
        assert_eq!(sniff_codec(&bytes).unwrap().transfer_syntax_uid(), general);
        assert_eq!(decode_frame_sniffed(&bytes, 8, 8).unwrap(), image.data());
        for uid in [lossless, general] {
            let by_uid = codec_for_transfer_syntax(uid).unwrap();
            assert_eq!(by_uid.transfer_syntax_uid(), uid);
            assert_eq!(by_uid.decode(&bytes, 8, 8).unwrap(), image);
            assert!(by_uid.decode(&bytes, 7, 8).is_err());
        }
        assert!(decode_frame(&bytes, 8, 8, transfer::JPEG_2000).is_err());
    }
    let mut part1 = Vec::new();
    codec_by_name("j2k")
        .unwrap()
        .encode(&image, &mut part1)
        .unwrap();
    assert!(decode_frame(&part1, 8, 8, general).is_err());
    let mut ds = Dataset::new();
    ds.set_gray_frames(&[image.clone(), image.clone()], 16, lossless)
        .unwrap();
    let collection = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert!(decode_frame_sniffed(collection, 8, 8).is_err());
    assert!(decode_frame(collection, 8, 8, lossless).is_err());
    assert_eq!(ds.gray_frame(1).unwrap(), image);
    let mut options = Jpeg2kOptions::default();
    options.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 16,
        mantissa: 0,
    });
    ds.set_jpeg2k_mc_gray_frames(&[image], &options).unwrap();
    let lossy = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert!(decode_frame(lossy, 8, 8, lossless).is_err());
    assert_eq!(
        decode_frame(lossy, 8, 8, general).unwrap(),
        ds.gray_frame(0).unwrap().data()
    );
}

#[test]
fn part1_does_not_decode_annex_j_as_an_independent_frame() {
    use dicos::{DicosStorage, GrayImage, RgbImage32, RgbImage64};
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.1", "2.25.2")
        .unwrap();
    let uid = transfer::JPEG_2000_MC_LOSSLESS;
    for bits in [16, 32, 36] {
        match bits {
            16 => ds
                .set_gray_frames(&[GrayImage::new(8, 8, 345)], 16, uid)
                .unwrap(),
            32 => ds
                .set_rgb32_frames(&[RgbImage32::new(8, 8, [7, 8, 9])], uid)
                .unwrap(),
            _ => ds
                .set_rgb64_frames_with_precision(&[RgbImage64::new(8, 8, [7, 8, 9])], 36, uid)
                .unwrap(),
        }
        ds.validate_dicos_file().unwrap();
        for part1 in [transfer::JPEG_2000_LOSSLESS, transfer::JPEG_2000] {
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, part1);
            match bits {
                16 => assert!(ds.gray_frame(0).is_err()),
                32 => assert!(ds.rgb32_frame(0).is_err()),
                _ => assert!(ds.rgb64_frame(0).is_err()),
            }
            assert!(ds.validate_dicos_file().is_err());
        }
    }
}

#[test]
fn wide_component_prediction() {
    use dicos::{GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions, RgbImage64};
    let mut ds = Dataset::new();
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    options.part2_transform = Jpeg2kComponentTransform::PreviousFrame;
    for bits in 33..=38 {
        options.precision = bits;
        let max = (1u64 << bits) - 1;
        let samples = [0, max, 1];
        let gray = samples.map(|v| GrayImage::new(2, 1, v));
        options.signed = false;
        ds.set_jpeg2k_mc_gray_frames(&gray, &options).unwrap();
        let parsed = fragmented(&ds, 16);
        assert_eq!(
            parsed.pixel_data().unwrap().num_frames(),
            if bits == 38 { 3 } else { 1 }
        );
        for (i, frame) in gray.iter().enumerate() {
            assert_eq!(&parsed.gray64_frame(i).unwrap(), frame);
        }
        let rgb = samples.map(|v| RgbImage64::new(2, 1, [v, max - v, 1]));
        ds.set_jpeg2k_mc_rgb_frames(&rgb, &options).unwrap();
        for (i, frame) in rgb.iter().enumerate() {
            assert_eq!(&ds.rgb64_frame(i).unwrap(), frame);
        }
        let before = ds.pixel_data().unwrap().clone();
        assert!(ds
            .set_jpeg2k_mc_rgb_frames(&[RgbImage64::new(1, 1, [u64::MAX, 0, 0])], &options)
            .is_err());
        assert!(ds
            .set_jpeg2k_mc_gray_frames(&[GrayImage::new(1, 1, u64::MAX)], &options)
            .is_err());
        assert!(ds.pixel_data() == Some(&before));
        options.signed = true;
        let signed = samples.map(|v| GrayImage::new(1, 1, v as i64 - (1i64 << (bits - 1))));
        ds.set_jpeg2k_mc_gray_frames(&signed, &options).unwrap();
        for (i, frame) in signed.iter().enumerate() {
            assert_eq!(
                ds.gray64_frame(i).unwrap().data()[0] as i64,
                frame.data()[0]
            );
        }
    }
}

#[test]
fn thirty_eight_bit_collections_use_actual_coefficients() {
    use dicos::{GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions, RgbImage64};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    let half = 1u64 << 37;
    let mut ds = Dataset::new();
    for transform in [
        Jpeg2kComponentTransform::Wavelet,
        Jpeg2kComponentTransform::PreviousFrame,
    ] {
        opts.part2_transform = transform;
        opts.signed = false;
        let frames = [half, half + 17, half + 3, half + 8].map(|v| GrayImage::new(4, 3, v));
        ds.set_jpeg2k_mc_gray_frames(&frames, &opts).unwrap();
        assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
        let mut parsed = fragmented(&ds, 8);
        let extracted = extract(&mut parsed, &[1, 3, 4]);
        assert_eq!(extracted.pixel_data().unwrap().num_frames(), 1);
        for (i, j) in [0, 2, 3].into_iter().enumerate() {
            assert_eq!(extracted.gray64_frame(i).unwrap(), frames[j]);
        }
        let rgb = [1, 3, 5].map(|v| RgbImage64::new(2, 1, [v, half + v, 2 * half - v]));
        ds.set_jpeg2k_mc_rgb_frames(&rgb, &opts).unwrap();
        assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
        for (i, frame) in rgb.iter().enumerate() {
            assert_eq!(&ds.rgb64_frame(i).unwrap(), frame);
        }
        opts.signed = true;
        let signed = [-7i64, 9, -1].map(|v| GrayImage::new(1, 1, v));
        ds.set_jpeg2k_mc_gray_frames(&signed, &opts).unwrap();
        assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
        for (i, frame) in signed.iter().enumerate() {
            assert_eq!(
                ds.gray64_frame(i).unwrap().data()[0] as i64,
                frame.data()[0]
            );
        }
    }
}

#[test]
fn minimum_38_bit_sample_survives_extraction() {
    use dicos::{GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions};
    let mut ds = Dataset::new();
    let mut options = Jpeg2kOptions::default();
    options.precision = 38;
    options.num_decomp_levels = 0;
    for transform in [
        Jpeg2kComponentTransform::PreviousFrame,
        Jpeg2kComponentTransform::Wavelet,
    ] {
        options.part2_transform = transform;
        for signed in [false, true] {
            options.signed = signed;
            let min = if signed { -(1i64 << 37) } else { 0 };
            let frames = [min + 3, min].map(|v| GrayImage::new(2, 1, v));
            ds.set_jpeg2k_mc_gray_frames(&frames, &options).unwrap();
            assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
            let result = extract(&mut ds, &[2]);
            assert_eq!(result.gray64_frame(0).unwrap().data(), [min as u64; 2]);
            let before = ds.pixel_data().unwrap().clone();
            let invalid = GrayImage::new(2, 1, min - 1);
            assert!(ds.set_jpeg2k_mc_gray_frames(&[invalid], &options).is_err());
            assert!(ds.pixel_data() == Some(&before));
        }
    }
}

#[test]
fn wide_group_retry_after_extraction_or_spatial_transform() {
    use dicos::{GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions};
    let half = 1u64 << 37;
    let max = 2 * half - 1;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.part2_transform = Jpeg2kComponentTransform::PreviousFrame;
    let mut ds = Dataset::new();
    // Adjacent prediction differences fit. Dropping the middle frame
    // forces the extractor to split the two remaining extremes.
    let ramp = [1, half, max].map(|v| GrayImage::new(2, 2, v));
    ds.set_jpeg2k_mc_gray_frames(&ramp, &opts).unwrap();
    assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
    let out = extract(&mut ds, &[1, 3]);
    assert_eq!(out.pixel_data().unwrap().num_frames(), 2);
    assert_eq!(out.gray64_frame(0).unwrap(), ramp[0]);
    assert_eq!(out.gray64_frame(1).unwrap(), ramp[2]);

    // Only the spatial high-pass of the prediction residual overflows.
    opts.num_decomp_levels = 1;
    let frames =
        [[half, max], [max, half]].map(|row| GrayImage::from_data(2, 2, row.repeat(2)).unwrap());
    ds.set_jpeg2k_mc_gray_frames(&frames, &opts).unwrap();
    assert_eq!(ds.pixel_data().unwrap().num_frames(), 2);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(&ds.gray64_frame(i).unwrap(), frame);
    }
}

#[test]
fn both_38_bit_endpoints_in_one_frame() {
    use dicos::{GrayImage, Jpeg2kOptions, RgbImage64};
    let mut ds = Dataset::new();
    let max = (1u64 << 38) - 1;
    let uid = transfer::JPEG_2000_MC_LOSSLESS;
    let pixels = vec![0, max, 0, max, 0, max];
    let gray = GrayImage::from_data(3, 2, pixels.clone()).unwrap();
    ds.set_gray64_frames_with_precision(std::slice::from_ref(&gray), 38, uid)
        .unwrap();
    let parsed = fragmented(&ds, 8);
    assert_eq!(parsed.gray64_frame(0).unwrap(), gray);
    let signed = GrayImage::from_data(
        3,
        2,
        pixels.iter().map(|&v| v as i64 - (1i64 << 37)).collect(),
    )
    .unwrap();
    ds.set_signed_gray64_frames_with_precision(std::slice::from_ref(&signed), 38, uid)
        .unwrap();
    let words = ds.gray64_frame(0).unwrap();
    assert!(words
        .data()
        .iter()
        .map(|&v| v as i64)
        .eq(signed.data().iter().copied()));
    let rgb =
        RgbImage64::from_data(3, 2, pixels.iter().map(|&v| [v, max - v, max]).collect()).unwrap();
    ds.set_rgb64_frames_with_precision(std::slice::from_ref(&rgb), 38, uid)
        .unwrap();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.9", "2.25.10")
        .unwrap();
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    assert_eq!(
        dicos::parse_dicos(bytes.as_slice())
            .unwrap()
            .rgb64_frame(0)
            .unwrap(),
        rgb
    );

    let before = ds.pixel_data().unwrap().clone();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.tile_width = 3;
    assert!(ds.set_jpeg2k_mc_gray_frames(&[gray], &opts).is_err());
    let checker = GrayImage::from_data(
        256,
        256,
        (0..65536)
            .map(|i| if (i + i / 256) % 2 == 0 { max } else { 0 })
            .collect(),
    )
    .unwrap();
    assert!(ds
        .set_gray64_frames_with_precision(&[checker], 38, uid)
        .is_err());
    assert!(ds.pixel_data() == Some(&before));
}

#[test]
fn wide_fixed_transforms_and_tile_overrides() {
    use dicos::{GrayImage, Jpeg2kComponentTransform::*, Jpeg2kOptions, RgbImage64};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.tile_width = 2;
    opts.part2_transform = ReversibleMatrix(vec![1, 2, 1, 0, 0, -1]);
    opts.part2_tile_transforms
        .insert(1, ReversibleDependency(vec![1, 2]));
    let mut ds = Dataset::new();
    let half = 1u64 << 37;
    let frames = [1, 3, 7, 5].map(|d| RgbImage64::new(4, 1, [half + d, half - d, half]));
    ds.set_jpeg2k_mc_rgb_frames(&frames, &opts).unwrap();
    let parsed = fragmented(&ds, 12);
    assert_eq!(parsed.pixel_data().unwrap().num_frames(), 2);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(&parsed.rgb64_frame(i).unwrap(), frame);
    }

    // A fixed dependency in one tile still binds the whole collection.
    // Preserve the original overflow and dataset when it cannot be split.
    opts.part2_transform = Wavelet;
    let gray = [2 * half - 1, 0].map(|v| GrayImage::new(4, 1, v));
    let before = ds.pixel_data().unwrap().clone();
    let err = ds.set_jpeg2k_mc_gray_frames(&gray, &opts).unwrap_err();
    let dicos::DicosError::Codec(dicos::CodecError::Backend { source, .. }) = err else {
        panic!("expected coefficient overflow, got {err}");
    };
    assert!(matches!(
        source.downcast_ref::<jpeg2k::error::CodecError>(),
        Some(jpeg2k::error::CodecError::CoefficientOverflow)
    ));
    assert_eq!(ds.pixel_data(), Some(&before));
}

#[test]
fn single_frame_negative_matrix_separates_endpoints() {
    use dicos::{GrayImage, Jpeg2kComponentTransform::*, Jpeg2kOptions};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.signed = true;
    opts.part2_transform = ReversibleMatrix(vec![1, -1]);
    let half = 1i64 << 37;
    let input = [-half, half - 1];
    let frame = GrayImage::from_data(2, 1, input.to_vec()).unwrap();
    let mut ds = Dataset::new();
    ds.set_jpeg2k_mc_gray_frames(&[frame], &opts).unwrap();
    let parsed = fragmented(&ds, 16);
    assert_eq!(
        parsed.gray64_frame(0).unwrap().data(),
        input.map(|x| x as u64)
    );
}

#[test]
fn scalar_quantization_above_32_bits() {
    use dicos::{
        GrayImage, Jpeg2kComponentTransform::*, Jpeg2kOptions, Jpeg2kQuantization,
        Jpeg2kQuantizationStep, RgbImage64,
    };
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 1;
    options.tile_width = 4;
    options.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
        exponent: 24,
        mantissa: 0,
    });
    let mut ds = Dataset::new();
    for bits in 33..=38 {
        options.precision = bits;
        let half = 1i64 << (bits - 1);
        let tolerance = 1u64 << (bits - 16);
        let signed = [-half, half - 1].map(|v| GrayImage::new(8, 4, v));
        let rgb = [0, 2 * half as u64 - 1].map(|v| RgbImage64::new(8, 4, [v, half as u64, v / 3]));
        for transform in [
            Wavelet,
            PreviousFrame,
            IrreversibleMatrix {
                frames: 2,
                analysis: vec![0.5, 0.5, 0.5, -0.5],
                synthesis: vec![1., 1., 1., -1.],
            },
            IrreversibleDependency(vec![0.25]),
        ] {
            options.part2_transform = transform;
            options.part2_tile_transforms.insert(1, Wavelet);
            options.signed = true;
            let mut signed = signed.clone();
            let mut rgb = rgb.clone();
            if bits == 38 && matches!(options.part2_transform, IrreversibleDependency(_)) {
                // The extreme pair needs a 39th signed bit for its residual.
                let before = ds.pixel_data().unwrap().clone();
                assert!(ds.set_jpeg2k_mc_gray_frames(&signed, &options).is_err());
                assert!(ds.pixel_data() == Some(&before));
                signed[1] = GrayImage::new(8, 4, half / 2);
                rgb[1] = RgbImage64::new(8, 4, [half as u64; 3]);
            }
            ds.set_jpeg2k_mc_gray_frames(&signed, &options).unwrap();
            assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_2000_MC);
            assert!(ds.has_lossy_compression().unwrap().unwrap());
            let parsed = fragmented(&ds, 64);
            for (i, image) in signed.iter().enumerate() {
                for (&a, &b) in parsed
                    .gray64_frame(i)
                    .unwrap()
                    .data()
                    .iter()
                    .zip(image.data())
                {
                    assert!(
                        (a as i64).abs_diff(b) < tolerance,
                        "{bits}: {} vs {b}",
                        a as i64
                    );
                }
            }
            options.signed = false;
            ds.set_jpeg2k_mc_rgb_frames(&rgb, &options).unwrap();
            let parsed = fragmented(&ds, 64);
            for (i, image) in rgb.iter().enumerate() {
                for (&a, &b) in parsed
                    .rgb64_frame(i)
                    .unwrap()
                    .data()
                    .iter()
                    .flatten()
                    .zip(image.data().iter().flatten())
                {
                    assert!(a.abs_diff(b) < tolerance, "{bits}: {a} vs {b}");
                }
            }
        }
    }
}

#[test]
fn fixed_dependency_crosses_one_byte_component_boundary() {
    use dicos::{GrayImage, Jpeg2kComponentTransform, Jpeg2kOptions};
    let frames: Vec<_> = (0..257u16).map(|v| GrayImage::new(1, 1, v)).collect();
    let mut weights = Vec::new();
    for n in 1..frames.len() {
        weights.extend(vec![0; n]);
        weights.push(1);
    }
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 10;
    opts.num_decomp_levels = 0;
    opts.part2_transform = Jpeg2kComponentTransform::ReversibleDependency(weights);
    let mut ds = Dataset::new();
    ds.set_jpeg2k_mc_gray_frames(&frames, &opts).unwrap();
    let parsed = fragmented(&ds, 4096);
    for i in [0, 255, 256] {
        assert_eq!(parsed.gray_frame(i).unwrap().data(), frames[i].data());
    }
}
