#![cfg(feature = "encode")]
use jpegls::{
    decode_mapped_image, encode_image, encode_mapping_tables, join_mapping_tables, read_header,
    read_stream_info, split_mapping_tables, write_spiff, EncodeOptions, MappingTable, StreamFormat,
};

fn table(id: u8, value: u8) -> MappingTable {
    MappingTable::new(id, 1, vec![value; 256]).unwrap()
}

fn encode(tables: &[MappingTable], external: bool) -> Vec<u8> {
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = tables.iter().cloned().map(Some).collect();
    opts.external_mapping_tables = external;
    let mut image = Vec::new();
    encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut image).unwrap();
    image
}

#[test]
fn preserves_spiff_metadata_and_scan_bytes() {
    let tables = [table(9, 45), table(2, 37)];
    let wrap = |mut image: Vec<u8>| {
        // A comment containing a marker-like sequence must survive unchanged.
        image.splice(2..2, [0xff, 0xfe, 0, 4, 0xff, 0xf8]);
        let header = jpegls::SpiffHeader::new(&read_header(&image).unwrap(), 2).unwrap();
        let mut wrapped = Vec::new();
        write_spiff(&image, &header, &[], &mut wrapped).unwrap();
        wrapped
    };
    let original = wrap(encode(&tables, false));
    let (bytes, extracted) = split_mapping_tables(&original).unwrap();
    assert_eq!(bytes, wrap(encode(&tables, true)));
    // The encoder writes initial definitions in ID order, independent of scan order.
    assert_eq!(extracted, [table(2, 37), table(9, 45)]);
    assert_eq!(
        read_stream_info(&bytes).unwrap().format,
        StreamFormat::AbbreviatedImageData
    );
    let joined = join_mapping_tables(&bytes, &extracted).unwrap();
    assert_eq!(
        decode_mapped_image(&joined).unwrap().tables(),
        decode_mapped_image(&original).unwrap().tables()
    );
}

#[test]
fn extracts_unused_segmented_definitions_once() {
    let image = encode(&[], false);
    assert_eq!(
        split_mapping_tables(&image).unwrap(),
        (image.clone(), vec![])
    );
    let wide = MappingTable::new(5, 2, vec![42; 131072]).unwrap();
    let mut data = Vec::new();
    encode_mapping_tables(std::slice::from_ref(&wide), &mut data).unwrap();
    assert!(split_mapping_tables(&data).is_err());
    let mut embedded = image.clone();
    embedded.splice(2..2, data[2..data.len() - 2].repeat(2));
    assert_eq!(
        split_mapping_tables(&embedded).unwrap(),
        (image, vec![wide])
    );
}

#[test]
fn rejects_conflicts_abbreviated_and_truncated_input() {
    assert!(split_mapping_tables(&encode(&[table(3, 1), table(3, 2)], false)).is_err());
    let tables = [table(7, 32), table(8, 42)];
    assert!(split_mapping_tables(&encode(&tables, true)).is_err());
    let mut image = encode(&tables, false);
    image.pop();
    assert!(split_mapping_tables(&image).is_err());
}
