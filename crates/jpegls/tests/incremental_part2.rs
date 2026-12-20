#![cfg(feature = "encode")]
#![cfg(feature = "part2")]
use jpegls::{
    decode_image, encode_image, EncodeOptions, EntropyCoding, NearChange, PlanarEncoder,
    PresetParameters, ScanExtensions,
};

#[test]
fn part_two_scan_state() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.scan_coding = vec![
        EntropyCoding::ExtendedGolomb,
        EntropyCoding::Arithmetic,
        EntropyCoding::Golomb,
    ];
    let mut extensions = vec![ScanExtensions::default(); 3];
    extensions[0].fixed_length_rows.push(2..5);
    extensions[0].initial_near_run = Some(1);
    extensions[1].start_extended_prediction = true;
    extensions[1].fourth_threshold = 90;
    extensions[1].visual_threshold = Some(5);
    extensions[2].near_changes.push(NearChange {
        row: 4,
        near: 2,
        near_run: 1,
        presets: None,
    });
    opts.scan_extensions = extensions;
    let samples: Vec<u16> = (0..384).map(|i| ((i * 47) % 256) as u16).collect();
    let mut reference = Vec::new();
    encode_image(&samples, 16, 8, 3, &opts, &mut reference).unwrap();
    let mut bytes = Vec::new();
    let mut encoder = PlanarEncoder::new(16, 8, 3, &opts, &mut bytes).unwrap();
    for plane in samples.chunks_exact(128) {
        encoder.encode_plane(plane).unwrap();
    }
    encoder.finish().unwrap();
    assert_eq!(bytes, reference);
    assert_eq!(decode_image(&bytes).unwrap().samples.len(), samples.len());
}

#[test]
fn changing_maximum_is_retryable() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.near_changes.push(NearChange {
        row: 2,
        near: 0,
        near_run: 0,
        presets: Some((
            PresetParameters {
                max_value: 100,
                ..Default::default()
            },
            0,
        )),
    });
    let mut bytes = Vec::new();
    let mut encoder = PlanarEncoder::new(4, 4, 1, &opts, &mut bytes).unwrap();
    let mut samples = [255; 16];
    assert!(encoder.encode_plane(&samples).is_err());
    samples[8..].fill(100);
    encoder.encode_plane(&samples).unwrap();
    encoder.finish().unwrap();
    assert_eq!(decode_image(&bytes).unwrap().samples, samples);
}

#[test]
fn mapped_maximum_change_checks_restored_indices_before_writing() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.presets = Some(PresetParameters {
        max_value: 127,
        ..Default::default()
    });
    opts.mapping_tables = vec![Some(
        jpegls::MappingTable::new(1, 1, (0..128).collect()).unwrap(),
    )];
    opts.near_changes.push(NearChange {
        row: 2,
        near: 0,
        near_run: 0,
        presets: Some((
            PresetParameters {
                max_value: 255,
                ..Default::default()
            },
            0,
        )),
    });
    for value in [127, 128] {
        let mut samples = [0; 16];
        samples[8..].fill(value);
        let mut bytes = Vec::new();
        let mut encoder = PlanarEncoder::new(4, 4, 1, &opts, &mut bytes).unwrap();
        if value == 128 {
            assert!(encoder.encode_plane(&samples).is_err());
            assert!(encoder.finish().is_err());
            assert!(bytes.is_empty());
        } else {
            encoder.encode_plane(&samples).unwrap();
            encoder.finish().unwrap();
            let mut expected = Vec::new();
            encode_image(&samples, 4, 4, 1, &opts, &mut expected).unwrap();
            assert_eq!(bytes, expected);
        }
    }
}
