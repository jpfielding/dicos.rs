#![cfg(feature = "encode")]
use jpeg2k::{decode_rgba, encode_jp2_rgba, GridDensity, Jp2Resolution, Jpeg2kOptions};

const PIXELS: [[u16; 4]; 2] = [[1, 2, 3, 4], [255, 254, 253, 252]];

fn boxed(resolution: Jp2Resolution, ht: bool) -> Vec<u8> {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.high_throughput = ht;
    opts.jp2_resolution = resolution;
    let mut bytes = Vec::new();
    encode_jp2_rgba(&PIXELS, 2, 1, &opts, &mut bytes).unwrap();
    bytes
}

#[test]
fn capture_and_display_are_independent_of_pixels() {
    let capture = [
        GridDensity::new(25, 2, 3).unwrap(),
        GridDensity::new(50000, 5, -1).unwrap(),
    ];
    assert_eq!(capture.map(GridDensity::points_per_meter), [12500., 1000.]);
    let display = [
        GridDensity::new(1, 65535, -128).unwrap(),
        GridDensity::new(65535, 1, 127).unwrap(),
    ];
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        for capture in [None, Some(capture)] {
            for default_display in [None, Some(display)] {
                let res = Jp2Resolution {
                    capture,
                    default_display,
                };
                let bytes = boxed(res, ht);
                let mut decoding = jpeg2k::DecodeOptions::default();
                decoding.high_throughput = ht;
                assert_eq!(Jp2Resolution::read(&bytes).unwrap(), res);
                assert_eq!(decode_rgba(&bytes, 2, 1, decoding).unwrap(), PIXELS);
                let raw = bytes.windows(4).position(|w| w == b"jp2c").unwrap() + 4;
                assert_eq!(
                    Jp2Resolution::read(&bytes[raw..]).unwrap(),
                    Jp2Resolution::default()
                );
                if capture.is_some() {
                    assert!(bytes
                        .windows(14)
                        .any(|w| w == b"resc\x00\x19\x00\x02\xc3\x50\x00\x05\x03\xff"));
                }
            }
        }
    }
}

#[test]
fn rejects_empty_duplicate_truncated_and_zero_resolution_fields() {
    let pair = Some([GridDensity::new(1, 1, 0).unwrap(); 2]);
    let bytes = boxed(
        Jp2Resolution {
            capture: pair,
            default_display: pair,
        },
        false,
    );
    let start = bytes.windows(4).position(|w| w == b"resc").unwrap();
    for i in 0..4 {
        let mut bad = bytes.clone();
        bad[start + 5 + i * 2] = 0;
        assert!(Jp2Resolution::read(&bad).is_err());
    }
    let mut bad = bytes.clone();
    bad[start + 18..start + 22].copy_from_slice(b"resc");
    assert!(Jp2Resolution::read(&bad).is_err());
    bad[start..start + 4].copy_from_slice(b"free");
    bad[start + 18..start + 22].copy_from_slice(b"free");
    assert!(Jp2Resolution::read(&bad).is_err());
    let mut bad = bytes.clone();
    bad[start - 1] = 17;
    assert!(Jp2Resolution::read(&bad).is_err());
    let mut bad = bytes.clone();
    let outer = start - 8;
    bad[outer - 4..outer].copy_from_slice(&26u32.to_be_bytes());
    bad.splice(outer + 22..outer + 22, *b"\0\0\0\x1ares ");
    let len = u32::from_be_bytes(bad[32..36].try_into().unwrap());
    bad[32..36].copy_from_slice(&(len + 8).to_be_bytes());
    assert!(Jp2Resolution::read(&bad).is_err());
    assert!(Jp2Resolution::read(b"garbage").is_err());
}
