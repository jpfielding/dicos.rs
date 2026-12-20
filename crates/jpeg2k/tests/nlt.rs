#![cfg(feature = "encode")]
use jpeg2k::{decode_planar, encode, DecodeOptions, Jpeg2kOptions};

#[test]
fn gamma_marker_validation() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    let mut data = Vec::new();
    encode(&[0, 1, 64, 128, 255], 5, 1, &opts, &mut data).unwrap();
    let pos = data.windows(2).position(|w| w == [0xff, 0x90]).unwrap();
    // E=1/2 (approximately), S=A=1, T=B=0. The inverse squares the samples.
    let marker = [
        0xff, 0x76, 0, 21, 255, 255, 7, 1, 0, 128, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    ];
    data.splice(pos..pos, marker);
    let decode = |bytes: &[u8]| decode_planar(bytes, Default::default());
    assert!(decode(&data).is_err());
    data[6..8].copy_from_slice(&0x8200u16.to_be_bytes());
    assert_eq!(
        decode(&data).unwrap().components[0].samples,
        [0, 0, 16, 64, 255]
    );
    let mut wider = data.clone();
    wider[pos + 6] = 8;
    let image = decode(&wider).unwrap();
    assert_eq!(image.components[0].precision, 9);
    assert_eq!(image.components[0].samples, [0, 0, 32, 128, 511]);
    let mut strict = DecodeOptions::default();
    strict.require_reversible = true;
    assert!(decode_planar(&data, strict).is_err());
    for (index, byte) in [(3, 20), (5, 254), (6, 38), (7, 2), (9, 0), (11, 0), (17, 0)] {
        let mut bad = data.clone();
        bad[pos + index] = byte;
        assert!(decode(&bad).is_err(), "byte {index}");
    }
    // A component override takes precedence over the main default. A tile
    // default in turn takes precedence over both main-header markers.
    let mut specific = marker;
    specific[4..6].copy_from_slice(&0u16.to_be_bytes());
    specific[8..11].copy_from_slice(&[1, 0, 0]);
    let mut overrides = data.clone();
    overrides.splice(pos..pos, specific);
    assert_eq!(
        decode(&overrides).unwrap().components[0].samples,
        [0, 1, 64, 128, 255]
    );
    let sot = pos + 2 * marker.len();
    let length = &mut overrides[sot + 6..sot + 10];
    let psot = u32::from_be_bytes(length[..].try_into().unwrap());
    length.copy_from_slice(&(psot + marker.len() as u32).to_be_bytes());
    overrides.splice(sot + 12..sot + 12, marker);
    assert_eq!(
        decode(&overrides).unwrap().components[0].samples,
        [0, 0, 16, 64, 255]
    );
    data.splice(pos..pos, marker);
    assert!(decode(&data).is_err());
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_gamma_reference() {
    use std::{env, fs, path::PathBuf};
    let files = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").expect("ISO files directory"));
    let stream = fs::read(files.join("codestreams_extended/nlt1.j2k")).unwrap();
    let image = decode_planar(&stream, Default::default()).unwrap();
    assert_eq!(image.components.len(), 3);
    for (i, plane) in image.components.iter().enumerate() {
        let pgx = fs::read(files.join(format!("reference_extended/nlt1-{i}.pgx"))).unwrap();
        let samples = pgx.strip_prefix(b"PG ML +8 480 270\n").unwrap();
        assert_eq!(samples.len(), plane.samples.len());
        let mut differences = 0;
        for (&v, &expected) in plane.samples.iter().zip(samples) {
            let diff = v.abs_diff(u16::from(expected));
            assert!(diff <= 1);
            differences += usize::from(diff);
        }
        assert!(differences * 100 < samples.len() * 3);
    }
}

fn lut(depth: u8, bits: u8, points: &[u32]) -> Vec<u8> {
    let mut bytes = vec![255, 0x76, 0, 0, 255, 255, depth, 2];
    bytes.extend(((points.len() - 1) as u16).to_be_bytes());
    bytes.extend(0u32.to_be_bytes());
    bytes.extend(u32::MAX.to_be_bytes());
    bytes.push(bits);
    for &p in points {
        match bits {
            1..=8 => bytes.push(p as u8),
            9..=16 => bytes.extend((p as u16).to_be_bytes()),
            _ => bytes.extend(p.to_be_bytes()),
        }
    }
    let len = bytes.len() as u16 - 2;
    bytes[2..4].copy_from_slice(&len.to_be_bytes());
    bytes
}

