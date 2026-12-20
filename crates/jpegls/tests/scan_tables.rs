#![cfg(feature = "encode")]
use jpegls::{
    decode_mapped_image_with_options, encode_image, visit_mapping_tables, EncodeOptions,
    MappingTable, MetadataSegment, PlanarEncoder,
};

#[test]
fn first_use_reuse_and_replacement_follow_scan_order() {
    let a = MappingTable::new(7, 1, vec![1, 2, 3, 4]).unwrap();
    let b = MappingTable::new(7, 1, vec![4, 3, 2, 1]).unwrap();
    let external = MappingTable::new(9, 1, vec![5; 4]).unwrap();
    let extra = MappingTable::new(1, 1, vec![6; 4]).unwrap();
    let samples = [0, 1, 2, 3, 1, 0, 3, 2, 1, 2];
    let mut opts = EncodeOptions::default();
    assert!(!opts.mapping_tables_at_scan);
    opts.precision = Some(2);
    opts.external_mapping_table_ids = vec![9];
    opts.extra_mapping_tables = vec![extra.clone()];
    opts.mapping_tables = vec![
        None,
        Some(a.clone()),
        Some(a.clone()),
        Some(b.clone()),
        Some(external.clone()),
    ];
    opts.add_scan_metadata(1, MetadataSegment::Comment(b"xyz"))
        .unwrap();
    for deferred in [false, true] {
        opts.mapping_tables_at_scan = deferred;
        let mut bytes = vec![];
        encode_image(&samples, 2, 1, 5, &opts, &mut bytes).unwrap();
        let mut incremental = vec![];
        let mut writer = PlanarEncoder::new(2, 1, 5, &opts, &mut incremental).unwrap();
        for plane in samples.chunks_exact(2) {
            writer.encode_plane(plane).unwrap();
        }
        writer.finish().unwrap();
        assert_eq!(bytes, incremental);
        let mut entries = vec![];
        visit_mapping_tables(&bytes, |n, t| entries.push((n, t))).unwrap();
        assert_eq!(
            entries,
            [
                (0, extra.clone()),
                (usize::from(deferred), a.clone()),
                (3, b.clone())
            ]
        );
        if deferred {
            // COM, mapping table definition, then the first SOS selecting table 7.
            let sequence = [
                0xff, 0xfe, 0, 5, b'x', b'y', b'z', 0xff, 0xf8, 0, 9, 2, 7, 1, 1, 2, 3, 4, 0xff,
                0xda,
            ];
            assert!(bytes.windows(sequence.len()).any(|w| w == sequence));
        }
        let decoded = decode_mapped_image_with_options(
            &bytes,
            &Default::default(),
            std::slice::from_ref(&external),
        )
        .unwrap();
        assert_eq!(decoded.tables(), opts.mapping_tables);
        assert_eq!(decoded.image().samples, samples);
    }
}

#[test]
fn deferred_continuations_survive_split_and_join_after_dnl() {
    let table = MappingTable::new(3, 2, vec![42; 131072]).unwrap();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(16);
    opts.defer_height = true;
    opts.mapping_tables_at_scan = true;
    opts.mapping_tables = vec![None, Some(table.clone())];
    let samples = [1, 2, 0, 65535];
    let mut bytes = vec![];
    encode_image(&samples, 2, 1, 2, &opts, &mut bytes).unwrap();
    let (image, tables) = jpegls::split_mapping_tables(&bytes).unwrap();
    assert_eq!(tables, [table]);
    let joined = jpegls::join_mapping_tables(&image, &tables).unwrap();
    let decoded = decode_mapped_image_with_options(&joined, &Default::default(), &[]).unwrap();
    assert_eq!(decoded.image().samples, samples);
    assert_eq!(decoded.tables(), opts.mapping_tables);
}
