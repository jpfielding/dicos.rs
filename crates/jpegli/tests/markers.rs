#![cfg(feature = "encode")]
use jpegli::{decode_rgb, encode_rgb, visit_markers, write_marker, EncodeOptions};

fn fixture() -> Vec<u8> {
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    opts.separate_scans = true;
    opts.restart_interval_rows = 1;
    let mut data = vec![];
    encode_rgb(&[[123, 456, 789]; 12], 4, 3, &opts, &mut data).unwrap();
    data
}

#[test]
fn preserves_multiscan_restart_and_dnl() {
    let mut data = fixture();
    let next = data
        .windows(2)
        .enumerate()
        .filter(|(_, p)| *p == [255, 218])
        .nth(1)
        .unwrap()
        .0;
    data.splice(next..next, [255, 255, 238, 0, 3, 42]);
    let end = data.len() - 2;
    data.splice(end..end, [255, 254, 0, 2]);
    data.push(0);
    let data = write_marker(&data, 224, &[255, 217]).unwrap();
    let data = write_marker(&data, 239, b"abc").unwrap();
    let mut seen = vec![];
    visit_markers(&data, |code, p| seen.push((code, p))).unwrap();
    assert_eq!(
        seen,
        vec![
            (224, &[255, 217][..]),
            (239, b"abc"),
            (238, &[42]),
            (254, &[])
        ]
    );
    assert_eq!(decode_rgb(&data, 4, 3).unwrap(), [[123, 456, 789]; 12]);
}

#[test]
fn bounds_and_framing() {
    let data = fixture();
    assert!(write_marker(&data, 218, &[]).is_err());
    assert!(write_marker(&data, 254, &vec![0; 65534]).is_err());
    let data = write_marker(&data, 254, &vec![0; 65533]).unwrap();
    visit_markers(&data, |_, p| assert_eq!(p.len(), 65533)).unwrap();
    assert!(visit_markers(&data[..data.len() - 2], |_, _| {}).is_err());
    let mut bad = data;
    bad[4..6].copy_from_slice(&[0, 1]);
    assert!(visit_markers(&bad, |_, _| {}).is_err());
}
