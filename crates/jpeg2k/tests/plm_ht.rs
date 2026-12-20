#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar64, encode, packet_index, tile_part_index, DecodeOptions, Jpeg2kOptions,
    PacketHeaders, ProgressionOrder, TileParts,
};

#[test]
fn automatic_plm_parts_keep_ht_rpcl_resolution_boundaries() {
    // 80 low-resolution and 320 full-resolution precincts. Low contrast
    // keeps each encoded packet length within one base-128 digit.
    let pixels: Vec<u16> = (0..320 * 64).map(|i| 127 + (i % 3) as u16).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.progression = ProgressionOrder::Rpcl;
    opts.precinct_exponents = vec![(3, 3); 2];
    opts.tile_parts = TileParts::Auto;
    opts.plm = true;
    opts.sop = true;
    opts.eph = true;
    let mut strict = DecodeOptions::default();
    strict.high_throughput = true;
    strict.require_rpcl = true; // Also validates TLM against all generated parts.
    for mode in [
        PacketHeaders::Inline,
        PacketHeaders::TilePart,
        PacketHeaders::Main,
    ] {
        opts.packet_headers = mode;
        let mut data = Vec::new();
        encode(&pixels, 320, 64, &opts, &mut data).unwrap();
        let parts = tile_part_index(&data, strict).unwrap();
        let packets = packet_index(&data, strict).unwrap();
        assert_eq!(packets.len(), 400);
        let main = &data[..parts[0].range.start];
        let plm = main.windows(2).position(|m| m == [0xff, 0x57]).unwrap();
        let size = u16::from_be_bytes([main[plm + 2], main[plm + 3]]) as usize;
        let mut records = &main[plm + 5..plm + 2 + size];
        let mut counts = Vec::new();
        let mut start = 0;
        for part in parts {
            let n = usize::from(records[0]);
            counts.push(n);
            let group = &packets[start..start + n];
            assert_eq!(group[0].range.start, part.header_end);
            assert_eq!(group[n - 1].range.end, part.range.end);
            for (packet, &length) in group.iter().zip(&records[1..=n]) {
                assert!(length < 128);
                assert_eq!(packet.range.len(), usize::from(length));
            }
            start += n;
            records = &records[1 + n..];
        }
        assert!(records.is_empty());
        assert_eq!(start, packets.len());
        if mode == PacketHeaders::Inline {
            assert_eq!(counts, [80, 255, 65]);
            assert_eq!(packets[79].resolution, 0);
            assert_eq!(packets[80].resolution, 1);
        } else {
            assert_eq!(counts, [255, 145]);
        }
        let image = decode_planar64(&data, strict).unwrap();
        assert!(image.components[0]
            .samples
            .iter()
            .copied()
            .eq(pixels.iter().copied().map(u64::from)));
    }
}
