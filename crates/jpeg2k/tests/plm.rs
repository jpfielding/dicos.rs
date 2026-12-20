#![cfg(feature = "encode")]
//! Main-header packet lengths in codestream tile-part order.
use jpeg2k::{
    decode_planar64_with_report, encode, packet_index, tile_part_index, DecodeOptions,
    Jpeg2kOptions, PacketHeaders, ProgressionOrder, TileParts,
};
use std::{fs, process::Command};

fn image(mode: PacketHeaders) -> (Vec<u16>, Jpeg2kOptions) {
    let pixels = (0..128 * 16)
        .map(|i| ((i * 37 + 5) ^ (i / 128 * 29)) as u8 as u16)
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.tile_width = 64;
    opts.tile_height = 16;
    opts.cb_width_exp = 4;
    opts.cb_height_exp = 4;
    opts.precinct_exponents = vec![(4, 4)];
    opts.progression = ProgressionOrder::Lrcp;
    opts.sop = true;
    opts.eph = true;
    opts.packet_headers = mode;
    opts.preview_layers = vec![2];
    opts.tile_parts = TileParts::Layer;
    (pixels, opts)
}

fn segment(header: &[u8], marker: u8) -> &[u8] {
    let pos = header.windows(2).position(|m| m == [0xff, marker]).unwrap();
    let size = usize::from(u16::from_be_bytes([header[pos + 2], header[pos + 3]]));
    assert_eq!(header[pos + 4], 0);
    &header[pos + 5..pos + 2 + size]
}

#[test]
fn lengths_match_tile_parts_and_isolate_bad_packets() {
    check_lengths(false);
    #[cfg(feature = "htj2k")]
    check_lengths(true);
}

fn check_lengths(ht: bool) {
    for mode in [
        PacketHeaders::Inline,
        PacketHeaders::TilePart,
        PacketHeaders::Main,
    ] {
        let (pixels, mut opts) = image(mode);
        opts.high_throughput = ht;
        assert!(!opts.plm);
        opts.plt = true;
        let mut reference = Vec::new();
        encode(&pixels, 128, 16, &opts, &mut reference).unwrap();
        let mut strict = DecodeOptions::default();
        strict.high_throughput = ht;
        let parts = tile_part_index(&reference, strict).unwrap();
        assert_eq!(parts.len(), 4);
        let mut expected = Vec::new();
        for part in parts {
            let lengths = segment(&reference[part.range.start..part.header_end], 0x58);
            expected.push(u8::try_from(lengths.len()).unwrap());
            expected.extend_from_slice(lengths);
        }
        assert!(expected.iter().any(|&v| v > 127));
        opts.plm = true;
        assert!(encode(&pixels, 128, 16, &opts, &mut Vec::new()).is_err());
        opts.plt = false;
        let mut stream = Vec::new();
        encode(&pixels, 128, 16, &opts, &mut stream).unwrap();
        let parts = tile_part_index(&stream, strict).unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(segment(&stream[..parts[0].range.start], 0x57), expected);
        for part in parts {
            assert!(!stream[part.range.start..part.header_end]
                .windows(2)
                .any(|m| m == [0xff, 0x58]));
        }
        let (clean, _) = decode_planar64_with_report(&stream, strict).unwrap();
        assert!(clean.components[0]
            .samples
            .iter()
            .copied()
            .eq(pixels.iter().copied().map(u64::from)));
        let packets = packet_index(&stream, strict).unwrap();
        assert_eq!(packets.len(), 16);
        // Second precinct in the second tile, first layer.
        let start = packets[9].range.start;
        assert_eq!(&stream[start..start + 4], &[0xff, 0x91, 0, 4]);
        stream[start + 3] = 0;
        assert!(decode_planar64_with_report(&stream, strict).is_err());
        let mut preview = strict;
        preview.conceal_packet_errors = true;
        let (decoded, report) = decode_planar64_with_report(&stream, preview).unwrap();
        assert_eq!(report.incomplete_tiles, 1);
        for (i, &v) in pixels.iter().enumerate() {
            let expected = if (80..96).contains(&(i % 128)) {
                128
            } else {
                u64::from(v)
            };
            assert_eq!(
                decoded.components[0].samples[i], expected,
                "{mode:?} pixel {i}"
            );
        }
        // A broken sequence number disables the table for the whole stream.
        let pos = stream.windows(2).position(|m| m == [0xff, 0x57]).unwrap();
        stream[pos + 4] = 1;
        let (fallback, report) = decode_planar64_with_report(&stream, preview).unwrap();
        assert_eq!(report.incomplete_tiles, 1);
        for (i, &v) in pixels.iter().enumerate() {
            let expected = if i % 128 >= 64 { 128 } else { u64::from(v) };
            assert_eq!(fallback.components[0].samples[i], expected);
        }
    }
}

#[test]
fn oversized_main_record_leaves_output_untouched() {
    let (_, mut opts) = image(PacketHeaders::Inline);
    opts.tile_width = 0;
    opts.tile_height = 0;
    opts.tile_parts = TileParts::Single;
    opts.plm = true;
    let mut bytes = Vec::new();
    let pixels = vec![128; 256 * 256];
    let err = encode(&pixels, 256, 256, &opts, &mut bytes).unwrap_err();
    assert!(err.to_string().contains("255"));
    assert!(bytes.is_empty());
    opts.plm = false;
    opts.plt = true;
    encode(&pixels, 256, 256, &opts, &mut bytes).unwrap();
}

