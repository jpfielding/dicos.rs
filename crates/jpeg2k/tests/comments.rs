#![cfg(feature = "encode")]
use jpeg2k::{decode_planar64, encode_gray64, Comment, DecodeOptions, Jpeg2kOptions};

fn modes() -> impl Iterator<Item = bool> {
    std::iter::once(false).chain(cfg!(feature = "htj2k").then_some(true))
}

fn encode(ht: bool, comments: Vec<Comment>) -> Result<Vec<u8>, jpeg2k::error::CodecError> {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    options.precision = 8;
    options.high_throughput = ht;
    options.comments = comments;
    let mut stream = Vec::new();
    encode_gray64(&[3, 4, 5, 6], 2, 2, &options, &mut stream)?;
    Ok(stream)
}

#[test]
fn ordered_comments_preserve_samples() {
    for ht in modes() {
        let stream = encode(
            ht,
            vec![
                Comment::Text("café".into()),
                Comment::Binary(vec![0xff, 0x90, 0]),
            ],
        )
        .unwrap();
        let expected = b"\xff\x64\0\x08\0\x01caf\xe9\xff\x64\0\x07\0\0\xff\x90\0";
        assert!(stream
            .windows(expected.len())
            .any(|bytes| bytes == expected));
        let mut options = DecodeOptions::default();
        options.high_throughput = ht;
        let image = decode_planar64(&stream, options).unwrap();
        assert_eq!(image.components[0].samples, [3, 4, 5, 6]);
    }
}

#[test]
fn enforce_segment_size_and_charset() {
    encode(false, vec![Comment::Text("é".repeat(65531))]).unwrap();
    assert!(encode(false, vec![Comment::Binary(vec![0; 65532])]).is_err());
    assert!(encode(false, vec![Comment::Text("λ".into())]).is_err());
}

#[test]
fn openjpeg_reads_frames_with_embedded_marker_bytes() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for ht in modes() {
        let mut options = Jpeg2kOptions::default();
        options.high_throughput = ht;
        options.num_decomp_levels = 0;
        options.precision = 8;
        options.tlm = true;
        options.comments = vec![
            Comment::Text("café".into()),
            Comment::Binary(vec![255, 144, 255, 217]),
        ];
        options.tile_part_comments.push(jpeg2k::TilePartComment {
            tile: 0,
            part: 0,
            comment: Comment::Binary(vec![255, 147, 255, 217]),
        });
        let mut stream = Vec::new();
        encode_gray64(&[3, 4, 5, 6], 2, 2, &options, &mut stream).unwrap();
        let base = std::env::temp_dir().join(format!("comments-{}-{ht}", std::process::id()));
        let input = base.with_extension("j2k");
        let output = base.with_extension("pgm");
        std::fs::write(&input, stream).unwrap();
        let result = std::process::Command::new("opj_decompress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        std::fs::remove_file(input).unwrap();
        assert!(result.status.success(), "{result:?}");
        let pgm = std::fs::read(&output).unwrap();
        std::fs::remove_file(output).unwrap();
        assert!(pgm.ends_with(b"2 2\n255\n\x03\x04\x05\x06"), "{pgm:?}");
    }
}

#[test]
fn reads_raw_and_boxed_comments_in_order() {
    use jpeg2k::{comments, encode_jp2_planar64, Jp2ColorSpace};
    assert!(comments(&encode(false, vec![]).unwrap())
        .unwrap()
        .is_empty());
    for ht in modes() {
        let expected = vec![
            Comment::Binary(vec![255, 144, 255, 100, 0]),
            Comment::Text((0..=255u8).map(char::from).collect()),
            Comment::Text(String::new()),
            Comment::Binary(Vec::new()),
        ];
        let raw = encode(ht, expected.clone()).unwrap();
        assert_eq!(comments(&raw).unwrap(), expected);
        let mut opts = DecodeOptions::default();
        opts.high_throughput = ht;
        let image = decode_planar64(&raw, opts).unwrap();
        let mut options = Jpeg2kOptions::default();
        options.high_throughput = ht;
        options.num_decomp_levels = 0;
        options.comments = expected.clone();
        let mut file = Vec::new();
        encode_jp2_planar64(&image, Jp2ColorSpace::Gray, &options, &mut file).unwrap();
        assert_eq!(comments(&file).unwrap(), expected);
    }
}

#[test]
fn comment_reader_validates_lengths_registrations_and_count() {
    let mut raw = encode(false, vec![Comment::Binary(vec![])]).unwrap();
    let i = raw.windows(2).position(|v| v == [255, 100]).unwrap();
    raw[i + 5] = 2;
    assert!(jpeg2k::comments(&raw).is_err());
    assert!(decode_planar64(&raw, DecodeOptions::default()).is_ok());
    raw[i + 2..i + 4].copy_from_slice(&3u16.to_be_bytes());
    assert!(jpeg2k::comments(&raw).is_err());
    raw[i + 2..i + 4].copy_from_slice(&65535u16.to_be_bytes());
    assert!(jpeg2k::comments(&raw).is_err());
    raw.splice(i..i + 6, [255, 100, 0, 4, 0, 0].repeat(65536));
    assert_eq!(jpeg2k::comments(&raw).unwrap().len(), 65536);
    raw.splice(i..i, [255, 100, 0, 4, 0, 0]);
    assert!(jpeg2k::comments(&raw).is_err());
}

