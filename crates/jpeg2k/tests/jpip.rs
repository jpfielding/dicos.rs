#![cfg(feature = "encode")]
use jpeg2k::{decode, encode, reassemble_jpt, Jpeg2kOptions};

fn fixture() -> (Vec<u8>, Vec<u8>, Vec<u16>) {
    let pixels: Vec<u16> = (0..128).map(|i| i * 3).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let mut codestream = vec![];
    encode(&pixels, 16, 8, &opts, &mut codestream).unwrap();
    let sot = codestream.windows(2).position(|s| s == [255, 144]).unwrap();
    codestream.truncate(codestream.len() - 2);
    let tile = codestream.split_off(sot);
    (codestream, tile, pixels)
}

fn number(n: usize, out: &mut Vec<u8>) {
    if n >= 128 {
        number(n >> 7, out);
        *out.last_mut().unwrap() |= 128;
    }
    out.push((n & 127) as u8);
}

fn message(out: &mut Vec<u8>, prefix: &[u8], offset: usize, data: &[u8]) {
    out.extend(prefix);
    number(offset, out);
    number(data.len(), out);
    out.extend(data);
}

#[test]
fn out_of_order_overlaps_and_inherited_fields() {
    let (header, tile, pixels) = fixture();
    let mut first = vec![];
    // Independent header message for CSn 129, then inherited class and CSn.
    message(&mut first, &[0x70, 6, 0x81, 1], 10, &header[10..]);
    message(&mut first, &[0x20], 0, &header[..14]);
    message(&mut first, &[0x50, 4], 12, &tile[12..]);
    // Metadata and another codestream must not contaminate this one.
    message(&mut first, &[0x50, 8], 0, b"meta");
    message(&mut first, &[0x70, 6, 0], 0, b"other");
    first.extend([0, 4, 2, 10, 20]);
    // Extended tile message, two-byte auxiliary value, then EOR.
    let mut second = vec![0x60, 5, 0x81, 1, 0, 12, 0x81, 0];
    second.extend(&tile[..12]);
    second.extend([0, 1, 0]);
    assert!(reassemble_jpt(129, &[&first]).is_err());
    assert!(reassemble_jpt(129, &[&second]).is_err());
    let data = reassemble_jpt(129, &[&second, &first, &first]).unwrap();
    assert_eq!(decode(&data, 16, 8).unwrap().0, pixels);
    second[8] ^= 1;
    assert!(reassemble_jpt(129, &[&first, &second]).is_err());
}

