//! Independent HT packet and spatial decoding for Annex J component tests.
use jpeg2000_decoder::decode_codestream_reconstructed;
use jpeg2k::{encode_component_planes, ComponentTransform, Jpeg2kOptions};
#[path = "annex_j/custom.rs"]
mod custom;
#[path = "annex_j/prediction.rs"]
mod prediction;
#[path = "annex_j/wavelet.rs"]
mod wavelet;

// The peer rejects COD selectors 2 and 4. For these single-tile fixtures
// remove the component transform metadata, preserving SIZ, quantization,
// coding style, and all packet bytes. Read before clipping or level shift.
fn coefficients(bytes: &[u8]) -> Vec<Vec<i64>> {
    let mut raw = bytes[..2].to_vec();
    let mut pos = 2;
    let mut ht = false;
    while bytes[pos..pos + 2] != [255, 0x90] {
        assert_eq!(bytes[pos], 255);
        let end = pos + 2 + usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
        match bytes[pos + 1] {
            0x74 | 0x75 | 0x77 | 0x78 => (),
            0x52 => {
                let start = raw.len();
                raw.extend_from_slice(&bytes[pos..end]);
                assert!(matches!(raw[start + 8], 2 | 4));
                raw[start + 8] = 0;
                ht = raw[start + 12] & 64 != 0;
            }
            _ => raw.extend_from_slice(&bytes[pos..end]),
        }
        pos = end;
    }
    assert!(ht);
    raw.extend_from_slice(&bytes[pos..]);
    let decoded = decode_codestream_reconstructed(&raw, &Default::default()).unwrap();
    decoded
        .components()
        .iter()
        .map(|p| {
            assert_eq!(p.fraction_bits(), 0);
            p.samples().to_vec()
        })
        .collect()
}

// The peer interprets the Annex J graph from MCO/MCC independently
// of the Part 1 MCT switch. Clear that switch for these tests.
#[test]
fn independent_component_synthesis() {
    use ComponentTransform::*;
    for (t, frames) in [
        (Wavelet, 5),
        (
            MultilevelWavelet {
                levels: 2,
                origin: 1,
            },
            9,
        ),
        (PreviousFrame, 4),
        (ReversibleDependency(vec![1, 2, -1, 1, 2]), 3),
        (ReversibleMatrix(vec![1, 2, 1, 0, 0, -1]), 2),
    ] {
        for signed in [true, false] {
            let mut opts = Jpeg2kOptions::default();
            opts.high_throughput = true;
            opts.precision = 10;
            opts.signed = signed;
            opts.num_decomp_levels = 1;
            opts.part2_transform = t.clone();
            let planes: Vec<Vec<i64>> = (0..frames * 2)
                .map(|c| {
                    (0..63)
                        .map(|i| (i * 41 + c * 101) % 1024 - if signed { 512 } else { 0 })
                        .collect()
                })
                .collect();
            let mut bytes = Vec::new();
            encode_component_planes(planes.clone(), 9, 7, 2, &opts, &mut bytes).unwrap();
            let cod = bytes.windows(2).position(|w| w == [255, 82]).unwrap();
            let wavelet = matches!(t, Wavelet | MultilevelWavelet { .. });
            assert_eq!(bytes[cod + 8], if wavelet { 4 } else { 2 });
            assert_ne!(bytes[cod + 12] & 64, 0);
            bytes[cod + 8] = 0;
            // The peer rejects wavelet offset references. Check both channel
            // collections and their shared i32 MCT array before applying it here.
            if wavelet && !signed {
                let frames = frames as usize;
                let mcc = bytes.windows(2).position(|w| w == [255, 0x75]).unwrap();
                let stride = 12 + 2 * frames;
                let mct = mcc + 11 + 2 * stride;
                assert_eq!(
                    &bytes[mct..mct + 10],
                    &[255, 116, 0, (8 + 4 * frames) as u8, 0, 0, 6, 1, 0, 0]
                );
                for c in 0..2 {
                    let index = mcc + 11 + c * stride + 6 + 2 * frames;
                    assert_eq!(bytes[index], 1);
                    bytes[index] = 0;
                }
                for i in 0..frames {
                    let start = mct + 10 + 4 * i;
                    assert_eq!(&bytes[start..start + 4], &512i32.to_be_bytes());
                }
            }
            let decoded = decode_codestream_reconstructed(&bytes, &Default::default()).unwrap();
            assert_eq!(decoded.components().len(), planes.len());
            for (p, want) in decoded.components().iter().zip(&planes) {
                assert_eq!(p.fraction_bits(), 0);
                let offset = if wavelet && !signed { 512 } else { 0 };
                let actual: Vec<_> = p.samples().iter().map(|v| v + offset).collect();
                assert_eq!(&actual, want, "{t:?} signed={signed}");
            }
        }
    }
}