#[test]
fn tile_comments_are_excluded() {
    let main = vec![Comment::Text("main".into())];
    let mut raw = encode(false, main.clone()).unwrap();
    let sot = raw.windows(2).position(|v| v == [255, 144]).unwrap();
    let tile = [255, 100, 0, 8, 0, 1, b't', b'i', b'l', b'e'];
    let length = u32::from_be_bytes(raw[sot + 6..sot + 10].try_into().unwrap()) + tile.len() as u32;
    raw[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
    raw.splice(sot + 12..sot + 12, tile);
    assert_eq!(jpeg2k::comments(&raw).unwrap(), main);
}

#[test]
fn reads_tile_comments_across_layer_parts() {
    use jpeg2k::{
        comments, encode_jp2_planar64, tile_part_comments, tile_part_index, Jp2ColorSpace,
        TilePartComment, TileParts,
    };
    for ht in modes() {
        let mut opts = DecodeOptions::default();
        opts.high_throughput = ht;
        let image = decode_planar64(&encode(ht, vec![]).unwrap(), opts).unwrap();
        let mut options = Jpeg2kOptions::default();
        options.high_throughput = ht;
        options.num_decomp_levels = 0;
        options.comments = vec![Comment::Text("main".into())];
        options.preview_layers = vec![1];
        options.tile_parts = TileParts::Layer;
        options.tile_width = 1;
        options.tile_height = 2;
        let mut file = Vec::new();
        encode_jp2_planar64(&image, Jp2ColorSpace::Gray, &options, &mut file).unwrap();
        assert!(tile_part_comments(&file).unwrap().is_empty());
        let parts = tile_part_index(&file, opts).unwrap();
        assert_eq!(parts.len(), 4);
        let start = file.windows(4).position(|w| w == b"jp2c").unwrap() + 4;
        let mut expected = Vec::new();
        for part in parts.iter().rev() {
            let sot = part.range.start;
            let markers = [
                255,
                100,
                0,
                6,
                0,
                1,
                65 + part.part,
                233,
                255,
                100,
                0,
                6,
                0,
                0,
                255,
                147,
            ];
            let length = (part.range.len() + markers.len()) as u32;
            file[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
            file.splice(sot + 12..sot + 12, markers);
        }
        for part in parts {
            for comment in [
                Comment::Text(format!("{}é", char::from(65 + part.part))),
                Comment::Binary(vec![255, 147]),
            ] {
                expected.push(TilePartComment {
                    tile: part.tile,
                    part: part.part,
                    comment,
                });
            }
        }
        let size = (file.len() - start + 8) as u32;
        file[start - 8..start - 4].copy_from_slice(&size.to_be_bytes());
        for data in [&file[..], &file[start..]] {
            assert_eq!(comments(data).unwrap(), options.comments);
            assert_eq!(tile_part_comments(data).unwrap(), expected);
            assert_eq!(
                decode_planar64(data, opts).unwrap().components[0].samples,
                [3, 4, 5, 6]
            );
        }
        let first = tile_part_index(&file, opts).unwrap()[0].range.start + 12;
        file[first + 5] = 2;
        assert!(tile_part_comments(&file).is_err());
        assert_eq!(comments(&file).unwrap(), options.comments);
    }
}

#[test]
fn tile_comment_writer_accounts_for_tlm_and_psot() {
    use jpeg2k::{tile_part_comments, tile_part_index, PacketHeaders, TilePartComment, TileParts};
    let entry = |tile, part, comment| TilePartComment {
        tile,
        part,
        comment,
    };
    let expected = vec![
        entry(0, 1, Comment::Text("café".into())),
        entry(1, 0, Comment::Binary(vec![255, 144, 255, 217])),
        entry(1, 0, Comment::Text("second".into())),
    ];
    for ht in modes() {
        let mut opts = DecodeOptions::default();
        opts.high_throughput = ht;
        let mut options = Jpeg2kOptions::default();
        options.high_throughput = ht;
        options.precision = 8;
        options.num_decomp_levels = 0;
        options.preview_layers = vec![1];
        options.tile_parts = TileParts::Layer;
        options.tile_width = 1;
        options.tile_height = 2;
        options.threads = std::num::NonZeroUsize::new(2);
        options.tlm = true;
        options.plt = true;
        options.tile_part_comments = expected.clone();
        options.tile_part_comments.rotate_left(1);
        for mode in [
            PacketHeaders::Inline,
            PacketHeaders::Main,
            PacketHeaders::TilePart,
        ] {
            options.packet_headers = mode;
            let mut raw = Vec::new();
            encode_gray64(&[3, 4, 5, 6], 2, 2, &options, &mut raw).unwrap();
            assert_eq!(tile_part_comments(&raw).unwrap(), expected);
            let parts = tile_part_index(&raw, opts).unwrap();
            assert_eq!(parts.len(), 4);
            let tlm = raw.windows(2).position(|w| w == [255, 85]).unwrap();
            for (part, record) in parts.iter().zip(raw[tlm + 6..].chunks_exact(5)) {
                assert_eq!(u16::from(record[0]), part.tile);
                let length = (part.range.len() as u32).to_be_bytes();
                assert_eq!(record[1..], length);
                assert_eq!(raw[part.range.start + 6..part.range.start + 10], length);
            }
            assert_eq!(
                decode_planar64(&raw, opts).unwrap().components[0].samples,
                [3, 4, 5, 6]
            );
        }
    }
}

#[test]
fn rejects_unaddressable_or_invalid_tile_comments_before_output() {
    for (tile, part, text) in [(0, 1, "valid"), (1, 0, "valid"), (0, 0, "λ")] {
        let mut options = Jpeg2kOptions::default();
        options.num_decomp_levels = 0;
        options.tile_part_comments.push(jpeg2k::TilePartComment {
            tile,
            part,
            comment: Comment::Text(text.into()),
        });
        let mut output = Vec::new();
        assert!(encode_gray64(&[1, 2, 3, 4], 2, 2, &options, &mut output).is_err());
        assert!(output.is_empty());
    }
}
