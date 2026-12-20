#![cfg(feature = "encode")]
//! T.801 equation M-18 with nominal channel maximum 1 for PXFM layers.
use jpeg2k::{
    encode_jpx, encode_planar32, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLab, JpxLayer,
    PlanarImage,
};

fn stream(bits: u8, signed: bool, words: &[u32]) -> Vec<u8> {
    let planes = PlanarImage {
        origin: (0, 0),
        width: 1,
        height: 1,
        components: words
            .iter()
            .map(|&word| ComponentPlane {
                width: 1,
                height: 1,
                sampling: (1, 1),
                precision: bits,
                signed,
                samples: vec![word],
            })
            .collect(),
    };
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    let mut raw = vec![];
    encode_planar32(&planes, &options, &mut raw).unwrap();
    raw
}

fn check(layer: JpxLayer<'_>, alpha: f32) {
    let mut bytes = vec![];
    encode_jpx(&[layer], 1, 1, None, &mut bytes).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    let pixels = file
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(pixels.len(), 1);
    assert_eq!(pixels[0][3], alpha);
    // D50 L*=50, a*=21.25, b*=-25. Little CMS transicc -i'*Lab4' -o'*sRGB' -t1.
    for (actual, expected) in pixels[0][..3].iter().zip([138.8912, 106.7814, 161.985]) {
        assert!((actual * 255. - expected).abs() < 0.01, "{pixels:?}");
    }
}

#[test]
fn binary16_premultiplied_and_binary32_keyed() {
    // Half of the unsigned default samples (0.5, 0.625, 0.25).
    let half = stream(16, false, &[0x3400, 0x3500, 0x3000, 0x3800]);
    let mut layer = JpxLayer::new(&half);
    layer.floating_point = true;
    layer.cielab = Some(JpxLab::Default);
    layer.premultiplied = true;
    check(layer, 0.5);

    let samples = [0.5f32, 0.625, 0.25].map(f32::to_bits);
    let single = stream(32, false, &samples);
    let mut layer = JpxLayer::new(&single);
    layer.floating_point = true;
    layer.cielab = Some(JpxLab::Default);
    let key = samples.map(i64::from);
    layer.chroma_key = Some(&key);
    check(layer, 0.);
}

#[test]
fn signed_fixed_point_and_custom_unsigned_offsets() {
    let signed = stream(10, true, &[128, 32, (-32i32) as u32]);
    let mut layer = JpxLayer::new(&signed);
    layer.fixed_point = Some(&[8; 3]);
    layer.cielab = Some(JpxLab::Default);
    check(layer, 1.);

    // Offsets divide by 2^precision, independently of the fractional bits.
    let unsigned = stream(10, false, &[128, 96, 96]);
    let mut layer = JpxLayer::new(&unsigned);
    layer.fixed_point = Some(&[8; 3]);
    layer.cielab = Some(JpxLab::Custom {
        ranges: [100, 170, 200],
        offsets: [0, 256, 512],
        illuminant: *b"\0D50",
    });
    check(layer, 1.);
}

#[test]
fn shared_and_per_channel_exponents() {
    let shared = stream(8, false, &[128, 160, 64, 128]);
    let mut layer = JpxLayer::new(&shared);
    layer.shared_exponent = true;
    layer.cielab = Some(JpxLab::Default);
    check(layer, 1.);

    let separate = stream(8, false, &[128, 80, 16, 128, 129, 130]);
    let mut layer = JpxLayer::new(&separate);
    layer.per_color_exponents = true;
    layer.cielab = Some(JpxLab::Default);
    check(layer, 1.);
}

#[test]
fn nonfinite_lab_is_available_as_planes_but_not_display_rgb() {
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let data = stream(32, false, &[value.to_bits(), 0, 0]);
        let mut layer = JpxLayer::new(&data);
        layer.cielab = Some(JpxLab::Default);
        layer.floating_point = true;
        let mut out = vec![];
        encode_jpx(&[layer], 1, 1, None, &mut out).unwrap();
        let file = JpxFile::parse(&out).unwrap();
        let raw = file
            .decode_layer_float32(0, out.len(), Default::default())
            .unwrap();
        assert_eq!(raw.components[0].samples[0].to_bits(), value.to_bits());
        assert!(file
            .decode_layer_rgba_f32(0, out.len(), Default::default())
            .is_err());
    }
}

#[test]
fn animation_blends_after_lab_conversion() {
    let black = stream(8, false, &[0]);
    let white = stream(16, false, &[0x3c00, 0x3800, 0x3600, 0x3800]);
    let mut layer = JpxLayer::new(&white);
    layer.floating_point = true;
    layer.cielab = Some(JpxLab::Default);
    let mut bytes = vec![];
    encode_jpx(&[JpxLayer::new(&black), layer], 1, 1, None, &mut bytes).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    let mut animation = file
        .animation_f32(bytes.len(), 2, Default::default())
        .unwrap()
        .unwrap();
    let frame = animation.next().unwrap().unwrap();
    assert_eq!(frame.pixels[0][3], 1.);
    for value in &frame.pixels[0][..3] {
        assert!((value - 0.5).abs() < 0.0001, "{value}");
    }
}