#[test]
fn openjpeg_reads_main_lengths() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let (pixels, mut opts) = image(PacketHeaders::Inline);
    opts.plm = true;
    let mut bytes = Vec::new();
    encode(&pixels, 128, 16, &opts, &mut bytes).unwrap();
    verify_openjpeg(bytes, pixels);
    let (bytes, pixels) = automatic(PacketHeaders::Inline, true);
    verify_openjpeg(bytes, pixels);
}

fn verify_openjpeg(bytes: Vec<u8>, pixels: Vec<u16>) {
    let dir = std::env::temp_dir().join(format!("dicos_plm_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("image.j2k"), bytes).unwrap();
    let result = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "image.j2k", "-o", "output.raw"])
        .output()
        .unwrap();
    let output = fs::read(dir.join("output.raw"));
    fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        output.unwrap(),
        pixels.into_iter().map(|v| v as u8).collect::<Vec<_>>()
    );
}

fn automatic(mode: PacketHeaders, textured: bool) -> (Vec<u8>, Vec<u16>) {
    let (_, mut opts) = image(mode);
    opts.tile_width = 0;
    opts.tile_height = 0;
    opts.tile_parts = TileParts::Auto;
    opts.plm = true;
    opts.tlm = true;
    opts.sop = false;
    opts.preview_layers.clear();
    let mut pixels = vec![128; 256 * 256];
    if textured {
        // The first 128 packets each require two Iplm bytes, so packet
        // 128 must start the next record, even though one byte remains.
        for (i, v) in pixels[..256 * 128].iter_mut().enumerate() {
            *v = ((i * 37 + 5) ^ (i / 256 * 29)) as u8 as u16;
        }
    }
    let mut bytes = Vec::new();
    encode(&pixels, 256, 256, &opts, &mut bytes).unwrap();
    (bytes, pixels)
}

#[test]
fn automatic_parts_split_between_complete_lengths() {
    for mode in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        for textured in [false, true] {
            let (bytes, pixels) = automatic(mode, textured);
            let parts = tile_part_index(&bytes, Default::default()).unwrap();
            assert_eq!(parts.len(), 2);
            let packets = packet_index(&bytes, Default::default()).unwrap();
            assert_eq!(packets.len(), 256);
            let mut records = segment(&bytes[..parts[0].range.start], 0x57);
            assert_eq!(records[0], if textured { 254 } else { 255 });
            let mut packet = packets.iter();
            for part in parts {
                let (lengths, rest) = records[1..].split_at(records[0] as usize);
                records = rest;
                assert_eq!(lengths.last().unwrap() & 128, 0);
                let mut size = 0;
                for encoded in lengths.split_inclusive(|v| v & 128 == 0) {
                    let len = encoded
                        .iter()
                        .fold(0usize, |len, v| len * 128 + usize::from(v & 127));
                    let start = part.header_end + size;
                    assert_eq!(packet.next().unwrap().range, start..start + len);
                    size += len;
                }
                assert_eq!(size, part.range.end - part.header_end);
                if !textured && !matches!(mode, PacketHeaders::Inline) {
                    assert_eq!(size, 0);
                }
            }
            assert!(records.is_empty() && packet.next().is_none());
            let mut preview = DecodeOptions::default();
            preview.conceal_packet_errors = true;
            let (decoded, report) = decode_planar64_with_report(&bytes, preview).unwrap();
            assert_eq!(report.incomplete_tiles, 0);
            assert!(decoded.components[0]
                .samples
                .iter()
                .copied()
                .eq(pixels.into_iter().map(u64::from)));
        }
    }
}

#[test]
fn automatic_split_respects_tile_part_limit() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.precinct_exponents = vec![(0, 0)];
    opts.plm = true;
    let pixels = vec![128; 255 * 256];
    let mut bytes = Vec::new();
    // One empty packet per pixel, one length byte per packet.
    let err = encode(&pixels, 255, 256, &opts, &mut bytes).unwrap_err();
    assert!(err.to_string().contains("255 tile-parts"), "{err}");
    assert!(bytes.is_empty());
    encode(&pixels[..255 * 255], 255, 255, &opts, &mut bytes).unwrap();
    assert_eq!(
        tile_part_index(&bytes, Default::default()).unwrap().len(),
        255
    );
}

#[test]
fn parallel_tiles_preserve_packed_records_across_layers() {
    let pixels: Vec<u16> = (0..128 * 64)
        .map(|i| ((i * 37) ^ (i / 128)) as u8 as u16)
        .collect();
    let (_, mut opts) = image(PacketHeaders::Main);
    opts.tile_height = 64;
    opts.precinct_exponents = vec![(2, 2)];
    opts.tile_parts = TileParts::Auto;
    opts.tlm = true;
    opts.plm = true;
    let mut serial = Vec::new();
    opts.threads = std::num::NonZeroUsize::new(1);
    encode(&pixels, 128, 64, &opts, &mut serial).unwrap();
    let mut parallel = Vec::new();
    opts.threads = std::num::NonZeroUsize::new(2);
    encode(&pixels, 128, 64, &opts, &mut parallel).unwrap();
    assert_eq!(serial, parallel);
    let parts = tile_part_index(&serial, Default::default()).unwrap();
    let order: Vec<_> = parts.iter().map(|p| (p.tile, p.part)).collect();
    assert_eq!(order, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)]);
    assert_eq!(jpeg2k::decode(&parallel, 128, 64).unwrap().0, pixels);
}
