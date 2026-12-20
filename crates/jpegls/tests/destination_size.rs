#![cfg(feature = "encode")]
use jpegls::{encode_image, EncodeOptions, MappingTable, MetadataSegment};

#[test]
fn estimate_includes_embedded_payloads() {
    let mut opts = EncodeOptions::default();
    let estimate = |o: &EncodeOptions| o.estimated_destination_size(16, 16, 1).unwrap();
    assert_eq!(estimate(&opts), 512 + 32 + 1058);
    opts.precision = Some(8);
    let base = 256 + 16 + 1058;
    assert_eq!(estimate(&opts), base);
    assert_eq!(
        opts.estimated_destination_size(16, 16, 3).unwrap(),
        768 + 48 + 1058
    );
    opts.add_metadata(MetadataSegment::Comment(&[0; 4096]))
        .unwrap();
    opts.mapping_tables = vec![Some(MappingTable::new(1, 2, vec![0; 512]).unwrap())];
    assert_eq!(estimate(&opts), base + 4100 + 512 + 7);
    let mut output = Vec::with_capacity(estimate(&opts));
    encode_image(&[0; 256], 16, 16, 1, &opts, &mut output).unwrap();
    assert!(output.len() <= estimate(&opts));
    opts.external_mapping_table_ids = vec![1];
    assert_eq!(estimate(&opts), base + 4100);
}

#[test]
fn rejects_invalid_frame_info() {
    let mut opts = EncodeOptions::default();
    assert!(opts.estimated_destination_size(1, 1, 0).is_err());
    assert!(opts.estimated_destination_size(0, 1, 1).is_err());
    assert!(opts
        .estimated_destination_size(u32::MAX, u32::MAX, 255)
        .is_err());
    opts.precision = Some(17);
    assert!(opts.estimated_destination_size(1, 1, 1).is_err());
}

#[test]
fn estimate_covers_headers_for_255_planar_scans() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let estimate = opts.estimated_destination_size(1, 1, 255).unwrap();
    let mut output = Vec::new();
    encode_image(&[0; 255], 1, 1, 255, &opts, &mut output).unwrap();
    assert!(estimate >= output.len(), "{estimate} < {}", output.len());
}

#[test]
fn estimate_counts_redefinitions_in_scan_order() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(16);
    let estimate = |o: &EncodeOptions| o.estimated_destination_size(1, 1, 3).unwrap();
    let base = estimate(&opts);
    let a = MappingTable::new(1, 3, vec![0; 196608]).unwrap();
    let b = MappingTable::new(1, 3, vec![1; 196608]).unwrap();
    opts.mapping_tables = vec![Some(a.clone()), Some(b), Some(a)];
    let bytes = 196608 + 4 * 7;
    assert_eq!(estimate(&opts), base + 3 * bytes);
    opts.scans = [0, 2, 1]
        .into_iter()
        .map(|component| jpegls::ScanSpec {
            components: vec![component],
            interleave_mode: jpegls::InterleaveMode::Planar,
            point_transform: 0,
            near: 0,
        })
        .collect();
    for deferred in [false, true] {
        opts.mapping_tables_at_scan = deferred;
        assert_eq!(estimate(&opts), base + 2 * bytes);
        let mut frame = Vec::new();
        encode_image(&[0; 3], 1, 1, 3, &opts, &mut frame).unwrap();
        let mut plain_options = opts.clone();
        plain_options.mapping_tables.clear();
        let mut plain = Vec::new();
        encode_image(&[0; 3], 1, 1, 3, &plain_options, &mut plain).unwrap();
        assert_eq!(frame.len() - plain.len(), 2 * bytes);
    }
}
