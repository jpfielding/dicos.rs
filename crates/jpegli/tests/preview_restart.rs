#![cfg(feature = "encode")]
use jpegli::{encode_planes, Component, DecodeOptions, EncodeOptions};

fn check_interval(separate: bool) {
    let planes = [0usize, 1, 2].map(|c| {
        let len = if c == 0 { 13 * 39 } else { 7 * 20 };
        Component {
            id: (c + 1) as u8,
            sampling: if c == 0 { (2, 2) } else { (1, 1) },
            samples: (0..len).map(|i| (1 + i * 107 + c * 257) as u16).collect(),
        }
    });
    let mut options = EncodeOptions::default();
    options.separate_scans = separate;
    options.restart_interval_rows = 2;
    options.predictor = 6;
    let mut bytes = Vec::new();
    encode_planes(&planes, 13, 39, &options, &mut bytes).unwrap();

    // Remove interval eight, delimited by RST7 and the next RST0.
    // For separate scans damage only the second component.
    let scan = bytes
        .windows(2)
        .enumerate()
        .filter(|(_, m)| *m == [0xff, 0xda])
        .nth(usize::from(separate))
        .unwrap()
        .0;
    let markers: Vec<_> = bytes
        .windows(2)
        .enumerate()
        .skip(scan)
        .filter_map(|(i, m)| (m[0] == 0xff && (0xd0..=0xd7).contains(&m[1])).then_some(i))
        .collect();
    let start = markers[7] + 2;
    assert_eq!(bytes[start - 1], 0xd7);
    assert_eq!(bytes[markers[8] + 1], 0xd0);
    assert!(markers[8] > start);
    bytes.drain(start..markers[8]);

    let decoder = DecodeOptions::default();
    assert!(decoder.decode_image(&bytes, 13, 39).is_err());
    let preview = decoder.decode_preview(&bytes, 13, 39).unwrap();
    assert!(preview.incomplete);
    for (c, plane) in planes.iter().enumerate() {
        let missing = if c == 0 {
            32 * 13..36 * 13
        } else {
            16 * 7..18 * 7
        };
        let samples = &preview.image.planes[c].samples;
        let valid = &preview.valid[c];
        assert_eq!(samples.len(), plane.samples.len());
        assert_eq!(valid.len(), plane.samples.len());
        for (i, &original) in plane.samples.iter().enumerate() {
            let lost = (!separate || c == 1) && missing.contains(&i);
            assert_eq!(valid[i], !lost, "component {c} sample {i}");
            assert_eq!(
                samples[i],
                if lost { 0 } else { original },
                "component {c} sample {i}"
            );
        }
    }
    bytes[start + 1] = 0xd1;
    assert!(decoder.decode_preview(&bytes, 13, 39).is_err());
}

#[test]
fn sampled_interleaved_restart_wraparound() {
    check_interval(false);
}

#[test]
fn separate_scan_restart_wraparound() {
    check_interval(true);
}
