#![cfg(feature = "encode")]
use jpeg2k::{
    encode_gray64, encode_jpx, error::CodecError, externalize_jpx, Jpeg2kOptions, JpxFile,
    JpxFragment, JpxFragmentStorage, JpxLayer,
};
use std::{borrow::Cow, io};

const HIGH: u64 = (1 << 45) + 7;

fn fixture() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    let mut stream = Vec::new();
    encode_gray64(&[1, 2], 2, 1, &options, &mut stream).unwrap();
    let mut inline = Vec::new();
    encode_jpx(&[JpxLayer::new(&stream)], 2, 1, None, &mut inline).unwrap();
    // Split SOC across resources and request the last two bytes out of order.
    let fragments = [
        JpxFragment {
            url: "partial",
            offset: HIGH,
            length: 1,
        },
        JpxFragment {
            url: "bound",
            offset: 1,
            length: stream.len() as u32 - 3,
        },
        JpxFragment {
            url: "partial",
            offset: 5,
            length: 2,
        },
    ];
    let external = externalize_jpx(&inline, &[&fragments], JpxFragmentStorage::Remote).unwrap();
    (stream, inline, external)
}

#[test]
fn only_unbound_ranges_are_read() {
    let (stream, inline, external) = fixture();
    let local = JpxFile::parse(&inline).unwrap();
    let raw = local
        .codestream_with_ranges(0, stream.len(), |_, _, _| unreachable!())
        .unwrap();
    assert!(matches!(raw, Cow::Borrowed(_)));
    assert_eq!(raw.as_ref(), stream);
    let mut file = JpxFile::parse(&external).unwrap();
    file.resolve_references(|url| (url == "bound").then_some(stream.as_slice()));
    let mut requests = Vec::new();
    let raw = file
        .codestream_with_ranges(0, stream.len(), |url, offset, dst| {
            assert_eq!(url, "partial");
            requests.push((offset, dst.len()));
            match offset {
                HIGH => dst.copy_from_slice(&stream[..1]),
                5 => dst.copy_from_slice(&stream[stream.len() - 2..]),
                _ => unreachable!(),
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(requests, [(HIGH, 1), (5, 2)]);
    assert_eq!(raw.as_ref(), stream);
    assert!(file.codestream(0, stream.len()).is_err());
}

#[test]
fn preflight_rejects_bad_later_ranges_before_io() {
    let (stream, _, external) = fixture();
    let mut file = JpxFile::parse(&external).unwrap();
    assert!(file
        .codestream_with_ranges(0, stream.len() - 1, |_, _, _| unreachable!())
        .is_err());
    file.resolve_references(|url| (url == "bound").then_some(&stream[..1]));
    assert!(file
        .codestream_with_ranges(0, stream.len(), |_, _, _| unreachable!())
        .is_err());

    // The final flst record follows the count and two 14-byte records.
    let last = external.windows(4).position(|w| w == b"flst").unwrap() + 4 + 2 + 28;
    for (offset, reference) in [(u64::MAX, 1u16), (5, 3), (HIGH, 0)] {
        let mut bytes = external.clone();
        bytes[last..last + 8].copy_from_slice(&offset.to_be_bytes());
        bytes[last + 12..last + 14].copy_from_slice(&reference.to_be_bytes());
        let file = JpxFile::parse(&bytes).unwrap();
        assert!(file
            .codestream_with_ranges(0, stream.len(), |_, _, _| unreachable!())
            .is_err());
    }
}

#[test]
fn read_errors_propagate_and_soc_is_required() {
    let (stream, _, external) = fixture();
    let file = JpxFile::parse(&external).unwrap();
    let err = file
        .codestream_with_ranges(0, stream.len(), |_, _, _| {
            Err(io::ErrorKind::UnexpectedEof.into())
        })
        .unwrap_err();
    assert!(matches!(err, CodecError::Io(e) if e.kind() == io::ErrorKind::UnexpectedEof));
    let err = file
        .codestream_with_ranges(0, stream.len(), |_, _, dst| {
            dst.fill(0);
            Ok(())
        })
        .unwrap_err();
    assert!(matches!(err, CodecError::InvalidData(_)));
}
