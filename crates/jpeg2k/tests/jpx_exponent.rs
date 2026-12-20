#![cfg(feature = "encode")]
use jpeg2k::{
    encode_jpx, encode_planar32, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLayer, JpxSource,
    PlanarImage,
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

fn encode(channels: &[(u8, bool, &[u32])]) -> Vec<u8> {
    let source = stream(channels);
    let mut layer = JpxLayer::new(&source);
    layer.shared_exponent = true;
    let mut bytes = vec![];
    encode_jpx(&[layer], channels[0].2.len() as u32, 1, None, &mut bytes).unwrap();
    bytes
}

#[test]
fn rgbe_box_fields_and_reconstruction() {
    let bytes = encode(&[
        (10, true, &[(-3i32) as u32, 4]),
        (8, false, &[2, 128]),
        (8, false, &[8, 1]),
        (8, false, &[135, 138]),
    ]);
    let r = body(&bytes, b"rreq");
    let width = usize::from(bytes[r]);
    let n = r + 1 + 2 * width;
    let count = u16::from_be_bytes([bytes[n], bytes[n + 1]]);
    assert!(bytes[n + 2..]
        .chunks_exact(2 + width)
        .take(count.into())
        .any(|v| v[..2] == 82u16.to_be_bytes()));
    let at = body(&bytes, b"pxfm");
    assert_eq!(
        &bytes[at..at + 18],
        &[0, 4, 0, 0, 16, 0, 0, 1, 16, 0, 0, 2, 16, 0, 0, 3, 32, 0]
    );
    let at = body(&bytes, b"cdef");
    assert_eq!(&bytes[at..at + 2], &[0, 4]);
    for (i, entry) in bytes[at + 2..at + 26].chunks_exact(6).enumerate() {
        assert_eq!(entry[..2], (i as u16).to_be_bytes());
        if i < 3 {
            assert_eq!(&entry[2..], &[0, 0, 0, i as u8 + 1]);
        } else {
            assert_eq!(&entry[4..], &[0, 0]);
        }
    }
    let file = JpxFile::parse(&bytes).unwrap();
    let expected = [[-1.5, 1., 4., 1.], [16., 512., 4., 1.]];
    let planar = file
        .decode_layer_float32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(planar.components.len(), 3);
    for (i, plane) in planar.components.iter().enumerate() {
        assert_eq!(plane.samples, expected.map(|v| v[i]));
    }
    assert_eq!(
        file.decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .unwrap(),
        expected
    );
    let mut pass = file
        .animation_f32(bytes.len(), 1, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(pass.next().unwrap().unwrap().pixels, expected);
    assert!(pass.next().is_none());
}

#[test]
fn signed_exponent_matches_one_colour_and_ignores_type() {
    let mut bytes = encode(&[
        (8, true, &[(-8i32) as u32, 64]),
        (10, true, &[(-1i32) as u32, 130]),
    ]);
    let c = body(&bytes, b"cdef") + 2;
    // T.801 Table M.35bis. Exponent type is ignored, association
    // may be the same colour as the mantissa rather than the whole image.
    bytes[c + 8..c + 12].copy_from_slice(&[0, 1, 0, 1]);
    let file = JpxFile::parse(&bytes).unwrap();
    let p = file
        .decode_layer_float32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(p.components.len(), 1);
    assert_eq!(p.components[0].samples, [-f32::from_bits(1 << 15), 1.]);
    let px = file
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(px[0][0], -f32::from_bits(1 << 15));
    assert_eq!(px[1], [1.; 4]);
}

#[test]
fn exponent_first_and_reordered_colour_associations() {
    let mut bytes = encode(&[
        (8, false, &[134]),
        (8, false, &[2]),
        (8, false, &[3]),
        (8, false, &[4]),
    ]);
    let f = body(&bytes, b"pxfm") + 2;
    bytes[f + 2] = 32;
    bytes[f + 14] = 16;
    let c = body(&bytes, b"cdef") + 2;
    for (i, association) in [0, 3, 2, 1].into_iter().enumerate() {
        bytes[c + 6 * i + 2..c + 6 * i + 6].copy_from_slice(&[0, 0, 0, association]);
    }
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(
        file.decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .unwrap(),
        [[1., 0.75, 0.5, 1.]]
    );
    let p = file
        .decode_layer_float32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(p.components.len(), 3);
    assert_eq!(
        p.components
            .iter()
            .map(|c| c.samples[0])
            .collect::<Vec<_>>(),
        [0.5, 0.75, 1.]
    );
}

#[test]
fn missing_or_unmatched_exponent_is_rejected() {
    let data = encode(&[
        (8, false, &[1]),
        (8, false, &[2]),
        (8, false, &[3]),
        (8, false, &[136]),
    ]);
    let f = body(&data, b"pxfm") + 2;
    let c = body(&data, b"cdef") + 2;
    for (offset, value) in [(f + 14, 16), (c + 23, 1), (c + 23, 4)] {
        let mut bytes = data.clone();
        bytes[offset] = value;
        let file = JpxFile::parse(&bytes).unwrap();
        assert!(file
            .decode_layer_float32(0, bytes.len(), Default::default())
            .is_err());
        assert!(file
            .decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .is_err());
    }
}

#[test]
fn inline_rgb_exponents_preserve_signed_mantissas_and_component_order() {
    let raw = stream(&[
        (12, true, &[(-3i32) as u32, 5]),
        (9, false, &[256, 1]),
        (10, true, &[7, (-4i32) as u32]),
        (8, false, &[135, 137]),
        (8, false, &[128, 138]),
        (8, false, &[136, 134]),
    ]);
    let mut layer = JpxLayer::new(&raw);
    layer.per_color_exponents = true;
    let mut bytes = Vec::new();
    encode_jpx(&[layer], 2, 1, Some(0), &mut bytes).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.codestream(0, bytes.len()).unwrap().as_ref(), raw);
    let pixels = file
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(pixels, [[-1.5, 1., 7., 1.], [10., 4., -1., 1.]]);
    let mut limited = jpeg2k::DecodeOptions::default();
    limited.max_samples = Some(11);
    assert!(file.decode_layer_float32(0, bytes.len(), limited).is_err());
    limited.max_samples = Some(12);
    assert!(file.decode_layer_float32(0, bytes.len(), limited).is_ok());

    // Swap the red and blue exponent associations without moving samples.
    let records = body(&bytes, b"cdef") + 2;
    bytes.swap(records + 3 * 6 + 5, records + 5 * 6 + 5);
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(
        file.decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .unwrap(),
        [[-3., 1., 3.5, 1.], [1.25, 4., -8., 1.]]
    );
}

fn gray(samples: [u32; 2]) -> Vec<u8> {
    stream(&[(8, false, &samples)])
}

fn source(data: &[u8]) -> JpxSource<'_> {
    JpxSource {
        codestream: data,
        step: (1, 1),
        offset: (0, 0),
    }
}

