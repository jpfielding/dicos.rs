//! Independent OpenJPEG input, including when no encoder is built.
#[test]
fn odd_sized_grayscale() {
    let stream = include_bytes!("fixtures/interop/odd-61x47.j2k");
    let (pixels, w, h) = jpeg2k::decode(stream, 0, 0).unwrap();
    assert_eq!((w, h), (61, 47));
    let expected = (0..47u32).flat_map(|y| (0..61).map(move |x| (x * 997 + y * 131) as u16));
    assert!(pixels.into_iter().eq(expected));
}

#[test]
fn external_jpx_fragment_without_writer() {
    // One fragment in the first resource, with no embedded codestream.
    let stream = include_bytes!("fixtures/interop/odd-61x47.j2k");
    let mut bytes = b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftypjpx \0\0\0\0jpx ".to_vec();
    bytes.extend_from_slice(b"\0\0\0\x20ftbl\0\0\0\x18flst\0\x01");
    bytes.extend_from_slice(&0u64.to_be_bytes());
    bytes.extend_from_slice(&(stream.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(b"\0\0\0\x1edtbl\0\x01\0\0\0\x14url \0\0\0\0odd.j2k\0");
    let mut file = jpeg2k::JpxFile::parse(&bytes).unwrap();
    file.resolve_references(|name| (name == "odd.j2k").then_some(stream.as_slice()));
    assert_eq!(file.codestream(0, stream.len()).unwrap().as_ref(), stream);
}
