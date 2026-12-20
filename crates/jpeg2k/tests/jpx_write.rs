#![cfg(feature = "encode")]
use jpeg2k::{
    encode_jpx, encode_planar32, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLayer, PlanarImage,
};
use std::time::Duration;

fn stream(planes: &[&[u32]], bits: u8) -> Vec<u8> {
    let width = planes[0].len() as u32;
    let image = PlanarImage {
        origin: (0, 0),
        width,
        height: 1,
        components: planes
            .iter()
            .map(|values| ComponentPlane {
                width,
                height: 1,
                signed: false,
                precision: bits,
                sampling: (1, 1),
                samples: values.to_vec(),
            })
            .collect(),
    };
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    let mut bytes = vec![];
    encode_planar32(&image, &options, &mut bytes).unwrap();
    bytes
}

#[test]
fn mixed_animation_blends_unclamped_colors_without_quantizing() {
    let gray = stream(&[&[255, 0, 255]], 8);
    let rgba = stream(
        &[
            &[2f32.to_bits()],
            &[(-1f32).to_bits()],
            &[0.25f32.to_bits()],
            &[0.25f32.to_bits()],
        ],
        32,
    );
    let mut base = JpxLayer::new(&gray);
    base.duration = Some(Duration::from_millis(12));
    let mut overlay = JpxLayer::new(&rgba);
    overlay.offset = (1, 0);
    overlay.size = Some((2, 1));
    overlay.floating_point = true;
    overlay.duration = None;
    overlay.persist = false;
    let mut out = vec![];
    encode_jpx(&[base, overlay], 3, 1, None, &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(file.layer_count(), 2);
    assert_eq!(file.codestream(1, out.len()).unwrap().as_ref(), rgba);
    assert_eq!(
        file.decode_layer_rgba_f32(1, out.len(), Default::default())
            .unwrap(),
        [[2., -1., 0.25, 0.25]]
    );
    let mut pass = file
        .animation_f32(out.len(), 2, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(pass.dimensions(), (3, 1));
    assert_eq!(pass.repetitions(), None);
    let frame = pass.next().unwrap().unwrap();
    assert_eq!(frame.duration, base.duration);
    assert_eq!(frame.pixels, [[1.; 4], [0., 0., 0., 1.], [1.; 4]]);
    let frame = pass.next().unwrap().unwrap();
    assert_eq!(frame.start, base.duration);
    assert_eq!(frame.duration, None);
    assert_eq!(
        frame.pixels,
        [[1.; 4], [0.5, -0.25, 0.0625, 1.], [1.25, 0.5, 0.8125, 1.]]
    );
    assert!(pass.next().is_none());
}

#[test]
fn half_alpha_and_still_composition() {
    let gray = stream(&[&[0x3c00, 0x3800], &[0x3800, 0]], 16);
    let mut layer = JpxLayer::new(&gray);
    layer.floating_point = true;
    layer.premultiplied = true;
    layer.crop = Some((0, 0, 1, 1));
    let mut out = vec![];
    encode_jpx(&[layer], 2, 1, Some(1), &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(
        file.decode_layer_rgba_f32(0, out.len(), Default::default())
            .unwrap(),
        [[2., 2., 2., 0.5], [0.; 4]]
    );
    let mut pass = file
        .animation_f32(out.len(), 1, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(pass.repetitions(), Some(1));
    assert_eq!(
        pass.next().unwrap().unwrap().pixels,
        [[2., 2., 2., 0.5], [0.; 4]]
    );
    let mut options = jpeg2k::DecodeOptions::default();
    options.max_samples = Some(7);
    assert!(file.animation_f32(out.len(), 1, options).is_err());
    assert!(file.decode_layer_rgba_f32(0, out.len(), options).is_err());
    assert!(file
        .decode_layer_rgba_f32(0, gray.len() - 1, Default::default())
        .is_err());
}

#[test]
fn invalid_layers_fail_before_output() {
    let gray = stream(&[&[1]], 8);
    let base = JpxLayer::new(&gray);
    let mut bad = [base; 6];
    bad[0].crop = Some((1, 0, 1, 1));
    bad[1].duration = Some(Duration::from_nanos(1));
    bad[2].persist = false;
    bad[3].premultiplied = true;
    bad[4].floating_point = true;
    bad[5].size = Some((0, 1));
    let mut out = vec![];
    for layer in bad {
        assert!(encode_jpx(&[base, layer], 1, 1, Some(0), &mut out).is_err());
        assert!(out.is_empty());
    }
    assert!(encode_jpx(&[], 1, 1, None, &mut out).is_err());
    assert!(encode_jpx(&[base], 1, 1, Some(255), &mut out).is_err());
    assert!(out.is_empty());
}

fn append(data: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
    data.extend_from_slice(&(8 + body.len() as u32).to_be_bytes());
    data.extend_from_slice(name);
    data.extend_from_slice(body);
}

#[test]
fn mapped_binary16_palette_and_direct_channel() {
    let stream = stream(&[&[0, 1], &[0x3c00, 0x3800]], 16);
    let mut file = b"\0\0\0\x0cjP  \r\n\x87\n".to_vec();
    append(&mut file, b"ftyp", b"jpx \0\0\0\0jpx ");
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 2, 0, 2, 15, 7, 0, 0],
    );
    append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, 16]);
    append(
        &mut header,
        b"pxfm",
        &[0, 3, 0, 0, 64, 10, 0, 1, 64, 10, 0, 2, 64, 10],
    );
    append(
        &mut header,
        b"pclr",
        &[0, 2, 2, 15, 143, 0x40, 0, 0xc0, 0, 0x34, 0, 0xb4, 0],
    );
    append(&mut header, b"cmap", &[0, 0, 1, 1, 0, 1, 0, 0, 0, 0, 1, 0]);
    append(&mut file, b"jp2h", &header);
    append(&mut file, b"jp2c", &stream);
    let parsed = JpxFile::parse(&file).unwrap();
    let planes = parsed
        .decode_float32(file.len(), Default::default())
        .unwrap();
    assert!(planes.components[0].signed);
    assert!(!planes.components[2].signed);
    assert_eq!(planes.components[0].samples, [-2., -0.25]);
    assert_eq!(
        parsed
            .decode_layer_rgba_f32(0, file.len(), Default::default())
            .unwrap(),
        [[-2., 1., 2., 1.], [-0.25, 0.5, 0.25, 1.]]
    );
}

