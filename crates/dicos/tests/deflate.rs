use dicos::{
    parse, parse_with_limit, tag, transfer, write, Dataset, DicosError, Element, PixelData, Value,
    Vr,
};
use std::io::Read;

fn dataset() -> Dataset {
    let mut ds = Dataset::new();
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        transfer::DEFLATED_EXPLICIT_VR,
    );
    ds.put_string(tag::IMPLEMENTATION_CLASS_UID, Vr::UI, "1.2.3");
    ds
}

fn encode(ds: &Dataset) -> Vec<u8> {
    let mut file = Vec::new();
    assert_eq!(write(&mut file, ds).unwrap(), file.len() as u64);
    assert_eq!(file.len() % 2, 0);
    file
}

fn body_start(file: &[u8]) -> usize {
    144 + u32::from_le_bytes(file[140..144].try_into().unwrap()) as usize
}

#[test]
fn stored_block_and_padding() {
    let mut file = encode(&dataset());
    let start = body_start(&file);
    assert!(parse(file.as_slice()).unwrap().rows().is_none());
    file.truncate(start);
    // Final RFC 1951 stored block with one explicit VR Rows element and a pad.
    file.extend_from_slice(b"\x01\x0a\x00\xf5\xff\x28\x00\x10\x00US\x02\x00\x02\x00\x00");
    let ds = parse(file.as_slice()).unwrap();
    assert_eq!(ds.rows(), Some(2));
    assert!(!ds.is_encapsulated());
    assert_eq!(ds.get_string(tag::IMPLEMENTATION_CLASS_UID), Some("1.2.3"));
    assert_eq!(parse(&file[..file.len() - 1]).unwrap().rows(), Some(2));
    for n in start..file.len() - 1 {
        assert!(parse(&file[..n]).is_err(), "truncated at {n}");
    }
    *file.last_mut().unwrap() = 1;
    assert!(parse(file.as_slice()).is_err());
    file.pop();
    file[start] = 0; // Whole element, but the final block is missing.
    assert!(parse(file.as_slice()).is_err());
}

#[test]
fn small_reads_nested_sequence_and_native_frames() {
    struct Bytewise<'a>(&'a [u8]);
    impl Read for Bytewise<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(1);
            self.0.read(&mut buf[..n])
        }
    }
    let mut ds = dataset();
    let mut item = Dataset::new();
    item.put_string(tag::MODALITY, Vr::CS, "CT");
    ds.put_sequence(tag::REFERENCED_SERIES_SEQUENCE, vec![item]);
    ds.put_u16(tag::ROWS, Vr::US, 2);
    ds.put_u16(tag::COLUMNS, Vr::US, 16);
    ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);
    let pixels = PixelData::native(vec![vec![0; 32], vec![65535; 32]]);
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OW,
        Value::PixelData(pixels),
    ));
    let mut file = encode(&ds);
    let parsed = parse(Bytewise(&file)).unwrap();
    assert_eq!(
        parsed
            .get_sequence(tag::REFERENCED_SERIES_SEQUENCE)
            .unwrap()[0]
            .modality(),
        "CT"
    );
    assert_eq!(
        parsed.pixel_data().unwrap().native_frame(1),
        Some(&[65535; 32][..])
    );
    assert!(matches!(
        parse_with_limit(file.as_slice(), 100),
        Err(DicosError::LengthExceedsLimit { length: 128, .. })
    ));
    file.extend_from_slice(&[0, 0]);
    assert!(parse(file.as_slice()).is_err());
    file.truncate(file.len() - 2);
    file[140..144].fill(0);
    assert!(parse(file.as_slice()).is_err());
}

#[test]
fn cannot_deflate_encapsulated_pixels() {
    let mut ds = dataset();
    let pixels = PixelData::encapsulated(vec![vec![1, 2]], vec![]);
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(pixels),
    ));
    let mut file = Vec::new();
    assert!(write(&mut file, &ds).is_err());
    assert!(file.is_empty());
}