fn stream(samples: &[u16], signed: bool, tile_width: u32, marker: &[u8]) -> Vec<u8> {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.signed = signed;
    opts.num_decomp_levels = 0;
    opts.tile_width = tile_width;
    let mut bytes = vec![];
    encode(samples, samples.len() as u32, 1, &opts, &mut bytes).unwrap();
    bytes[6..8].copy_from_slice(&0x8200u16.to_be_bytes());
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    bytes.splice(sot..sot, marker.iter().copied());
    bytes
}

#[test]
fn lut_clips_and_interpolates_signed_input_and_output() {
    // Domain [1/5,3/5] maps signed 8-bit samples -77..25 onto a triangle.
    for bits in [1, 8, 9, 16, 17, 32] {
        let mut marker = lut(0x89, bits, &[0, u32::MAX >> (32 - bits), 0]);
        marker[10..14].copy_from_slice(&(u32::MAX / 5).to_be_bytes());
        marker[14..18].copy_from_slice(&(u32::MAX / 5 * 3).to_be_bytes());
        let samples = [-128i16, -77, -60, -26, 8, 25, 127].map(|v| v as u16);
        let bytes = stream(&samples, true, 0, &marker);
        let plane = decode_planar(&bytes, Default::default())
            .unwrap()
            .components
            .remove(0);
        assert!(plane.signed);
        assert_eq!(plane.precision, 10);
        assert_eq!(
            plane.samples,
            [-512i16, -512, -171, 511, -171, -512, -512].map(|v| v as u16)
        );
        let mut strict = DecodeOptions::default();
        strict.require_reversible = true;
        assert!(decode_planar(&bytes, strict).is_err());
    }
}

#[test]
fn lut_output_width_and_identity_override() {
    let bytes = stream(&[0, 85, 255], false, 0, &lut(37, 32, &[0, u32::MAX]));
    assert!(jpeg2k::decode_planar32(&bytes, Default::default()).is_err());
    let image = jpeg2k::decode_planar64(&bytes, Default::default()).unwrap();
    let max = (1u64 << 38) - 1;
    assert_eq!(image.components[0].samples, [0, max / 3, max]);
    let mut bytes = stream(&[1, 2, 3, 4], false, 2, &lut(7, 8, &[255, 0]));
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    let identity = [255, 0x76, 0, 6, 0, 0, 7, 0];
    let len =
        u32::from_be_bytes(bytes[sot + 6..sot + 10].try_into().unwrap()) + identity.len() as u32;
    bytes[sot + 6..sot + 10].copy_from_slice(&len.to_be_bytes());
    bytes.splice(sot + 12..sot + 12, identity);
    assert_eq!(
        decode_planar(&bytes, Default::default())
            .unwrap()
            .components[0]
            .samples,
        [1, 2, 252, 251]
    );
    // Changing the inherited curve to 9 bits would leave the first tile
    // at 8 bits. A single native plane cannot report both layouts.
    let nlt = bytes.windows(2).position(|w| w == [255, 0x76]).unwrap();
    bytes[nlt + 6] = 8;
    assert!(decode_planar(&bytes, Default::default()).is_err());
}

#[test]
fn lut_follows_component_prediction() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.part2_transform = jpeg2k::ComponentTransform::PreviousFrame;
    let mut bytes = vec![];
    jpeg2k::encode_component_planes(vec![vec![10, 70], vec![20, 40]], 2, 1, 1, &opts, &mut bytes)
        .unwrap();
    bytes[6..8].copy_from_slice(&0x8300u16.to_be_bytes());
    let mut marker = lut(7, 8, &[255, 0]);
    marker[4..6].copy_from_slice(&1u16.to_be_bytes());
    let pos = bytes.windows(2).position(|w| w == [255, 0x78]).unwrap();
    bytes.splice(pos..pos, marker);
    let image = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(image.components[0].samples, [10, 70]);
    assert_eq!(image.components[1].samples, [235, 215]);
    // The DICOM Part 2 profile permits only Annex J extensions.
    assert!(jpeg2k::part2_component_count(&bytes).is_err());
}

#[test]
fn malformed_lut_markers() {
    let marker = lut(7, 7, &[0, 127]);
    for (index, value) in [
        (3, 18),
        (3, 20),
        (9, 0),
        (8, 32),
        (18, 0),
        (18, 33),
        (20, 128),
        (6, 38),
    ] {
        let mut bad = marker.clone();
        bad[index] = value;
        assert!(
            decode_planar(&stream(&[1], false, 0, &bad), Default::default()).is_err(),
            "index {index}"
        );
    }
    let mut empty_domain = marker;
    empty_domain[10..14].fill(255);
    for bad in [empty_domain, lut(7, 8, &[0; 257])] {
        assert!(decode_planar(&stream(&[1], false, 0, &bad), Default::default()).is_err());
    }
}

