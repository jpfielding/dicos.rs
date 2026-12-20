#![cfg(feature = "encode")]
use jpegls::{decode_image_with_metadata, encode_image, write_with_metadata, MetadataSegment::*};

#[test]
fn binary_metadata_before_frame_and_between_scans() {
    let mut frame = Vec::new();
    encode_image(&[1, 2], 1, 1, 2, &Default::default(), &mut frame).unwrap();
    let second = frame
        .windows(2)
        .enumerate()
        .filter(|(_, p)| *p == [255, 218])
        .nth(1)
        .unwrap()
        .0;
    frame.splice(second..second, [255, 254, 0, 3, 42]);
    let max = vec![255; 65533];
    let mut segments = vec![Comment(&[]), Comment(&[0, 255, 217]), Application(15, &max)];
    segments.extend((0..16).map(|id| Application(id, b"app")));
    let mut result = Vec::new();
    write_with_metadata(&frame, &segments, &mut result).unwrap();
    let (image, found) = decode_image_with_metadata(&result, &Default::default()).unwrap();
    assert_eq!(image.samples, [1, 2]);
    segments.push(Comment(&[42]));
    assert_eq!(found, segments);
}

#[test]
fn invalid_metadata_is_rejected() {
    for segment in [Application(16, &[]), Comment(&[0; 65534])] {
        let mut result = Vec::new();
        assert!(write_with_metadata(&[255, 216], &[segment], &mut result).is_err());
        assert!(result.is_empty());
    }
    assert!(
        decode_image_with_metadata(&[255, 216, 255, 254, 0, 4, 1], &Default::default()).is_err()
    );
}

#[test]
fn inspect_before_entropy_and_validate_scan_selectors() {
    let mut data = Vec::new();
    encode_image(&[1, 2], 1, 1, 2, &Default::default(), &mut data).unwrap();
    let mut frame = Vec::new();
    write_with_metadata(&data, &[Comment(b"abc")], &mut frame).unwrap();
    let sos = frame.windows(2).position(|p| p == [255, 218]).unwrap();
    frame.truncate(sos + 10);
    let h = jpegls::read_header(&frame).unwrap();
    assert_eq!((h.width, h.height, h.planes.len()), (1, 1, 2));
    assert_eq!(h.first_scan.components, [0]);
    assert_eq!(h.metadata, [Comment(b"abc")]);
    assert!(jpegls::decode_image(&frame).is_err());
    for n in 0..frame.len() {
        assert!(jpegls::read_header(&frame[..n]).is_err());
    }
    frame[sos + 5] = 255;
    assert!(jpegls::read_header(&frame).is_err());
}

#[test]
fn spiff_directory_is_separate_from_image_metadata() {
    use jpegls::{read_header, read_spiff, write_spiff, SpiffEntry, SpiffHeader};
    let mut image = Vec::new();
    encode_image(&[1, 255], 2, 1, 1, &Default::default(), &mut image).unwrap();
    let info = read_header(&image).unwrap();
    assert!(SpiffHeader::new(&info, 10).is_err());
    let header = SpiffHeader::new(&info, 8).unwrap();
    // Even a directory tag spelling mrfx cannot enable the HP transform.
    let entries = [SpiffEntry {
        tag: u32::from_be_bytes(*b"mrfx"),
        data: &[3],
    }];
    let mut wrapped = vec![];
    write_spiff(&image, &header, &entries, &mut wrapped).unwrap();
    let mut annotated = vec![];
    write_with_metadata(&wrapped, &[Comment(b"inside")], &mut annotated).unwrap();
    let parsed = read_spiff(&annotated).unwrap().unwrap();
    assert_eq!(parsed.entries, entries);
    assert_eq!(
        read_header(parsed.image).unwrap().metadata,
        [Comment(b"inside")]
    );
    let (pixels, markers) = decode_image_with_metadata(&annotated, &Default::default()).unwrap();
    assert_eq!(pixels.samples, [1, 255]);
    assert_eq!(markers.len(), 4);
    assert_eq!(markers[1], Application(8, b"mrfx\x03"));
    assert_eq!(markers[3], Comment(b"inside"));
    assert_eq!(markers, read_header(&annotated).unwrap().metadata);
    // Width is checked against SOF, even on header-only reads.
    annotated[23] = 3;
    assert!(read_header(&annotated).is_err());
    assert!(jpegls::decode_image(&annotated).is_err());
}
