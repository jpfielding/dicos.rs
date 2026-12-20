#![cfg(feature = "encode")]
use jpegls::{encode, read_spiff, visit_spiff_entries, write_spiff, SpiffEntry, SpiffHeader};

fn wrapped() -> Vec<u8> {
    let mut image = Vec::new();
    encode(&[255], 1, 1, &mut image).unwrap();
    let header = SpiffHeader::from_dimensions(1, 1, 8, 1, 8).unwrap();
    let entries = [
        SpiffEntry {
            tag: 6,
            data: b"title",
        },
        SpiffEntry {
            tag: u32::MAX,
            data: &[255, 216, 255, 217],
        },
        SpiffEntry { tag: 6, data: &[] },
    ];
    let mut out = Vec::new();
    write_spiff(&image, &header, &entries, &mut out).unwrap();
    out
}

#[test]
fn entries_borrow_payloads_in_directory_order() {
    let data = wrapped();
    let file = read_spiff(&data).unwrap().unwrap();
    let mut entries = Vec::new();
    let header = visit_spiff_entries(&data, |entry| entries.push(entry)).unwrap();
    assert_eq!(header, Some(file.header));
    assert_eq!(entries, file.entries);
    for entry in entries {
        assert!(data.as_ptr_range().contains(&entry.data.as_ptr()));
    }
}

#[test]
fn malformed_end_preserves_prior_callbacks() {
    let data = wrapped();
    let file = read_spiff(&data).unwrap().unwrap();
    let end = data.len() - file.image.len() + 1;
    let mut entries = Vec::new();
    assert!(visit_spiff_entries(&data[..end], |entry| entries.push(entry)).is_err());
    assert_eq!(entries, file.entries);
}

#[test]
fn ordinary_and_future_streams_have_no_callbacks() {
    let mut data = wrapped();
    let image = read_spiff(&data).unwrap().unwrap().image;
    assert_eq!(visit_spiff_entries(image, |_| panic!()).unwrap(), None);
    data[12] = 3;
    assert_eq!(visit_spiff_entries(&data, |_| panic!()).unwrap(), None);
}
