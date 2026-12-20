#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{read_coefficients, Color, DctOptions},
    transfer::*,
    GrayImage, RgbImage,
};

#[test]
fn coefficients_match_across_entropy_and_scan_modes() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let image = RgbImage::from_data(
            17,
            19,
            (0..323u16)
                .map(|i| [(i * 11) & max, (i * 7) & max, (i * 3) & max])
                .collect(),
        )
        .unwrap();
        let mut opts = DctOptions::new(bits, 90);
        opts.restart_interval = 2;
        opts.quant_tables = Some([std::array::from_fn(|i| i as u16 + 1), [11; 64]]);
        let encode = |uid| opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap();
        let bytes = encode(JPEG_EXTENDED);
        let planes = read_coefficients(&bytes).unwrap();
        assert_eq!(planes[0].quantization, opts.quant_tables.unwrap()[0]);
        assert_eq!(
            planes
                .iter()
                .map(|p| (p.width, p.height, p.blocks.len()))
                .collect::<Vec<_>>(),
            [(17, 19, 9), (9, 10, 4), (9, 10, 4)]
        );
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            if bits == 12 && uid == JPEG_BASELINE {
                continue;
            }
            let other = read_coefficients(&encode(uid)).unwrap();
            assert!(planes == other, "{bits} {uid}");
        }
        assert!(read_coefficients(&bytes[..bytes.len() - 2]).is_err());
    }
}

#[test]
fn constant_component_has_only_dc() {
    let mut opts = DctOptions::new(8, 100);
    opts.quant_tables = Some([[1; 64]; 2]);
    let bytes = opts
        .encode_gray(&GrayImage::new(8, 8, 130), JPEG_BASELINE)
        .unwrap();
    let planes = read_coefficients(&bytes).unwrap();
    let mut expected = [0; 64];
    expected[0] = 16;
    assert_eq!(planes[0].blocks, [expected]);
}

#[test]
fn jpegtran_transpose_preserves_quantized_blocks() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        let image =
            GrayImage::from_data(19, 13, (0..247u16).map(|i| i * 13 % (1 << bits)).collect())
                .unwrap();
        let mut opts = DctOptions::new(bits, 90);
        opts.quant_tables = Some([std::array::from_fn(|i| i as u16 + 1), [1; 64]]);
        let data = opts.encode_gray(&image, JPEG_EXTENDED).unwrap();
        let (tables, abbreviated) = dicos::jpeg_extended::split_jpeg_tables(&data).unwrap();
        let joined = dicos::jpeg_extended::join_jpeg_tables(&tables, &abbreviated).unwrap();
        let mut child = Command::new("jpegtran")
            .args(["-transpose", "-progressive"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&joined).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success());
        let a = read_coefficients(&data).unwrap().remove(0);
        let b = read_coefficients(&result.stdout).unwrap().remove(0);
        assert_eq!((b.width, b.height), (13, 19));
        for i in 0..64 {
            let j = i % 8 * 8 + i / 8;
            assert_eq!(a.quantization[i], b.quantization[j]);
            for k in 0..6 {
                assert_eq!(a.blocks[k][i], b.blocks[k % 3 * 2 + k / 3][j]);
            }
        }
    }
}

#[test]
fn rewrite_preserves_metadata_and_rejects_invalid_planes() {
    use dicos::{
        jpeg_extended::{transform_jpeg, write_coefficients, DctTransform},
        jpeg_markers::*,
    };
    let image = RgbImage::new(19, 25, [11, 33, 45]);
    let data = DctOptions::new(8, 92)
        .encode_rgb(&image, JPEG_FULL_PROGRESSION_ARITHMETIC, Color::Rgb)
        .unwrap();
    let data = write_marker(&data, 0xfe, b"original").unwrap();
    let data = write_icc_profile(&data, &vec![123; 70000]).unwrap();
    let rewritten = transform_jpeg(&data, DctTransform::Identity).unwrap();
    let markers = |data: &[u8]| {
        let mut result = vec![];
        visit_markers(data, |code, body| result.push((code, body.to_vec()))).unwrap();
        result
    };
    assert_eq!(markers(&rewritten), markers(&data));
    assert_eq!(read_header(&rewritten).unwrap().marker, 0xc0);
    let header = read_header(&data).unwrap();
    let mut planes = read_coefficients(&data).unwrap();
    assert_eq!(read_coefficients(&rewritten).unwrap(), planes);
    assert!(write_coefficients(&header, &planes[..2]).is_err());
    planes[0].quantization[2] = 256;
    let extended = write_coefficients(&header, &planes).unwrap();
    assert_eq!(read_header(&extended).unwrap().marker, 0xc1);
    assert_eq!(read_coefficients(&extended).unwrap(), planes);
    planes[0].quantization[2] = 0;
    assert!(write_coefficients(&header, &planes).is_err());
    planes[0].quantization[2] = 1;
    planes[1].blocks.pop();
    assert!(write_coefficients(&header, &planes).is_err());
}

