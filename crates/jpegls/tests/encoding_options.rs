#![cfg(feature = "encode")]
use jpegls::{encode_image, EncodeOptions};

fn encode(samples: &[u16], components: u8, opts: &EncodeOptions) -> Vec<u8> {
    let mut frame = Vec::new();
    encode_image(
        samples,
        (samples.len() / usize::from(components)) as u32,
        1,
        components,
        opts,
        &mut frame,
    )
    .unwrap();
    frame
}

#[test]
fn default_bytes_and_even_destination() {
    let mut expected = vec![
        255, 216, 255, 247, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0, 255, 218, 0, 8, 1, 1, 0, 0, 0, 0,
        128, 255, 217,
    ];
    let mut even = EncodeOptions::default();
    even.even_destination_size = true;
    assert_eq!(encode(&[0], 1, &Default::default()), expected);
    assert_eq!(encode(&[0], 1, &even), expected);

    expected[6] = 16;
    expected.splice(25..26, [64, 0]);
    assert_eq!(encode(&[65535], 1, &Default::default()), expected);
    expected.insert(expected.len() - 2, 255);
    let frame = encode(&[65535], 1, &even);
    assert_eq!(frame, expected);
    assert_eq!(jpegls::decode_image(&frame).unwrap().samples, [65535]);
}

#[test]
fn jai_explicit_defaults_start_at_thirteen_bits() {
    for precision in [8, 12, 13, 16] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(precision);
        opts.jai_presets = true;
        let frame = encode(&[1], 1, &opts);
        opts.jai_presets = false;
        let mut expected = encode(&[1], 1, &opts);
        if precision > 12 {
            let [hi, lo] = (u16::MAX >> (16 - precision)).to_be_bytes();
            // LSE ID 1 with explicit MAXVAL, T1, T2, T3 and RESET.
            expected.splice(
                15..15,
                [255, 248, 0, 13, 1, hi, lo, 0, 18, 0, 67, 1, 20, 0, 64],
            );
        }
        assert_eq!(frame, expected);
        assert_eq!(jpegls::decode_image(&frame).unwrap().samples, [1]);
    }
}

#[test]
fn version_comment_once_per_multiscan_image() {
    for combined in [false, true] {
        let samples = [0, 1, 2, if combined { 65535 } else { 255 }];
        let mut opts = EncodeOptions::default();
        opts.include_version = true;
        opts.jai_presets = combined;
        opts.even_destination_size = combined;
        let frame = encode(&samples, 2, &opts);
        let (image, metadata) =
            jpegls::decode_image_with_metadata(&frame, &Default::default()).unwrap();
        assert_eq!(image.samples, samples);
        let [jpegls::MetadataSegment::Comment(comment)] = metadata.as_slice() else {
            panic!("expected a single version comment")
        };
        let text = std::str::from_utf8(comment).unwrap();
        assert!(text.contains(env!("CARGO_PKG_NAME")));
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(frame.windows(2).filter(|p| *p == [255, 218]).count(), 2);
        if combined {
            assert_eq!(frame.len() % 2, 0);
            assert!(frame.windows(5).any(|p| p == [255, 248, 0, 13, 1]));
        }
    }
}

#[test]
fn partial_writes_count_only_accepted_bytes() {
    struct OneByte(Vec<u8>);
    impl std::io::Write for OneByte {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.extend(buf.first());
            Ok(buf.len().min(1))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut opts = EncodeOptions::default();
    opts.even_destination_size = true;
    for value in [0, 65535] {
        let mut dest = OneByte(Vec::new());
        encode_image(&[value], 1, 1, 1, &opts, &mut dest).unwrap();
        assert_eq!(dest.0, encode(&[value], 1, &opts));
    }
}

#[test]
fn metadata_precedes_scans_and_counts_toward_padding() {
    use jpegls::MetadataSegment::{Application, Comment};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.even_destination_size = true;
    let original = encode(&[0], 1, &opts);
    let markers = [Comment(b"a"), Application(15, &[255, 217]), Comment(b"")];
    for marker in markers {
        opts.add_metadata(marker).unwrap();
    }
    for bad in [
        Application(16, b""),
        Application(8, b"mrfx\x01"),
        Application(8, b"SPIFF\0"),
        Comment(&vec![0; 65534]),
    ] {
        assert!(opts.add_metadata(bad).is_err());
    }
    let encoded = encode(&[0], 1, &opts);
    assert_eq!(encoded.len() % 2, 0);
    assert!(encoded.ends_with(&[255, 255, 217]));
    let (image, metadata) =
        jpegls::decode_image_with_metadata(&encoded, &Default::default()).unwrap();
    assert_eq!(metadata, markers);
    assert_eq!(image.samples, [0]);
    let mut streamed = Vec::new();
    let mut encoder = jpegls::PlanarEncoder::new(1, 1, 1, &opts, &mut streamed).unwrap();
    encoder.encode_plane(&[0]).unwrap();
    encoder.finish().unwrap();
    assert_eq!(streamed, encoded);
    opts.clear_metadata();
    assert_eq!(encode(&[0], 1, &opts), original);
}
