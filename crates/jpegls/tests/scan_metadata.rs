#![cfg(feature = "encode")]
use jpegls::{
    decode_image, encode_image, visit_metadata, ColorTransform, EncodeOptions, InterleaveMode,
    MetadataSegment::{Application, Comment},
    PlanarEncoder,
};

#[test]
fn incremental_and_one_shot_markers_match_in_scan_order() {
    let samples: Vec<u16> = (0..105).map(|i| (i * 31) % 256).collect();
    for coupled in [false, true] {
        if coupled && !cfg!(feature = "part2") {
            continue;
        }
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        if coupled {
            opts.lifting_transform = Some(jpegls::LiftingTransform {
                maximum: 255,
                steps: [
                    (2, true, 2, vec![1, 1]),
                    (1, false, 0, vec![1, 0]),
                    (3, false, 0, vec![1, 0]),
                ]
                .map(
                    |(component, centered, shift, weights)| jpegls::LiftingStep {
                        component,
                        centered,
                        shift,
                        weights,
                    },
                )
                .into(),
            });
        }
        opts.interleave_mode = InterleaveMode::Planar;
        opts.even_destination_size = true;
        opts.add_metadata(Comment(b"file")).unwrap();
        opts.add_scan_metadata(2, Comment(b"last")).unwrap();
        opts.add_scan_metadata(0, Application(3, b"first")).unwrap();
        opts.add_scan_metadata(1, Comment(b"before")).unwrap();
        let middle = Application(7, b"\xff\xda\xff\xd9");
        let mut incremental = Vec::new();
        let mut writer = PlanarEncoder::new(7, 5, 3, &opts, &mut incremental).unwrap();
        writer.encode_plane(&samples[..35]).unwrap();
        assert!(writer.add_metadata(Application(16, b"bad")).is_err());
        writer.add_metadata(middle).unwrap();
        assert!(writer.encode_plane(&samples[35..69]).is_err());
        writer.encode_plane(&samples[35..70]).unwrap();
        writer.encode_plane(&samples[70..]).unwrap();
        assert!(writer.add_metadata(Comment(b"late")).is_err());
        let size = writer.finish_with_size().unwrap();
        assert_eq!(size, incremental.len() as u64);
        assert_eq!(size % 2, 0);

        opts.add_scan_metadata(1, middle).unwrap();
        let mut encoded = Vec::new();
        encode_image(&samples, 7, 5, 3, &opts, &mut encoded).unwrap();
        assert_eq!(incremental, encoded);
        assert_eq!(decode_image(&encoded).unwrap().samples, samples);
        let mut seen = vec![];
        visit_metadata(&encoded, |i, segment| {
            if !matches!(segment, Application(8, _)) {
                seen.push((i, segment));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            seen,
            [
                (0, Comment(b"file")),
                (0, Application(3, b"first")),
                (1, Comment(b"before")),
                (1, middle),
                (2, Comment(b"last"))
            ]
        );
    }
}

#[test]
fn validate_scan_indices_before_output_and_clear_all_metadata() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.interleave_mode = InterleaveMode::Sample;
    let estimate = |o: &EncodeOptions| o.estimated_destination_size(1, 1, 3).unwrap();
    let base = estimate(&opts);
    opts.add_metadata(Comment(b"abc")).unwrap();
    opts.add_scan_metadata(0, Application(1, b"xyz")).unwrap();
    assert_eq!(estimate(&opts), base + 14);
    assert!(opts.add_scan_metadata(0, Comment(&[0; 65534])).is_err());
    assert!(opts.add_scan_metadata(usize::MAX, Comment(b"")).is_err());
    opts.add_scan_metadata(1, Comment(b"no second scan"))
        .unwrap();
    let mut out = Vec::new();
    assert!(encode_image(&[1, 2, 3], 1, 1, 3, &opts, &mut out).is_err());
    assert!(PlanarEncoder::new(1, 1, 3, &opts, &mut out).is_err());
    assert!(out.is_empty());
    opts.clear_metadata();
    assert_eq!(estimate(&opts), base);
    encode_image(&[1, 2, 3], 1, 1, 3, &opts, &mut out).unwrap();
    visit_metadata(&out, |_, _| panic!("unexpected marker")).unwrap();
}

#[test]
fn failed_marker_write_cannot_be_retried_as_a_scan() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let mut storage = [0u8; 64];
    let mut output = &mut storage[..];
    let mut writer = PlanarEncoder::new(1, 1, 1, &opts, &mut output).unwrap();
    let result = writer
        .add_metadata(Comment(&[0; 100]))
        .and_then(|_| writer.encode_plane(&[9]));
    assert!(matches!(result, Err(jpegls::CodecError::Io(_))));
    assert_eq!(writer.bytes_written(), 64);
    assert!(writer.add_metadata(Comment(b"retry")).is_err());
    assert!(writer.encode_plane(&[9]).is_err());
    assert!(writer.finish().is_err());
}

#[test]
fn hp_transform_preserves_pending_marker() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.color_transform = ColorTransform::Hp1;
    opts.interleave_mode = InterleaveMode::Sample;
    let mut out = Vec::new();
    let mut writer = PlanarEncoder::new(1, 1, 3, &opts, &mut out).unwrap();
    writer.add_metadata(Comment(b"hp")).unwrap();
    writer.encode_scan(&[1, 2, 3]).unwrap();
    writer.finish().unwrap();
    opts.add_scan_metadata(0, Comment(b"hp")).unwrap();
    let mut expected = Vec::new();
    encode_image(&[1, 2, 3], 1, 1, 3, &opts, &mut expected).unwrap();
    assert_eq!(out, expected);
    assert_eq!(decode_image(&out).unwrap().samples, [1, 2, 3]);
}