#[test]
fn frame_registry_and_exact_native_bytes() {
    use dicos::{codec_registry, deflate, GrayImage};
    let codec = codec_registry::codec_by_name("deflate").unwrap();
    let uid = transfer::DEFLATED_IMAGE_FRAME;
    assert_eq!(codec.transfer_syntax_uid(), uid);
    let img = GrayImage::from_data(2, 1, vec![0x1234, 0xffff]).unwrap();
    let mut encoded = Vec::new();
    codec.encode(&img, &mut encoded).unwrap();
    assert_eq!(
        codec_registry::decode_frame(&encoded, 2, 1, uid).unwrap(),
        img.data()
    );
    assert_eq!(
        deflate::decode_frame(&encoded, 4).unwrap(),
        [0x34, 0x12, 255, 255]
    );
    assert!(deflate::decode_frame(&encoded, 3).is_err());
    assert!(deflate::decode_frame(&encoded, 5).is_err());
    assert!(deflate::decode_frame(&encoded[..encoded.len() - 1], 4).is_err());
    encoded.extend_from_slice(&[0, 0]);
    assert!(deflate::decode_frame(&encoded, 4).is_err());

    // A packed 10-bit mask or a pair of unsigned 8-bit samples.
    let mut packed = Vec::new();
    deflate::encode_frame(&[0x55, 3], &mut packed).unwrap();
    assert_eq!(deflate::decode_frame(&packed, 2).unwrap(), [0x55, 3]);
    assert_eq!(
        codec_registry::decode_frame(&packed, 2, 1, uid).unwrap(),
        [85, 3]
    );
}

#[test]
fn color_with_dataset_and_frame_compression() {
    use dicos::{RgbImage, RgbImage32};
    for uid in [
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
    ] {
        let mut ds = Dataset::new();
        for bits in [8, 12, 16] {
            let frames = [
                RgbImage::new(3, 1, [1, 2, 3]),
                RgbImage::new(3, 1, [u16::MAX >> (16 - bits), 10, 0]),
            ];
            ds.set_rgb_frames(&frames, bits, uid).unwrap();
            if ds.is_encapsulated() {
                ds.set_extended_offsets().unwrap();
            }
            let parsed = parse(encode(&ds).as_slice()).unwrap();
            assert_eq!(parsed.transfer_syntax().uid(), uid);
            for (i, frame) in frames.iter().enumerate() {
                assert_eq!(&parsed.rgb_frame(i).unwrap(), frame);
            }
        }
        let frame = RgbImage32::new(2, 1, [0x12345678, u32::MAX, 0]);
        ds.set_rgb32_frames(std::slice::from_ref(&frame), uid)
            .unwrap();
        assert_eq!(
            parse(encode(&ds).as_slice())
                .unwrap()
                .rgb32_frame(0)
                .unwrap(),
            frame
        );
    }
}

#[test]
fn reject_split_single_fragment_syntax_with_or_without_offsets() {
    for uid in [
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::RLE_LOSSLESS,
    ] {
        for offsets in [vec![], vec![0]] {
            let mut ds = Dataset::new();
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
            ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "1");
            let pixels = PixelData::encapsulated(vec![vec![3, 0]], offsets);
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(pixels),
            ));
            let mut file = encode(&ds);
            assert!(parse(file.as_slice()).is_ok());
            let end = file.len() - 8;
            file.splice(end..end, [0xfe, 0xff, 0, 0xe0, 2, 0, 0, 0, 3, 0]);
            assert!(parse(file.as_slice()).is_err());
        }
    }
}

#[test]
fn padded_uid_selects_dataset_compression() {
    let mut ds = dataset();
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        format!("{}\0", transfer::DEFLATED_EXPLICIT_VR),
    );
    ds.put_u16(tag::ROWS, Vr::US, 7);
    assert_eq!(parse(encode(&ds).as_slice()).unwrap().rows(), Some(7));
}

