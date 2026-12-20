#![cfg(feature = "encode")]
use jpegls::{
    decode_mapping_tables, encode_mapping_tables, encode_mapping_tables_with_metadata,
    visit_metadata, write_with_metadata, MappingTable, MetadataSegment::*,
};

#[test]
fn annotated_tables_match_postprocessing_and_round_trip() {
    // The larger table requires a continuation segment.
    let wide = MappingTable::new(7, 2, (0..70_000).map(|i| i as u8).collect()).unwrap();
    let small = MappingTable::new(2, 1, vec![4, 8, 16]).unwrap();
    let tables = [wide.clone(), small.clone(), wide.clone()];
    let mut plain = Vec::new();
    encode_mapping_tables(&tables, &mut plain).unwrap();
    let max = vec![255; 65_533];
    let segments = [
        Comment(&[]),
        Application(0, b"start"),
        Comment(b"binary\xff\xd9\xff\xf8"),
        Application(15, &max),
    ];
    for metadata in [&[][..], &segments[..]] {
        let mut expected = Vec::new();
        write_with_metadata(&plain, metadata, &mut expected).unwrap();
        let mut encoded = Vec::new();
        encode_mapping_tables_with_metadata(&tables, metadata, &mut encoded).unwrap();
        assert!(encoded == expected);
        let decoded = decode_mapping_tables(&encoded).unwrap();
        assert!(decoded == [small.clone(), wide.clone()]);
        let mut found = Vec::new();
        visit_metadata(&encoded, |scans, segment| {
            assert_eq!(scans, 0);
            found.push(segment);
            Ok(())
        })
        .unwrap();
        assert!(found == metadata);
    }
}

#[test]
fn invalid_tables_and_metadata_leave_output_untouched() {
    let tables = [
        MappingTable::new(1, 1, vec![1]).unwrap(),
        MappingTable::new(1, 1, vec![2]).unwrap(),
    ];
    let valid = Comment(b"first");
    let oversized = vec![0; 65_534];
    for (input, metadata) in [
        (&tables[..0], vec![valid]),
        (&tables[..], vec![valid]),
        (&tables[..1], vec![valid, Application(16, &[])]),
        (&tables[..1], vec![valid, Comment(&oversized)]),
        (&tables[..1], vec![valid, Application(1, &oversized)]),
    ] {
        let mut output = vec![1, 2, 3];
        assert!(encode_mapping_tables_with_metadata(input, &metadata, &mut output).is_err());
        assert_eq!(output, [1, 2, 3]);
    }
}
