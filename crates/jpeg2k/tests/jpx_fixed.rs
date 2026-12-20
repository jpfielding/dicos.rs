#![cfg(feature = "encode")]
use jpeg2k::{
    encode_jpx, encode_planar32, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLayer, PlanarImage,
};

fn stream(channels: &[(u8, bool, &[u32])]) -> Vec<u8> {
    let width = channels[0].2.len() as u32;
    let image = PlanarImage {
        origin: (0, 0),
        width,
        height: 1,
        components: channels
            .iter()
            .map(|&(precision, signed, values)| ComponentPlane {
                width,
                height: 1,
                signed,
                precision,
                sampling: (1, 1),
                samples: values.to_vec(),
            })
            .collect(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let mut out = vec![];
    encode_planar32(&image, &opts, &mut out).unwrap();
    out
}

fn body(bytes: &[u8], name: &[u8; 4]) -> usize {
    bytes.windows(4).position(|v| v == name).unwrap() + 4
}

#[test]
fn fixed_point_channels_preserve_signed_and_extended_range() {
    let source = stream(&[
        (32, true, &[i32::MIN as u32, (-1i32) as u32, 1 << 30]),
        (32, false, &[0, 1 << 31, u32::MAX]),
        (10, true, &[(-512i32) as u32, 128, 511]),
    ]);
    let mut layer = JpxLayer::new(&source);
    layer.fixed_point = Some(&[30, 31, 8]);
    let mut out = vec![];
    encode_jpx(&[layer], 3, 1, Some(0), &mut out).unwrap();
    // T.801 M.11.7.8 fixed-point format 0011 followed by 12 fractional-count bits.
    let at = body(&out, b"pxfm");
    assert_eq!(
        &out[at..at + 14],
        &[0, 3, 0, 0, 0x30, 30, 0, 1, 0x30, 31, 0, 2, 0x30, 8]
    );
    // Table M.14 distinguishes fixed point (80) from floating point (81).
    let r = body(&out, b"rreq");
    let width = usize::from(out[r]);
    let at = r + 1 + 2 * width;
    let count = u16::from_be_bytes([out[at], out[at + 1]]);
    let flags: Vec<_> = out[at + 2..]
        .chunks_exact(2 + width)
        .take(usize::from(count))
        .map(|v| u16::from_be_bytes([v[0], v[1]]))
        .collect();
    assert!(flags.contains(&80));
    assert!(!flags.contains(&81));
    let file = JpxFile::parse(&out).unwrap();
    let expected = [
        [-2., 0., -2., 1.],
        [-1. / 1073741824., 1., 0.5, 1.],
        [1., 2., 511. / 256., 1.],
    ];
    let planar = file
        .decode_layer_float32(0, out.len(), Default::default())
        .unwrap();
    assert_eq!(planar.components.len(), 3);
    for (c, p) in planar.components.iter().enumerate() {
        assert_eq!(p.samples, expected.map(|v| v[c]));
    }
    assert_eq!(
        file.decode_layer_rgba_f32(0, out.len(), Default::default())
            .unwrap(),
        expected
    );
}

#[test]
fn fixed_point_alpha_composites_over_signed_chroma_key() {
    let base = stream(&[(10, true, &[(-1i32) as u32, (-256i32) as u32])]);
    let mut bg = JpxLayer::new(&base);
    bg.fixed_point = Some(&[8]);
    bg.chroma_key = Some(&[-1]);
    let front = stream(&[(8, false, &[3, 3]), (8, false, &[64, 64])]);
    let mut fg = JpxLayer::new(&front);
    fg.fixed_point = Some(&[1, 8]);
    let mut out = vec![];
    encode_jpx(&[bg, fg], 2, 1, None, &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    let pixels = file
        .decode_layer_rgba_f32(0, out.len(), Default::default())
        .unwrap();
    assert_eq!(pixels[0][3], 0.);
    assert_eq!(pixels[1], [-1., -1., -1., 1.]);
    let mut pass = file
        .animation_f32(out.len(), 2, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        pass.next().unwrap().unwrap().pixels,
        [[1.5, 1.5, 1.5, 0.25], [-0.375, -0.375, -0.375, 1.]]
    );
}

#[test]
fn malformed_fixed_point_formats_fail() {
    let data = stream(&[(16, false, &[3])]);
    let mut layer = JpxLayer::new(&data);
    let mut out = vec![];
    for counts in [&[][..], &[1, 2], &[17]] {
        layer.fixed_point = Some(counts);
        assert!(encode_jpx(&[layer], 1, 1, None, &mut out).is_err());
        assert!(out.is_empty());
    }
    layer.fixed_point = Some(&[0]);
    layer.floating_point = true;
    assert!(encode_jpx(&[layer], 1, 1, None, &mut out).is_err());
    assert!(out.is_empty());
    layer.floating_point = false;
    encode_jpx(&[layer], 1, 1, None, &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(
        file.decode_layer_rgba_f32(0, out.len(), Default::default())
            .unwrap(),
        [[3., 3., 3., 1.]]
    );
    let at = body(&out, b"pxfm") + 4;
    for field in [0x3011u16, 0x3100, 0x5000] {
        out[at..at + 2].copy_from_slice(&field.to_be_bytes());
        let file = JpxFile::parse(&out).unwrap();
        assert!(file
            .decode_layer_float32(0, out.len(), Default::default())
            .is_err());
        assert!(file
            .decode_layer_rgba_f32(0, out.len(), Default::default())
            .is_err());
    }
}

#[test]
fn fixed_alpha_is_checked_before_float_rounding() {
    let data = stream(&[(8, false, &[32]), (32, false, &[(1 << 30) + 1])]);
    let mut layer = JpxLayer::new(&data);
    layer.fixed_point = Some(&[6, 30]);
    let mut out = vec![];
    encode_jpx(&[layer], 1, 1, None, &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    assert!(file
        .decode_layer_rgba_f32(0, out.len(), Default::default())
        .is_err());
    let mut pass = file
        .animation_f32(out.len(), 1, Default::default())
        .unwrap()
        .unwrap();
    assert!(pass.next().unwrap().is_err());
    assert!(pass.next().is_none());
}

#[test]
fn wide_keys_match_before_rounding_to_float() {
    for precision in 33..=38 {
        for signed in [false, true] {
            let key: i64 = if signed {
                -(1i64 << (precision - 1))
            } else {
                (1i64 << precision) - 2
            };
            let image = PlanarImage {
                origin: (0, 0),
                width: 2,
                height: 1,
                components: vec![ComponentPlane {
                    width: 2,
                    height: 1,
                    signed,
                    precision,
                    sampling: (1, 1),
                    samples: vec![key as u64, (key + 1) as u64],
                }],
            };
            let mut bytes = vec![];
            let mut opts = Jpeg2kOptions::default();
            // Reversible lifting makes the signed minimum fit the 37-plane budget.
            opts.num_decomp_levels = 1;
            jpeg2k::encode_planar64(&image, &opts, &mut bytes).unwrap();
            let mut layer = JpxLayer::new(&bytes);
            layer.fixed_point = Some(std::slice::from_ref(&precision));
            layer.chroma_key = Some(std::slice::from_ref(&key));
            let mut out = vec![];
            encode_jpx(&[layer], 2, 1, Some(0), &mut out).unwrap();
            let file = JpxFile::parse(&out).unwrap();
            let value = if signed { -0.5 } else { 1.0 };
            let raw = file.decode_float32(out.len(), Default::default()).unwrap();
            assert_eq!(raw.components[0].samples, [value, value]);
            let rgba = file
                .decode_layer_rgba_f32(0, out.len(), Default::default())
                .unwrap();
            assert_eq!(rgba, [[value, value, value, 0.], [value, value, value, 1.]]);
        }
    }
}

#[test]
fn signed_fixed_lab_matches_little_cms() {
    // transicc -i'*Lab' -o'*sRGB' -n -t1 on D50 L*a*b* values
    // (50,0,0), (50,21.25,-25), (75,-21.25,25), (25,0,25).
    let reference = [
        [118.9133, 118.9133, 118.9133],
        [138.8912, 106.7814, 161.985],
        [157.091, 195.2808, 137.0581],
        [67.6419, 58.6725, 19.5551],
    ];
    let source = stream(&[
        (8, false, &[4, 4, 6, 2]),
        (8, true, &[0, 1, u32::MAX, 0]),
        (8, true, &[0, u32::MAX, 1, 1]),
    ]);
    let mut layer = JpxLayer::new(&source);
    layer.fixed_point = Some(&[3; 3]);
    layer.cielab = Some(jpeg2k::JpxLab::Default);
    let mut out = vec![];
    encode_jpx(&[layer], 4, 1, None, &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    let rgba = file
        .decode_layer_rgba_f32(0, out.len(), Default::default())
        .unwrap();
    assert_eq!(rgba.len(), reference.len());
    for (pixel, expected) in rgba.iter().zip(reference) {
        assert_eq!(pixel[3], 1.);
        for (&sample, target) in pixel.iter().zip(expected) {
            assert!(
                (sample * 255. - target).abs() < 0.01,
                "{pixel:?} vs {expected:?}"
            );
        }
    }
}
