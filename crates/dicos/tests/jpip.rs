use dicos::{tag, transfer::*, Dataset, DicosStorage, Vr};

const PROVIDER: &str = "https://example.org/test.jp2";
const SYNTAXES: [&str; 4] = [
    JPIP_REFERENCED,
    JPIP_REFERENCED_DEFLATE,
    JPIP_HTJ2K_REFERENCED,
    JPIP_HTJ2K_REFERENCED_DEFLATE,
];

#[test]
fn referenced_metadata_roundtrips_without_inline_frames() {
    for uid in SYNTAXES {
        let mut ds = Dataset::new();
        ds.set_jpip_reference(uid, PROVIDER).unwrap();
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.11", "2.25.22")
            .unwrap();
        let syntax = ds.transfer_syntax();
        assert!(syntax.is_jpip() && syntax.is_explicit_vr() && syntax.is_little_endian());
        assert!(!syntax.is_encapsulated());
        assert_eq!(
            syntax.is_deflated(),
            matches!(uid, JPIP_REFERENCED_DEFLATE | JPIP_HTJ2K_REFERENCED_DEFLATE)
        );
        assert!(syntax.name().starts_with("JPIP"));
        assert!(dicos::codec_registry::codec_for_transfer_syntax(uid).is_none());
        let mut file = vec![];
        dicos::write_dicos(&mut file, &ds).unwrap();
        let mut raw = vec![];
        dicos::write_dataset(&mut raw, &ds, uid).unwrap();
        assert!(file.ends_with(&raw));
        assert_eq!(raw.starts_with(b"\x08\0\x16\0UI"), !syntax.is_deflated());
        for parsed in [
            dicos::parse(file.as_slice()).unwrap(),
            dicos::parse_dicos(file.as_slice()).unwrap(),
            dicos::parse_dataset(raw.as_slice(), uid).unwrap(),
        ] {
            assert_eq!(parsed.transfer_syntax(), syntax);
            assert!(parsed.pixel_data().is_none());
            assert_eq!(parsed.jpip_provider_url().unwrap(), PROVIDER);
            assert_eq!(
                parsed.jpip_frame_url(0).unwrap(),
                format!("{PROVIDER}?stream=1")
            );
            assert!(parsed.jpip_frame_url(1).is_err());
        }
        assert!(dicos::write_implicit_vr(&mut vec![], &ds).is_err());
        assert!(dicos::write_dataset(&mut vec![], &ds, EXPLICIT_VR_LITTLE_ENDIAN).is_err());
    }
}

#[test]
fn external_deflate_stream_and_stream_selection() {
    // Python zlib raw DEFLATE of Explicit VR Little Endian (0028,7FE0) UR.
    let compressed = [
        211, 96, 120, 80, 31, 26, 196, 192, 32, 195, 192, 192, 144, 81, 82, 82, 80, 108, 165, 175,
        159, 90, 145, 152, 91, 144, 147, 170, 151, 95, 148, 174, 95, 146, 90, 92, 162, 151, 85, 96,
        4, 0,
    ];
    for uid in [JPIP_REFERENCED_DEFLATE, JPIP_HTJ2K_REFERENCED_DEFLATE] {
        let mut ds = dicos::parse_dataset(compressed.as_slice(), uid).unwrap();
        assert_eq!(ds.jpip_provider_url().unwrap(), PROVIDER);
        assert!(dicos::parse_dataset(&compressed[..40], uid).is_err());
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "17");
        ds.set_jpip_reference(
            uid,
            "http://example.org/jpip?target=a%26b&stream=3&fsiz=200,200",
        )
        .unwrap();
        assert_eq!(
            ds.jpip_frame_url(16).unwrap(),
            "http://example.org/jpip?target=a%26b&fsiz=200,200&stream=17"
        );
        assert!(ds.jpip_frame_url(usize::MAX).is_err());
    }
}

