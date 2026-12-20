#![cfg(feature = "encode")]
use jpegls::{
    decode_image, encode_image, read_header, read_spiff, write_spiff, EncodeOptions,
    MetadataSegment::Comment, PlanarEncoder, SpiffEntry, SpiffHeader,
};

const PIXELS: [u16; 6] = [0, 1, 255, 99, 40, 128];

fn both(opts: &EncodeOptions) -> Vec<u8> {
    let mut image = Vec::new();
    encode_image(&PIXELS, 3, 2, 1, opts, &mut image).unwrap();
    let mut streamed = Vec::new();
    let mut encoder = PlanarEncoder::new(3, 2, 1, opts, &mut streamed).unwrap();
    encoder.encode_plane(&PIXELS).unwrap();
    let size = encoder.finish_with_size().unwrap();
    assert_eq!(size, streamed.len() as u64);
    assert_eq!(streamed, image);
    image
}

#[test]
fn directory_precedes_metadata_and_counts_toward_even_length() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let note = Comment(b"abc");
    opts.add_metadata(note).unwrap();
    let plain = both(&opts);
    let header = SpiffHeader::from_dimensions(3, 2, 8, 1, 8).unwrap();
    for title in [&b"AB"[..], b"ABC"] {
        let entries = [SpiffEntry {
            tag: 6,
            data: title,
        }];
        let mut expected = Vec::new();
        write_spiff(&plain, &header, &entries, &mut expected).unwrap();
        opts.set_spiff(header, &entries).unwrap();
        assert_eq!(both(&opts), expected);
        opts.even_destination_size = true;
        if expected.len() % 2 != 0 {
            expected.insert(expected.len() - 2, 0xff);
        }
        let encoded = both(&opts);
        assert_eq!(encoded, expected);
        let file = read_spiff(&encoded).unwrap().unwrap();
        assert_eq!(file.header, header);
        assert_eq!(file.entries, entries);
        assert_eq!(read_header(file.image).unwrap().metadata, [note]);
        assert_eq!(decode_image(&encoded).unwrap().samples, PIXELS);
        opts.even_destination_size = false;
        opts.clear_spiff();
        assert_eq!(both(&opts), plain);
    }
}

#[test]
fn invalid_directory_and_mismatched_frame_fail_before_output() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let header = SpiffHeader::from_dimensions(3, 2, 8, 1, 8).unwrap();
    assert!(SpiffHeader::from_dimensions(3, 2, 8, 1, 10).is_err());
    for entry in [
        SpiffEntry { tag: 1, data: &[] },
        SpiffEntry {
            tag: 6,
            data: &[0; 65530],
        },
    ] {
        assert!(opts.set_spiff(header, &[entry]).is_err());
    }
    for mismatch in [
        SpiffHeader { width: 4, ..header },
        SpiffHeader {
            height: 3,
            ..header
        },
        SpiffHeader {
            bits_per_sample: 12,
            ..header
        },
        SpiffHeader::from_dimensions(3, 2, 8, 3, 10).unwrap(),
    ] {
        opts.set_spiff(mismatch, &[]).unwrap();
        let mut out = Vec::new();
        assert!(encode_image(&PIXELS, 3, 2, 1, &opts, &mut out).is_err());
        assert!(out.is_empty());
        assert!(PlanarEncoder::new(3, 2, 1, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn color_transform_app8_is_distinct_from_spiff_directory() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.interleave_mode = jpegls::InterleaveMode::Sample;
    opts.color_transform = jpegls::ColorTransform::Hp1;
    let header = SpiffHeader::from_dimensions(2, 1, 8, 3, 10).unwrap();
    opts.set_spiff(header, &[]).unwrap();
    let mut output = Vec::new();
    let mut encoder = PlanarEncoder::new(2, 1, 3, &opts, &mut output).unwrap();
    encoder.encode_scan(&PIXELS).unwrap();
    let size = encoder.finish_with_size().unwrap();
    assert_eq!(size, output.len() as u64);
    let file = read_spiff(&output).unwrap().unwrap();
    assert_eq!(file.header, header);
    assert!(file.entries.is_empty());
    assert!(file.image.windows(4).any(|w| w == b"mrfx"));
    assert_eq!(decode_image(&output).unwrap().samples, PIXELS);
}

#[test]
fn rejected_replacement_preserves_owned_directory_and_auto_precision_checks() {
    let mut opts = EncodeOptions::default();
    let header = SpiffHeader::from_dimensions(3, 2, 8, 1, 8).unwrap();
    let mut title = *b"original";
    opts.set_spiff(
        header,
        &[SpiffEntry {
            tag: 6,
            data: &title,
        }],
    )
    .unwrap();
    title.fill(0);
    assert!(opts
        .set_spiff(header, &[SpiffEntry { tag: 1, data: &[] }])
        .is_err());
    let mut out = Vec::new();
    // A 9-bit input conflicts with the configured 8-bit directory.
    assert!(encode_image(&[256; 6], 3, 2, 1, &opts, &mut out).is_err());
    assert!(out.is_empty());
    encode_image(&PIXELS, 3, 2, 1, &opts, &mut out).unwrap();
    let file = read_spiff(&out).unwrap().unwrap();
    assert_eq!(
        file.entries,
        [SpiffEntry {
            tag: 6,
            data: b"original"
        }]
    );
}
