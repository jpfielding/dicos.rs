#![cfg(feature = "encode")]
use jpeg2k::{decode_planar, decode_rgb};
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_part_two_transforms() {
    use std::{env, fs, path::PathBuf};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").expect("ISO files directory"));
    for (name, count) in [("mct3o", 3), ("mct1", 60), ("mct2", 180)] {
        let bytes = fs::read(files.join(format!("codestreams_extended/{name}.j2k"))).unwrap();
        let image = decode_planar(&bytes, Default::default()).unwrap();
        assert_eq!(image.components.len(), count);
        let mut peak = 0;
        let mut total = 0u64;
        // ISO reference file numbering follows 0, 10..19, 1, 20..29, 2, ...
        // MCT2 has three consecutive channels for each frame.
        let frames = std::iter::once(0)
            .chain((1..=5).flat_map(|i| (10 * i..10 * i + 10).chain([i])))
            .chain(6..10);
        let channels = if name == "mct1" { 1 } else { 3 };
        let indices = frames.flat_map(|i| (0..channels).map(move |c| i * channels + c));
        for (plane, index) in image.components.iter().zip(indices) {
            assert_eq!(
                (plane.width, plane.height, plane.precision, plane.signed),
                (480, 270, 8, false)
            );
            let pgx =
                fs::read(files.join(format!("reference_extended/{name}-{index}.pgx"))).unwrap();
            let samples = pgx.strip_prefix(b"PG ML +8 480 270\n").unwrap();
            assert_eq!(plane.samples.len(), samples.len());
            for (&v, &expected) in plane.samples.iter().zip(samples) {
                let diff = v.abs_diff(u16::from(expected));
                peak = peak.max(diff);
                total += u64::from(diff);
            }
        }
        assert!(peak <= 1, "{name} peak error {peak}");
        assert!(
            total * 100 < count as u64 * 480 * 270 * 2,
            "{name} differences {total}"
        );
        if count == 3 {
            let rgb = decode_rgb(&bytes, 480, 270, Default::default()).unwrap();
            for (i, p) in rgb.iter().enumerate() {
                assert_eq!(*p, std::array::from_fn(|c| image.components[c].samples[i]));
            }
        }
    }
}
#[test]
fn expand_one_plane_with_reordered_outputs() {
    use jpeg2k::{encode, DecodeOptions, Jpeg2kOptions};
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.tile_width = 2;
    let mut bytes = Vec::new();
    encode(&[129, 132, 140], 3, 1, &opts, &mut bytes).unwrap();
    let marker = |m| bytes.windows(2).position(|w| w == [255, m]).unwrap();
    let cod = marker(0x52);
    let sot = marker(0x90);
    bytes[6..8].copy_from_slice(&0x8100u16.to_be_bytes());
    bytes[cod + 8] = 2;
    // The three rows produce B, R, G in that order. No implicit DC offset.
    let header = [
        255, 0x77, 0, 4, 1, 1, 255, 0x78, 0, 5, 128, 3, 7, 255, 0x75, 0, 21, 0, 0, 1, 0, 0, 0, 1,
        1, 0, 1, 0, 0, 3, 2, 0, 1, 0, 0, 1, 255, 0x74, 0, 14, 0, 0, 1, 1, 0, 0, 0, 3, 0, 1, 0, 2,
    ];
    bytes.splice(sot..sot, header);
    let expected = [[1, 2, 3], [4, 8, 12], [12, 24, 36]];
    assert_eq!(
        decode_rgb(&bytes, 3, 1, Default::default()).unwrap(),
        expected
    );
    let mut limits = DecodeOptions::default();
    limits.max_samples = Some(8);
    assert!(decode_planar(&bytes, limits).is_err());
    for (offset, byte) in [(5, 2), (11, 2), (27, 1), (31, 2), (35, 2), (42, 2)] {
        let mut bad = bytes.clone();
        bad[sot + offset] = byte;
        assert!(
            decode_planar(&bad, Default::default()).is_err(),
            "offset {offset}"
        );
    }
}

