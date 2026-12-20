#![cfg(feature = "encode")]
use jpeg2k::{
    decode_jpp_planar64, decode_jpp_window64, decode_jpt_planar64, decode_jpt_window64,
    decode_partial_planar64, decode_partial_window64, decode_planar64, decode_window64, encode,
    packet_index, DecodeOptions, Jpeg2kOptions,
};

fn bin(response: &mut Vec<u8>, id: u8, class: u8, data: &[u8]) {
    response.extend([id, class, 0]);
    assert!(data.len() < 16384);
    if data.len() >= 128 {
        response.push(128 | (data.len() >> 7) as u8);
    }
    response.push((data.len() & 127) as u8);
    response.extend(data);
}

#[test]
fn omitted_detail_packets_match_explicit_empty_packets_on_larger_grids() {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 3;
    let pixels: Vec<_> = (0..65 * 49u32).map(|i| (i * 7919 + i * i) as u16).collect();
    let mut full = Vec::new();
    encode(&pixels, 65, 49, &options, &mut full).unwrap();
    let packets = packet_index(&full, Default::default()).unwrap();
    assert_eq!(packets.len(), 4);
    let sot = full.windows(2).position(|w| w == [255, 144]).unwrap();
    let end = packets[1].range.end;
    let prefix = &full[..end];

    // One tile and one precinct per resolution. Replace the last two packets
    // with empty packets, then repair Psot for an independent ordinary decode.
    let mut empty = prefix.to_vec();
    empty.extend([0, 0]);
    let length = (empty.len() - sot) as u32;
    empty[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
    empty.extend([255, 217]);

    let mut jpp = Vec::new();
    bin(&mut jpp, 0x50, 6, &full[..sot]);
    let mut jpt = jpp.clone();
    bin(&mut jpt, 0x40, 4, &prefix[sot..]);
    jpt.extend([0, 4, 0]);
    bin(
        &mut jpp,
        0x50,
        2,
        &full[sot + 12..packets[0].range.start - 2],
    );
    for (r, packet) in packets[..2].iter().enumerate() {
        bin(&mut jpp, 0x50 | r as u8, 0, &full[packet.range.clone()]);
    }
    jpp.extend([0, 1, 0]);

    for reduce in 0..=2 {
        let mut opts = DecodeOptions::default();
        opts.reduce = reduce;
        let expected = decode_planar64(&empty, opts).unwrap();
        let crop = decode_window64(&empty, opts, 2..16, 1..11).unwrap();
        if reduce < 2 {
            assert!(decode_planar64(&full, opts).unwrap() != expected);
            assert!(decode_partial_planar64(prefix, opts).is_err());
            assert!(decode_jpt_planar64(0, &[&jpt], opts).is_err());
            assert!(decode_jpp_planar64(0, &[&jpp], opts).is_err());
        }
        // Enabling preview recovery must not satisfy missing JPIP dependencies.
        opts.conceal_packet_errors = true;
        if reduce < 2 {
            assert!(decode_jpt_planar64(0, &[&jpt], opts).is_err());
            assert!(decode_jpp_planar64(0, &[&jpp], opts).is_err());
        }
        opts.skip_read_resolutions = Some(2);
        assert!(decode_planar64(&full, opts).unwrap() == expected);
        assert!(decode_planar64(prefix, opts).is_err());
        assert!(decode_partial_planar64(&prefix[..end - 1], opts).is_err());
        assert!(decode_partial_planar64(prefix, opts).unwrap() == expected);
        assert!(decode_jpt_planar64(0, &[&jpt], opts).unwrap() == expected);
        assert!(decode_jpp_planar64(0, &[&jpp], opts).unwrap() == expected);
        assert!(decode_partial_window64(prefix, opts, 2..16, 1..11).unwrap() == crop);
        assert!(decode_jpt_window64(0, &[&jpt], opts, 2..16, 1..11).unwrap() == crop);
        assert!(decode_jpp_window64(0, &[&jpp], opts, 2..16, 1..11).unwrap() == crop);
    }
}