#[test]
fn binary16_key_compares_signed_zero_by_word() {
    let source = stream(&[&[0, 0x8000]], 16);
    let mut file = b"\0\0\0\x0cjP  \r\n\x87\n".to_vec();
    append(&mut file, b"ftyp", b"jpx \0\0\0\0jpx ");
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 2, 0, 1, 15, 7, 0, 0],
    );
    append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    append(&mut header, b"pxfm", &[0, 1, 0, 0, 64, 10]);
    append(&mut file, b"jp2h", &header);
    let mut layer = vec![];
    append(&mut layer, b"opct", &[2, 1, 128, 0]);
    append(&mut file, b"jplh", &layer);
    append(&mut file, b"jp2c", &source);
    let file = JpxFile::parse(&file).unwrap();
    let p = file
        .decode_layer_rgba_f32(0, source.len(), Default::default())
        .unwrap();
    assert_eq!(p[0][3], 1.);
    assert_eq!(p[1][3], 0.);
    assert!(p[1][0].is_sign_negative());
}

#[test]
fn wide_integer_and_invalid_alpha() {
    let words = stream(&[&[0, 1 << 31, u32::MAX]], 32);
    let mut out = vec![];
    encode_jpx(&[JpxLayer::new(&words)], 3, 1, Some(0), &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    let p = file
        .decode_layer_rgba_f32(0, words.len(), Default::default())
        .unwrap();
    assert_eq!(p, [[0., 0., 0., 1.], [0.5, 0.5, 0.5, 1.], [1.; 4]]);
    for alpha in [f32::NAN, -0.1, f32::INFINITY, 1.1] {
        let invalid = stream(&[&[1f32.to_bits()], &[alpha.to_bits()]], 32);
        let mut layer = JpxLayer::new(&invalid);
        layer.floating_point = true;
        out.clear();
        encode_jpx(&[layer], 1, 1, None, &mut out).unwrap();
        let file = JpxFile::parse(&out).unwrap();
        let mut iter = file
            .animation_f32(invalid.len(), 1, Default::default())
            .unwrap()
            .unwrap();
        assert!(iter.next().unwrap().is_err());
        assert!(iter.next().is_none());
    }
}

#[test]
fn sycc_layers_preserve_samples_and_signal_color_conversion() {
    let data = stream(&[&[100], &[128], &[178]], 8);
    let rgb = JpxLayer::new(&data);
    let mut ycc = rgb;
    ycc.sycc = true;
    let mut out = Vec::new();
    encode_jpx(&[rgb, ycc], 1, 1, None, &mut out).unwrap();
    let start = out.windows(4).position(|v| v == b"rreq").unwrap() + 4;
    let width = usize::from(out[start]);
    let count = start + 1 + 2 * width;
    let n = u16::from_be_bytes([out[count], out[count + 1]]);
    assert!(out[count + 2..]
        .chunks_exact(2 + width)
        .take(usize::from(n))
        .any(|entry| entry[..2] == 23u16.to_be_bytes()));
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(
        file.decode_layer_rgba(0, out.len(), Default::default())
            .unwrap(),
        [[100, 128, 178, 255]]
    );
    assert_eq!(
        file.decode_layer_rgba(1, out.len(), Default::default())
            .unwrap(),
        [[170, 65, 100, 255]]
    );
    assert_eq!(file.codestream(1, out.len()).unwrap().as_ref(), data);
    let gray = stream(&[&[100]], 8);
    ycc.codestream = &gray;
    assert!(encode_jpx(&[ycc], 1, 1, None, &mut Vec::new()).is_err());
    ycc.codestream = &data;
    ycc.floating_point = true;
    assert!(encode_jpx(&[ycc], 1, 1, None, &mut Vec::new()).is_err());
}

#[test]
fn chroma_key_registered_sources_match_all_native_samples() {
    let streams = [
        stream(&[&[7, 7, 7]], 8),
        stream(&[&[1023, 1022, 1023]], 10),
        stream(&[&[4095, 4095, 4094]], 12),
    ];
    let sources = streams.each_ref().map(|codestream| jpeg2k::JpxSource {
        codestream,
        step: (1, 1),
        offset: (0, 0),
    });
    let mut layer = JpxLayer::registered((1, 1), &sources);
    layer.chroma_key = Some(&[7, 1023, 4095]);
    let mut bytes = vec![];
    encode_jpx(&[layer], 3, 1, None, &mut bytes).unwrap();
    assert!(bytes
        .windows(11)
        .any(|b| b == b"opct\x02\x03\x07\x03\xff\x0f\xff"));
    let pixels = JpxFile::parse(&bytes)
        .unwrap()
        .decode_layer_rgba(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(
        pixels.iter().map(|p| p[3]).collect::<Vec<_>>(),
        [0, 4095, 4095]
    );
    for key in [&[0][..], &[-1, 0, 0], &[0, 1024, 0], &[0, 0, 4096]] {
        layer.chroma_key = Some(key);
        bytes.clear();
        assert!(encode_jpx(&[layer], 3, 1, None, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}

#[test]
fn chroma_key_float_uses_raw_words_and_excludes_opacity_planes() {
    let gray = stream(&[&[0, 0x8000]], 16);
    let mut layer = JpxLayer::new(&gray);
    layer.floating_point = true;
    layer.chroma_key = Some(&[0x8000]);
    let mut bytes = vec![];
    encode_jpx(&[layer], 2, 1, None, &mut bytes).unwrap();
    let pixels = JpxFile::parse(&bytes)
        .unwrap()
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!([pixels[0][3], pixels[1][3]], [1., 0.]);
    layer.alpha_codestream = Some(&gray);
    bytes.clear();
    assert!(encode_jpx(&[layer], 2, 1, None, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
fn signed_chroma_key_roundtrip() {
    let mut options = Jpeg2kOptions::default();
    options.precision = 10;
    options.signed = true;
    options.num_decomp_levels = 0;
    let mut data = Vec::new();
    jpeg2k::encode_gray64(
        &[(-512i64) as u64, u64::MAX, 0, 511],
        4,
        1,
        &options,
        &mut data,
    )
    .unwrap();
    for value in [-513i64, -512, -1, 0, 511, 512] {
        let key = [value];
        let mut layer = JpxLayer::new(&data);
        layer.chroma_key = Some(&key);
        let mut bytes = Vec::new();
        let result = encode_jpx(&[layer], 4, 1, None, &mut bytes);
        if !(-512..=511).contains(&value) {
            assert!(result.is_err());
            assert!(bytes.is_empty());
            continue;
        }
        result.unwrap();
        let [hi, lo] = (value as i16).to_be_bytes();
        assert!(bytes
            .windows(8)
            .any(|w| w == [b'o', b'p', b'c', b't', 2, 1, hi, lo]));
        let file = JpxFile::parse(&bytes).unwrap();
        let pixels = file
            .decode_layer_rgba(0, bytes.len(), Default::default())
            .unwrap();
        for (pixel, sample) in pixels.iter().zip([-512i64, -1, 0, 511]) {
            let gray = (sample + 512) as u16;
            assert_eq!(
                *pixel,
                [gray, gray, gray, if sample == value { 0 } else { 1023 }]
            );
        }
    }
}

#[test]
fn instruction_layout_omits_defaults_and_rejects_legacy_rotation() {
    let gray = stream(&[&[17, 23]], 8);
    let mut layer = JpxLayer::new(&gray);
    let mut output = Vec::new();
    encode_jpx(&[layer], 2, 1, Some(0), &mut output).unwrap();
    let instruction = output.windows(4).position(|v| v == b"inst").unwrap() + 4;
    // Offset and size, no repeats, no timer tick.
    assert_eq!(
        &output[instruction..instruction + 8],
        &[0, 3, 0, 0, 0, 0, 0, 0]
    );
    layer.orientation = jpeg2k::JpxOrientation::Rotate90;
    output.clear();
    assert!(jpeg2k::encode_jpx_legacy_timing(&[layer], 1, 2, Some(0), &mut output).is_err());
    assert!(output.is_empty());
}