#[test]
fn signed_gamma_preserves_polarity() {
    let identity = [
        255, 0x76, 0, 21, 255, 255, 135, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    ];
    let samples = [-128i16, -100, -1, 0, 1, 100, 127].map(|v| v as u16);
    let image = decode_planar(&stream(&samples, true, 0, &identity), Default::default()).unwrap();
    assert_eq!(image.components[0].samples, samples);
}

#[test]
fn sign_magnitude_is_reversible_and_preserves_layout() {
    let mut opts = DecodeOptions::default();
    opts.require_reversible = true;
    let mut marker = [255, 0x76, 0, 6, 255, 255, 135, 3];
    let input = [-128i16, -127, -2, -1, 0, 1, 127].map(|v| v as u16);
    let output = decode_planar(&stream(&input, true, 0, &marker), opts).unwrap();
    let words = &output.components[0].samples;
    assert_eq!(*words, [-1i16, -2, -127, -128, 0, 1, 127].map(|v| v as u16));
    assert_eq!(
        decode_planar(&stream(words, true, 0, &marker), opts)
            .unwrap()
            .components[0]
            .samples,
        input
    );
    marker[6] = 7;
    assert!(decode_planar(&stream(&input, true, 0, &marker), opts).is_err());
    let unsigned = [0, 1, 127, 128, 255];
    assert_eq!(
        decode_planar(&stream(&unsigned, false, 0, &marker), opts)
            .unwrap()
            .components[0]
            .samples,
        unsigned
    );
}

fn lookup(precision: u8, values: Vec<u32>) -> jpeg2k::PointTransform {
    jpeg2k::PointTransform::Lookup {
        min: 0.,
        max: 1.,
        precision,
        values,
    }
}

#[test]
fn encode_sign_magnitude_wide_words() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.signed = true;
    opts.tile_width = 3;
    opts.point_transforms
        .insert(0, jpeg2k::PointTransform::SignMagnitude);
    let words = [0x80000000, 0x80000001, 0xffffffff, 0, 1, 0x7fffffff];
    let mut bytes = vec![];
    jpeg2k::encode_gray32(&words, 6, 1, &opts, &mut bytes).unwrap();
    let mut strict = DecodeOptions::default();
    strict.require_reversible = true;
    assert_eq!(
        jpeg2k::decode_planar32(&bytes, strict).unwrap().components[0].samples,
        words
    );
    let pos = bytes.windows(2).position(|v| v == [255, 0x76]).unwrap();
    assert_eq!(&bytes[pos..pos + 8], &[255, 0x76, 0, 6, 0, 0, 159, 3]);
    bytes.drain(pos..pos + 8);
    bytes[6..8].fill(0);
    assert_eq!(
        jpeg2k::decode_planar32(&bytes, strict).unwrap().components[0].samples,
        [0xffffffff, 0xfffffffe, 0x80000000, 0, 1, 0x7fffffff]
    );
}

#[test]
fn encode_monotone_tables_and_plateaus() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    for bits in [8, 16, 32] {
        let scale = (u32::MAX >> (32 - bits)) / 255;
        opts.point_transforms.insert(
            0,
            lookup(bits, vec![0, 85 * scale, 85 * scale, 255 * scale]),
        );
        let mut bytes = vec![];
        encode(&[0, 85, 255], 3, 1, &opts, &mut bytes).unwrap();
        assert_eq!(
            decode_planar(&bytes, Default::default())
                .unwrap()
                .components[0]
                .samples,
            [0, 85, 255]
        );
        let pos = bytes.windows(2).position(|v| v == [255, 0x76]).unwrap();
        let len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        bytes.drain(pos..pos + 2 + len);
        bytes[6..8].fill(0);
        assert_eq!(
            decode_planar(&bytes, Default::default())
                .unwrap()
                .components[0]
                .samples,
            [0, 85, 255]
        );
    }
}

#[test]
fn encode_gamma_and_table_on_separate_channels() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.multi_component_transform = true;
    opts.point_transforms.insert(
        0,
        jpeg2k::PointTransform::Gamma {
            exponent: 2.,
            slope: 1.,
            threshold: 0.,
            scale: 1.,
            offset: 0.,
        },
    );
    opts.point_transforms.insert(2, lookup(8, vec![255, 0]));
    let mut bytes = vec![];
    jpeg2k::encode_rgb(&[[128, 9, 17], [255, 11, 0]], 2, 1, &opts, &mut bytes).unwrap();
    let image = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(image.components[0].samples, [127, 255]);
    assert_eq!(image.components[1].samples, [9, 11]);
    assert_eq!(image.components[2].samples, [17, 0]);
}

