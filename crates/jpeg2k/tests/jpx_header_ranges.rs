#![cfg(feature = "encode")]
use jpeg2k::{encode, Jpeg2kOptions, JpxFile};

fn append(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend((body.len() as u32 + 8).to_be_bytes());
    out.extend(kind);
    out.extend(body);
}

fn fragments(ranges: &[(u64, u32)]) -> Vec<u8> {
    let mut list = (ranges.len() as u16).to_be_bytes().to_vec();
    for &(offset, len) in ranges {
        list.extend(offset.to_be_bytes());
        list.extend(len.to_be_bytes());
        list.extend(1u16.to_be_bytes());
    }
    let mut result = Vec::new();
    append(&mut result, b"flst", &list);
    result
}

#[test]
fn referenced_color_group_and_pixels_share_range_budget() {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    options.precision = 8;
    let mut resource = Vec::new();
    encode(&[42], 1, 1, &options, &mut resource).unwrap();
    let size = resource.len();
    // Split the grayscale colr box inside its type code, after the codestream.
    append(&mut resource, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    let mut file = Vec::new();
    append(&mut file, b"jP  ", b"\r\n\x87\n");
    append(&mut file, b"ftyp", b"jpx \0\0\0\0jpx ");
    let mut header = Vec::new();
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 7, 7, 0, 0],
    );
    append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, 16]);
    append(&mut file, b"jp2h", &header);
    let mut reference = b"cgrp".to_vec();
    reference.extend(fragments(&[(size as u64, 6), (size as u64 + 6, 9)]));
    let mut layer = Vec::new();
    append(&mut layer, b"cref", &reference);
    append(&mut file, b"jplh", &layer);
    let mut table = vec![0, 1];
    append(&mut table, b"url ", b"\0\0\0\0source\0");
    append(&mut file, b"dtbl", &table);
    append(&mut file, b"ftbl", &fragments(&[(0, size as u32)]));
    let parsed = JpxFile::parse(&file).unwrap();

    let info = parsed
        .layer_info_with_ranges(0, 15, |name, offset, dst| {
            assert_eq!(name, "source");
            let start = offset as usize;
            assert!(start >= size);
            dst.copy_from_slice(&resource[start..start + dst.len()]);
            Ok(())
        })
        .unwrap();
    assert_eq!((info.width, info.height), (1, 1));
    assert_eq!(info.sources[0].codestream, 0);

    let render = |budget, requests: &mut Vec<_>| {
        parsed.decode_layer_rgba_with_ranges(0, budget, Default::default(), |name, offset, dst| {
            assert_eq!(name, "source");
            let start = offset as usize;
            requests.push((start, dst.len()));
            dst.copy_from_slice(&resource[start..start + dst.len()]);
            Ok(())
        })
    };
    let mut requests = Vec::new();
    assert!(render(14, &mut requests).is_err());
    assert!(requests.is_empty());
    assert!(render(resource.len() - 1, &mut requests).is_err());
    assert_eq!(requests, [(size, 6), (size + 6, 9)]);
    requests.clear();
    assert_eq!(
        render(resource.len(), &mut requests).unwrap(),
        [[42, 42, 42, 255]]
    );
    assert_eq!(requests, [(size, 6), (size + 6, 9), (0, size)]);
}