#[test]
fn reversible_component_wavelet() {
    use jpeg2k::{encode_planar, ComponentPlane, DecodeOptions, Jpeg2kOptions, PlanarImage};
    let image = PlanarImage {
        width: 2,
        height: 1,
        origin: (0, 0),
        components: [vec![12, 12], vec![5, (-5i16) as u16]]
            .map(|samples| ComponentPlane {
                width: 2,
                height: 1,
                precision: 9,
                signed: true,
                sampling: (1, 1),
                samples,
            })
            .into(),
    };
    let mut bytes = Vec::new();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    encode_planar(&image, &opts, &mut bytes).unwrap();
    let marker = |m| bytes.windows(2).position(|w| w == [255, m]).unwrap();
    let cod = marker(0x52);
    let sot = marker(0x90);
    bytes[6..8].copy_from_slice(&0x8100u16.to_be_bytes());
    bytes[cod + 8] = 4;
    let header = [
        255, 0x77, 0, 4, 1, 1, 255, 0x78, 0, 5, 128, 2, 7, 255, 0x75, 0, 25, 0, 0, 1, 0, 0, 0, 1,
        3, 0, 2, 0, 1, 0, 2, 0, 1, 1, 0, 1, 0, 0, 0, 0,
    ];
    bytes.splice(sot..sot, header);
    let mut strict = DecodeOptions::default();
    strict.require_reversible = true;
    let decoded = decode_planar(&bytes, strict).unwrap();
    // Each even value is L - floor((H + 1)/2), each odd value is even + H.
    assert_eq!(decoded.components[0].samples, [9, 14]);
    assert_eq!(decoded.components[1].samples, [14, 9]);
    bytes[sot + header.len() - 5] = 0;
    assert!(decode_planar(&bytes, strict).is_err());
}

fn array_stream(kind: u8, reversible: bool, coefficients: &[i16], offsets: &[i16]) -> Vec<u8> {
    use jpeg2k::{encode_planar, ComponentPlane, Jpeg2kOptions, PlanarImage};
    let image = PlanarImage {
        width: 1,
        height: 1,
        origin: (0, 0),
        components: [-4i16, 2, 7]
            .map(|v| ComponentPlane {
                width: 1,
                height: 1,
                precision: 9,
                signed: true,
                sampling: (1, 1),
                samples: vec![v as u16],
            })
            .into(),
    };
    let mut bytes = Vec::new();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    encode_planar(&image, &opts, &mut bytes).unwrap();
    let marker = |m| bytes.windows(2).position(|w| w == [255, m]).unwrap();
    let cod = marker(0x52);
    let sot = marker(0x90);
    bytes[6..8].copy_from_slice(&0x8100u16.to_be_bytes());
    bytes[cod + 8] = 2;
    let mut header = vec![];
    for (ty, id, values) in [(kind, 1, coefficients), (2, 2, offsets)] {
        if !values.is_empty() {
            header.extend([255, 0x74, 0, 8 + 2 * values.len() as u8, 0, 0, ty, id, 0, 0]);
            header.extend(values.iter().flat_map(|k| k.to_be_bytes()));
        }
    }
    // Scatter the reconstructed components to planes 2, 0, 1.
    header.extend([
        255,
        0x75,
        0,
        23,
        0,
        0,
        1,
        0,
        0,
        0,
        1,
        kind,
        0,
        3,
        0,
        1,
        2,
        0,
        3,
        2,
        0,
        1,
        reversible as u8,
        2 * !offsets.is_empty() as u8,
        !coefficients.is_empty() as u8,
        255,
        0x77,
        0,
        4,
        1,
        1,
        255,
        0x78,
        0,
        5,
        128,
        3,
        143,
    ]);
    bytes.splice(sot..sot, header);
    bytes
}

fn reconstructed(bytes: &[u8], strict: bool) -> Vec<i16> {
    let mut options = jpeg2k::DecodeOptions::default();
    options.require_reversible = strict;
    let image = decode_planar(bytes, options).unwrap();
    [2, 0, 1]
        .map(|i| image.components[i].samples[0] as i16)
        .into()
}

