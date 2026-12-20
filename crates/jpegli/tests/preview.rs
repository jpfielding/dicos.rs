#![cfg(feature = "encode")]
use jpegli::{encode_planes, Component, DecodeOptions, EncodeOptions};

fn sampled(separate: bool) -> (Vec<Component>, Vec<u8>) {
    let planes = [(2, 2), (1, 1), (1, 1)]
        .into_iter()
        .enumerate()
        .map(|(index, sampling)| Component {
            id: index as u8 + 1,
            sampling,
            samples: (0..if index == 0 { 13 * 19 } else { 7 * 10 })
                .map(|i| (i * 137 + index * 29) as u16)
                .collect(),
        })
        .collect::<Vec<_>>();
    let mut options = EncodeOptions::default();
    options.separate_scans = separate;
    let mut bytes = Vec::new();
    encode_planes(&planes, 13, 19, &options, &mut bytes).unwrap();
    (planes, bytes)
}

fn scan_start(bytes: &[u8], scan: usize) -> usize {
    let (offset, _) = bytes
        .windows(2)
        .enumerate()
        .filter(|(_, m)| *m == [0xff, 0xda])
        .nth(scan)
        .unwrap();
    offset + 2 + usize::from(u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]))
}

#[test]
fn complete_and_partial_native_planes() {
    let decoder = DecodeOptions::default();
    for separate in [false, true] {
        let (planes, bytes) = sampled(separate);
        let full = decoder.decode_preview(&bytes, 13, 19).unwrap();
        assert!(!full.incomplete);
        assert_eq!(full.image.planes, planes);
        assert_eq!(full.valid.len(), planes.len());
        for (mask, plane) in full.valid.iter().zip(&planes) {
            assert_eq!(mask, &vec![true; plane.samples.len()]);
        }

        // Stop inside the second scan when separate. The first plane is
        // complete and the third has not even received a scan header.
        let cut = scan_start(&bytes, usize::from(separate)) + 32;
        let partial = &bytes[..cut];
        assert!(decoder.decode_image(partial, 13, 19).is_err());
        let preview = decoder.decode_preview(partial, 13, 19).unwrap();
        assert!(preview.incomplete);
        assert_eq!(preview.valid.len(), planes.len());
        assert_eq!(preview.image.planes.len(), planes.len());
        assert!(preview.valid[0][0]); // A decoded zero is still valid.
        for (i, original) in planes.iter().enumerate() {
            let actual = &preview.image.planes[i];
            let mask = &preview.valid[i];
            assert_eq!(actual.id, original.id);
            assert_eq!(actual.sampling, original.sampling);
            assert_eq!(actual.samples.len(), original.samples.len());
            assert_eq!(mask.len(), original.samples.len());
            assert_eq!(mask.iter().any(|&v| v), !separate || i != 2);
            assert_eq!(mask.iter().all(|&v| v), separate && i == 0);
            for (j, &valid) in mask.iter().enumerate() {
                assert_eq!(
                    actual.samples[j],
                    if valid { original.samples[j] } else { 0 }
                );
            }
        }
    }
}

#[test]
fn malformed_scan_headers_remain_errors() {
    let decoder = DecodeOptions::default();
    let (_, mut bytes) = sampled(true);
    let start = scan_start(&bytes, 1);
    assert!(decoder.decode_preview(&bytes[..start - 1], 13, 19).is_err());
    bytes[start - 3] = 8; // Invalid predictor in a later SOS.
    assert!(decoder.decode_preview(&bytes, 13, 19).is_err());
}