#[test]
fn malformed_ranges_and_truncation() {
    let (header, tile, _) = fixture();
    let mut valid = vec![];
    message(&mut valid, &[0x50, 6], 0, &header);
    message(&mut valid, &[0x50, 4], 0, &tile);
    valid.extend([0, 1, 0]);
    let parse = |extra: &[u8]| reassemble_jpt(0, &[&valid, extra]);
    assert!(reassemble_jpt(0, &[&valid]).is_ok());
    for i in 0..valid.len() {
        assert!(reassemble_jpt(0, &[&valid[..i]]).is_err());
    }
    for bad in [
        &[0, 1, 0, 0][..],                                    // trailing byte
        &[0, 1, 1],                                           // short EOR
        &[0x50, 4, 0, 1, 42, 0, 1, 0],                        // conflicting retransmission
        &[0x50, 4, 0, 0, 0, 1, 0],                            // conflicting final length
        &[0x51, 6, 0, 0, 0, 1, 0],                            // invalid main header ID
        &[0x50, 2, 0, 0, 0, 1, 0],                            // JPP
        &[0x10, 0, 0, 0, 1, 0],                               // prohibited header
        &[0x30, 0, 0, 0, 1, 0],                               // class resets at response boundary
        &[0x50, 4, 0xff, 0xff, 0xff, 0xff, 0x7f, 0, 0, 1, 0], // sparse offset
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    let mut overflow = vec![0x50, 4, 0];
    overflow.extend([255; 11]);
    overflow.extend([0, 0, 1, 0]);
    assert!(parse(&overflow).is_err());
}

#[test]
fn multi_tile_variable_ids_and_zero_psot() {
    let pixels: Vec<u16> = (0..136).map(|i| i * 10).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.tile_width = 8;
    opts.tile_height = 1;
    let mut source = vec![];
    encode(&pixels, 136, 1, &opts, &mut source).unwrap();
    let mut pos = source.windows(2).position(|s| s == [255, 144]).unwrap();
    let mut response = vec![];
    message(&mut response, &[0x50, 6], 0, &source[..pos]);
    let mut tiles = vec![];
    while pos < source.len() - 2 {
        let len = u32::from_be_bytes(source[pos + 6..pos + 10].try_into().unwrap()) as usize;
        tiles.push(source[pos..pos + len].to_vec());
        pos += len;
    }
    assert_eq!(tiles.len(), 17);
    tiles[0][6..10].fill(0);
    message(&mut response, &[0xd0, 16, 4], 0, &tiles[16]);
    let mut partial = response.clone();
    message(&mut partial, &[0x2f], 0, &tiles[15][..7]);
    partial.extend([0, 2, 0]);
    let window = |x, opts| jpeg2k::decode_jpt_window64(0, &[&partial], opts, x, 0..1);
    let mut opts = jpeg2k::DecodeOptions::default();
    let image = window(129..134, opts).unwrap();
    assert_eq!(image.origin, (129, 0));
    assert_eq!(
        image.components[0].samples,
        pixels[129..134]
            .iter()
            .copied()
            .map(u64::from)
            .collect::<Vec<_>>()
    );
    assert!(window(127..134, opts).is_err());
    assert!(window(129..137, opts).is_err());
    assert!(window(129..129, opts).is_err());
    assert!(reassemble_jpt(0, &[&partial]).is_err());
    opts.max_samples = Some(135);
    assert!(window(129..134, opts).is_err());
    opts.reduce = 33;
    assert!(window(129..134, opts).is_err());
    for i in (0..16).rev() {
        message(&mut response, &[0x30 | i as u8], 0, &tiles[i]);
    }
    response.extend([0, 2, 0]);
    let data = reassemble_jpt(0, &[&response]).unwrap();
    assert_eq!(decode(&data, 136, 1).unwrap().0, pixels);
}

#[cfg(feature = "htj2k")]
#[test]
fn resolution_tile_parts_must_all_arrive() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.progression = jpeg2k::ProgressionOrder::Rpcl;
    opts.num_decomp_levels = 2;
    let pixels: Vec<u16> = (0..4096).map(|i| i * 7).collect();
    let mut stream = vec![];
    encode(&pixels, 64, 64, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let tile = &stream[sot..stream.len() - 2];
    assert_eq!(tile[11], 3);
    let first = u32::from_be_bytes(tile[6..10].try_into().unwrap()) as usize;
    let assemble = |bytes: &[u8]| {
        let mut response = vec![];
        message(&mut response, &[0x50, 6], 0, &stream[..sot]);
        message(&mut response, &[0x50, 4], 0, bytes);
        response.extend([0, 1, 0]);
        reassemble_jpt(0, &[&response])
    };
    assert!(assemble(&tile[..first]).is_err());
    assert!(assemble(&tile[first..]).is_err());
    assert!(assemble(tile).unwrap() == stream);
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = true;
    decode.reduce = 2;
    let mut prefix = vec![];
    message(&mut prefix, &[0x50, 6], 0, &stream[..sot]);
    message(&mut prefix, &[0x40, 4], 0, &tile[..first]);
    prefix.extend([0, 4, 0]);
    assert!(
        jpeg2k::decode_jpt_planar64(0, &[&prefix], decode).unwrap()
            == jpeg2k::decode_planar64(&stream, decode).unwrap()
    );
    decode.reduce = 1;
    assert!(jpeg2k::decode_jpt_planar64(0, &[&prefix], decode).is_err());
    assert!(reassemble_jpt(0, &[&prefix]).is_err());
    for offset in [0, 3, 5, 6, 10, 11] {
        let mut bad = tile.to_vec();
        bad[first + offset] ^= 1;
        assert!(assemble(&bad).is_err());
    }
}

#[test]
fn jpp_split_layers_and_extended_messages() {
    let pixels: Vec<u16> = (0..128).map(|i| i * 219).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.preview_layers = vec![8, 4];
    let mut stream = vec![];
    encode(&pixels, 16, 8, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|s| s == [255, 144]).unwrap();
    let packets = &stream[sot + 14..stream.len() - 2];
    let mut first = vec![];
    message(&mut first, &[0x50, 6], 0, &stream[..sot]);
    message(&mut first, &[0x50, 2], 0, &[255, 147]);
    message(&mut first, &[0x50, 0], 2, &packets[2..]);
    first.extend([0, 2, 0]);
    // Extended precinct class, four bytes from offset zero, Aux = 0.
    let mut second = vec![0x40, 1, 0, 4, 0];
    second.extend(&packets[..4]);
    second.extend([0, 1, 0]);
    let parse = |other: &[u8]| jpeg2k::decode_jpp_planar64(0, &[&first, other], Default::default());
    assert!(parse(&[0, 1, 0]).is_err());
    let decoded = parse(&second).unwrap();
    assert_eq!(
        decoded.components[0].samples,
        pixels.into_iter().map(u64::from).collect::<Vec<_>>()
    );
    second[8] ^= 1;
    assert!(parse(&second).is_err());
}

#[test]
fn jpp_enforces_precinct_boundaries() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 1;
    let mut stream = vec![];
    encode(&[32768; 128], 16, 8, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|s| s == [255, 144]).unwrap();
    let packets = &stream[sot + 14..stream.len() - 2];
    let parse = |split: usize, id: u8, header: &[u8]| {
        let mut response = vec![];
        message(&mut response, &[0x50, 6], 0, &stream[..sot]);
        message(&mut response, &[0x50, 2], 0, header);
        message(&mut response, &[0x50, 0], 0, &packets[..split]);
        message(&mut response, &[0x30 | id], 0, &packets[split..]);
        response.extend([0, 1, 0]);
        jpeg2k::decode_jpp_planar64(0, &[&response], Default::default())
    };
    assert_eq!(packets, &[0, 0]);
    assert!(parse(1, 1, &[]).is_ok());
    assert!(parse(0, 1, &[]).is_err());
    assert!(parse(2, 1, &[]).is_err());
    assert!(parse(1, 2, &[]).is_err());
    assert!(parse(1, 1, &[255, 147, 0]).is_err());
    assert!(parse(1, 1, &[255, 97, 0, 3, 0]).is_err());
}