#[test]
fn dependency_uses_prior_outputs_with_offsets() {
    let offsets = [1, -2, 3];
    // Residuals [-3, 0, 10]. Round -3/2 toward positive infinity at the tie.
    let bytes = array_stream(0, true, &[1, 2, 2, -1, 4], &offsets);
    assert_eq!(reconstructed(&bytes, true), [-3, -1, 9]);
    let bytes = array_stream(0, false, &[1, 2, -1], &offsets);
    assert_eq!(reconstructed(&bytes, false), [-3, -3, 7]);
    let mut strict = jpeg2k::DecodeOptions::default();
    strict.require_reversible = true;
    assert!(decode_planar(&bytes, strict).is_err());
}

#[test]
fn reversible_matrix_lifts_in_order_then_offsets() {
    // Changed samples in order are 9, -3, -3, -12 before offsets.
    let matrix = [1, 0, 2, 0, 2, 1, 2, 1, 0, 1, 1, -2];
    let bytes = array_stream(1, true, &matrix, &[1, -2, 3]);
    assert_eq!(reconstructed(&bytes, true), [-2, -5, -9]);
    for kind in [0, 1] {
        assert_eq!(
            reconstructed(&array_stream(kind, true, &[], &[]), true),
            [-4, 2, 7]
        );
    }
}

#[test]
fn invalid_array_lengths_and_scales_are_rejected() {
    for scale in [0, -2, 3] {
        let bytes = array_stream(0, true, &[1, scale, 2, -1, 4], &[]);
        assert!(decode_planar(&bytes, Default::default()).is_err());
        let bytes = array_stream(1, true, &[1, 0, scale, 0, 2, 1, 2, 1, 0, 1, 1, -2], &[]);
        assert!(decode_planar(&bytes, Default::default()).is_err());
    }
    for kind in [0, 1] {
        let bytes = array_stream(kind, true, &[1, 2], &[]);
        assert!(decode_planar(&bytes, Default::default()).is_err());
    }
}

#[test]
fn interleaved_transform_segments() {
    let mut bytes = array_stream(0, true, &[1, 2, 2, -1, 4], &[]);
    let start = bytes.windows(2).position(|m| m == [255, 0x74]).unwrap();
    let end = bytes.windows(2).position(|m| m == [255, 0x77]).unwrap();
    // Split both a coefficient and an MCC input count across markers.
    let segments = [
        255, 0x74, 0, 11, 0, 0, 0, 1, 0, 1, 0, 1, 0, 255, 0x75, 0, 11, 0, 0, 1, 0, 1, 0, 1, 0, 0,
        255, 0x74, 0, 13, 0, 1, 0, 1, 2, 0, 2, 255, 255, 0, 4, 255, 0x75, 0, 17, 0, 1, 1, 3, 0, 1,
        2, 0, 3, 2, 0, 1, 1, 0, 1,
    ];
    bytes.splice(start..end, segments);
    assert_eq!(reconstructed(&bytes, true), [-4, 0, 5]);
    for (position, value) in [(9, 2), (26 + 5, 2), (26 + 7, 2), (41 + 5, 0)] {
        let mut broken = bytes.clone();
        broken[start + position] = value;
        assert!(decode_planar(&broken, Default::default()).is_err());
    }
}

#[test]
fn dependency_fractional_coefficients_require_irreversible_mode() {
    for reversible in [true, false] {
        let mut bytes = array_stream(0, reversible, &[], &[]);
        let mcc = bytes.windows(2).position(|m| m == [255, 0x75]).unwrap();
        bytes[mcc + 24] = 1;
        let coefficients: &[f32] = if reversible {
            &[0.5, 1., 1., -1., 1.]
        } else {
            &[0.5, 1., -1.]
        };
        let mut marker = vec![
            255,
            0x74,
            0,
            8 + 4 * coefficients.len() as u8,
            0,
            0,
            8,
            1,
            0,
            0,
        ];
        marker.extend(coefficients.iter().flat_map(|v| v.to_be_bytes()));
        bytes.splice(mcc..mcc, marker);
        if reversible {
            assert!(decode_planar(&bytes, Default::default()).is_err());
        } else {
            // T.801 (2002) J.3.1.2.1 adds one for absent offsets.
            // The third output uses 1.5 before conversion to integer samples.
            assert_eq!(reconstructed(&bytes, false), [-3, 1, 3]);
        }
    }
}

