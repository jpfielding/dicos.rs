#![cfg(feature = "encode")]
use jpegls::{
    encode_image, encode_mapping_tables, visit_metadata, CodecError, EncodeOptions, MappingTable,
    MetadataSegment::{self, Application, Comment},
    SpiffEntry, SpiffHeader,
};

fn collect(data: &[u8]) -> Result<Vec<(usize, MetadataSegment<'_>)>, CodecError> {
    let mut seen = Vec::new();
    visit_metadata(data, |scans, segment| {
        let bytes = match segment {
            Comment(bytes) | Application(_, bytes) => bytes,
        };
        if !bytes.is_empty() {
            assert!(data.as_ptr_range().contains(&bytes.as_ptr()));
        }
        seen.push((scans, segment));
        Ok(())
    })?;
    Ok(seen)
}

#[test]
fn spiff_directory_and_image_markers_in_wire_order() {
    let mut opts = EncodeOptions::default();
    let header = SpiffHeader::from_dimensions(2, 1, 8, 1, 8).unwrap();
    opts.set_spiff(
        header,
        &[SpiffEntry {
            tag: 6,
            data: b"\xff\xd9\xff\xda",
        }],
    )
    .unwrap();
    opts.add_metadata(Comment(b"inside")).unwrap();
    let mut data = Vec::new();
    encode_image(&[1, 255], 2, 1, 1, &opts, &mut data).unwrap();
    assert_eq!(
        collect(&data).unwrap(),
        [
            (0, Application(8, &data[6..36])),
            (0, Application(8, b"\0\0\0\x06\xff\xd9\xff\xda")),
            (0, Application(8, b"\0\0\0\x01\xff\xd8")),
            (0, Comment(b"inside")),
        ]
    );
}

#[test]
fn counts_scans_across_fill_restart_and_stuffed_bytes() {
    let mut data = Vec::new();
    encode_image(&[1, 2], 1, 1, 2, &Default::default(), &mut data).unwrap();
    let second = data
        .windows(2)
        .enumerate()
        .filter(|(_, p)| *p == [255, 218])
        .nth(1)
        .unwrap()
        .0;
    // Framing inspection skips entropy without interpreting its sample count.
    data.splice(
        second..second,
        [
            255, 0x7f, 255, 0xd0, 255, 255, 0xef, 0, 5, 255, 0xfe, 0, 255, 0xfe, 0, 2,
        ],
    );
    data.splice(2..2, [255, 0xfe, 0, 3, 42]);
    assert_eq!(
        collect(&data).unwrap(),
        [
            (0, Comment(&[42])),
            (1, Application(15, &[255, 0xfe, 0])),
            (1, Comment(&[]))
        ]
    );
}

#[test]
fn table_only_markers_skip_mapping_payload() {
    let table = MappingTable::new(3, 1, vec![255, 0xfe, 0, 2, 255, 0xd9]).unwrap();
    let mut data = Vec::new();
    encode_mapping_tables(&[table], &mut data).unwrap();
    data.splice(2..2, [255, 0xe0, 0, 3, 9]);
    assert_eq!(collect(&data).unwrap(), [(0, Application(0, &[9]))]);
}

#[test]
fn callback_can_stop_before_truncated_next_segment() {
    let data = [255, 216, 255, 254, 0, 3, 42, 255, 224, 0, 5, 9];
    let mut visits = 0;
    let error = visit_metadata(&data, |_, segment| {
        assert_eq!(segment, Comment(&[42]));
        Err(CodecError::InvalidData("stop".into()))
    })
    .unwrap_err();
    assert!(matches!(error, CodecError::InvalidData(s) if s == "stop"));
    assert!(visit_metadata(&data, |_, _| {
        visits += 1;
        Ok(())
    })
    .is_err());
    assert_eq!(visits, 1);
}
