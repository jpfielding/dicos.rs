#![cfg(feature = "encode")]
use jpegls::{
    decode_image, encode_image, read_stream_info, visit_mapping_tables, EncodeOptions,
    MappingTable, PlanarEncoder,
};

#[test]
fn unused_tables_survive_without_selecting_them() {
    let table = MappingTable::new(11, 2, vec![42; 131072]).unwrap();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.external_mapping_tables = true;
    let before = opts.estimated_destination_size(3, 1, 1).unwrap();
    opts.extra_mapping_tables.push(table.clone());
    assert_eq!(
        opts.estimated_destination_size(3, 1, 1).unwrap(),
        before + 131072 + 3 * 7
    );
    let samples = [0, 42, 255];
    let mut bytes = Vec::new();
    encode_image(&samples, 3, 1, 1, &opts, &mut bytes).unwrap();
    let mut found = Vec::new();
    visit_mapping_tables(&bytes, |n, t| found.push((n, t))).unwrap();
    assert_eq!(found, [(0, table)]);
    assert_eq!(
        read_stream_info(&bytes).unwrap().scans[0].mapping_selectors,
        [0]
    );
    assert_eq!(decode_image(&bytes).unwrap().samples, samples);
    let mut streamed = Vec::new();
    let mut encoder = PlanarEncoder::new(3, 1, 1, &opts, &mut streamed).unwrap();
    encoder.encode_plane(&samples).unwrap();
    encoder.finish().unwrap();
    assert_eq!(streamed, bytes);
}

#[test]
fn conflicting_ids_leave_output_untouched() {
    let table = MappingTable::new(5, 1, vec![1; 256]).unwrap();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.extra_mapping_tables.push(table.clone());
    for case in 0..3 {
        match case {
            0 => opts.mapping_tables = vec![Some(table.clone())],
            1 => {
                opts.mapping_tables.clear();
                opts.external_mapping_selectors = vec![5];
            }
            _ => {
                opts.external_mapping_selectors.clear();
                opts.extra_mapping_tables
                    .push(MappingTable::new(5, 1, vec![2; 256]).unwrap());
            }
        }
        let mut bytes = vec![42];
        assert!(encode_image(&[1], 1, 1, 1, &opts, &mut bytes).is_err());
        assert!(PlanarEncoder::new(1, 1, 1, &opts, &mut bytes).is_err());
        assert_eq!(bytes, [42]);
    }
}
