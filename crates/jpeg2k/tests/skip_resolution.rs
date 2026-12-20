#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, decode_tile64, decode_window64, encode, DecodeOptions, Jpeg2kOptions,
    PacketHeaders, PlanarImage,
};

#[test]
fn skipped_detail_is_zero_before_inverse_lifting() {
    let mut encoder = Jpeg2kOptions::default();
    encoder.num_decomp_levels = 1;
    encoder.precision = 8;
    let mut stream = Vec::new();
    encode(&[20, 10, 40, 70, 60], 5, 1, &encoder, &mut stream).unwrap();
    // Forward 5/3 produces details [-20, 20] and low-pass [10, 40, 70].
    // Zero details leave the even samples unchanged and interpolate the odds.
    let mut opts = DecodeOptions::default();
    opts.skip_read_resolutions = Some(1);
    let full = decode_planar64(&stream, opts).unwrap();
    assert_eq!(full.components[0].samples, [10, 25, 40, 55, 70]);
    opts.reduce = 1;
    let low = decode_planar64(&stream, opts).unwrap();
    assert_eq!(low.components[0].samples, [10, 40, 70]);
}

fn tiled(headers: PacketHeaders) -> Vec<u8> {
    let mut encoder = Jpeg2kOptions::default();
    encoder.num_decomp_levels = 3;
    encoder.precision = 12;
    encoder.packet_headers = headers;
    encoder.tile_width = 24;
    encoder.tile_height = 24;
    encoder.image_origin = (5, 7);
    encoder.tile_origin = (1, 3);
    encoder.preview_layers = vec![2];
    let samples = (0..53 * 35u32)
        .map(|i| ((i * 73 + i * i) % 4096) as u16)
        .collect::<Vec<_>>();
    let mut stream = Vec::new();
    encode(&samples, 53, 35, &encoder, &mut stream).unwrap();
    stream
}

#[test]
fn reject_unavailable_read_or_reconstruction_levels() {
    let stream = tiled(PacketHeaders::Inline);
    for (read, reduce) in [(0, 1), (1, 2), (4, 0), (33, 2), (255, 0)] {
        let mut opts = DecodeOptions::default();
        opts.skip_read_resolutions = Some(read);
        opts.reduce = reduce;
        assert!(decode_planar64(&stream, opts).is_err());
        assert!(decode_tile64(&stream, opts, 0).is_err());
        assert!(decode_window64(&stream, opts, 0..1, 0..1).is_err());
    }
}

fn check_crop(full: &PlanarImage<u64>, crop: &PlanarImage<u64>) {
    let x = crop.origin.0 - full.origin.0;
    let y = crop.origin.1 - full.origin.1;
    for row in 0..crop.height {
        let start = ((y + row) * full.width + x) as usize;
        let dst = (row * crop.width) as usize;
        let width = crop.width as usize;
        assert_eq!(
            &crop.components[0].samples[dst..dst + width],
            &full.components[0].samples[start..start + width]
        );
    }
}

#[test]
fn odd_grid_windows_tiles_and_packed_headers() {
    let inline = tiled(PacketHeaders::Inline);
    for headers in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        let stream = tiled(headers);
        for reduce in 0..=3 {
            let mut opts = DecodeOptions::default();
            opts.reduce = reduce;
            let original = decode_planar64(&stream, opts).unwrap();
            opts.skip_read_resolutions = Some(reduce);
            assert_eq!(decode_planar64(&stream, opts).unwrap(), original);
            for read in reduce + 1..=3 {
                opts.skip_read_resolutions = Some(read);
                let full = decode_planar64(&stream, opts).unwrap();
                assert_eq!(full, decode_planar64(&inline, opts).unwrap());
                assert_eq!(
                    (full.origin, full.width, full.height),
                    (original.origin, original.width, original.height)
                );
                assert_ne!(full.components[0].samples, original.components[0].samples);
                let window =
                    decode_window64(&stream, opts, 1..full.width - 1, 1..full.height - 1).unwrap();
                assert_eq!(window.origin, (full.origin.0 + 1, full.origin.1 + 1));
                check_crop(&full, &window);
                for i in 0..6 {
                    check_crop(&full, &decode_tile64(&stream, opts, i).unwrap());
                }
            }
        }
    }
}

#[cfg(feature = "legacy-decode")]
#[test]
fn legacy_read_skip_matches_zeroed_detail_coefficients() {
    let original = include_bytes!("fixtures/legacy/odd-13x7.j2c");
    let mut empty = original.to_vec();
    let offset = empty.windows(2).position(|m| m == [0xff, 0xd3]).unwrap() + 6;
    for (i, word) in empty[offset..].chunks_exact_mut(4).take(13 * 7).enumerate() {
        if i % 13 >= 4 || i / 13 >= 2 {
            word.fill(0);
        }
    }
    for reduce in 0..=2 {
        let mut opts = DecodeOptions::default();
        opts.reduce = reduce;
        let expected = decode_planar64(&empty, opts).unwrap();
        opts.skip_read_resolutions = Some(2);
        assert_eq!(decode_planar64(original, opts).unwrap(), expected);
    }
}

#[test]
fn index_decimation_preserves_labels() {
    let stream = tiled(PacketHeaders::Inline);
    let mut opts = DecodeOptions::default();
    opts.reduce = 1;
    let expected = jpeg2k::decode_indices(&stream, opts).unwrap();
    opts.skip_read_resolutions = Some(1);
    assert!(jpeg2k::decode_indices(&stream, opts).unwrap() == expected);
    opts.skip_read_resolutions = Some(2);
    assert!(jpeg2k::decode_indices(&stream, opts).is_err());
}