#[test]
fn checked_dataset_requires_odd_stream_padding() {
    let mut ds = dataset();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.123", "2.25.456")
        .unwrap();
    let mut file = Vec::new();
    dicos::write_dicos(&mut file, &ds).unwrap();
    let start = body_start(&file);
    let mut bytes = Vec::new();
    flate2::read::DeflateDecoder::new(&file[start..])
        .read_to_end(&mut bytes)
        .unwrap();
    // A single final stored block adds five bytes to the even-length dataset.
    let len = u16::try_from(bytes.len()).unwrap();
    assert_eq!(len % 2, 0);
    file.truncate(start);
    file.push(1);
    file.extend(len.to_le_bytes());
    file.extend((!len).to_le_bytes());
    file.extend(bytes);
    parse(file.as_slice()).unwrap();
    assert!(dicos::parse_dicos(file.as_slice()).is_err());
    file.push(0);
    dicos::parse_dicos(file.as_slice()).unwrap();
}

#[test]
fn checked_dataset_rejects_legacy_gzip_footer() {
    let mut ds = dataset();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.123", "2.25.456")
        .unwrap();
    let mut file = Vec::new();
    dicos::write_dicos(&mut file, &ds).unwrap();
    dicos::parse_dicos(file.as_slice()).unwrap();

    // Reproduce image_dfl.dcm's gzip footer without a gzip header.
    let start = body_start(&file);
    let mut decoder = flate2::read::DeflateDecoder::new(&file[start..]);
    let mut bytes = Vec::new();
    decoder.read_to_end(&mut bytes).unwrap();
    file.truncate(start + decoder.total_in() as usize);
    let mut crc = flate2::Crc::new();
    crc.update(&bytes);
    file.extend(crc.sum().to_le_bytes());
    file.extend(crc.amount().to_le_bytes());
    parse(file.as_slice()).unwrap();
    assert!(dicos::parse_dicos(file.as_slice()).is_err());
    for i in [file.len() - 8, file.len() - 4] {
        file[i] ^= 1;
        assert!(parse(file.as_slice()).is_err());
        file[i] ^= 1;
    }
}

#[test]
fn independent_frame_block_types_and_padding() {
    fn decode_frame(stream: &[u8], len: usize) -> Result<Vec<u8>, dicos::CodecError> {
        let result = dicos::deflate::decode_frame(stream, len);
        let mut output = vec![0xa5; len];
        let direct = dicos::deflate::decode_frame_into(stream, &mut output);
        assert_eq!(direct.is_ok(), result.is_ok());
        if let Ok(expected) = &result {
            assert_eq!(&output, expected);
        }
        result
    }
    // Reproduce with Python 3 (zlib 1.2.12). The last stream keeps the
    // dictionary across a sync flush, so the final block can refer back.
    // import zlib as z
    // for n, level, strategy in [(1,0,0), (10,6,z.Z_FIXED), (1000,6,0), (20,6,z.Z_FIXED)]:
    //     c = z.compressobj(level, wbits=-15, strategy=strategy)
    //     x = bytes(range(5)) * n
    //     out = c.compress(x[:50]) + c.flush(z.Z_SYNC_FLUSH) if n == 20 else b""
    //     print((out + c.compress(x[50:] if n == 20 else x) + c.flush()).hex())
    for (count, header, stream) in [
        (1, 0b001, &b"\x01\x05\x00\xfa\xff\x00\x01\x02\x03\x04"[..]),
        (10, 0b011, b"\x63\x60\x64\x62\x66\x61\x20\x85\x00\x00"),
        (
            1000,
            0b101,
            b"\xed\xc4\x39\x01\x00\x00\x08\x04\xa0\xf3\xe9\x9f\xd9\x14\x6e\x30\
            \x90\xea\xd9\x48\x92\x24\x49\x92\x24\x49\xfa\xec\x00",
        ),
        (
            20,
            0b010,
            b"\x62\x60\x64\x62\x66\x61\x20\x85\x00\x00\x00\x00\xff\xff\x23\x9d\x00\x00",
        ),
    ] {
        // Low three bits are BFINAL and BTYPE of the first block.
        assert_eq!(stream[0] & 7, header);
        let expected = [0, 1, 2, 3, 4].repeat(count);
        assert_eq!(decode_frame(stream, expected.len()).unwrap(), expected);
        for end in 0..stream.len() {
            assert!(decode_frame(&stream[..end], expected.len()).is_err());
        }
        let mut padded = stream.to_vec();
        padded.push(0);
        if stream.len() % 2 == 1 {
            assert_eq!(decode_frame(&padded, expected.len()).unwrap(), expected);
        } else {
            assert!(decode_frame(&padded, expected.len()).is_err());
        }
        padded.push(0);
        assert!(decode_frame(&padded, expected.len()).is_err());
        padded.pop();
        *padded.last_mut().unwrap() = 1;
        assert!(decode_frame(&padded, expected.len()).is_err());
        let pair = stream.repeat(2);
        assert!(decode_frame(&pair, expected.len()).is_err());
        let mut decoder = dicos::deflate::FrameDecoder::default();
        let mut source = pair.as_slice();
        for remaining in [stream, &[]] {
            let mut output = Vec::new();
            let used = decoder
                .decode_prefix(&mut source, expected.len() as u64, &mut output)
                .unwrap();
            assert_eq!(used, stream.len() as u64);
            assert_eq!(output, expected);
            assert_eq!(source, remaining);
        }
    }
}