#[test]
fn invalid_point_options_write_nothing() {
    use jpeg2k::PointTransform::*;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    for curve in [
        lookup(8, vec![0, 255, 0]),
        lookup(8, vec![0, 0]),
        lookup(8, vec![0, 256]),
        lookup(0, vec![0, 1]),
        lookup(32, (0..257).collect()),
        Gamma {
            exponent: f64::NAN,
            slope: 1.,
            threshold: 0.,
            scale: 1.,
            offset: 0.,
        },
        Gamma {
            exponent: 0.0000001,
            slope: 1.,
            threshold: 0.,
            scale: 1.,
            offset: 0.,
        },
        Lookup {
            min: 0.5,
            max: 0.5,
            precision: 1,
            values: vec![0, 1],
        },
    ] {
        opts.point_transforms.insert(0, curve);
        let mut bytes = vec![];
        assert!(encode(&[1], 1, 1, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
    opts.point_transforms.clear();
    opts.point_transforms.insert(1, SignMagnitude);
    let mut bytes = vec![];
    assert!(encode(&[1], 1, 1, &opts, &mut bytes).is_err());
    assert!(jpeg2k::encode_jp2_rgba(&[[1, 2, 3, 4]], 1, 1, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

// Substitute comments of the same length to inspect samples before inverse NLT.
// Skip packet data via Psot so marker-like bytes in the payload stay untouched.
fn disable_nlt(bytes: &mut [u8]) -> Vec<(Option<u16>, u16, u8)> {
    let mut markers = Vec::new();
    let mut tile = None;
    let mut end = 0;
    let mut i = 2;
    while i < bytes.len() {
        let word = |pos: usize| u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
        let code = word(i);
        if code == 0xffd9 {
            break;
        }
        if code == 0xff93 {
            assert!(end > i);
            i = end;
            continue;
        }
        let size = usize::from(word(i + 2));
        match code {
            0xff90 => {
                tile = Some(word(i + 4));
                end = i + u32::from_be_bytes(bytes[i + 6..i + 10].try_into().unwrap()) as usize;
            }
            0xff76 => {
                markers.push((tile, word(i + 4), bytes[i + 7]));
                bytes[i + 1] = 0x64;
            }
            _ => {}
        }
        i += 2 + size;
    }
    bytes[6] &= !2;
    if bytes[6] == 0x80 {
        bytes[6] = 0;
    }
    markers
}

#[test]
fn tile_override_replaces_or_cancels_inherited_curve() {
    use jpeg2k::{PacketHeaders::*, PointTransform::*};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.image_origin = (3, 1);
    opts.tile_origin = (1, 0);
    opts.tile_width = 6;
    opts.point_transforms.insert(0, lookup(8, vec![255, 0]));
    opts.tile_point_transforms.insert((1, 0), Identity);
    opts.tile_point_transforms.insert(
        (2, 0),
        Gamma {
            exponent: 2.,
            slope: 1.,
            threshold: 0.,
            scale: 1.,
            offset: 0.,
        },
    );
    for packing in [Inline, Main, TilePart] {
        opts.packet_headers = packing;
        let mut bytes = vec![];
        encode(&[128; 12], 12, 1, &opts, &mut bytes).unwrap();
        assert_eq!(&bytes[6..8], &[0x82, 0]);
        let image = decode_planar(&bytes, Default::default()).unwrap();
        assert_eq!(
            image.components[0].samples,
            [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 127, 127]
        );
        assert_eq!(
            disable_nlt(&mut bytes),
            [(None, 0, 2), (Some(1), 0, 0), (Some(2), 0, 1)]
        );
        let raw = decode_planar(&bytes, Default::default()).unwrap();
        assert_eq!(
            raw.components[0].samples,
            [127, 127, 127, 127, 128, 128, 128, 128, 128, 128, 64, 64]
        );
    }
}

#[test]
fn tile_curve_uses_component_grid() {
    let image = jpeg2k::PlanarImage {
        width: 12,
        height: 1,
        origin: (3, 1),
        components: vec![jpeg2k::ComponentPlane {
            width: 6,
            height: 1,
            precision: 8,
            signed: false,
            sampling: (2, 1),
            samples: vec![10, 20, 30, 40, 50, 60],
        }],
    };
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.image_origin = image.origin;
    opts.tile_origin = (1, 0);
    opts.tile_width = 6;
    opts.tile_point_transforms
        .insert((1, 0), lookup(8, vec![255, 0]));
    let mut bytes = vec![];
    jpeg2k::encode_planar(&image, &opts, &mut bytes).unwrap();
    assert_eq!(decode_planar(&bytes, Default::default()).unwrap(), image);
    assert_eq!(disable_nlt(&mut bytes), [(Some(1), 0, 2)]);
    let raw = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(raw.components[0].samples, [10, 20, 225, 215, 205, 60]);
}

#[test]
fn tile_curve_precedes_component_prediction() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.tile_width = 2;
    opts.part2_transform = jpeg2k::ComponentTransform::PreviousFrame;
    opts.tile_point_transforms
        .insert((1, 0), lookup(8, vec![255, 0]));
    let mut bytes = vec![];
    jpeg2k::encode_component_planes(vec![vec![10; 6], vec![20; 6]], 6, 1, 1, &opts, &mut bytes)
        .unwrap();
    assert_eq!(&bytes[6..8], &[0x83, 0]);
    let image = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(image.components[0].samples, [10; 6]);
    assert_eq!(image.components[1].samples, [20; 6]);
    assert_eq!(disable_nlt(&mut bytes), [(Some(1), 0, 2)]);
    let raw = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(raw.components[0].samples, [10, 10, 245, 245, 10, 10]);
    assert_eq!(raw.components[1].samples, [20; 6]);
}

#[test]
fn invalid_tile_options_write_nothing() {
    let mut opts = Jpeg2kOptions::default();
    let mut bytes = vec![];
    for key in [(1, 0), (0, 2)] {
        opts.tile_point_transforms
            .insert(key, jpeg2k::PointTransform::Identity);
        assert!(encode(&[1], 1, 1, &opts, &mut bytes).is_err());
        assert!(jpeg2k::encode_component_planes(
            vec![vec![1], vec![2]],
            1,
            1,
            1,
            &opts,
            &mut bytes
        )
        .is_err());
        opts.tile_point_transforms.clear();
    }
    opts.tile_point_transforms
        .insert((0, 0), jpeg2k::PointTransform::Identity);
    assert!(jpeg2k::encode_jp2_rgba(&[[1, 2, 3, 4]], 1, 1, &opts, &mut bytes).is_err());
    opts.high_throughput = true;
    assert!(jpeg2k::encode_jp2_rgba(&[[1, 2, 3, 4]], 1, 1, &opts, &mut bytes).is_err());
    #[cfg(not(feature = "htj2k"))]
    assert!(encode(&[1], 1, 1, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_sign_magnitude_float_words() {
    let samples: Vec<_> = (0..512)
        .map(|i| ((i as f32 - 255.) * 0.125).to_bits())
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.signed = true;
    opts.precision = 32;
    opts.num_decomp_levels = 2;
    opts.point_transforms
        .insert(0, jpeg2k::PointTransform::SignMagnitude);
    let mut encoded = Vec::new();
    jpeg2k::encode_gray32(&samples, 32, 16, &opts, &mut encoded).unwrap();
    assert_eq!(&encoded[6..8], &[0xc2, 0]);
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    decode.require_reversible = true;
    assert_eq!(
        jpeg2k::decode_gray32(&encoded, 32, 16, decode).unwrap().0,
        samples
    );
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_none() {
        return;
    }
    // OpenJPH maps signed PFM data to NLT type 3. Rows on disk run bottom-up.
    use std::{fs, process::Command};
    let dir = std::env::temp_dir().join(format!("rust-ht-nlt-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut pfm = b"Pf\n32 16\n-1.0\n".to_vec();
    for row in samples.chunks_exact(32).rev() {
        pfm.extend(row.iter().flat_map(|v| v.to_le_bytes()));
    }
    fs::write(dir.join("in.pfm"), &pfm).unwrap();
    fs::write(dir.join("rust.j2c"), &encoded).unwrap();
    assert!(Command::new("ojph_compress")
        .current_dir(&dir)
        .args([
            "-i",
            "in.pfm",
            "-o",
            "ref.j2c",
            "-reversible",
            "true",
            "-num_decomps",
            "2"
        ])
        .status()
        .unwrap()
        .success());
    let other = fs::read(dir.join("ref.j2c")).unwrap();
    assert_eq!(
        jpeg2k::decode_gray32(&other, 32, 16, decode).unwrap().0,
        samples
    );
    assert!(Command::new("ojph_expand")
        .current_dir(&dir)
        .args(["-i", "rust.j2c", "-o", "out.pfm"])
        .status()
        .unwrap()
        .success());
    let actual = fs::read(dir.join("out.pfm")).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert!(actual.ends_with(&pfm[pfm.len() - 4 * samples.len()..]));
}