#[test]
fn jpp_tile_and_component_numbering() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.multi_component_transform = false;
    opts.tile_width = 8;
    opts.tile_height = 8;
    let pixels: Vec<_> = (0..128).map(|i| [32768, i * 177, 32768]).collect();
    let mut stream = vec![];
    jpeg2k::encode_rgb(&pixels, 16, 8, &opts, &mut stream).unwrap();
    let mut sot = stream.windows(2).position(|s| s == [255, 144]).unwrap();
    let mut response = vec![];
    message(&mut response, &[0x50, 6], 0, &stream[..sot]);
    for tile in 0..2 {
        message(&mut response, &[0x50 | tile, 2], 0, &[]);
        let len = u32::from_be_bytes(stream[sot + 6..sot + 10].try_into().unwrap()) as usize;
        let data = &stream[sot + 14..sot + len];
        // Red and blue are level-shifted to zero, one empty packet each.
        message(&mut response, &[0x50 | tile, 0], 0, &data[..1]);
        message(&mut response, &[0x32 | tile], 0, &data[1..data.len() - 1]);
        message(&mut response, &[0x34 | tile], 0, &data[data.len() - 1..]);
        sot += len;
    }
    response.extend([0, 1, 0]);
    let image = jpeg2k::decode_jpp_planar64(0, &[&response], Default::default()).unwrap();
    for (c, plane) in image.components.iter().enumerate() {
        assert_eq!(
            plane.samples,
            pixels
                .iter()
                .map(|rgb| u64::from(rgb[c]))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn packed_headers_with_empty_and_multilayer_bodies() {
    use jpeg2k::PacketHeaders::{Main, TilePart};
    for placement in [Main, TilePart] {
        for pixels in [vec![32768; 128], (0..128).map(|i| i * 233).collect()] {
            let mut opts = Jpeg2kOptions::default();
            opts.num_decomp_levels = 0;
            opts.preview_layers = vec![8, 4];
            opts.packet_headers = placement;
            let mut stream = vec![];
            encode(&pixels, 16, 8, &opts, &mut stream).unwrap();
            let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
            let sod = stream.windows(2).position(|v| v == [255, 147]).unwrap();
            let data = &stream[sod + 2..stream.len() - 2];
            assert_eq!(data.is_empty(), pixels[0] == 32768);
            let parse = |body: &[u8]| {
                let mut response = vec![];
                message(&mut response, &[0x50, 6], 0, &stream[..sot]);
                message(&mut response, &[0x50, 2], 0, &stream[sot + 12..sod]);
                message(&mut response, &[0x50, 0], 0, body);
                response.extend([0, 1, 0]);
                jpeg2k::decode_jpp_planar64(0, &[&response], Default::default())
            };
            let image = parse(data).unwrap();
            assert_eq!(
                image.components[0].samples,
                pixels.iter().copied().map(u64::from).collect::<Vec<_>>()
            );
            if !data.is_empty() {
                assert!(parse(&data[1..]).is_err());
            }
            let mut extra = data.to_vec();
            extra.push(0);
            assert!(parse(&extra).is_err());
        }
    }
}

#[test]
fn identical_ppm_records_need_no_tile_order() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.packet_headers = jpeg2k::PacketHeaders::Main;
    opts.tile_width = 8;
    opts.tile_height = 1;
    let pixels: Vec<_> = (0..8).map(|i| i * 43).cycle().take(16).collect();
    let mut stream = vec![];
    encode(&pixels, 16, 1, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let second = sot + u32::from_be_bytes(stream[sot + 6..sot + 10].try_into().unwrap()) as usize;
    let mut jpt = vec![];
    message(&mut jpt, &[0x50, 6], 0, &stream[..sot]);
    let mut jpp = jpt.clone();
    for (id, tile) in [
        (0x51, &stream[second..stream.len() - 2]),
        (0x50, &stream[sot..second]),
    ] {
        message(&mut jpt, &[id, 4], 0, tile);
        message(&mut jpp, &[id, 2], 0, &[]);
        message(&mut jpp, &[id, 0], 0, &tile[14..]);
    }
    jpt.extend([0, 1, 0]);
    jpp.extend([0, 1, 0]);
    assert_eq!(reassemble_jpt(0, &[&jpt]).unwrap(), stream);
    assert!(
        jpeg2k::decode_jpp_planar64(0, &[&jpp], Default::default()).unwrap()
            == jpeg2k::decode_planar64(&stream, Default::default()).unwrap()
    );
}

#[test]
fn repeated_ppm_records_across_multiple_tiles_and_parts() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 1;
    opts.tile_width = 16;
    opts.tile_height = 8;
    let mut stream = vec![];
    encode(&[32768; 256], 32, 8, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let mut jpt = vec![];
    let mut jpp = vec![];
    let mut right_jpt = vec![];
    let mut right_jpp = vec![];
    for tile in [1, 0] {
        let mut parts = vec![];
        for part in 0..2 {
            parts.extend([255, 144, 0, 10, 0, tile, 0, 0, 0, 14, part, 2, 255, 147]);
        }
        message(&mut jpt, &[0x50 | tile, 4], 0, &parts);
        message(&mut jpp, &[0x50 | tile, 2], 0, &[255, 147, 255, 147]);
        if tile == 1 {
            right_jpt.clone_from(&jpt);
            right_jpp.clone_from(&jpp);
        }
    }
    for bin in 0..4 {
        message(&mut jpp, &[0x50 | bin, 0], 0, &[]);
        if bin % 2 == 1 {
            message(&mut right_jpp, &[0x50 | bin, 0], 0, &[]);
        }
    }
    right_jpt.extend([0, 2, 0]);
    right_jpp.extend([0, 2, 0]);
    jpt.extend([0, 1, 0]);
    jpp.extend([0, 1, 0]);
    // Four identical one-byte headers across two marker segments.
    // Neither a missing nor an extra PPM record can be ignored.
    let main = |records: u8| {
        let mut header = stream[..sot].to_vec();
        header.extend([255, 96, 0, 8, 0, 0, 0, 0, 1, 0]);
        header.extend([255, 96, 0, 3 + 5 * (records - 1), 1]);
        header.extend([0, 0, 0, 1, 0].repeat(usize::from(records - 1)));
        let mut response = vec![];
        message(&mut response, &[0x50, 6], 0, &header);
        response.extend([0, 2, 0]);
        response
    };
    let order = [1, 0, 1, 0];
    let indexed_jpt = |n| jpeg2k::reassemble_jpt_with_order(0, &[&main(n), &jpt], &order);
    let indexed_jpp = |n| {
        jpeg2k::decode_jpp_planar64_with_order(0, &[&main(n), &jpp], Default::default(), &order)
    };
    let restored = indexed_jpt(4).unwrap();
    let ids: Vec<_> = restored
        .windows(12)
        .filter(|w| w.starts_with(&[255, 144]))
        .map(|w| (w[5], w[10]))
        .collect();
    assert_eq!(ids, [(1, 0), (0, 0), (1, 1), (0, 1)]);
    assert_eq!(decode(&restored, 32, 8).unwrap().0, [32768; 256]);
    assert_eq!(indexed_jpp(4).unwrap().components[0].samples, [32768; 256]);
    for n in [3, 5] {
        assert!(indexed_jpt(n).is_err());
        assert!(indexed_jpp(n).is_err());
        assert!(reassemble_jpt(0, &[&main(n), &jpt]).is_err());
        assert!(jpeg2k::decode_jpp_planar64(0, &[&main(n), &jpp], Default::default()).is_err());
    }
    for (stream, response) in [
        (jpeg2k::JpipStream::Jpt, &right_jpt),
        (jpeg2k::JpipStream::Jpp, &right_jpp),
    ] {
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.reduce = 1;
        let partial =
            |x| stream.decode_with_order(0, &[&main(4), response], opts, Some((x, 0..4)), &order);
        assert_eq!(partial(8..16).unwrap().components[0].samples, [32768; 32]);
        assert!(partial(7..16).is_err());
    }
    let assembled = reassemble_jpt(0, &[&main(4), &jpt]).unwrap();
    assert_eq!(decode(&assembled, 32, 8).unwrap().0, [32768; 256]);
    let image = jpeg2k::decode_jpp_planar64(0, &[&main(4), &jpp], Default::default()).unwrap();
    assert_eq!(image.components[0].samples, [32768; 256]);
    let opts = Default::default();
    let right =
        jpeg2k::decode_jpt_window64(0, &[&main(4), &right_jpt], opts, 16..32, 0..8).unwrap();
    assert_eq!(right.components[0].samples, [32768; 128]);
    assert!(
        right
            == jpeg2k::decode_jpp_window64(0, &[&main(4), &right_jpp], opts, 16..32, 0..8).unwrap()
    );
}

#[test]
fn ppm_uses_original_tile_order_for_both_media_types() {
    // Encode two distinct tiles, then put the empty one first in the
    // codestream. Transmit the populated tile first in both JPIP streams.
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.packet_headers = jpeg2k::PacketHeaders::Main;
    opts.tile_width = 8;
    opts.tile_height = 1;
    let pixels: Vec<_> = (0..8).map(|i| i * 43).chain([32768; 8]).collect();
    let mut stream = vec![];
    encode(&pixels, 16, 1, &opts, &mut stream).unwrap();
    let ppm = stream.windows(2).position(|v| v == [255, 96]).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let length = |i| u32::from_be_bytes(stream[i..i + 4].try_into().unwrap()) as usize;
    let split = ppm + 9 + length(ppm + 5);
    let second = sot + length(sot + 6);
    let tiles = [&stream[sot..second], &stream[second..stream.len() - 2]];
    assert_eq!(tiles[1].len(), 14);
    let mut header = stream[..ppm + 5].to_vec();
    header.extend(&stream[split..sot]);
    header.extend(&stream[ppm + 5..split]);
    let make = |header: &[u8], jpp: bool| {
        let mut response = vec![];
        message(&mut response, &[0x50, 6], 0, header);
        for (i, tile) in tiles.iter().enumerate() {
            let id = 0x50 | i as u8;
            if jpp {
                message(&mut response, &[id, 2], 0, &[]);
                message(&mut response, &[id, 0], 0, &tile[14..]);
            } else {
                message(&mut response, &[id, 4], 0, tile);
            }
        }
        response.extend([0, 1, 0]);
        response
    };
    let jpt = |h: &[u8]| reassemble_jpt(0, &[&make(h, false)]);
    let jpp = |h: &[u8]| jpeg2k::decode_jpp_planar64(0, &[&make(h, true)], Default::default());
    assert!(jpt(&header).is_err());
    assert!(jpp(&header).is_err());
    let indexed_jpt =
        |h: &[u8], order: &[u16]| jpeg2k::reassemble_jpt_with_order(0, &[&make(h, false)], order);
    let indexed_jpp = |h: &[u8], order: &[u16]| {
        jpeg2k::decode_jpp_planar64_with_order(0, &[&make(h, true)], Default::default(), order)
    };
    let target = [header.as_slice(), tiles[1], tiles[0], &[255, 217]].concat();
    let tpix = jpeg2k::encode_tpix(&target, Default::default()).unwrap();
    let order = jpeg2k::tpix_tile_order(&tpix).unwrap();
    assert_eq!(order, [1, 0]);
    for kind in [jpeg2k::JpipStream::Jpt, jpeg2k::JpipStream::Jpp] {
        let response = make(&header, kind == jpeg2k::JpipStream::Jpp);
        let crop = kind
            .decode_components_with_order(
                0,
                &[&response],
                Default::default(),
                &[0],
                Some((6..11, 0..1)),
                &order,
            )
            .unwrap();
        assert_eq!(
            crop,
            jpeg2k::decode_window_components64(&target, Default::default(), &[0], 6..11, 0..1)
                .unwrap()
        );
    }
    let restored = indexed_jpt(&header, &order).unwrap();
    assert_eq!(decode(&restored, 16, 1).unwrap().0, pixels);
    assert_eq!(
        indexed_jpp(&header, &order).unwrap().components[0].samples,
        pixels.iter().copied().map(u64::from).collect::<Vec<_>>()
    );
    for order in [&[][..], &[1], &[1, 2], &[1, 1], &[1, 0, 0]] {
        assert!(indexed_jpt(&header, order).is_err());
        assert!(indexed_jpp(&header, order).is_err());
    }
    header.extend([255, 85, 0, 10, 0, 16, 1, 0, 14, 0]);
    header.extend((tiles[0].len() as u16).to_be_bytes());
    assert!(indexed_jpt(&header, &[0, 1]).is_err());
    assert!(indexed_jpp(&header, &[0, 1]).is_err());
    let assembled = jpt(&header).unwrap();
    assert_eq!(&assembled[header.len()..header.len() + 14], tiles[1]);
    assert_eq!(decode(&assembled, 16, 1).unwrap().0, pixels);
    for (i, tile) in tiles.iter().enumerate() {
        let mut response = vec![];
        message(&mut response, &[0x50, 6], 0, &header);
        message(&mut response, &[0x50 | i as u8, 4], 0, tile);
        response.extend([0, 2, 0]);
        let left = i as u32 * 8;
        let image =
            jpeg2k::decode_jpt_window64(0, &[&response], Default::default(), left..left + 8, 0..1)
                .unwrap();
        assert_eq!(
            image.components[0].samples,
            pixels[i * 8..i * 8 + 8]
                .iter()
                .copied()
                .map(u64::from)
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(
        jpp(&header).unwrap().components[0].samples,
        pixels.into_iter().map(u64::from).collect::<Vec<_>>()
    );
    let n = header.len();
    header[n - 1] ^= 1;
    assert!(jpt(&header).is_err());
    header[n - 3] = 2;
    assert!(jpt(&header).is_err());
    assert!(jpp(&header).is_err());
}

#[test]
fn jpp_packed_headers_across_tile_parts() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 1;
    let mut stream = vec![];
    encode(&[32768; 128], 16, 8, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let parse = |main: &[u8], local: &[u8]| {
        let mut response = vec![];
        let mut header = stream[..sot].to_vec();
        header.extend(main);
        message(&mut response, &[0x50, 6], 0, &header);
        message(&mut response, &[0x50, 2], 0, local);
        message(&mut response, &[0x50, 0], 0, &[]);
        message(&mut response, &[0x31], 0, &[]);
        response.extend([0, 1, 0]);
        jpeg2k::decode_jpp_planar64(0, &[&response], Default::default())
    };
    // Two empty packets, one per resolution, with no body bytes.
    let ppt = [255, 97, 0, 4, 0, 0, 255, 147];
    let ppm = [255, 96, 0, 13, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];
    let mut jpt = vec![];
    let mut main = stream[..sot].to_vec();
    main.extend(ppm);
    message(&mut jpt, &[0x50, 6], 0, &main);
    message(
        &mut jpt,
        &[0x40, 4],
        0,
        &[255, 144, 0, 10, 0, 0, 0, 0, 0, 14, 0, 2, 255, 147],
    );
    jpt.extend([0, 4, 0]);
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.reduce = 1;
    let preview = jpeg2k::decode_jpt_planar64(0, &[&jpt], decode).unwrap();
    assert_eq!(preview.components[0].samples, [32768; 32]);
    assert!(reassemble_jpt(0, &[&jpt]).is_err());
    let a = parse(&[], &ppt.repeat(2)).unwrap();
    let b = parse(&ppm, &[]).unwrap();
    assert_eq!(a.components[0].samples, vec![32768; 128]);
    assert!(a == b);
    assert!(parse(&ppm, &ppt).is_err());
    assert!(parse(&[], &ppt).is_err());
    assert!(parse(&[], &ppt.repeat(3)).is_err());
    assert!(parse(&[], &ppt[..6].repeat(2)).is_err());
    let mut truncated = ppm;
    truncated[13] = 2;
    assert!(parse(&truncated, &[]).is_err());
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_ppt_rgb_precincts() {
    let root = std::path::PathBuf::from(std::env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let file = std::fs::read(root.join("codestreams_profile1/p1_06.j2k")).unwrap();
    let expected = jpeg2k::decode_planar64(&file, Default::default()).unwrap();
    let mut response = vec![];
    let mut pos = file.windows(2).position(|s| s == [255, 144]).unwrap();
    message(&mut response, &[0x50, 6], 0, &file[..pos]);
    let mut reduced = response.clone();
    let mut sparse = response.clone();
    let mut selected = response.clone();
    // Sixteen 3x3 tiles, equally sampled components, one layer, PCRL.
    // Each nonempty resolution fits in one precinct. SOP marks each body.
    for _ in 0..16 {
        let len = u32::from_be_bytes(file[pos + 6..pos + 10].try_into().unwrap()) as usize;
        let part = &file[pos..pos + len];
        let tile = part[5];
        let start = response.len();
        let sod = part.windows(2).position(|s| s == [255, 147]).unwrap();
        for out in [&mut response, &mut reduced, &mut selected] {
            message(out, &[0x50 | tile, 2], 0, &part[12..sod]);
        }
        let mut starts: Vec<_> = part
            .windows(4)
            .enumerate()
            .filter_map(|(i, w)| (w == [255, 145, 0, 4]).then_some(i))
            .collect();
        assert_eq!(starts.len() % 3, 0);
        let per_component = starts.len() / 3;
        starts.push(len);
        for (index, range) in starts.windows(2).enumerate() {
            let component = index / per_component;
            let resolution = index % per_component;
            let id = usize::from(tile) + 16 * (component + 3 * resolution);
            let prefix = [0xd0 | (id >> 7) as u8, (id & 127) as u8, 0];
            let packet = &part[range[0]..range[1]];
            message(&mut response, &prefix, 0, packet);
            if component != 1 {
                message(&mut selected, &prefix, 0, packet);
            }
            if resolution + 1 < per_component {
                message(&mut reduced, &prefix, 0, packet);
            }
        }
        if [5, 6, 9, 10].contains(&tile) {
            sparse.extend_from_slice(&response[start..]);
        }
        pos += len;
    }
    selected.extend([0, 1, 0]);
    let opts = jpeg2k::DecodeOptions::default();
    assert_eq!(
        jpeg2k::decode_jpp_components64(0, &[&selected], opts, &[2, 0]).unwrap(),
        jpeg2k::decode_components64(&file, opts, &[2, 0]).unwrap()
    );
    assert!(jpeg2k::decode_jpp_components64(0, &[&selected], opts, &[1]).is_err());
    sparse.extend([0, 1, 0]);
    let crop = jpeg2k::decode_jpp_window64(0, &[&sparse], Default::default(), 4..8, 5..9).unwrap();
    for (plane, full) in crop.components.iter().zip(&expected.components) {
        let samples: Vec<_> = full
            .samples
            .chunks_exact(12)
            .skip(5)
            .take(4)
            .flat_map(|row| row[4..8].iter().copied())
            .collect();
        assert_eq!(plane.samples, samples);
    }
    assert!(jpeg2k::decode_jpp_window64(0, &[&sparse], Default::default(), 2..8, 5..9).is_err());
    response.extend([0, 1, 0]);
    let image = jpeg2k::decode_jpp_planar64(0, &[&response], Default::default()).unwrap();
    assert!(image == expected);
    reduced.extend([0, 1, 0]);
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.reduce = 1;
    let preview = jpeg2k::decode_jpp_planar64(0, &[&reduced], opts).unwrap();
    assert_eq!((preview.width, preview.height), (6, 6));
    assert!(preview == jpeg2k::decode_planar64(&file, opts).unwrap());
}

#[test]
fn reduced_quality_prefixes_match_complete_codestreams() {
    use jpeg2k::PacketHeaders::{Inline, Main, TilePart};
    let pixels: Vec<_> = (0..32 * 24).map(|i| ((i * 7919) % 65536) as u16).collect();
    for placement in [Inline, Main, TilePart] {
        let mut opts = Jpeg2kOptions::default();
        opts.num_decomp_levels = 2;
        opts.preview_layers = vec![8, 4];
        opts.packet_headers = placement;
        opts.sop = true;
        opts.eph = true;
        let mut stream = vec![];
        encode(&pixels, 32, 24, &opts, &mut stream).unwrap();
        let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
        let sod = stream.windows(2).position(|v| v == [255, 147]).unwrap();
        let mut starts: Vec<_> = stream
            .windows(4)
            .enumerate()
            .filter_map(|(i, w)| (w == [255, 145, 0, 4]).then_some(i))
            .collect();
        assert_eq!(starts.len(), 9);
        starts.push(stream.len() - 2);
        let packet = |i: usize| &stream[starts[i]..starts[i + 1]];
        let mut response = vec![];
        message(&mut response, &[0x50, 6], 0, &stream[..sot]);
        let mut tile_response = response.clone();
        message(
            &mut tile_response,
            &[0x50, 4],
            0,
            &stream[sot..stream.len() - 2],
        );
        tile_response.extend([0, 2, 0]);
        message(&mut response, &[0x50, 2], 0, &stream[sot + 12..sod]);
        // LRCP, one precinct per resolution. Omit r=2 and layer 2.
        for r in [1, 0] {
            message(
                &mut response,
                &[0x40 | r as u8, 0],
                packet(r).len(),
                packet(r + 3),
            );
            message(&mut response, &[0x40 | r as u8, 0], 0, packet(r));
        }
        response.extend([0, 1, 0]);
        let mut decode = jpeg2k::DecodeOptions::default();
        decode.reduce = 1;
        let parse = |opts| jpeg2k::decode_jpp_planar64(0, &[&response], opts);
        assert!(parse(decode).is_err());
        for layers in [1, 2] {
            decode.max_layers = std::num::NonZeroU16::new(layers);
            let expected = jpeg2k::decode_planar64(&stream, decode).unwrap();
            let stop = starts[usize::from(layers) * 3 - 1];
            let prefix = |end| {
                let mut partial = vec![];
                message(&mut partial, &[0x50, 6], 0, &stream[..sot]);
                message(&mut partial, &[0x40, 4], 0, &stream[sot..end]);
                partial.extend([0, 4, 0]);
                jpeg2k::decode_jpt_planar64(0, &[&partial], decode)
            };
            assert!(prefix(stop).unwrap() == expected);
            assert!(prefix(stop + 2).unwrap() == expected);
            assert!(prefix(stop - 1).is_err());
            let region =
                jpeg2k::decode_jpt_window64(0, &[&tile_response], decode, 1..8, 2..7).unwrap();
            let crop: Vec<_> = expected.components[0]
                .samples
                .chunks_exact(16)
                .skip(2)
                .take(5)
                .flat_map(|row| row[1..8].iter().copied())
                .collect();
            assert_eq!(
                region.components[0].samples, crop,
                "{placement:?}, {layers}"
            );
            assert!(
                parse(decode).unwrap() == expected,
                "{placement:?}, {layers}"
            );
        }
        decode.reduce = 0;
        assert!(parse(decode).is_err());
        decode.reduce = 3;
        assert!(parse(decode).is_err());
        decode.reduce = 1;
        decode.max_layers = std::num::NonZeroU16::new(3);
        assert!(parse(decode).is_err());
        decode.max_layers = std::num::NonZeroU16::new(2);
        // Truncate a requested packet without changing JPIP framing.
        let mut short = vec![];
        message(&mut short, &[0x50, 6], 0, &stream[..sot]);
        message(&mut short, &[0x50, 2], 0, &stream[sot + 12..sod]);
        for r in [0, 1] {
            let mut bytes = [packet(r), packet(r + 3)].concat();
            if r == 1 {
                bytes.pop();
            }
            message(&mut short, &[0x40 | r as u8, 0], 0, &bytes);
        }
        short.extend([0, 1, 0]);
        assert!(jpeg2k::decode_jpp_planar64(0, &[&short], decode).is_err());
    }
}

#[test]
fn spatial_window_requires_neighboring_wavelet_coefficients() {
    use jpeg2k::PacketHeaders::{Inline, Main, TilePart};
    let pixels: Vec<_> = (0..4096)
        .map(|i| ((i * 1223 + i * i) % 65536) as u16)
        .collect();
    for packing in [Inline, Main, TilePart] {
        for quantization in [
            jpeg2k::Quantization::Reversible,
            jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
                exponent: 16,
                mantissa: 0,
            }),
        ] {
            let mut opts = Jpeg2kOptions::default();
            opts.num_decomp_levels = 1;
            opts.precinct_exponents = vec![(4, 4); 2];
            opts.sop = true;
            opts.quantization = quantization;
            opts.packet_headers = packing;
            let mut stream = vec![];
            encode(&pixels, 64, 64, &opts, &mut stream).unwrap();
            let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
            let sod = stream.windows(2).position(|v| v == [255, 147]).unwrap();
            let mut starts: Vec<_> = stream
                .windows(4)
                .enumerate()
                .filter_map(|(i, w)| (w == [255, 145, 0, 4]).then_some(i))
                .collect();
            assert_eq!(starts.len(), 20);
            starts.push(stream.len() - 2);
            let parse = |ids: &[usize], x, y| {
                let mut response = vec![];
                message(&mut response, &[0x50, 6], 0, &stream[..sot]);
                message(&mut response, &[0x50, 2], 0, &stream[sot + 12..sod]);
                for &i in ids {
                    message(
                        &mut response,
                        &[0xd0, i as u8, 0],
                        0,
                        &stream[starts[i]..starts[i + 1]],
                    );
                }
                response.extend([0, 1, 0]);
                jpeg2k::decode_jpp_window64(0, &[&response], Default::default(), x, y)
            };
            // One low-resolution precinct and the four detail precincts
            // meeting at (16,16). The requested pixel is in precinct 4.
            let ids = [0, 4, 5, 8, 9];
            let expected = jpeg2k::decode_planar64(&stream, Default::default()).unwrap();
            let image = parse(&ids, 15..16, 15..16).unwrap();
            let tile_window = |end| {
                let mut response = vec![];
                message(&mut response, &[0x50, 6], 0, &stream[..sot]);
                message(&mut response, &[0x40, 4], 0, &stream[sot..end]);
                response.extend([0, 4, 0]);
                jpeg2k::decode_jpt_window64(0, &[&response], Default::default(), 15..16, 15..16)
            };
            assert!(tile_window(starts[10]).unwrap() == image);
            assert!(tile_window(starts[10] - 1).is_err());
            assert_eq!(
                image.components[0].samples,
                [expected.components[0].samples[15 * 64 + 15]]
            );
            assert!(parse(&ids[..4], 15..16, 15..16).is_err());
            let image = parse(&ids, 12..21, 9..24).unwrap();
            let crop: Vec<_> = expected.components[0]
                .samples
                .chunks_exact(64)
                .skip(9)
                .take(15)
                .flat_map(|row| row[12..21].iter().copied())
                .collect();
            assert_eq!(image.components[0].samples, crop);
            assert!(parse(&ids, 0..0, 0..1).is_err());
            assert!(parse(&ids, 0..u32::MAX, 0..1).is_err());
        }
    }
}

#[test]
fn jpt_prefix_uses_wire_order_for_each_progression() {
    use jpeg2k::ProgressionOrder::*;
    let pixels: Vec<_> = (0..32 * 32).map(|i| (i * 59117) as u16).collect();
    for progression in [Lrcp, Rlcp, Rpcl, Pcrl, Cprl] {
        let mut opts = Jpeg2kOptions::default();
        opts.num_decomp_levels = 2;
        opts.preview_layers = vec![8, 4];
        opts.precinct_exponents = vec![(3, 3); 3];
        opts.progression = progression;
        opts.sop = true;
        let mut stream = vec![];
        encode(&pixels, 32, 32, &opts, &mut stream).unwrap();
        let sot = stream.windows(2).position(|w| w == [255, 144]).unwrap();
        let mut decode = jpeg2k::DecodeOptions::default();
        decode.reduce = 1;
        decode.max_layers = std::num::NonZeroU16::new(2);
        let expected = jpeg2k::decode_window64(&stream, decode, 1..6, 2..7).unwrap();
        let prefix = |end| {
            let mut response = vec![];
            message(&mut response, &[0x50, 6], 0, &stream[..sot]);
            message(&mut response, &[0x40, 4], 0, &stream[sot..end]);
            response.extend([0, 4, 0]);
            jpeg2k::decode_jpt_window64(0, &[&response], decode, 1..6, 2..7)
        };
        let end = stream
            .windows(4)
            .enumerate()
            .filter_map(|(i, marker)| (marker == [255, 145, 0, 4]).then_some(i))
            .find(|&i| prefix(i).is_ok())
            .unwrap();
        assert!(prefix(end).unwrap() == expected, "{progression:?}");
        assert!(prefix(end - 1).is_err(), "{progression:?}");
        // A standalone codestream with the same prefix is still incomplete.
        let mut short = stream[..end].to_vec();
        short[sot + 6..sot + 10].copy_from_slice(&((end - sot) as u32).to_be_bytes());
        short.extend([255, 217]);
        assert!(jpeg2k::decode_window64(&short, decode, 1..6, 2..7).is_err());
    }
}

#[test]
fn reduced_window_uses_absolute_grid_phase() {
    let pixels: Vec<_> = (0..39 * 31).map(|i| ((i * 2331) % 65536) as u16).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.image_origin = (5, 7);
    opts.tile_origin = (2, 4);
    opts.num_decomp_levels = 3;
    opts.sop = true;
    let mut stream = vec![];
    encode(&pixels, 39, 31, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let starts: Vec<_> = stream
        .windows(4)
        .enumerate()
        .filter_map(|(i, w)| (w == [255, 145, 0, 4]).then_some(i))
        .collect();
    assert_eq!(starts.len(), 4);
    let mut response = vec![];
    message(&mut response, &[0x50, 6], 0, &stream[..sot]);
    let mut tile_response = response.clone();
    message(
        &mut tile_response,
        &[0x50, 4],
        0,
        &stream[sot..stream.len() - 2],
    );
    tile_response.extend([0, 2, 0]);
    message(
        &mut response,
        &[0x50, 2],
        0,
        &stream[sot + 12..starts[0] - 2],
    );
    for i in 0..3 {
        message(
            &mut response,
            &[0x50 | i as u8, 0],
            0,
            &stream[starts[i]..starts[i + 1]],
        );
    }
    response.extend([0, 1, 0]);
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.reduce = 1;
    let full = jpeg2k::decode_planar64(&stream, decode).unwrap();
    assert_eq!(full.origin, (3, 4));
    for (x, y) in [(0..1, 0..1), (2..15, 3..10), (18..19, 14..15)] {
        let image =
            jpeg2k::decode_jpp_window64(0, &[&response], decode, x.clone(), y.clone()).unwrap();
        assert!(
            image
                == jpeg2k::decode_jpt_window64(0, &[&tile_response], decode, x.clone(), y.clone())
                    .unwrap()
        );
        assert!(image == jpeg2k::decode_window64(&stream, decode, x.clone(), y.clone()).unwrap());
        assert_eq!(image.origin, (3 + x.start, 4 + y.start));
        let expected: Vec<_> = full.components[0]
            .samples
            .chunks_exact(19)
            .skip(y.start as usize)
            .take((y.end - y.start) as usize)
            .flat_map(|row| row[x.start as usize..x.end as usize].iter().copied())
            .collect();
        assert_eq!(image.components[0].samples, expected);
    }
}

#[test]
fn window_preserves_subsampled_component_phase() {
    let image = jpeg2k::PlanarImage {
        width: 16,
        height: 12,
        origin: (3, 5),
        components: [(16, 12, (1, 1)), (8, 6, (2, 2))]
            .map(|(width, height, sampling)| jpeg2k::ComponentPlane {
                width,
                height,
                sampling,
                precision: 12,
                signed: false,
                samples: (0..width * height).map(|i| i as u16 * 17).collect(),
            })
            .to_vec(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.sop = true;
    let mut stream = vec![];
    jpeg2k::encode_planar(&image, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let starts: Vec<_> = stream
        .windows(4)
        .enumerate()
        .filter_map(|(i, w)| (w == [255, 145, 0, 4]).then_some(i))
        .collect();
    assert_eq!(starts.len(), 2);
    let mut response = vec![];
    message(&mut response, &[0x50, 6], 0, &stream[..sot]);
    message(
        &mut response,
        &[0x50, 2],
        0,
        &stream[sot + 12..starts[0] - 2],
    );
    message(&mut response, &[0x50, 0], 0, &stream[starts[0]..starts[1]]);
    response.extend([0, 1, 0]);
    let crop =
        jpeg2k::decode_jpp_window64(0, &[&response], Default::default(), 0..1, 0..1).unwrap();
    assert_eq!(crop.components[0].samples, [0]);
    assert!(crop.components[1].samples.is_empty());
    assert!(jpeg2k::decode_jpp_window64(0, &[&response], Default::default(), 2..6, 2..6).is_err());
    let mut second = vec![];
    message(
        &mut second,
        &[0x51, 0],
        0,
        &stream[starts[1]..stream.len() - 2],
    );
    second.extend([0, 1, 0]);
    let crop =
        jpeg2k::decode_jpp_window64(0, &[&response, &second], Default::default(), 2..6, 2..6)
            .unwrap();
    assert_eq!(crop.origin, (5, 7));
    assert_eq!(
        crop.components[1].samples,
        [9 * 17, 10 * 17, 17 * 17, 18 * 17]
    );
}

#[test]
fn jpt_preview_resumes_inside_an_overlapping_tile_header() {
    let mut encoder = Jpeg2kOptions::default();
    encoder.tile_parts = jpeg2k::TileParts::Layer;
    encoder.preview_layers = vec![4];
    encoder.num_decomp_levels = 1;
    encoder.packet_headers = jpeg2k::PacketHeaders::TilePart;
    let pixels: Vec<_> = (0..256u16).map(|i| i * 251).collect();
    let mut stream = Vec::new();
    encode(&pixels, 16, 16, &encoder, &mut stream).unwrap();
    let parts = jpeg2k::tile_part_index(&stream, Default::default()).unwrap();
    let start = parts[0].range.start;
    let end = parts[1].range.start + 15;
    assert!(end < parts[1].header_end);
    let mut first = Vec::new();
    message(&mut first, &[0x50, 6], 0, &stream[..start]);
    message(&mut first, &[0x40, 4], 0, &stream[start..end]);
    first.extend([0, 4, 0]);
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.max_layers = std::num::NonZeroU16::new(1);
    assert_eq!(
        jpeg2k::decode_jpt_planar64(0, &[&first], opts).unwrap(),
        jpeg2k::decode_planar64(&stream, opts).unwrap()
    );
    assert!(reassemble_jpt(0, &[&first]).is_err());
    let mut last = Vec::new();
    message(
        &mut last,
        &[0x50, 4],
        end - start - 3,
        &stream[end - 3..stream.len() - 2],
    );
    last.extend([0, 1, 0]);
    assert_eq!(reassemble_jpt(0, &[&last, &first]).unwrap(), stream);
    assert_eq!(
        jpeg2k::decode_jpt_planar64(0, &[&first, &last], Default::default()).unwrap(),
        jpeg2k::decode_planar64(&stream, Default::default()).unwrap()
    );
}