#[test]
fn segmented_reversible_matrix_preserves_signed_planes() {
    use jpeg2k::{encode_component_planes, ComponentTransform, Jpeg2kOptions};
    // 129 rows of 128 i32 coefficients cross a marker boundary.
    let n = 128;
    let mut coefficients = vec![0; (n + 1) * n];
    for (step, row) in coefficients.chunks_exact_mut(n).enumerate() {
        row[n - 1 - step % n] = 1;
    }
    let mut opts = Jpeg2kOptions::default();
    opts.part2_transform = ComponentTransform::ReversibleMatrix(coefficients);
    opts.precision = 16;
    opts.signed = true;
    let planes = (0..n).map(|i| vec![i as i64 - 64, -32768, 32767]).collect();
    let mut bytes = Vec::new();
    encode_component_planes(planes, 3, 1, 1, &opts, &mut bytes).unwrap();
    let image = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(image.components.len(), n);
    for (i, plane) in image.components.iter().enumerate() {
        assert_eq!(plane.samples, [(i as i16 - 64) as u16, 32768, 32767]);
    }
}

#[test]
fn subunit_coefficients_reach_spatial_quantization() {
    use jpeg2k::{
        encode_component_planes, ComponentTransform, Jpeg2kOptions, Quantization, QuantizationStep,
    };
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.signed = true;
    options.num_decomp_levels = 0;
    options.quantization = Quantization::ScalarDerived(QuantizationStep {
        exponent: 17,
        mantissa: 0,
    });
    options.part2_transform = ComponentTransform::IrreversibleMatrix {
        frames: 1,
        analysis: vec![1.0 / 32.0],
        synthesis: vec![32.0],
    };
    // Rounding the transformed plane to integers would erase all four samples.
    let samples = [-15i64, -7, 7, 15];
    let mut bytes = Vec::new();
    encode_component_planes(vec![samples.to_vec()], 4, 1, 1, &options, &mut bytes).unwrap();
    let image = decode_planar(&bytes, Default::default()).unwrap();
    for (&word, expected) in image.components[0].samples.iter().zip(samples) {
        assert!((word as i16).abs_diff(expected as i16) <= 1);
    }
}

// Six one-pixel tiles. SIZ samples are [1,2,3,4,5,6] after DC centering.
// The default reversible identity matrix adds an explicit offset of ten.
const ORDER: [u8; 6] = [255, 0x77, 0, 4, 1, 1];
const OFFSET: [u8; 12] = [255, 0x74, 0, 10, 0, 0, 2, 1, 0, 0, 0, 10];
const COLLECTION: [u8; 21] = [
    255, 0x75, 0, 19, 0, 0, 1, 0, 0, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0,
];