fn check<const N: usize>(channels: [[u32; 2]; N], expected: [[f32; 4]; 2]) {
    let streams = channels.map(gray);
    let sources = streams.each_ref().map(|data| source(data));
    let mut layer = JpxLayer::registered((1, 1), &sources);
    layer.per_color_exponents = true;
    let mut bytes = Vec::new();
    encode_jpx(&[layer], 2, 1, None, &mut bytes).unwrap();

    // Both halves use matching one-based color associations. In particular,
    // the gray exponent must not be written as a shared exponent (zero).
    let cdef = body(&bytes, b"cdef");
    assert_eq!(&bytes[cdef..cdef + 2], &(N as u16).to_be_bytes());
    for i in 0..N {
        let at = cdef + 2 + i * 6;
        assert_eq!(&bytes[at..at + 2], &(i as u16).to_be_bytes());
        assert_eq!(
            &bytes[at + 4..at + 6],
            &((i % (N / 2) + 1) as u16).to_be_bytes()
        );
    }

    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.layer_dimensions(0, bytes.len()).unwrap(), (2, 1));
    let planar = file
        .decode_layer_float32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(planar.components.len(), N / 2);
    for (c, plane) in planar.components.iter().enumerate() {
        assert_eq!(plane.samples, expected.map(|pixel| pixel[c]));
    }
    assert_eq!(
        file.decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .unwrap(),
        expected
    );
    let mut pass = file
        .animation_f32(bytes.len(), 1, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(pass.next().unwrap().unwrap().pixels, expected);
    assert!(pass.next().is_none());
}

#[test]
fn registered_rgb_with_independent_exponents() {
    // Channel order R, G, B, Er, Eg, Eb. Scale each mantissa by 2^(E-136).
    check(
        [[3, 5], [4, 7], [9, 2], [135, 140], [136, 133], [138, 137]],
        [[1.5, 4., 36., 1.], [80., 0.875, 4., 1.]],
    );
}

#[test]
fn registered_gray_with_its_own_exponent() {
    check(
        [[5, 3], [134, 137]],
        [[1.25, 1.25, 1.25, 1.], [6., 6., 6., 1.]],
    );
}

#[test]
fn reject_incomplete_and_conflicting_exponent_layouts() {
    let streams = [[1, 2], [3, 4], [5, 6], [136, 137], [138, 139], [140, 141]].map(gray);
    let sources = streams.each_ref().map(|data| source(data));
    for count in 1..=6 {
        let mut layer = JpxLayer::registered((1, 1), &sources[..count]);
        layer.per_color_exponents = true;
        // Two and six channels are valid only with one exponent mode selected.
        layer.shared_exponent = matches!(count, 2 | 6);
        let mut out = vec![];
        assert!(
            encode_jpx(&[layer], 2, 1, None, &mut out).is_err(),
            "{count}"
        );
    }
}
