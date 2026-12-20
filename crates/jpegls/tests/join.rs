#![cfg(feature = "encode")]
use jpegls::{
    decode_mapped_image, encode_image, encode_mapping_tables, join_mapping_tables, read_header,
    read_spiff, read_stream_info, write_spiff, EncodeOptions, MappingTable, SpiffHeader,
    StreamFormat,
};

fn table(id: u8, value: u8) -> MappingTable {
    MappingTable::new(id, 1, vec![value; 256]).unwrap()
}

fn mixed() -> Vec<u8> {
    let mut opts = EncodeOptions::default();
    opts.external_mapping_table_ids = vec![7];
    opts.mapping_tables = vec![Some(table(3, 11)), Some(table(7, 22))];
    let mut image = Vec::new();
    encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut image).unwrap();
    image
}

#[test]
fn resolves_only_missing_tables_inside_spiff() {
    let image = mixed();
    let header = SpiffHeader::new(&read_header(&image).unwrap(), 2).unwrap();
    let mut wrapped = Vec::new();
    write_spiff(&image, &header, &[], &mut wrapped).unwrap();
    let tables = [table(3, 99), table(7, 22), table(5, 88)];
    let joined = join_mapping_tables(&wrapped, &tables).unwrap();
    let inner = read_spiff(&joined).unwrap().unwrap().image;
    assert!(inner.ends_with(&image[2..]));
    assert_eq!(joined.len(), wrapped.len() + 7 + 256);
    assert_eq!(
        read_stream_info(&joined).unwrap().format,
        StreamFormat::Interchange
    );
    let mapped = decode_mapped_image(&joined).unwrap();
    assert_eq!(mapped.tables(), &[Some(table(3, 11)), Some(table(7, 22))]);
    assert_eq!(join_mapping_tables(&joined, &tables).unwrap(), joined);
}

#[test]
fn rejects_missing_conflicting_or_short_tables_and_table_only_input() {
    let image = mixed();
    assert!(join_mapping_tables(&image, &[]).is_err());
    assert!(join_mapping_tables(&image, &[table(7, 10), table(7, 11)]).is_err());
    assert!(
        join_mapping_tables(&image, &[MappingTable::new(7, 1, vec![42; 255]).unwrap()]).is_err()
    );
    let mut data = Vec::new();
    encode_mapping_tables(&[table(7, 22)], &mut data).unwrap();
    assert!(join_mapping_tables(&data, &[]).is_err());
}

#[test]
fn joins_segmented_tables_without_rewriting_scans() {
    let wide = MappingTable::new(2, 2, vec![3; 131072]).unwrap();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(16);
    opts.external_mapping_tables = true;
    opts.mapping_tables = vec![Some(wide.clone())];
    let mut bytes = vec![];
    encode_image(&[65535, 42], 2, 1, 1, &opts, &mut bytes).unwrap();
    let joined = join_mapping_tables(&bytes, std::slice::from_ref(&wide)).unwrap();
    assert!(joined.ends_with(&bytes[2..]));
    assert_eq!(
        decode_mapped_image(&joined).unwrap().tables(),
        &[Some(wide)]
    );
}

#[test]
fn later_redefinition_supersedes_external_table() {
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = vec![Some(table(3, 11)), Some(table(3, 22))];
    let mut image = Vec::new();
    encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut image).unwrap();
    let start = image
        .windows(7)
        .position(|w| w == [0xff, 0xf8, 1, 5, 2, 3, 1])
        .unwrap();
    image.drain(start..start + 7 + 256);
    let joined = join_mapping_tables(&image, &[table(3, 11)]).unwrap();
    assert_eq!(
        decode_mapped_image(&joined).unwrap().tables(),
        opts.mapping_tables
    );
}
