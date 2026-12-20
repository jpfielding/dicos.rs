#![cfg(feature = "encode")]
use jpeg2k::{
    encode_gray64, encode_jpx, externalize_jpx, Jpeg2kOptions, JpxFile, JpxFragment,
    JpxFragmentStorage, JpxLayer,
};

#[test]
fn binary32_ranges_match_inline_and_preserve_signed_zero() {
    let values = [0.0f32, -0.0, -2.5, 1.125, f32::from_bits(1)];
    let words = values.map(|v| u64::from(v.to_bits()));
    let width = values.len() as u32;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.num_decomp_levels = 0;
    let mut stream = Vec::new();
    encode_gray64(&words, width, 1, &opts, &mut stream).unwrap();

    let mut layer = JpxLayer::new(&stream);
    layer.binary_fraction_bits = Some(&[23]);
    let mut inline = Vec::new();
    encode_jpx(&[layer], width, 1, None, &mut inline).unwrap();
    let local = JpxFile::parse(&inline).unwrap();
    let limit = stream.len();
    let fragments = [
        JpxFragment {
            url: "gray",
            offset: 0,
            length: 1,
        },
        JpxFragment {
            url: "gray",
            offset: 1,
            length: limit as u32 - 1,
        },
    ];
    let index = externalize_jpx(&inline, &[&fragments], JpxFragmentStorage::Local).unwrap();
    let external = JpxFile::parse(&index).unwrap();
    let read = |url: &str, offset: u64, dst: &mut [u8]| {
        assert_eq!(url, "gray");
        let start = offset as usize;
        dst.copy_from_slice(&stream[start..start + dst.len()]);
        Ok(())
    };
    let planes = external
        .decode_layer_float32_with_ranges(0, limit, Default::default(), read)
        .unwrap();
    let rgba = external
        .decode_layer_rgba_f32_with_ranges(0, limit, Default::default(), read)
        .unwrap();
    assert_eq!(
        planes,
        local
            .decode_layer_float32(0, limit, Default::default())
            .unwrap()
    );
    assert_eq!(
        rgba,
        local
            .decode_layer_rgba_f32(0, limit, Default::default())
            .unwrap()
    );
    assert_eq!(rgba.len(), values.len());
    for (i, value) in values.into_iter().enumerate() {
        assert_eq!(planes.components[0].samples[i].to_bits(), value.to_bits());
        assert_eq!(
            rgba[i].map(f32::to_bits),
            [value, value, value, 1.0].map(f32::to_bits)
        );
    }
}
