#![cfg(feature = "encode")]
use jpeg2k::{
    decode_with_options, encode, packet_index, tile_part_index, DecodeOptions, Jpeg2kOptions,
    Quantization,
};

#[test]
fn segmentation_failure_conceals_only_the_damaged_block() {
    let pixels: Vec<u16> = (0..128).map(|i| (i * 79 + 13) % 256).collect();
    for lossy in [false, true] {
        let mut options = Jpeg2kOptions::default();
        options.num_decomp_levels = 0;
        options.precision = 8;
        options.cb_width_exp = 3;
        options.cb_height_exp = 3;
        options.code_block_style.segmentation_symbols = true;
        if lossy {
            options.quantization = Quantization::from_step_size(0.01, 0).unwrap();
        }
        let mut bytes = Vec::new();
        encode(&pixels, 16, 8, &options, &mut bytes).unwrap();
        let strict = DecodeOptions::default();
        assert!(!strict.conceal_block_errors);
        let clean = decode_with_options(&bytes, 16, 8, strict).unwrap().0;
        let parts = tile_part_index(&bytes, strict).unwrap();
        let packets = packet_index(&bytes, strict).unwrap();
        assert_eq!(packets.len(), 1);
        let packet = &packets[0];

        // Corrupt the left block's arithmetic data without altering its framing.
        bytes[packet.header_end] ^= 0x80;
        let error = decode_with_options(&bytes, 16, 8, strict).unwrap_err();
        assert!(error.to_string().contains("segmentation symbol"), "{error}");
        let mut packets_only = strict;
        packets_only.conceal_packet_errors = true;
        assert!(decode_with_options(&bytes, 16, 8, packets_only).is_err());
        let mut preview = strict;
        preview.conceal_block_errors = true;
        let recovered = decode_with_options(&bytes, 16, 8, preview).unwrap().0;
        for (actual, expected) in recovered.chunks_exact(16).zip(clean.chunks_exact(16)) {
            // No decomposition: zero coefficients become unsigned midgray.
            assert_eq!(&actual[..8], &[128; 8]);
            assert_eq!(&actual[8..], &expected[8..]);
        }

        // Shorten Psot to preserve valid tile framing but truncate the right block.
        bytes.remove(packet.range.end - 1);
        let part = &parts[0].range;
        let psot = part.start + 6;
        bytes[psot..psot + 4].copy_from_slice(&((part.len() - 1) as u32).to_be_bytes());
        let error = decode_with_options(&bytes, 16, 8, preview).unwrap_err();
        assert!(
            error.to_string().contains("code-block body truncated"),
            "{error}"
        );
    }
}

#[test]
fn report_counts_damaged_blocks_across_tiles() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.tile_width = 8;
    opts.tile_height = 8;
    opts.num_decomp_levels = 0;
    opts.code_block_style.segmentation_symbols = true;
    let pixels: Vec<u16> = (0..256)
        .map(|i| ((i / 32 * 8 + i % 8) * 79 + 13) % 256)
        .collect();
    let mut stream = Vec::new();
    encode(&pixels, 32, 8, &opts, &mut stream).unwrap();
    let mut decode = DecodeOptions::default();
    decode.conceal_block_errors = true;
    decode.threads = std::num::NonZeroUsize::new(3);
    let packets = packet_index(&stream, decode).unwrap();
    assert_eq!(packets.len(), 4);
    for count in 0..=4 {
        let (image, report) = jpeg2k::decode_planar64_with_report(&stream, decode).unwrap();
        assert_eq!(report.concealed_blocks, count);
        for (i, &value) in image.components[0].samples.iter().enumerate() {
            assert_eq!(
                value,
                if i % 32 < 8 * count {
                    128
                } else {
                    pixels[i].into()
                }
            );
        }
        if let Some(packet) = packets.get(count) {
            stream[packet.header_end] ^= 0x80;
        }
    }
}
