#![cfg(feature = "encode")]
use jpeg2k::{
    decode_partial_planar64, decode_planar64, encode, packet_index, tile_part_index, DecodeOptions,
    Jpeg2kOptions, TileParts,
};

fn stream(parts: TileParts, tiled: bool) -> Vec<u8> {
    let mut opts = Jpeg2kOptions::default();
    opts.tile_parts = parts;
    opts.preview_layers = vec![4];
    opts.num_decomp_levels = 2;
    if tiled {
        opts.tile_width = 32;
        opts.tile_height = 32;
    }
    let pixels: Vec<_> = (0..4096u32).map(|x| (x * x + 91 * x) as u16).collect();
    let mut out = vec![];
    encode(&pixels, 64, 64, &opts, &mut out).unwrap();
    out
}

#[test]
fn eoc_optional_only_on_explicit_path() {
    let full = stream(TileParts::Single, true);
    let expected = decode_planar64(&full, Default::default()).unwrap();
    for cut in 0..=2 {
        let prefix = &full[..full.len() - cut];
        assert_eq!(
            decode_partial_planar64(prefix, Default::default()).unwrap(),
            expected
        );
        if cut != 0 {
            assert!(decode_planar64(prefix, Default::default()).is_err());
        }
    }
    assert!(decode_partial_planar64(&full[..full.len() - 3], Default::default()).is_err());
}

#[test]
fn preview_needs_every_requested_packet() {
    for tiled in [false, true] {
        let full = stream(TileParts::Single, tiled);
        let mut opts = DecodeOptions::default();
        opts.max_layers = std::num::NonZeroU16::new(1);
        let expected = decode_planar64(&full, opts).unwrap();
        let end = packet_index(&full, Default::default())
            .unwrap()
            .iter()
            .filter(|p| p.layer == 0)
            .map(|p| p.range.end)
            .max()
            .unwrap();
        for prefix in [&full[..end], &full[..end + 1]] {
            assert_eq!(decode_partial_planar64(prefix, opts).unwrap(), expected);
            assert!(decode_partial_planar64(prefix, Default::default()).is_err());
            assert!(decode_planar64(prefix, opts).is_err());
        }
        assert!(decode_partial_planar64(&full[..end - 1], opts).is_err());
    }
}

#[test]
fn omit_later_parts_but_never_missing_tiles() {
    for tiled in [false, true] {
        let full = stream(TileParts::Layer, tiled);
        let parts = tile_part_index(&full, Default::default()).unwrap();
        let prefix = &full[..parts[0].range.end];
        let mut opts = DecodeOptions::default();
        opts.max_layers = std::num::NonZeroU16::new(1);
        let actual = decode_partial_planar64(prefix, opts);
        if tiled {
            assert!(actual.is_err());
        } else {
            let expected = decode_planar64(&full, opts).unwrap();
            assert_eq!(actual.unwrap(), expected);
            for end in parts[1].range.start..=parts[1].header_end {
                let cut = &full[..end];
                assert_eq!(decode_partial_planar64(cut, opts).unwrap(), expected);
                assert!(decode_partial_planar64(cut, Default::default()).is_err());
            }
            let mut malformed = full[..parts[1].range.start + 11].to_vec();
            *malformed.last_mut().unwrap() = 7;
            assert!(decode_partial_planar64(&malformed, opts).is_err());
        }
        assert!(decode_partial_planar64(prefix, Default::default()).is_err());
    }
}

#[test]
fn reduced_resolution_prefix_and_strict_complete_input() {
    let full = stream(TileParts::Single, false);
    let mut opts = DecodeOptions::default();
    opts.reduce = 1;
    let end = packet_index(&full, Default::default())
        .unwrap()
        .iter()
        .filter(|p| p.resolution < 2)
        .map(|p| p.range.end)
        .max()
        .unwrap();
    assert_eq!(
        decode_partial_planar64(&full[..end], opts).unwrap(),
        decode_planar64(&full, opts).unwrap()
    );
    assert!(decode_partial_planar64(&full[..end - 1], opts).is_err());
    let mut malformed = full[..end].to_vec();
    malformed.extend([255, 217]);
    assert!(decode_partial_planar64(&malformed, opts).is_err());
}