#[test]
fn invalid_references_and_mixed_storage_are_rejected_before_output() {
    let mut ds = Dataset::new();
    ds.set_jpip_reference(JPIP_REFERENCED, PROVIDER).unwrap();
    for url in [
        "",
        "ftp://example.org",
        "http:///a",
        "http://x/%zz",
        "http://x/a b",
        "http://x/a#frag",
        "http://x/\\a",
    ] {
        assert!(ds.set_jpip_reference(JPIP_HTJ2K_REFERENCED, url).is_err());
        assert_eq!(ds.jpip_provider_url().unwrap(), PROVIDER);
        assert_eq!(ds.transfer_syntax().uid(), JPIP_REFERENCED);
    }
    assert!(ds.set_jpip_reference(JPEG_2000, PROVIDER).is_err());
    for key in [
        tag::PIXEL_DATA,
        tag::FLOAT_PIXEL_DATA,
        tag::DOUBLE_FLOAT_PIXEL_DATA,
        tag::EXTENDED_OFFSET_TABLE,
    ] {
        let mut invalid = ds.clone();
        invalid.put_u16(key, Vr::US, 1);
        assert!(invalid
            .set_jpip_reference(JPIP_REFERENCED, PROVIDER)
            .is_err());
        let mut output = vec![];
        assert!(dicos::write(&mut output, &invalid).is_err());
        assert!(output.is_empty());
    }
    for n in ["0", "-1", "2147483648", "2\\3"] {
        let mut invalid = ds.clone();
        invalid.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, n);
        assert!(invalid.jpip_frame_url(0).is_err());
    }
    ds.remove(tag::PIXEL_DATA_PROVIDER_URL);
    assert!(dicos::write(&mut vec![], &ds).is_err());
    assert!(dicos::parse_dataset(&[][..], JPIP_REFERENCED).is_err());
    ds.put_string(tag::PIXEL_DATA_PROVIDER_URL, Vr::LO, PROVIDER);
    assert!(ds.jpip_provider_url().is_err());
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn full_frame_responses_match_openjpeg() {
    let root = std::path::PathBuf::from(std::env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let jp2 = std::fs::read(root.join("testfiles_jp2/file6.jp2")).unwrap();
    let jph = std::fs::read(root.join("testfiles_jph/file6_b15.jph")).unwrap();
    let mut ds = Dataset::new();
    for (key, n) in [
        (tag::ROWS, 512),
        (tag::COLUMNS, 768),
        (tag::SAMPLES_PER_PIXEL, 1),
        (tag::BITS_ALLOCATED, 16),
        (tag::BITS_STORED, 12),
        (tag::HIGH_BIT, 11),
        (tag::PIXEL_REPRESENTATION, 0),
    ] {
        ds.put_u16(key, Vr::US, n);
    }
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME2");
    for (syntax, file, other, enabled) in [
        (JPIP_REFERENCED, &jp2, &jph, cfg!(feature = "jpeg2k")),
        (
            JPIP_HTJ2K_REFERENCED_DEFLATE,
            &jph,
            &jp2,
            cfg!(feature = "htj2k"),
        ),
    ] {
        ds.set_jpip_reference(syntax, PROVIDER).unwrap();
        if !enabled {
            assert!(matches!(
                ds.decode_jpip_frame(file),
                Err(dicos::DicosError::UnsupportedTransferSyntax(uid)) if uid == syntax
            ));
            assert!(ds.jpip_session(dicos::JpipStream::Jpp, 1024).is_err());
            continue;
        }
        let decoded = ds.decode_jpip_frame(file).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.components.len()),
            (768, 512, 1)
        );
        // OpenJPEG 2.5.4 file6.jp2 PGX samples, little-endian u16.
        let plane = &decoded.components[0];
        assert_eq!((plane.precision, plane.signed), (12, false));
        let hash = plane
            .samples
            .iter()
            .flat_map(|&v| u16::try_from(v).unwrap().to_le_bytes())
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        assert_eq!(hash, 0xf928_58a4_862b_ed76);
        let start = file.windows(4).position(|v| v == b"jp2c").unwrap() + 4;
        assert!(ds.decode_jpip_frame(&file[start..]).unwrap() == decoded);
        // T.808 A.2 independent main header, then a class-only tile header.
        // The ISO files each contain one complete tile-part and a final EOC.
        let (header_len, size) = if syntax == JPIP_REFERENCED {
            (80, [0x98, 0x89, 0x03])
        } else {
            (127, [0x9a, 0xc3, 0x44])
        };
        let mut response = vec![0x70, 6, 1, 0, header_len];
        let sot = start + usize::from(header_len);
        response.extend_from_slice(&file[start..sot]);
        response.extend([0x50, 4, 0]);
        response.extend(size);
        response.extend_from_slice(&file[sot..file.len() - 2]);
        response.extend([0, 1, 0]);
        assert!(ds.decode_jpt_frame(1, &[&response]).unwrap() == decoded);
        assert!(ds.decode_jpt_frame(0, &[&response]).is_err());
        let mut tiles = ds
            .jpip_session(dicos::JpipStream::Jpt, response.len())
            .unwrap();
        tiles
            .accept_response("image/jpt-stream", None, response.clone())
            .unwrap();
        assert!(tiles.decode_frame(1).unwrap() == decoded);
        // Both ISO files have one layer. Offsets are relative to SOD's end.
        let offsets: &[usize] = if syntax == JPIP_REFERENCED {
            &[0, 533, 1938, 7334, 28643, 113023, 394357]
        } else {
            &[
                0, 583, 2075, 7759, 30127, 89900, 117367, 168170, 217158, 261700, 318587, 378744,
                434614,
            ]
        };
        let payload = &file[sot + 14..file.len() - 2];
        assert_eq!(offsets.last(), Some(&payload.len()));
        response.truncate(5 + usize::from(header_len));
        // A JPT byte-limited response containing the first four resolutions.
        let mut tile_prefix = response.clone();
        let size = 14 + offsets[4];
        tile_prefix.extend([
            0x40,
            4,
            0,
            0x80 | (size >> 14) as u8,
            0x80 | ((size >> 7) & 127) as u8,
            (size & 127) as u8,
        ]);
        tile_prefix.extend_from_slice(&file[sot..sot + size]);
        tile_prefix.extend([0, 4, 0]);
        let mut partial = ds
            .jpip_session(dicos::JpipStream::Jpt, tile_prefix.len())
            .unwrap();
        partial
            .accept_response("image/jpt-stream", None, tile_prefix)
            .unwrap();
        assert!(partial.decode_frame(1).is_err());
        assert!(partial.decode_preview(1, 1, None).is_err());
        response.extend([0x50, 2, 0, 0]);
        let mut preview = response.clone();
        let mut detail = vec![];
        for (id, pair) in offsets.windows(2).enumerate().rev() {
            let start = response.len();
            let bytes = &payload[pair[0]..pair[1]];
            response.extend([0x50 | id as u8, 0, 0]);
            for shift in [14, 7, 0] {
                if shift == 0 || bytes.len() >> shift != 0 {
                    response.push(
                        ((bytes.len() >> shift) & 127) as u8 | if shift == 0 { 0 } else { 128 },
                    );
                }
            }
            response.extend(bytes);
            // Both images use one precinct per resolution through r=3.
            if id < 4 {
                preview.extend_from_slice(&response[start..]);
            } else {
                // The first message in each response sets the wire CSn.
                if detail.is_empty() {
                    detail.extend([response[start] | 0x20, 0, 1]);
                    detail.extend_from_slice(&response[start + 2..]);
                } else {
                    detail.extend_from_slice(&response[start..]);
                }
            }
        }
        preview.extend([0, 1, 0]);
        assert!(ds.decode_jpp_frame(1, &[&preview]).is_err());
        assert!(ds.decode_jpp_preview(1, &[&preview], 1, None).is_err());
        let reduced = ds.decode_jpp_preview(1, &[&preview], 2, None).unwrap();
        assert_eq!((reduced.width, reduced.height), (192, 128));
        assert!(partial.decode_preview(1, 2, None).unwrap() == reduced);
        let one = std::num::NonZeroU16::new(1);
        assert!(tiles.decode_preview(1, 2, one).unwrap() == reduced);
        assert!(ds.decode_jpip_preview(file, 2, one).unwrap() == reduced);
        detail.extend([0, 1, 0]);
        let mut session = ds
            .jpip_session(dicos::JpipStream::Jpp, preview.len() + detail.len())
            .unwrap();
        let mut first = preview.clone();
        let reason = first.len() - 2;
        first[reason] = 4;
        assert_eq!(
            session
                .accept_response(
                    "image/jpp-stream",
                    Some("cid=xyz,path=jpip,transport=http"),
                    first
                )
                .unwrap(),
            dicos::JpipEnd::ByteLimit
        );
        assert!(session.decode_frame(1).is_err());
        assert!(session.decode_preview(1, 2, None).unwrap() == reduced);
        let cached = session.decode_window(1, 2, one, 11..39, 17..66).unwrap();
        assert!(partial.decode_window(1, 2, one, 11..39, 17..66).unwrap() == cached);
        assert!(tiles.decode_window(1, 2, one, 11..39, 17..66).unwrap() == cached);
        assert!(ds.decode_jpip_window(file, 2, one, 11..39, 17..66).unwrap() == cached);
        assert!(tiles.decode_window(1, 2, None, 0..193, 0..1).is_err());
        assert!(tiles.close_url().is_none());
        assert_eq!(
            session
                .accept_response("image/jpp-stream", None, detail)
                .unwrap(),
            dicos::JpipEnd::ImageDone
        );
        assert!(session.decode_frame(1).unwrap() == decoded);
        assert_eq!(
            session.close_url().as_deref(),
            Some("https://example.org/jpip?cclose=xyz")
        );
        let window = ds
            .decode_jpp_window(1, &[&preview], 2, None, 11..39, 17..66)
            .unwrap();
        assert!(cached == window);
        assert_eq!(
            (window.origin, window.width, window.height),
            ((11, 17), 28, 49)
        );
        let expected: Vec<_> = reduced.components[0]
            .samples
            .chunks_exact(192)
            .skip(17)
            .take(49)
            .flat_map(|row| row[11..39].iter().copied())
            .collect();
        assert_eq!(window.components[0].samples, expected);
        assert!(ds
            .decode_jpp_window(1, &[&preview], 2, None, 0..193, 0..1)
            .is_err());
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.reduce = 2;
        opts.high_throughput = syntax != JPIP_REFERENCED;
        assert!(reduced == jpeg2k::decode_planar64(file, opts).unwrap());
        response.extend([0, 1, 0]);
        assert!(reduced == ds.decode_jpp_preview(1, &[&response], 2, None).unwrap());
        assert!(ds.decode_jpp_frame(1, &[&response]).unwrap() == decoded);
        assert!(ds.decode_jpp_frame(0, &[&response]).is_err());
        assert!(ds.decode_jpip_frame(other).is_err());
        ds.put_u16(tag::ROWS, Vr::US, 513);
        assert!(ds.decode_jpip_frame(file).is_err());
        assert!(ds.decode_jpp_preview(1, &[&preview], 2, None).is_err());
        assert!(ds.decode_jpp_frame(1, &[&response]).is_err());
        ds.put_u16(tag::ROWS, Vr::US, 512);
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn signed_and_color_responses_keep_native_samples() {
    use dicos::{GrayImage, RgbImage};
    let mut ds = Dataset::new();
    let signed = GrayImage::from_data(3, 1, vec![-2048i16, -1, 2047]).unwrap();
    ds.set_signed_gray_frames(&[signed], 12, JPEG_2000_LOSSLESS)
        .unwrap();
    let frame = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap()
        .to_vec();
    assert!(ds.set_jpip_reference(JPIP_REFERENCED, PROVIDER).is_err());
    ds.remove(tag::PIXEL_DATA);
    ds.set_jpip_reference(JPIP_REFERENCED, PROVIDER).unwrap();
    let image = ds.decode_jpip_frame(&frame).unwrap();
    assert!(image.components[0].signed);
    let window = ds.decode_jpip_window(&frame, 0, None, 1..2, 0..1).unwrap();
    assert_eq!(window.components[0].samples, [u64::MAX]);
    assert!(ds.decode_jpip_window(&frame, 0, None, 1..2, 1..2).is_err());
    assert_eq!(
        image.components[0].samples,
        [(-2048i64) as u64, u64::MAX, 2047]
    );

    let rgb = RgbImage::from_data(2, 1, vec![[1, 2, 3], [255, 0, 64]]).unwrap();
    ds.set_rgb_frames(&[rgb], 8, JPEG_2000_LOSSLESS).unwrap();
    assert!(ds.jpip_provider_url().is_err());
    assert!(!ds.contains(tag::PIXEL_DATA_PROVIDER_URL));
    let frame = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap()
        .to_vec();
    ds.remove(tag::PIXEL_DATA);
    ds.set_jpip_reference(JPIP_REFERENCED_DEFLATE, PROVIDER)
        .unwrap();
    let image = ds.decode_jpip_frame(&frame).unwrap();
    for (c, expected) in image.components.iter().zip([[1, 255], [2, 0], [3, 64]]) {
        assert_eq!(c.samples, expected);
    }
    let window = ds.decode_jpip_window(&frame, 0, None, 1..2, 0..1).unwrap();
    for (c, expected) in window.components.iter().zip([255, 0, 64]) {
        assert_eq!(c.samples, [expected]);
    }
}

#[cfg(feature = "jpeg2k")]
mod session {
    use super::*;
    use dicos::{JpipEnd, JpipStream};
    const MEDIA: &str = "image/jpp-stream";
    const BODY: &[u8] = &[0x50, 6, 0, 1, 42, 0, 2, 0];

    fn dataset() -> Dataset {
        let mut ds = Dataset::new();
        ds.put_u16(tag::ROWS, Vr::US, 200);
        ds.put_u16(tag::COLUMNS, Vr::US, 300);
        ds.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, 1);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "3");
        ds.set_jpip_reference(JPIP_REFERENCED,"https://example.org:9000/a/b?target=x%26y&fsiz=1,1&stream=4&cid=old&layers=2&type=jpt-stream").unwrap();
        ds
    }

    #[test]
    fn interleaved_tile_parts_follow_original_offsets() {
        let a = (100, [255, 144, 0, 10, 0, 1, 0, 0, 0, 14, 0, 2]);
        let b = (114, [255, 144, 0, 10, 0, 0, 0, 0, 0, 15, 0, 1]);
        let c = (129, [255, 144, 0, 10, 0, 1, 0, 0, 0, 0, 1, 2]);
        let recover = dicos::JpipSession::tile_part_order;
        assert_eq!(recover(&[c, a, b]).unwrap(), [1, 0, 1]);
        assert!(recover(&[a, b]).is_err());
        assert!(recover(&[a, a, b, c]).is_err());
        assert!(recover(&[a, c]).is_err());
        assert!(recover(&[a, b, c, (143, b.1)]).is_err());
        assert!(recover(&[(u64::MAX, b.1)]).is_err());
    }

    #[test]
    fn indexed_tiles_keep_dataset_checks_and_window_coordinates() {
        let mut ds = dataset();
        for (key, n) in [
            (tag::ROWS, 1),
            (tag::COLUMNS, 16),
            (tag::BITS_ALLOCATED, 16),
            (tag::BITS_STORED, 16),
            (tag::HIGH_BIT, 15),
            (tag::PIXEL_REPRESENTATION, 0),
        ] {
            ds.put_u16(key, Vr::US, n);
        }
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME2");
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.num_decomp_levels = 0;
        opts.packet_headers = jpeg2k::PacketHeaders::Main;
        opts.tile_width = 8;
        opts.tile_height = 1;
        let pixels: Vec<_> = [32768; 8].into_iter().chain(1..=8).collect();
        let mut bytes = vec![];
        jpeg2k::encode(&pixels, 16, 1, &opts, &mut bytes).unwrap();
        let sot = bytes.windows(2).position(|m| m == [255, 144]).unwrap();
        let right = &bytes[sot + 14..bytes.len() - 2];
        let first = (sot as u64, bytes[sot..sot + 12].try_into().unwrap());
        let second = (first.0 + 14, right[..12].try_into().unwrap());
        let order = dicos::JpipSession::tile_part_order(&[second, first]).unwrap();
        assert_eq!(order, [0, 1]);
        for mut bad in [first, second] {
            bad.0 += 1;
            assert!(dicos::JpipSession::tile_part_order(&[first, bad]).is_err());
        }
        let mut bad = second;
        bad.1[10] = 1;
        assert!(dicos::JpipSession::tile_part_order(&[first, bad]).is_err());
        assert!(sot < 128 && right.len() < 128);
        for stream in [JpipStream::Jpt, JpipStream::Jpp] {
            let mut body = vec![0x50, 6, 0, sot as u8];
            body.extend(&bytes[..sot]);
            if stream == JpipStream::Jpt {
                body.extend([0x51, 4, 0, right.len() as u8]);
                body.extend(right);
            } else {
                body.extend([0x51, 2, 0, 0, 0x51, 0, 0, (right.len() - 14) as u8]);
                body.extend(&right[14..]);
            }
            body.extend([0, 2, 0]);
            let decode = |dataset: &Dataset| {
                let mut session = dataset.jpip_session(stream, body.len()).unwrap();
                session
                    .accept_response(stream.media_type(), None, body.clone())
                    .unwrap();
                assert!(session.decode_window(0, 0, None, 9..13, 0..1).is_err());
                session.decode_with_order(0, 0, None, Some((9..13, 0..1)), &order)
            };
            assert_eq!(decode(&ds).unwrap().components[0].samples, [2, 3, 4, 5]);
            ds.put_u16(tag::COLUMNS, Vr::US, 17);
            assert!(decode(&ds).is_err());
            ds.put_u16(tag::COLUMNS, Vr::US, 16);
        }
    }

    #[test]
    fn adjusted_response_windows() {
        let adjust = |size, offset, region| {
            dicos::JpipSession::adjusted_window((300, 200), 9..30, 7..10, size, offset, region)
        };
        assert_eq!(
            adjust(None, None, None).unwrap(),
            ((300, 200), 9..30, 7..10)
        );
        assert_eq!(
            adjust(Some("150,100"), Some("1,2"), None).unwrap(),
            ((150, 100), 1..22, 2..5)
        );
        assert_eq!(
            adjust(None, None, Some("1,1")).unwrap(),
            ((300, 200), 9..10, 7..8)
        );
        for bad in [
            "",
            "+1,2",
            "0,2",
            "1,2,3",
            "292,1",
            "4294967295,1",
            "1,2\r\n",
        ] {
            assert!(adjust(None, None, Some(bad)).is_err());
        }
        assert!(adjust(Some("10,10"), None, None).is_err());
    }

    #[test]
    fn open_window_continue_and_close() {
        let ds = dataset();
        let mut client = ds.jpip_session(JpipStream::Jpp, 1024).unwrap();
        assert_eq!(client.frame_url(2).unwrap(),"https://example.org:9000/a/b?target=x%26y&stream=3&cnew=http&type=jpp-stream&fsiz=300,200&roff=0,0&rsiz=300,200");
        assert!(client.frame_url(3).is_err());
        assert!(client.window_url(0, (12, 8), 0..13, 0..1, None).is_err());
        assert!(client.window_url(0, (12, 8), 0..1, 1..1, None).is_err());
        let end = client
            .accept_response(
                "Image/JPP-Stream;foo=bar",
                Some("cid=J_1, path=jpip/next,transport=http"),
                BODY.to_vec(),
            )
            .unwrap();
        assert_eq!(end, JpipEnd::WindowDone);
        assert_eq!(client.window_url(1,(150,100),9..30,7..10,std::num::NonZeroU16::new(1)).unwrap(),"https://example.org:9000/jpip/next?cid=J_1&stream=2&type=jpp-stream&fsiz=150,100&roff=9,7&rsiz=21,3&layers=1");
        assert_eq!(
            client.close_url().unwrap(),
            "https://example.org:9000/jpip/next?cclose=J_1"
        );
    }

    #[test]
    fn reject_invalid_assignments_and_responses_before_cache_changes() {
        let ds = dataset();
        assert!(ds.jpip_session(JpipStream::Jpp, 0).is_err());
        let mut client = ds.jpip_session(JpipStream::Jpp, 64).unwrap();
        for bad in [
            "cid=",
            "cid=x&y",
            "cid=x,path=//other",
            "cid=x,path=../other",
            "cid=x,path=/a?x",
            "cid=x,host=other",
            "cid=x,port=8888",
            "cid=x,transport=http-tcp",
            "cid=x,cid=y",
            "path=x,cid=y",
            "cid=x\r\nBad: header",
        ] {
            assert!(
                client
                    .accept_response(MEDIA, Some(bad), BODY.to_vec())
                    .is_err(),
                "{bad:?}"
            );
        }
        assert!(client
            .accept_response("image/jpt-stream", None, BODY.to_vec())
            .is_err());
        for bad in [
            &[][..],
            &[0, 0, 0],
            &[0, 2, 1],
            &[0, 1, 0, 1],
            &[0x50, 4, 0, 0, 0, 2, 0],
        ] {
            assert!(client
                .accept_response(MEDIA, Some("cid=bad"), bad.to_vec())
                .is_err());
        }
        assert!(client.responses().is_empty());
        assert!(client.frame_url(0).unwrap().contains("cnew=http"));
        client
            .accept_response(MEDIA, Some("cid=good"), BODY.to_vec())
            .unwrap();
        assert!(client
            .accept_response(MEDIA, Some("cid=other"), BODY.to_vec())
            .is_err());
        assert_eq!(client.responses(), [BODY]);
        assert_eq!(
            client.close_url().unwrap(),
            "https://example.org:9000/a/b?cclose=good"
        );
    }

    #[test]
    fn expiration_and_stateless_replies_do_not_mix_caches() {
        let ds = dataset();
        let mut client = ds.jpip_session(JpipStream::Jpp, BODY.len()).unwrap();
        client
            .accept_response(MEDIA, Some("cid=old"), BODY.to_vec())
            .unwrap();
        assert!(client.accept_response(MEDIA, None, BODY.to_vec()).is_err());
        for (code, reason) in [
            (3, JpipEnd::WindowChange),
            (5, JpipEnd::QualityLimit),
            (7, JpipEnd::ResponseLimit),
            (255, JpipEnd::Unspecified),
            (6, JpipEnd::SessionLimit),
        ] {
            assert!(client.frame_url(0).unwrap().contains("cid=old"));
            assert_eq!(
                client
                    .accept_response(MEDIA, None, vec![0, code, 1, 99])
                    .unwrap(),
                reason
            );
            assert_eq!(client.responses(), [BODY]);
        }
        assert!(client.frame_url(0).unwrap().contains("cnew=http"));
        let mut next = BODY.to_vec();
        next[4] = 17;
        client.accept_response(MEDIA, None, next.clone()).unwrap();
        assert_eq!(client.responses(), [next.as_slice()]);
        client.accept_response(MEDIA, None, BODY.to_vec()).unwrap();
        assert_eq!(client.responses(), [BODY]);
        assert!(client.close_url().is_none());
    }
}
