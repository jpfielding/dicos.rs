#![cfg(feature = "encode")]
use jpegli::{
    decode, encode_abbreviated, encode_with_options, read_adobe_header, read_icc_profile,
    visit_markers, write_icc_profile, write_marker, AdobeHeader, ColorMarker, Component,
    EncodeOptions, HuffmanTables,
};

fn encode(opts: &EncodeOptions) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode_with_options(&[0, 255, 8191, 65535], 2, 2, opts, &mut bytes).unwrap();
    bytes
}

#[test]
fn ordered_metadata_matches_standalone_writers() {
    let mut opts = EncodeOptions::default();
    let profile: Vec<_> = (0..140_000).map(|n| (n * 37) as u8).collect();
    let comment = [0xff, 0xd9, 0, 0xff, 0xda];
    let mut expected = write_marker(&encode(&opts), 0xe1, b"Exif\0\0").unwrap();
    expected = write_icc_profile(&expected, &profile).unwrap();
    expected = write_marker(&expected, 0xfe, &comment).unwrap();
    expected = write_marker(&expected, 0xef, &[]).unwrap();
    opts.add_marker(0xe1, b"Exif\0\0").unwrap();
    opts.add_icc_profile(&profile).unwrap();
    opts.add_marker(0xfe, &comment).unwrap();
    opts.add_marker(0xef, &[]).unwrap();

    let encoded = encode(&opts);
    assert!(encoded == expected);
    let mut markers = Vec::new();
    visit_markers(&encoded, |code, _| markers.push(code)).unwrap();
    assert_eq!(markers, [0xe0, 0xe1, 0xe2, 0xe2, 0xe2, 0xfe, 0xef]);
    assert!(read_icc_profile(&encoded).unwrap().as_deref() == Some(profile.as_slice()));
    assert_eq!(decode(&encoded, 2, 2).unwrap().0, [0, 255, 8191, 65535]);
    opts.clear_metadata();
    assert_eq!(encode(&opts), encode(&EncodeOptions::default()));
    opts.add_icc_profile(b"second").unwrap();
}

#[test]
fn abbreviated_stream_keeps_metadata_on_image_only() {
    let planes: Vec<_> = (1..=3)
        .map(|id| Component {
            id,
            sampling: (1, 1),
            samples: vec![id.into(), 17, 31, 65535],
        })
        .collect();
    let mut opts = EncodeOptions::default();
    let adobe = AdobeHeader::default();
    opts.color_marker = ColorMarker::Adobe(adobe);
    let encode_pair = |opts: &EncodeOptions| {
        let (mut tables, mut image) = (vec![], vec![]);
        encode_abbreviated(&planes, 2, 2, opts, &mut tables, &mut image).unwrap();
        (tables, image)
    };
    let plain = encode_pair(&opts);
    let max = vec![5; 65533];
    opts.add_marker(0xfe, &max).unwrap();
    opts.add_icc_profile(b"profile").unwrap();
    let (tables, image) = encode_pair(&opts);
    assert_eq!(tables, plain.0);
    let expected = write_marker(&plain.1, 0xfe, &max).unwrap();
    assert!(image == write_icc_profile(&expected, b"profile").unwrap());
    assert_eq!(read_adobe_header(&image).unwrap(), Some(adobe));
    let mut decoder = HuffmanTables::default();
    decoder.install(&tables).unwrap();
    assert_eq!(decoder.decode_image(&image, 2, 2).unwrap().planes, planes);
    opts.clear_metadata();
    assert_eq!(encode_pair(&opts), plain);
}

#[test]
fn invalid_metadata_does_not_modify_options() {
    let mut opts = EncodeOptions::default();
    opts.add_marker(0xfe, b"keep").unwrap();
    let original = opts.clone();
    for (code, body) in [
        (0xda, &[][..]),
        (0xe0, b"JFIF\0"),
        (0xee, b"Adobe"),
        (0xe2, b"ICC_PROFILE\0"),
        (0xef, &vec![0; 65534]),
    ] {
        assert!(opts.add_marker(code, body).is_err());
        assert_eq!(opts, original);
    }
    for profile in [&[][..], &vec![0; 65519 * 255 + 1]] {
        assert!(opts.add_icc_profile(profile).is_err());
        assert_eq!(opts, original);
    }
    opts.add_icc_profile(b"first").unwrap();
    let before = opts.clone();
    assert!(opts.add_icc_profile(b"duplicate").is_err());
    assert_eq!(opts, before);
}
