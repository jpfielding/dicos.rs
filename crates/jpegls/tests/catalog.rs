#![cfg(feature = "encode")]
use jpegls::{
    encode_image, encode_mapping_tables, read_stream_info, visit_mapping_tables, EncodeOptions,
    MappingTable,
};

fn segments(table: &MappingTable) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode_mapping_tables(std::slice::from_ref(table), &mut bytes).unwrap();
    bytes[2..bytes.len() - 2].to_vec()
}

#[test]
fn standalone_catalog_preserves_order_and_continuations() {
    let large = MappingTable::new(11, 2, vec![23; 131072]).unwrap();
    let small = MappingTable::new(2, 1, vec![1, 2]).unwrap();
    let mut bytes = vec![255, 216];
    bytes.extend(segments(&large));
    bytes.extend(segments(&small));
    bytes.extend(segments(&large));
    bytes.extend([255, 217]);
    let mut entries = vec![];
    visit_mapping_tables(&bytes, |n, t| entries.push((n, t))).unwrap();
    assert_eq!(entries, [(0, large.clone()), (0, small), (0, large)]);
}

#[test]
fn image_catalog_includes_unused_and_replacement_tables() {
    let a = MappingTable::new(7, 1, vec![0; 256]).unwrap();
    let b = MappingTable::new(7, 1, vec![1; 256]).unwrap();
    let unused = MappingTable::new(12, 1, vec![3; 256]).unwrap();
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = vec![Some(a.clone()), Some(b.clone())];
    let mut bytes = vec![];
    encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut bytes).unwrap();
    bytes.splice(2..2, segments(&unused));
    let mut entries = vec![];
    visit_mapping_tables(&bytes, |n, t| entries.push((n, t))).unwrap();
    assert_eq!(entries, [(0, unused), (0, a.clone()), (1, b.clone())]);
    let start = bytes.windows(2).position(|m| m == [255, 218]).unwrap();
    let first = segments(&a);
    assert_eq!(&bytes[start - first.len()..start], first);
    bytes.drain(start - first.len()..start);
    let info = read_stream_info(&bytes).unwrap();
    assert_eq!(info.external_mapping_table_ids, [7]);
    bytes.pop();
    assert!(visit_mapping_tables(&bytes, |_, _| {}).is_err());
}
