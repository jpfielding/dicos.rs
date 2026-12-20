#![cfg(feature = "encode")]
//! Hand-built 4x2 image with two independent tiles and one reversible 5/3 level.
//! Uses neither the Rust encoder nor its packet writer to construct test input.
use jpeg2k::{decode_gray64, DecodeOptions};

fn image(bits: u8, signed: bool) -> Vec<u8> {
    let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0];
    // SIZ: 4x2 grid, 2x2 tiles and one full-resolution component.
    for v in [4u32, 2, 0, 0, 2, 2, 0, 0] {
        data.extend(v.to_be_bytes());
    }
    data.extend([0, 1, (bits - 1) | (u8::from(signed) << 7), 1, 1]);
    data.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 1, 4, 4, 0, 1]);
    // Seven guard bits. Mb = bits-1 for LL and seven for HL, LH, HH.
    data.extend([0xff, 0x5c, 0, 7, 0xe0, (bits - 7) << 3, 8, 8, 8]);
    for tile in 0..=1 {
        data.extend([0xff, 0x90, 0, 10, 0, tile, 0, 0, 0, 26, 0, 1, 0xff, 0x93]);
        // One LL block, no missing planes. B.10 packet header with a
        // stuffed bit after FF, 3*planes-2 passes and two MQ bytes.
        let n = 3 * (bits - 1) - 2 - 37;
        data.extend([0xff, 0x78 | (n >> 4), n << 4, 8]);
        // OpenJPEG 2.5.4 opj_mqc_encode_macro after reset/init: (context,
        // bit) = (0,1), (9,sign), then for LL only (14,1) and bits-3
        // repetitions of (16,1). opj_mqc_flush gives the LL payloads
        // 0a3f (-) and 013f (+), and unit payloads 03 (+) and 07 (-).
        // Second packet visits HL, LH and HH. A zero block contributes
        // one zero bit. Each unit block contributes 1 0000001 0 0 001
        // (included, six zero planes, one pass, no increment, one byte).
        if tile == 0 {
            data.extend([0x0a, 0x3f, 0xa0, 0x43, 0x02, 0x10, 0x03, 0x07]);
        } else {
            data.extend([0x01, 0x3f, 0xc0, 0x85, 0x02, 0x10, 0x07, 0x03]);
        }
    }
    data.extend([0xff, 0xd9]);
    data
}

fn endpoints(bits: u8, signed: bool) -> [i64; 8] {
    let min = if signed { -(1i64 << (bits - 1)) } else { 0 };
    let max = min + (1i64 << bits) - 1;
    // Inverse 5/3 on (LL, HL, LH, HH) = (1-half,0,1,-1) and
    // (half-1,-1,0,1), using a = low-ceil(high/2), b = a+high.
    [
        min,
        min + 1,
        max,
        max - 1,
        min + 1,
        min + 1,
        max - 1,
        max - 1,
    ]
}

fn encode(bits: u8, signed: bool) -> Vec<u8> {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = bits;
    opts.signed = signed;
    opts.tile_width = 2;
    opts.tile_height = 2;
    opts.num_decomp_levels = 1;
    let mut encoded = Vec::new();
    jpeg2k::encode_gray64(
        &endpoints(bits, signed).map(|x| x as u64),
        4,
        2,
        &opts,
        &mut encoded,
    )
    .unwrap();
    encoded
}

#[test]
fn reversible_full_range_tiles() {
    for bits in 31..=38 {
        for signed in [false, true] {
            let bytes = image(bits, signed);
            let (pixels, _, _) = decode_gray64(&bytes, 4, 2, DecodeOptions::default()).unwrap();
            assert_eq!(pixels, endpoints(bits, signed).map(|v| v as u64));

            // These fixtures have four header bytes before each LL payload.
            // Different quantization exponents change the detail packet header
            // length, but the last two bytes of each tile are the detail data.
            let encoded = encode(bits, signed);
            let mut offsets = encoded
                .windows(2)
                .enumerate()
                .filter_map(|(i, m)| (m == [0xff, 0x90]).then_some(i));
            for (ll, detail) in [([0x0a, 0x3f], [3, 7]), ([1, 0x3f], [7, 3])] {
                let at = offsets.next().unwrap();
                let len = u32::from_be_bytes(encoded[at + 6..at + 10].try_into().unwrap()) as usize;
                let tile = &encoded[at..at + len];
                let sod = tile.windows(2).position(|m| m == [0xff, 0x93]).unwrap();
                assert_eq!(&tile[sod + 6..sod + 8], &ll);
                assert!(tile.ends_with(&detail));
            }
            assert_eq!(offsets.next(), None);
        }
    }
}

#[test]
fn openjpeg_checks_tile_layout() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_precision_tiles_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for signed in [false, true] {
        let expected = endpoints(31, signed).map(|x| i32::try_from(x).unwrap());
        for stream in [image(31, signed), encode(31, signed)] {
            std::fs::write(dir.join("tiles.j2k"), stream).unwrap();
            let result = std::process::Command::new("opj_decompress")
                .current_dir(&dir)
                .args(["-i", "tiles.j2k", "-o", "pixels.pgx"])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let pgx = std::fs::read(dir.join("pixels_0.pgx")).unwrap();
            std::fs::remove_file(dir.join("pixels_0.pgx")).unwrap();
            assert_eq!(
                &pgx[pgx.len() - 32..],
                expected.map(i32::to_be_bytes).as_flattened()
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