fn tile_stream(main: &[u8], locals: &[&[u8]]) -> Vec<u8> {
    let mut options = jpeg2k::Jpeg2kOptions::default();
    options.precision = 8;
    options.tile_width = 1;
    options.num_decomp_levels = 0;
    let mut bytes = vec![];
    jpeg2k::encode(&[129, 130, 131, 132, 133, 134], 6, 1, &options, &mut bytes).unwrap();
    let marker = |m| bytes.windows(2).position(|w| w == [255, m]).unwrap();
    let cod = marker(0x52);
    let mut sot = marker(0x90);
    bytes[6..8].copy_from_slice(&0x8100u16.to_be_bytes());
    bytes[cod + 8] = 2;
    let cbd = [255, 0x78, 0, 5, 128, 1, 7];
    bytes.splice(sot..sot, cbd.into_iter().chain(main.iter().copied()));
    sot += cbd.len() + main.len();
    for local in locals {
        assert_eq!(&bytes[sot..sot + 2], &[255, 0x90]);
        let length =
            u32::from_be_bytes(bytes[sot + 6..sot + 10].try_into().unwrap()) + local.len() as u32;
        bytes[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
        bytes.splice(sot + 12..sot + 12, local.iter().copied());
        sot += length as usize;
    }
    bytes
}

#[test]
fn tile_overrides_do_not_leak() {
    let main = [&ORDER[..], &OFFSET, &COLLECTION].concat();
    let mut offset = OFFSET;
    offset[11] = 20;
    let mut no_offset = COLLECTION;
    no_offset[19] = 0;
    let mut second = COLLECTION;
    second[6] = 2;
    let twice = [&[255, 0x77, 0, 5, 2, 2, 1][..], &second].concat();
    let off = [255, 0x77, 0, 3, 0];
    let bytes = tile_stream(&main, &[&offset, &[], &no_offset, &twice, &off]);
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.require_reversible = true;
    let image = decode_planar(&bytes, opts).unwrap();
    assert_eq!(image.components[0].samples, [21, 12, 3, 24, 133, 16]);
}

#[test]
fn tile_only_order_and_lossless_validation() {
    let main = [&OFFSET[..], &COLLECTION].concat();
    let mut lossy = COLLECTION;
    lossy[18] = 0;
    let local = [&ORDER[..], &lossy].concat();
    let bytes = tile_stream(&main, &[&ORDER, &ORDER, &ORDER, &ORDER, &ORDER, &local]);
    assert_eq!(
        decode_planar(&bytes, Default::default())
            .unwrap()
            .components[0]
            .samples,
        [11, 12, 13, 14, 15, 16]
    );
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.require_reversible = true;
    assert!(decode_planar(&bytes, opts).is_err());
    let missing = tile_stream(&main, &[&ORDER]);
    assert!(decode_planar(&missing, Default::default()).is_err());
}

#[test]
fn reject_invalid_tile_definitions() {
    let main = [&ORDER[..], &OFFSET, &COLLECTION].concat();
    let mut incomplete = OFFSET;
    incomplete[9] = 1;
    for bad in [
        vec![255, 0x78, 0, 5, 128, 1, 7],
        vec![255, 0x77, 0, 4, 1, 8],
        [ORDER, ORDER].concat(),
        [OFFSET, OFFSET].concat(),
        [COLLECTION, COLLECTION].concat(),
        incomplete.to_vec(),
    ] {
        let bytes = tile_stream(&main, &[&[], &bad]);
        assert!(decode_planar(&bytes, Default::default()).is_err());
    }
}

#[test]
fn tile_coding_selects_wavelet_and_inherits_offset() {
    let main = [&ORDER[..], &OFFSET, &COLLECTION].concat();
    let base = tile_stream(&main, &[]);
    let cod = base.windows(2).position(|w| w == [255, 0x52]).unwrap();
    let len = usize::from(u16::from_be_bytes([base[cod + 2], base[cod + 3]]));
    let mut local = base[cod..cod + 2 + len].to_vec();
    local[8] = 4;
    let mut wave = COLLECTION.to_vec();
    wave[3] += 4;
    wave[11] = 3;
    wave[20] = 1;
    wave.extend([0; 4]);
    assert!(decode_planar(&tile_stream(&main, &[&wave]), Default::default()).is_err());
    local.extend(wave);
    let bytes = tile_stream(&main, &[&local]);
    let image = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(image.components[0].samples, [11, 12, 13, 14, 15, 16]);
}

#[test]
fn tile_order_must_be_in_first_part() {
    let main = [&ORDER[..], &OFFSET, &COLLECTION].concat();
    let mut bytes = tile_stream(&main, &[]);
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    let end = sot + u32::from_be_bytes(bytes[sot + 6..sot + 10].try_into().unwrap()) as usize;
    bytes[sot + 11] = 2;
    let mut second = vec![255, 0x90, 0, 10, 0, 0, 0, 0, 0, 14, 1, 2, 255, 0x93];
    bytes.splice(end..end, second.iter().copied());
    assert!(decode_planar(&bytes, Default::default()).is_ok());
    second[9] += ORDER.len() as u8;
    second.splice(12..12, ORDER);
    bytes.splice(end..end + 14, second);
    assert!(decode_planar(&bytes, Default::default()).is_err());
}

#[test]
fn encode_tile_transforms_with_packed_headers() {
    use jpeg2k::{ComponentTransform::*, Jpeg2kOptions, PacketHeaders::*};
    let mut opts = Jpeg2kOptions::default();
    opts.image_origin = (3, 4);
    opts.tile_origin = (1, 2);
    opts.tile_width = 8;
    opts.tile_height = 8;
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    let mut coding = opts.default_coding();
    coding.num_decomp_levels = 1;
    opts.component_coding[0] = Some(coding);
    opts.part2_tile_transforms.insert(0, PreviousFrame);
    opts.part2_tile_transforms
        .insert(2, ReversibleDependency(vec![10, 1]));
    opts.part2_tile_transforms
        .insert(4, ReversibleMatrix(vec![0, 1, 1, 0, 0, -1]));
    let planes: Vec<Vec<i64>> = [1, 3]
        .map(|factor| (0..17 * 13).map(|i| (factor * i + 119) % 256).collect())
        .into();
    for packing in [Inline, Main, TilePart] {
        opts.packet_headers = packing;
        let mut bytes = Vec::new();
        jpeg2k::encode_component_planes(planes.clone(), 17, 13, 1, &opts, &mut bytes).unwrap();
        let mut sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
        for i in 0..6 {
            assert_eq!(&bytes[sot..sot + 2], &[255, 0x90]);
            let len = u32::from_be_bytes(bytes[sot + 6..sot + 10].try_into().unwrap()) as usize;
            if opts.part2_tile_transforms.contains_key(&i) {
                assert_eq!(&bytes[sot + 12..sot + 14], &[255, 0x52]);
                assert_eq!(bytes[sot + 20], 2);
                assert!(bytes[sot..sot + len].windows(2).any(|v| v == [255, 0x75]));
            }
            sot += len;
        }
        assert_eq!(&bytes[sot..], &[255, 0xd9]);
        let decoded = decode_planar(&bytes, Default::default()).unwrap();
        assert_eq!(decoded.components.len(), 2);
        for (actual, expected) in decoded.components.iter().zip(&planes) {
            assert!(actual
                .samples
                .iter()
                .map(|&v| i64::from(v))
                .eq(expected.iter().copied()));
        }
    }
}

#[test]
fn invalid_tile_transform_writes_nothing() {
    use jpeg2k::{ComponentTransform::*, Jpeg2kOptions};
    for (tile, transform) in [
        (2, PreviousFrame),
        (1, ReversibleDependency(vec![1, 1, 1, 1, 1])),
        (0, IrreversibleDependency(vec![0.5])),
    ] {
        let mut opts = Jpeg2kOptions::default();
        opts.tile_width = 2;
        opts.part2_tile_transforms.insert(tile, transform);
        let mut bytes = Vec::new();
        assert!(
            jpeg2k::encode_component_planes(vec![vec![1; 4]; 2], 4, 1, 1, &opts, &mut bytes)
                .is_err()
        );
        assert!(bytes.is_empty());
    }
}

#[test]
fn wide_prediction_coefficient_boundaries() {
    use jpeg2k::{encode_component_planes, error::CodecError, ComponentTransform, Jpeg2kOptions};
    let mut options = Jpeg2kOptions::default();
    options.precision = 38;
    options.num_decomp_levels = 0;
    options.part2_transform = ComponentTransform::PreviousFrame;
    let half = 1i64 << 37;
    for sign in [-1i64, 1] {
        let mut bytes = Vec::new();
        let delta = sign * (half - 1);
        let first = half - sign;
        encode_component_planes(
            vec![vec![first], vec![first + delta]],
            1,
            1,
            1,
            &options,
            &mut bytes,
        )
        .unwrap();
        let decoded = jpeg2k::decode_planar64(&bytes, Default::default()).unwrap();
        assert_eq!(decoded.components[1].samples, [(first + delta) as u64]);
        bytes.clear();
        assert!(matches!(
            encode_component_planes(
                vec![vec![first], vec![first + sign * half]],
                1,
                1,
                1,
                &options,
                &mut bytes
            ),
            Err(CodecError::CoefficientOverflow)
        ));
        assert!(bytes.is_empty());
    }
    for signed in [false, true] {
        options.signed = signed;
        let min = if signed { -half } else { 0 };
        let mut bytes = Vec::new();
        encode_component_planes(
            vec![vec![min, min + 2 * half - 2]],
            2,
            1,
            1,
            &options,
            &mut bytes,
        )
        .unwrap();
        // MCT array 1 contains one big-endian 64-bit synthesis offset.
        let prefix = [0xff, 0x74, 0, 16, 0, 0, 0x0e, 1, 0, 0];
        let pos = bytes
            .windows(prefix.len())
            .position(|w| w == prefix)
            .unwrap()
            + prefix.len();
        assert_eq!(bytes[pos..pos + 8], ((min + half - 1) as f64).to_be_bytes());
        assert!(matches!(
            encode_component_planes(
                vec![vec![min, min + 2 * half - 1]],
                2,
                1,
                1,
                &options,
                &mut Vec::new()
            ),
            Err(CodecError::CoefficientOverflow)
        ));
    }
}

#[test]
fn independent_wide_offsets_per_channel_and_tile() {
    use jpeg2k::{ComponentTransform, Jpeg2kOptions, PacketHeaders::*};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.image_origin = (3, 4);
    opts.tile_origin = (1, 2);
    opts.tile_width = 4;
    opts.tile_height = 3;
    for transform in [
        ComponentTransform::PreviousFrame,
        ComponentTransform::Wavelet,
    ] {
        opts.part2_transform = transform;
        for signed in [true, false] {
            opts.signed = signed;
            let lo = if signed { -(1i64 << 37) } else { 0 };
            let hi = lo + (1i64 << 38) - 1;
            let planes = vec![
                vec![lo, lo, hi, hi, hi, hi, lo, lo],
                vec![hi, hi, lo, lo, lo, lo, hi, hi],
                vec![hi; 8],
            ];
            for packing in [Inline, Main, TilePart] {
                opts.packet_headers = packing;
                let mut bytes = Vec::new();
                jpeg2k::encode_component_planes(planes.clone(), 4, 2, 3, &opts, &mut bytes)
                    .unwrap();
                let decoded = jpeg2k::decode_planar64(&bytes, Default::default()).unwrap();
                assert_eq!(decoded.components.len(), 3);
                for (actual, expected) in decoded.components.iter().zip(&planes) {
                    assert!(actual
                        .samples
                        .iter()
                        .map(|&v| v as i64)
                        .eq(expected.iter().copied()));
                }
            }
        }
    }
}

#[test]
fn wide_reversible_arrays_per_tile() {
    use jpeg2k::{ComponentTransform::*, Jpeg2kOptions};
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 2;
    opts.num_decomp_levels = 0;
    opts.part2_transform = ReversibleMatrix(vec![1, 2, 1, 0, 0, -1]);
    opts.part2_tile_transforms
        .insert(1, ReversibleDependency(vec![1, 2]));
    opts.part2_tile_transforms.insert(2, Wavelet);
    opts.part2_tile_transforms.insert(3, PreviousFrame);
    for bits in 33..=38 {
        opts.precision = bits;
        for signed in [false, true] {
            opts.signed = signed;
            let base = if signed { 0 } else { 1i64 << (bits - 1) };
            let delta = 1i64 << (bits - 3);
            let planes = vec![
                [base + delta + 1, base - delta - 1].repeat(4),
                [base - delta, base + delta].repeat(4),
            ];
            let mut bytes = Vec::new();
            jpeg2k::encode_component_planes(planes.clone(), 8, 1, 1, &opts, &mut bytes).unwrap();
            let image = jpeg2k::decode_planar64(&bytes, Default::default()).unwrap();
            for (actual, expected) in image.components.iter().zip(&planes) {
                assert!(actual
                    .samples
                    .iter()
                    .map(|&x| x as i64)
                    .eq(expected.iter().copied()));
            }
        }
    }
}

#[test]
fn wide_matrix_sign_preserves_endpoint_offsets_across_tile_overrides() {
    use jpeg2k::{ComponentTransform::*, Jpeg2kOptions};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.tile_width = 1;
    opts.num_decomp_levels = 0;
    opts.part2_transform = ReversibleMatrix(vec![1, -1]);
    opts.part2_tile_transforms.insert(1, Wavelet);
    opts.part2_tile_transforms.insert(2, PreviousFrame);
    for signed in [false, true] {
        opts.signed = signed;
        let lo = if signed { -(1i64 << 37) } else { 0 };
        let hi = lo + (1i64 << 38) - 1;
        let planes = vec![vec![lo, lo, hi, hi], vec![hi, hi, lo, lo], vec![lo; 4]];
        let mut bytes = Vec::new();
        jpeg2k::encode_component_planes(planes.clone(), 4, 1, 3, &opts, &mut bytes).unwrap();
        let image = jpeg2k::decode_planar64(&bytes, Default::default()).unwrap();
        for (actual, expected) in image.components.iter().zip(&planes) {
            assert!(actual
                .samples
                .iter()
                .map(|&x| x as i64)
                .eq(expected.iter().copied()));
        }
    }
}

#[test]
fn spatial_lifting_can_fit_both_38_bit_endpoints() {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 1;
    for signed in [true, false] {
        opts.signed = signed;
        let half = 1i64 << 37;
        let shift = if signed { 0 } else { half };
        let samples = [-half, 1, half - 1, 0, 0].map(|v| (v + shift) as u64);
        let mut part1 = vec![];
        jpeg2k::encode_gray64(&samples, 5, 1, &opts, &mut part1).unwrap();
        let mut part2 = vec![];
        jpeg2k::encode_component_planes(
            vec![samples.iter().map(|&v| v as i64).collect()],
            5,
            1,
            1,
            &opts,
            &mut part2,
        )
        .unwrap();
        for stream in [part1, part2] {
            let decoded = jpeg2k::decode_planar64(&stream, Default::default()).unwrap();
            assert_eq!(decoded.components[0].samples, samples);
        }
    }
}

#[test]
fn wide_collection_minima_have_independent_offsets() {
    use jpeg2k::ComponentTransform::*;
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.tile_width = 2;
    for (transform, frames) in [
        (PreviousFrame, 2),
        (PreviousFrame, 257),
        (Wavelet, 3),
        (
            MultilevelWavelet {
                levels: 2,
                origin: 1,
            },
            7,
        ),
        (
            MultilevelWavelet {
                levels: 2,
                origin: 0,
            },
            5,
        ),
    ] {
        opts.part2_transform = transform;
        for signed in [true, false] {
            opts.signed = signed;
            let lo = if signed { -(1i64 << 37) } else { 0 };
            let hi = lo + (1i64 << 38) - 1;
            let planes: Vec<_> = (0..frames)
                .flat_map(|i| [vec![lo, lo + i, hi, hi - i], vec![hi, hi - i, lo, lo + i]])
                .collect();
            let mut bytes = vec![];
            jpeg2k::encode_component_planes(planes.clone(), 4, 1, 2, &opts, &mut bytes).unwrap();
            let image = jpeg2k::decode_planar64(&bytes, Default::default()).unwrap();
            assert_eq!(image.components.len(), planes.len());
            for (component, expected) in image.components.iter().zip(planes) {
                assert!(component.samples.iter().map(|&v| v as i64).eq(expected));
            }
        }
    }
}
