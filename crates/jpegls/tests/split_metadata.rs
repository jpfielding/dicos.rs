#![cfg(feature = "encode")]
use jpegls::{
    encode_image, encode_mapping_tables, split_mapping_tables, EncodeOptions, MappingTable,
};

#[test]
fn split_preserves_marker_lookalikes_and_fill_on_both_sides() {
    let table = MappingTable::new(7, 1, vec![42; 256]).unwrap();
    let mut standalone = Vec::new();
    encode_mapping_tables(std::slice::from_ref(&table), &mut standalone).unwrap();
    let definition = &standalone[2..standalone.len() - 2];

    let mut image = Vec::new();
    encode_image(&[1, 2], 2, 1, 1, &EncodeOptions::default(), &mut image).unwrap();
    let mut metadata = Vec::new();
    // Each payload contains a byte-exact copy of the real table marker.
    for marker in [0xe5, 0xfe] {
        metadata.extend([0xff, marker]);
        metadata.extend(((definition.len() + 2) as u16).to_be_bytes());
        metadata.extend_from_slice(definition);
    }
    metadata.extend([0xff; 5]);
    image.splice(2..2, metadata.iter().copied());
    let expected = image.clone();
    let position = 2 + metadata.len() - 3;
    image.splice(position..position, definition.iter().copied());
    assert_eq!(
        split_mapping_tables(&image).unwrap(),
        (expected, vec![table])
    );
}