#[test]
#[ignore = "requires python3 with zlib"]
fn zlib_decodes_rust_frame() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut encoded = Vec::new();
    dicos::deflate::encode_frame(&[0, 1, 2, 3, 4].repeat(1000), &mut encoded).unwrap();
    let mut encoder = dicos::deflate::FrameEncoder::new(6).unwrap();
    let mut buf = vec![0; 8192];
    for count in [0, 1000, 17] {
        let size = encoder
            .encode_into(&[0, 1, 2, 3, 4].repeat(count), &mut buf)
            .unwrap();
        encoded.extend_from_slice(&buf[..size]);
    }
    let mut child = Command::new("python3")
        .args([
            "-I",
            "-c",
            r#"
import sys, zlib
remaining = sys.stdin.buffer.read()
for count in [1000, 0, 1000, 17]:
    decoder = zlib.decompressobj(wbits=-15)
    pixels = decoder.decompress(remaining)
    if not decoder.eof or pixels != bytes(range(5)) * count:
        sys.exit("expected an independent raw DEFLATE frame")
    remaining = decoder.unused_data
if remaining:
    sys.exit("unexpected trailing bytes")
"#,
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&encoded).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn frame_compression_levels() {
    use std::io::Write;

    let pixels = b"repeated pixel pattern".repeat(512);
    let mut default = Vec::new();
    dicos::deflate::encode_frame(&pixels, &mut default).unwrap();
    for level in 0..=9 {
        let mut encoded = Vec::new();
        dicos::deflate::encode_frame_with_level(&pixels, level, &mut encoded).unwrap();
        let mut reference =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(level));
        reference.write_all(&pixels).unwrap();
        assert_eq!(encoded, reference.finish().unwrap(), "level {level}");
        assert_eq!(
            dicos::deflate::decode_frame(&encoded, pixels.len()).unwrap(),
            pixels
        );
        if level == flate2::Compression::default().level() {
            assert_eq!(encoded, default);
        }
    }
}

#[test]
fn invalid_frame_level_leaves_writer_untouched() {
    for level in [10, u32::MAX] {
        let mut output = vec![42];
        let error =
            dicos::deflate::encode_frame_with_level(b"pixels", level, &mut output).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(output, [42]);
    }
}

#[test]
fn direct_frame_requires_exact_buffer() {
    use dicos::deflate::{decode_frame_into, encode_frame_with_level};
    for size in [0, 1, 131_073] {
        let pixels: Vec<_> = (0..size).map(|i| i as u8).collect();
        let mut encoded = Vec::new();
        encode_frame_with_level(&pixels, 0, &mut encoded).unwrap();
        let mut output = vec![0xa5; size + 2];
        decode_frame_into(&encoded, &mut output[1..size + 1]).unwrap();
        assert_eq!(&output[1..size + 1], pixels);
        assert_eq!((output[0], output[size + 1]), (0xa5, 0xa5));
        assert!(decode_frame_into(&encoded, &mut output[..size + 1]).is_err());
        if size > 0 {
            assert!(decode_frame_into(&encoded, &mut output[..size - 1]).is_err());
        }
    }
    assert!(decode_frame_into(&[], &mut []).is_err());
}