#[test]
fn djpeg_decodes_rewritten_progressive_samples_exactly() {
    use dicos::jpeg_extended::{transform_jpeg, DctTransform};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let decode = |bytes: &[u8]| {
        let mut child = Command::new("djpeg")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success());
        result.stdout
    };
    for bits in [8, 12] {
        let mask = (1u16 << bits) - 1;
        let pixels = (0..17 * 23u16)
            .map(|i| [(i * 47) & mask, (i * 83) & mask, (i * 29) & mask])
            .collect();
        let image = RgbImage::from_data(17, 23, pixels).unwrap();
        let bytes = DctOptions::new(bits, 92)
            .encode_rgb(&image, JPEG_FULL_PROGRESSION, Color::Ycbcr420)
            .unwrap();
        let rewritten = transform_jpeg(&bytes, DctTransform::Identity).unwrap();
        assert_eq!(decode(&bytes), decode(&rewritten));
    }
}

#[test]
fn marker_selection_preserves_color_signaling() {
    use dicos::{
        jpeg_extended::{DctTransformOptions, MarkerCopy},
        jpeg_markers::*,
    };
    let image = RgbImage::new(17, 13, [200, 100, 50]);
    let original = DctOptions::new(8, 90)
        .encode_rgb(&image, JPEG_EXTENDED, Color::Rgb)
        .unwrap();
    let bytes = write_icc_profile(
        &write_marker(&original, 0xfe, b"comment").unwrap(),
        b"profile",
    )
    .unwrap();
    for (markers, comment, icc) in [
        (MarkerCopy::All, true, true),
        (MarkerCopy::None, false, false),
        (MarkerCopy::Comments, true, false),
        (MarkerCopy::Icc, false, true),
    ] {
        let out = DctTransformOptions {
            markers,
            ..Default::default()
        }
        .apply(&bytes)
        .unwrap();
        let mut found = false;
        visit_markers(&out, |code, _| found |= code == 0xfe).unwrap();
        assert_eq!(found, comment);
        assert_eq!(read_icc_profile(&out).unwrap().is_some(), icc);
        let decode = |data| dicos::jpeg_extended::decode_rgb(data, 17, 13).unwrap();
        assert_eq!(decode(&out), decode(&original));
    }
    assert!(DctTransformOptions {
        grayscale: true,
        ..Default::default()
    }
    .apply(&bytes)
    .is_err());
}

#[test]
fn grayscale_keeps_the_original_luma_blocks() {
    use dicos::{jpeg_extended::DctTransformOptions, jpeg_markers::*};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let image = RgbImage::from_data(
            35,
            21,
            (0..735u16)
                .map(|i| [(i * 13) & max, (i * 53) & max, (i * 83) & max])
                .collect(),
        )
        .unwrap();
        for color in [Color::Ycbcr444, Color::Ycbcr422, Color::Ycbcr420] {
            let original = DctOptions::new(bits, 87)
                .encode_rgb(&image, JPEG_EXTENDED, color)
                .unwrap();
            let data = write_icc_profile(&original, b"color profile").unwrap();
            let out = DctTransformOptions {
                grayscale: true,
                ..Default::default()
            }
            .apply(&data)
            .unwrap();
            assert_eq!(read_icc_profile(&out).unwrap(), None);
            let result = read_coefficients(&out).unwrap();
            assert_eq!(result.len(), 1);
            assert_eq!(result[0], read_coefficients(&original).unwrap()[0]);
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let mut child = Command::new("jpegtran")
                    .arg("-grayscale")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&original).unwrap();
                let reference = child.wait_with_output().unwrap();
                assert!(reference.status.success());
                assert_eq!(result, read_coefficients(&reference.stdout).unwrap());
            }
        }
    }
}
