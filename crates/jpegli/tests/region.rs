#![cfg(feature = "encode")]
use jpegli::*;

#[test]
fn fractional_crop_preserves_phase_and_padding() {
    let planes = [(3, 2), (2, 1)]
        .into_iter()
        .enumerate()
        .map(|(i, sampling)| Component {
            id: i as u8 + 1,
            sampling,
            samples: (0..[99, 40][i]).map(|k| k + 50 * i as u16).collect(),
        })
        .collect::<Vec<_>>();
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 1;
    opts.defer_height = true;
    let mut data = Vec::new();
    encode_planes(&planes, 11, 9, &opts, &mut data).unwrap();
    let mut full = [0; 198];
    decode_into(&data, 11, 9, 2, &mut full, 22).unwrap();
    for (x, y) in [(1, 1), (4, 6), (0, 0)] {
        let region = Region {
            x,
            y,
            width: 7,
            height: 3,
        };
        let mut out = [255; 46];
        let mut wide = [255; 46];
        decode_sv1_region_into_u8(&data, (11, 9), region, 2, &mut out, 16).unwrap();
        decode_region_into(&data, (11, 9), region, 2, &mut wide, 16).unwrap();
        assert_eq!(out.map(u16::from), wide);
        for (row, line) in wide.chunks(16).enumerate() {
            let start = (y as usize + row) * 22 + x as usize * 2;
            assert_eq!(&line[..14], &full[start..start + 14]);
            assert!(line[14..].iter().all(|&v| v == 255));
        }
    }
}

#[test]
fn errors_do_not_modify_output() {
    let mut data = Vec::new();
    let mut opts = EncodeOptions::default();
    opts.predictor = 7;
    opts.precision = 16;
    encode_with_options(&[60000; 64], 8, 8, &opts, &mut data).unwrap();
    let r = Region {
        x: 3,
        y: 4,
        width: 2,
        height: 2,
    };
    let mut out = [5; 4];
    assert!(decode_sv1_region_into(&data, (8, 8), r, 1, &mut out, 2).is_err());
    assert!(decode_region_into(&data[..data.len() - 5], (8, 8), r, 1, &mut out, 2).is_err());
    assert!(
        decode_region_into(&data, (8, 8), Region { x: u32::MAX, ..r }, 1, &mut out, 2).is_err()
    );
    assert!(decode_region_into(&data, (8, 8), r, 1, &mut out, usize::MAX).is_err());
    assert_eq!(out, [5; 4]);
    let mut bytes = [4; 4];
    assert!(decode_region_into_u8(&data, (8, 8), r, 1, &mut bytes, 2).is_err());
    assert_eq!(bytes, [4; 4]);
    decode_region_into(&data, (8, 8), r, 1, &mut out, 2).unwrap();
    assert_eq!(out, [60000; 4]);
}

#[test]
fn late_scan_and_misplaced_dnl_leave_crop_untouched() {
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    opts.defer_height = true;
    let mut data = Vec::new();
    encode_with_options(&[42; 16], 4, 4, &opts, &mut data).unwrap();
    let eoi = data.len() - 2;
    data.splice(eoi..eoi, [0xff, 0xfe, 0, 3, 42]);
    let region = Region {
        x: 1,
        y: 1,
        width: 2,
        height: 2,
    };
    let mut out = [99; 5];
    decode_sv1_region_into_u8(&data, (4, 4), region, 1, &mut out, 3).unwrap();
    assert_eq!(out, [42, 42, 99, 42, 42]);
    for extra in [
        &[0xff, 0xda, 0, 8, 1, 1, 0, 7, 0, 0][..],
        &[0xff, 0xdc, 0, 4, 0, 4],
    ] {
        let mut malformed = data.clone();
        let end = malformed.len() - 2;
        malformed.splice(end..end, extra.iter().copied());
        out.fill(99);
        assert!(decode_sv1_region_into_u8(&malformed, (4, 4), region, 1, &mut out, 3).is_err());
        assert_eq!(out, [99; 5]);
    }
}
