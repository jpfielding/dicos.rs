#![cfg(feature = "encode")]
use jpeg2k::{decode_planar, error::CodecError, Jpeg2kOptions, JpxFile};
use std::{borrow::Cow, env, fs, path::PathBuf};

fn append(file: &mut Vec<u8>, kind: &[u8; 4], bytes: &[u8]) {
    file.extend_from_slice(&(bytes.len() as u32 + 8).to_be_bytes());
    file.extend_from_slice(kind);
    file.extend_from_slice(bytes);
}

fn prefix() -> Vec<u8> {
    let mut file = Vec::new();
    append(&mut file, b"jP  ", b"\r\n\x87\n");
    append(&mut file, b"ftyp", b"jpx \0\0\0\0jpx ");
    file
}

fn table(entries: &[(u64, u32, u16)]) -> Vec<u8> {
    let mut list = (entries.len() as u16).to_be_bytes().to_vec();
    for &(offset, len, reference) in entries {
        list.extend_from_slice(&offset.to_be_bytes());
        list.extend_from_slice(&len.to_be_bytes());
        list.extend_from_slice(&reference.to_be_bytes());
    }
    let mut body = vec![];
    append(&mut body, b"flst", &list);
    body
}

fn references(locations: &[&str]) -> Vec<u8> {
    let mut body = (locations.len() as u16).to_be_bytes().to_vec();
    for location in locations {
        let mut entry = vec![0; 4];
        entry.extend_from_slice(location.as_bytes());
        entry.push(0);
        append(&mut body, b"url ", &entry);
    }
    body
}

#[test]
fn indexes_mixed_storage_and_checks_all_ranges() {
    let mut bytes = prefix();
    let start = bytes.len() as u64 + 8;
    append(&mut bytes, b"mdat", b"\xff\xd9\xff\x4f");
    append(&mut bytes, b"jp2c", b"\xff\x4f\x01");
    append(
        &mut bytes,
        b"ftbl",
        &table(&[(start + 2, 2, 0), (start, 2, 0)]),
    );
    append(&mut bytes, b"ftbl", &table(&[(start + 2, 2, 0); 3]));
    append(&mut bytes, b"ftbl", &table(&[(0, 2, 1)]));
    append(&mut bytes, b"ftbl", &table(&[(u64::MAX, 2, 0)]));
    append(&mut bytes, b"ftbl", &table(&[(start + 2, u32::MAX, 0)]));
    append(&mut bytes, b"ftbl", &table(&[]));
    append(&mut bytes, b"dtbl", &references(&["other.j2k"]));
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.codestream_count(), 7);
    assert!(matches!(file.codestream(0, 3).unwrap(), Cow::Borrowed(_)));
    assert_eq!(file.codestream(1, 4).unwrap().as_ref(), b"\xff\x4f\xff\xd9");
    assert!(file.codestream(0, 2).is_err());
    assert!(file.codestream(1, 3).is_err());
    assert!(file.codestream(2, 5).is_err());
    assert!(matches!(
        file.codestream(3, 100),
        Err(CodecError::Unsupported(_))
    ));
    for i in 4..=7 {
        assert!(file.codestream(i, usize::MAX).is_err());
    }
    assert!(JpxFile::parse(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn external_fragments_use_the_selected_resource_and_shared_budget() {
    let mut bytes = prefix();
    let offset = (bytes.len() + 8) as u64;
    append(&mut bytes, b"mdat", &[0x4f]);
    append(
        &mut bytes,
        b"ftbl",
        &table(&[(2, 1, 2), (offset, 1, 0), (1, 2, 1)]),
    );
    append(&mut bytes, b"ftbl", &table(&[(2, 4, 2)]));
    append(&mut bytes, b"ftbl", &table(&[(0, 2, 3)]));
    append(
        &mut bytes,
        b"dtbl",
        &references(&["α.dat", "file:///unused.bin"]),
    );
    let mut file = JpxFile::parse(&bytes).unwrap();
    assert!(file.data_references().eq(["α.dat", "file:///unused.bin"]));
    let data = b"..\xff\x4f\xff\xd9";
    file.resolve_references(|url| (url == "file:///unused.bin").then_some(data));
    assert!(matches!(
        file.codestream(0, 4),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(file.codestream(1, 4).unwrap(), Cow::Borrowed(_)));
    assert!(matches!(
        file.codestream(2, 4),
        Err(CodecError::InvalidData(_))
    ));
    file.resolve_references(|url| match url {
        "α.dat" => Some(b".\xff\xd9"),
        "file:///unused.bin" => Some(data),
        _ => None,
    });
    assert_eq!(file.codestream(0, 4).unwrap().as_ref(), &data[2..]);
    assert!(file.codestream(0, 3).is_err());
    file.resolve_references(|_| Some(b"..\xff"));
    assert!(file.codestream(1, 4).is_err());
    file.resolve_references(|_| None);
    assert!(matches!(
        file.codestream(1, 4),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn data_tables_require_exact_counts_and_version_zero_utf8_urls() {
    let mut bytes = prefix();
    append(&mut bytes, b"jp2c", b"\xff\x4f");
    let valid = references(&["a.b"]);
    // Count, box type, version, flags, UTF-8, interior NUL and missing terminator.
    for (index, replacement) in [
        (1, 0),
        (1, 2),
        (6, b'x'),
        (10, 1),
        (13, 1),
        (14, 255),
        (15, 0),
        (17, 1),
    ] {
        let mut bad = valid.clone();
        bad[index] = replacement;
        let mut input = bytes.clone();
        append(&mut input, b"dtbl", &bad);
        assert!(JpxFile::parse(&input).is_err(), "byte {index}");
    }
    append(&mut bytes, b"dtbl", &references(&[]));
    assert_eq!(JpxFile::parse(&bytes).unwrap().data_references().len(), 0);
    append(&mut bytes, b"dtbl", &valid);
    assert!(JpxFile::parse(&bytes).is_err());
}

#[test]
fn binary32_restores_sign_subnormals_and_special_values() {
    let words = [
        0x80000000, 1, 0x80000001, 0x7f800000, 0xff800000, 0x7fc00123, 0x3f800000,
    ];
    let mut options = Jpeg2kOptions::default();
    options.precision = 32;
    options.signed = true;
    options
        .point_transforms
        .insert(0, jpeg2k::PointTransform::SignMagnitude);
    let mut stream = vec![];
    jpeg2k::encode_gray32(&words, 7, 1, &options, &mut stream).unwrap();
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        b"\0\0\0\x01\0\0\0\x07\0\x01\x9f\x07\0\0",
    );
    append(&mut header, b"colr", b"\x01\0\0\0\0\0\x11");
    append(&mut header, b"pxfm", b"\0\x01\0\0\x40\x17");
    let mut bytes = prefix();
    append(&mut bytes, b"jp2h", &header);
    let end = bytes.len();
    append(&mut bytes, b"jp2c", &stream);
    let im = JpxFile::parse(&bytes)
        .unwrap()
        .decode_float32(stream.len(), Default::default())
        .unwrap();
    assert!(im.components[0]
        .samples
        .iter()
        .map(|n| n.to_bits())
        .eq(words));
    for (pos, value) in [(end - 1, 30), (end - 3, 1), (end - 5, 2), (end - 2, 0)] {
        let mut bad = bytes.clone();
        bad[pos] = value;
        assert!(JpxFile::parse(&bad)
            .unwrap()
            .decode_float32(bytes.len(), Default::default())
            .is_err());
    }

    // Register a second copy of the same codestream in the same layer.
    // The two channels must preserve every bit, even for NaNs.
    let mut paired = prefix();
    append(&mut paired, b"jp2h", &header[..header.len() - 14]);
    let mut layer = registration(&[0, 1, 0, 1, 0, 1, 1, 1, 0, 0, 0, 0, 1, 1, 0, 0], 17);
    append(&mut layer, b"pxfm", &[0, 2, 0, 0, 0x40, 23, 0, 1, 0x40, 23]);
    append(&mut paired, b"jplh", &layer);
    for _ in 0..2 {
        append(&mut paired, b"jp2c", &stream);
    }
    let file = JpxFile::parse(&paired).unwrap();
    let image = file
        .decode_float32(2 * stream.len(), Default::default())
        .unwrap();
    assert_eq!(image.components.len(), 2);
    for plane in image.components {
        assert!(plane.samples.into_iter().map(f32::to_bits).eq(words));
    }

    // Move the format to an external layer header and store image data
    // in a different resource. Swap the first layer for an unrelated stream.
    let mut external = prefix();
    append(&mut external, b"jp2h", &header[..header.len() - 14]);
    append(&mut external, b"jplh", &[]);
    let mut layer = vec![];
    let mut reference = b"pxfm".to_vec();
    reference.extend(table(&[(1, 6, 2)]));
    append(&mut layer, b"cref", &reference);
    append(&mut external, b"jplh", &layer);
    append(&mut external, b"jp2c", b"\xff\x4f");
    append(
        &mut external,
        b"ftbl",
        &table(&[(0, stream.len() as u32, 1)]),
    );
    append(&mut external, b"dtbl", &references(&["pixels", "format"]));
    let mut file = JpxFile::parse(&external).unwrap();
    file.resolve_references(|url| match url {
        "pixels" => Some(&stream),
        "format" => Some(b".\0\x01\0\0\x40\x17"),
        _ => None,
    });
    assert!(file.decode_float32(usize::MAX, Default::default()).is_err());
    assert!(file
        .decode_layer_float32(1, stream.len() + 5, Default::default())
        .is_err());
    let layer = file
        .decode_layer_float32(1, stream.len() + 6, Default::default())
        .unwrap();
    assert!(layer.components[0]
        .samples
        .iter()
        .map(|v| v.to_bits())
        .eq(words));
    assert!(file
        .decode_layer_rgba(1, stream.len() + 6, Default::default())
        .is_err());
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_jpx_layers_and_floating_point() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    for name in ["multi_img", "reboxing", "float"] {
        let bytes = fs::read(root.join(format!("testfiles_jpx/{name}.jpx"))).unwrap();
        let file = JpxFile::parse(&bytes).unwrap();
        assert_eq!(file.codestream_count(), if name == "float" { 1 } else { 2 });
        for i in 0..file.codestream_count() {
            let stream = file.codestream(i, bytes.len()).unwrap();
            assert_eq!(matches!(stream, Cow::Owned(_)), name == "reboxing");
            // The ISO TIFFs are uncompressed and the strips are contiguous.
            // Offsets and channel counts were checked with tiffdump.
            if name == "float" {
                let image = file
                    .decode_float32(bytes.len(), Default::default())
                    .unwrap();
                assert_eq!(
                    (image.width, image.height, image.components.len()),
                    (539, 359, 3)
                );
                let tiff = fs::read(root.join("reference_jpx/float.tif")).unwrap();
                let mut squared = 0.;
                let n = 539 * 359 * 3;
                for (j, word) in tiff[158..158 + 4 * n].chunks_exact(4).enumerate() {
                    let expected = f32::from_le_bytes(word.try_into().unwrap());
                    let difference = image.components[j % 3].samples[j / 3] - expected;
                    // Regression bounds for this irreversible stream.
                    assert!(difference.abs() < 0.005);
                    squared += f64::from(difference).powi(2);
                }
                assert!((squared / n as f64).sqrt() < 0.00025);
                continue;
            }
            let rgba = file
                .decode_layer_rgba(i, bytes.len(), Default::default())
                .unwrap();
            if name == "reboxing" && i == 1 {
                // H.2 provides no independent TIFF for the second layer.
                let native = decode_planar(&stream, Default::default()).unwrap();
                assert_eq!(
                    (native.width, native.height, native.components.len()),
                    (240, 135, 1)
                );
                assert_eq!(rgba.len(), 240 * 135);
                for (pixel, v) in rgba.iter().zip(&native.components[0].samples) {
                    assert_eq!(*pixel, [*v, *v, *v, 255]);
                }
                assert!(file
                    .decode_layer_rgba(i, stream.len(), Default::default())
                    .is_err());
                continue;
            }
            let (file_name, start, channels) = if name == "multi_img" {
                (format!("multi_img-{i}.tif"), 8, 4)
            } else {
                ("reboxing.tif".into(), 158, 3)
            };
            let tiff = fs::read(root.join("reference_jpx").join(file_name)).unwrap();
            assert_eq!(rgba.len(), 480 * 270);
            for (pixel, reference) in rgba
                .iter()
                .zip(tiff[start..start + 480 * 270 * channels].chunks_exact(channels))
            {
                assert_eq!(pixel[3], 255);
                for c in 0..3 {
                    assert!(pixel[c].abs_diff(reference[c].into()) <= 1);
                }
            }
        }
    }
}

fn mono(file: &mut Vec<u8>, width: u32, samples: &[u16]) -> usize {
    mono_at(file, width, samples, (0, 0))
}

fn mono_at(file: &mut Vec<u8>, width: u32, samples: &[u16], origin: (u32, u32)) -> usize {
    let height = samples.len() as u32 / width;
    let mut header = vec![];
    let mut ihdr = height.to_be_bytes().to_vec();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend([0, 1, 7, 7, 0, 0]);
    append(&mut header, b"ihdr", &ihdr);
    append(file, b"jpch", &header);
    let mut options = Jpeg2kOptions::default();
    options.image_origin = origin;
    options.precision = 8;
    let mut stream = vec![];
    jpeg2k::encode(samples, width, height, &options, &mut stream).unwrap();
    append(file, b"jp2c", &stream);
    stream.len()
}

fn registration(body: &[u8], color: u8) -> Vec<u8> {
    let mut layer = vec![];
    append(&mut layer, b"creg", body);
    let mut group = vec![];
    append(&mut group, b"colr", &[1, 0, 0, 0, 0, 0, color]);
    append(&mut layer, b"cgrp", &group);
    layer
}

#[test]
fn registration_uses_layer_order_intersection_and_fractional_offsets() {
    let mut bytes = prefix();
    let len0 = mono(&mut bytes, 4, &[10, 11, 12, 13, 14, 15, 16, 17]);
    let len1 = mono(&mut bytes, 2, &[20, 21, 22, 23]);
    let len2 = mono(&mut bytes, 3, &[30, 31, 32]);
    let len = len0 + len1 + len2;
    // Red is stream 2, replicated twice vertically. Blue has 1.5x
    // horizontal spacing and a half-pixel offset. Green sets the height.
    let grid = [
        0, 2, 0, 2, 0, 2, 2, 4, 0, 0, 0, 0, 2, 2, 0, 0, 0, 1, 3, 2, 1, 0,
    ];
    append(&mut bytes, b"jplh", &registration(&grid, 16));
    append(
        &mut bytes,
        b"jplh",
        &registration(&[0, 2, 0, 1, 0, 1, 3, 1, 1, 0], 17),
    );
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!((file.layer_count(), file.codestream_count()), (2, 3));
    assert_eq!(file.layer_dimensions(0, 0).unwrap(), (3, 2));
    assert_eq!(file.layer_dimensions(1, len1).unwrap(), (4, 2));
    let rgba = file.decode_layer_rgba(0, len, Default::default()).unwrap();
    assert_eq!(
        rgba,
        [
            [30, 10, 20, 255],
            [31, 11, 20, 255],
            [32, 12, 21, 255],
            [30, 14, 22, 255],
            [31, 15, 22, 255],
            [32, 16, 23, 255]
        ]
    );
    let gray = file.decode_layer_rgba(1, len1, Default::default()).unwrap();
    assert_eq!(
        gray,
        [20, 20, 21, 21, 22, 22, 23, 23].map(|v| [v, v, v, 255])
    );
    assert!(file
        .decode_layer_rgba(0, len - 1, Default::default())
        .is_err());
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.max_samples = Some(23);
    assert!(file.decode_layer_rgba(0, len, opts).is_err());
    opts.max_samples = Some(24);
    assert_eq!(file.decode_layer_rgba(0, len, opts).unwrap(), rgba);
    assert!(file.layer_dimensions(2, len).is_err());
}

#[test]
fn registration_shares_native_sample_budget_and_checks_offsets() {
    let mut base = prefix();
    for value in [42, 61, 79] {
        mono(&mut base, 4, &[value; 16]);
    }
    let grid = [
        0, 2, 0, 2, 0, 0, 1, 1, 0, 0, 0, 1, 1, 1, 0, 0, 0, 2, 1, 1, 0, 0,
    ];
    let mut bytes = base.clone();
    append(&mut bytes, b"jplh", &registration(&grid, 16));
    let file = JpxFile::parse(&bytes).unwrap();
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.max_samples = Some(47);
    assert!(file.decode_layer_rgba(0, bytes.len(), opts).is_err());
    opts.max_samples = Some(48);
    assert_eq!(
        file.decode_layer_rgba(0, bytes.len(), opts).unwrap(),
        [[42, 61, 79, 255]; 4]
    );
    for (offset, value) in [(1, 0), (3, 0), (5, 3), (6, 0), (7, 0), (8, 2), (9, 2)] {
        let mut bad = base.clone();
        let mut entry = grid;
        entry[offset] = value;
        append(&mut bad, b"jplh", &registration(&entry, 16));
        let file = JpxFile::parse(&bad).unwrap();
        assert!(file.layer_dimensions(0, bad.len()).is_err());
    }
    for n in [0, 4, 9, 21] {
        let mut bad = base.clone();
        append(&mut bad, b"jplh", &registration(&grid[..n], 16));
        assert!(JpxFile::parse(&bad)
            .unwrap()
            .layer_dimensions(0, bad.len())
            .is_err());
    }
    append(&mut bytes, b"jplh", &[]);
    assert!(JpxFile::parse(&bytes).is_err());
    for kind in [b"jp2h", b"jpch"] {
        let mut bad = base.clone();
        append(&mut bad, kind, &registration(&grid, 16));
        assert!(JpxFile::parse(&bad).is_err());
    }
}

fn group(count: u32, hint: u32) -> Vec<u8> {
    let mut body = vec![];
    let info = [count, hint].map(u32::to_be_bytes).concat();
    append(&mut body, b"j2ci", &info);
    body
}

fn extension(repeats: u32, streams: u32, layers: u32) -> Vec<u8> {
    let mut body = vec![];
    let info = [repeats, streams, layers, 0, 0]
        .map(u32::to_be_bytes)
        .concat();
    append(&mut body, b"jlxi", &info);
    body
}

fn composition(bytes: &mut Vec<u8>) {
    let mut body = vec![];
    append(&mut body, b"copt", &[0, 0, 1, 14, 0, 0, 1, 224, 0]);
    append(bytes, b"comp", &body);
}

#[test]
fn nested_group_order_counts_stride_and_final_exception() {
    let mut base = prefix();
    append(&mut base, b"jp2c", b"\xff\x4fA");
    let start = base.len() as u64 + 8;
    append(&mut base, b"mdat", b"\xff\x4fC");
    let mut nested = group(2, 11);
    append(&mut nested, b"jp2c", b"\xff\x4fB");
    append(&mut nested, b"ftbl", &table(&[(start, 3, 0)]));
    append(&mut nested, b"free", &[]);
    let stride = (1 << 26) | (nested.len() + 8) as u32;
    let mut outer = group(3, stride);
    append(&mut outer, b"j2cx", &nested);
    append(&mut outer, b"jp2c", b"\xff\x4fD");
    append(&mut outer, b"mdat", &[0; 4]);
    let mut file = base.clone();
    append(&mut file, b"j2cx", &outer);
    let parsed = JpxFile::parse(&file).unwrap();
    assert_eq!(parsed.codestream_count(), 4);
    assert_eq!(parsed.layer_count(), 1);
    for i in (0..4).rev() {
        assert_eq!(
            parsed.codestream(i, 3).unwrap().as_ref(),
            [255, 79, b'A' + i as u8]
        );
    }
    for (count, hint) in [
        (0, stride),
        (2, stride),
        (u32::MAX, stride),
        (3, stride - 1),
        (3, stride ^ (1 << 26)),
    ] {
        let mut bad = base.clone();
        let mut body = group(count, hint);
        body.extend_from_slice(&outer[16..]);
        append(&mut bad, b"j2cx", &body);
        assert!(JpxFile::parse(&bad).is_err());
    }
    let mut bad = prefix();
    append(&mut bad, b"j2cx", &outer);
    assert!(JpxFile::parse(&bad).is_err());
    // Assemble the nesting in linear time. Each wrapper contributes an
    // eight-byte header and a sixteen-byte info box around the child.
    let mut deep = base.clone();
    let info = group(1, 0);
    for depth in (1..=4096u32).rev() {
        deep.extend((24 * depth + 11).to_be_bytes());
        deep.extend(b"j2cx");
        deep.extend(&info);
    }
    append(&mut deep, b"jp2c", b"\xff\x4fZ");
    let parsed = JpxFile::parse(&deep).unwrap();
    assert_eq!(parsed.codestream(1, 3).unwrap().as_ref(), b"\xff\x4fZ");
    append(&mut file, b"jp2c", b"\xff\x4fE");
    assert!(JpxFile::parse(&file).is_err());
    for kind in [b"free", b"mdat", b"j2ci", b"jpch"] {
        let mut bad = base.clone();
        let mut body = group(1, 0);
        append(&mut body, kind, &[]);
        append(&mut body, b"jp2c", b"\xff\x4f");
        append(&mut bad, b"j2cx", &body);
        assert!(JpxFile::parse(&bad).is_err());
    }
}

#[test]
fn repeated_registration_keeps_global_sources_and_moves_local_sources() {
    let mut bytes = prefix();
    mono(&mut bytes, 1, &[10]);
    append(
        &mut bytes,
        b"jplh",
        &registration(&[0, 1, 0, 1, 0, 0, 1, 1, 0, 0], 17),
    );
    composition(&mut bytes);
    let mut streams = group(6, 0);
    for value in [20, 30, 40, 50, 60, 70] {
        let mut raw = vec![];
        let mut options = Jpeg2kOptions::default();
        options.precision = 8;
        jpeg2k::encode(&[value], 1, 1, &options, &mut raw).unwrap();
        append(&mut streams, b"jp2c", &raw);
    }
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 7, 7, 0, 0],
    );
    // Two extension groups use the same local identifiers. The final
    // group's repetition count is inferred from the remaining streams.
    for repeat in [1, 0] {
        let mut ext = extension(repeat, 2, 1);
        append(&mut ext, b"jpch", &header);
        append(&mut ext, b"jpch", &header);
        append(
            &mut ext,
            b"jplh",
            &registration(
                &[
                    0, 1, 0, 1, 0, 2, 1, 1, 0, 0, 0, 0, 1, 1, 0, 0, 0, 1, 1, 1, 0, 0,
                ],
                16,
            ),
        );
        append(&mut bytes, b"jclx", &ext);
    }
    append(&mut bytes, b"j2cx", &streams);
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!((file.codestream_count(), file.layer_count()), (7, 4));
    for (i, expected) in [
        [10, 10, 10, 255],
        [30, 10, 20, 255],
        [50, 10, 40, 255],
        [70, 10, 60, 255],
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            file.decode_layer_rgba(i, bytes.len(), Default::default())
                .unwrap(),
            [*expected]
        );
    }
    assert!(file.layer_dimensions(4, 0).is_err());
}

#[test]
fn compact_repetitions_check_counts_without_expansion() {
    let mut bytes = prefix();
    mono(&mut bytes, 1, &[66]);
    let global = registration(&[0, 1, 0, 1, 0, 0, 1, 1, 0, 0], 17);
    append(&mut bytes, b"jplh", &global);
    composition(&mut bytes);
    for (n, c, l) in [(0, 0, 1), (3, 1, 1), (1, 0, 0), (1, 0, 2)] {
        let mut bad = bytes.clone();
        let mut ext = extension(n, c, l);
        append(&mut ext, b"jplh", &global);
        append(&mut bad, b"jclx", &ext);
        assert!(JpxFile::parse(&bad).is_err());
    }
    let mut ext = extension(1_000_000_000, 0, 1);
    append(&mut ext, b"jplh", &global);
    append(&mut bytes, b"jclx", &ext);
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.layer_count(), 1_000_000_001);
    assert_eq!(
        file.decode_layer_rgba(1_000_000_000, bytes.len(), Default::default())
            .unwrap(),
        [[66, 66, 66, 255]]
    );
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn grouped_iso_images_match_original_layers() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let original = fs::read(root.join("testfiles_jpx/multi_img.jpx")).unwrap();
    let file = JpxFile::parse(&original).unwrap();
    let first = file.codestream(0, original.len()).unwrap();
    let second = file.codestream(1, original.len()).unwrap();
    // ISO multi_img declares a shared JP2 header and empty per-image headers.
    let mut bytes = original[..118].to_vec();
    composition(&mut bytes);
    append(&mut bytes, b"jp2c", &first);
    let mut ext = extension(0, 1, 1);
    append(&mut ext, b"jpch", &[]);
    append(&mut ext, b"jplh", &[]);
    append(&mut bytes, b"jclx", &ext);
    let mut body = group(2, 0);
    append(&mut body, b"jp2c", &second);
    append(&mut body, b"jp2c", &first);
    append(&mut bytes, b"j2cx", &body);
    let grouped = JpxFile::parse(&bytes).unwrap();
    assert_eq!(grouped.layer_count(), 3);
    for i in [2, 1, 0] {
        assert_eq!(grouped.layer_dimensions(i, 0).unwrap(), (480, 270));
        let stream = file.codestream(i % 2, original.len()).unwrap();
        let rgba = grouped
            .decode_layer_rgba(i, stream.len(), Default::default())
            .unwrap();
        assert!(
            rgba == file
                .decode_layer_rgba(i % 2, stream.len(), Default::default())
                .unwrap()
        );
    }
}

#[test]
fn opacity_overrides_default_layout_and_uses_registered_alpha() {
    let mut bytes = prefix();
    let mut defaults = vec![];
    // Inherited definitions would select the first plane as alpha.
    append(
        &mut defaults,
        b"cdef",
        &[0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1],
    );
    append(&mut bytes, b"jp2h", &defaults);
    mono(&mut bytes, 3, &[32, 0, 255]);
    mono(&mut bytes, 3, &[64, 0, 255]);
    for mode in [0, 1] {
        let mut layer = registration(&[0, 1, 0, 1, 0, 0, 1, 1, 0, 0, 0, 1, 1, 1, 0, 0], 17);
        append(&mut layer, b"opct", &[mode]);
        append(&mut bytes, b"jplh", &layer);
    }
    let file = JpxFile::parse(&bytes).unwrap();
    for (i, v) in [32, 128].into_iter().enumerate() {
        assert_eq!(
            file.decode_layer_rgba(i, bytes.len(), Default::default())
                .unwrap(),
            [[v, v, v, 64], [0; 4], [255; 4]]
        );
    }
}

#[test]
fn chroma_key_matches_after_palette_lookup_before_conversion() {
    let mut bytes = prefix();
    let mut defaults = vec![];
    append(&mut defaults, b"colr", &[1, 0, 0, 0, 0, 0, 18]);
    // Two sYCC entries differ by one 10-bit Cr unit.
    append(
        &mut defaults,
        b"pclr",
        &[0, 2, 3, 7, 7, 9, 80, 128, 2, 0, 80, 128, 2, 1],
    );
    append(
        &mut defaults,
        b"cmap",
        &[0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2],
    );
    append(&mut bytes, b"jp2h", &defaults);
    mono(&mut bytes, 2, &[0, 1]);
    let mut layer = vec![];
    append(&mut layer, b"opct", &[2, 3, 80, 128, 2, 0]);
    append(&mut bytes, b"jplh", &layer);
    let file = JpxFile::parse(&bytes).unwrap();
    let pixels = file
        .decode_layer_rgba(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!([pixels[0][3], pixels[1][3]], [0, 1023]);
}

#[test]
fn cmyk_layer_with_separately_registered_opacity() {
    let mut bytes = prefix();
    let mut grid = vec![0, 1, 0, 1];
    for (i, samples) in [[255, 0], [0, 0], [0, 0], [0, 255], [50, 100]]
        .iter()
        .enumerate()
    {
        mono(&mut bytes, 2, samples);
        grid.extend([0, i as u8, 1, 1, 0, 0]);
    }
    let mut layer = registration(&grid, 12);
    append(&mut layer, b"opct", &[0]);
    append(&mut bytes, b"jplh", &layer);
    let file = JpxFile::parse(&bytes).unwrap();
    let pixels = file
        .decode_layer_rgba(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(pixels, [[0, 255, 255, 50], [0, 0, 0, 100]]);
}

#[test]
fn cmyk_key_compares_black_before_rgb_conversion() {
    let mut bytes = prefix();
    let mut defaults = vec![];
    append(&mut defaults, b"colr", &[1, 0, 0, 0, 0, 0, 12]);
    // Both entries render black, but only the first matches the native key.
    append(
        &mut defaults,
        b"pclr",
        &[0, 2, 4, 7, 7, 7, 7, 255, 255, 255, 0, 255, 255, 255, 1],
    );
    let map: Vec<_> = (0..4).flat_map(|i| [0, 0, 1, i]).collect();
    append(&mut defaults, b"cmap", &map);
    append(&mut bytes, b"jp2h", &defaults);
    mono(&mut bytes, 2, &[0, 1]);
    let mut layer = vec![];
    append(&mut layer, b"opct", &[2, 4, 255, 255, 255, 0]);
    append(&mut bytes, b"jplh", &layer);
    let file = JpxFile::parse(&bytes).unwrap();
    let pixels = file
        .decode_layer_rgba(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(pixels, [[0, 0, 0, 0], [0, 0, 0, 255]]);
}

#[test]
fn opacity_requires_one_valid_layer_layout() {
    let mut base = prefix();
    mono(&mut base, 2, &[17, 18]);
    let mut group = vec![];
    append(&mut group, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    let render = |key: &[u8]| {
        let mut bytes = base.clone();
        let mut layer = vec![];
        append(&mut layer, b"cgrp", &group);
        append(&mut layer, b"opct", key);
        append(&mut bytes, b"jplh", &layer);
        JpxFile::parse(&bytes)?.decode_layer_rgba(0, bytes.len(), Default::default())
    };
    assert_eq!(
        render(&[2, 1, 17]).unwrap(),
        [[17, 17, 17, 0], [18, 18, 18, 255]]
    );
    for bad in [
        &[][..],
        &[0],
        &[1],
        &[2],
        &[2, 1],
        &[2, 1, 17, 0],
        &[2, 2, 17, 18],
        &[3],
    ] {
        assert!(render(bad).is_err(), "{bad:?}");
    }
    for kind in [b"opct", b"cdef"] {
        let mut bytes = base.clone();
        let mut layer = vec![];
        append(&mut layer, b"opct", &[2, 1, 17]);
        append(&mut layer, kind, &[2, 1, 17]);
        append(&mut bytes, b"jplh", &layer);
        assert!(JpxFile::parse(&bytes).is_err());
    }
    for kind in [b"jpch", b"jp2h"] {
        let mut bytes = base.clone();
        let mut header = vec![];
        append(&mut header, b"opct", &[2, 1, 17]);
        append(&mut bytes, kind, &header);
        assert!(JpxFile::parse(&bytes).is_err());
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn referenced_key_on_iso_rgb_image() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let original = fs::read(root.join("testfiles_jpx/multi_img.jpx")).unwrap();
    let file = JpxFile::parse(&original).unwrap();
    let stream = file.codestream(0, original.len()).unwrap();
    let mut expected = file
        .decode_layer_rgba(0, stream.len(), Default::default())
        .unwrap();
    let [r, g, b, _] = expected[0];
    for pixel in &mut expected {
        if pixel[..3] == [r, g, b] {
            pixel[3] = 0;
        }
    }
    assert!(expected.iter().any(|p| p[3] == 255));

    // Replace the first empty jplh in memory. The original has no opacity box.
    let mut bytes = original[..110].to_vec();
    let offset = bytes.len() as u64 + 8;
    append(&mut bytes, b"free", &[2, 3, r as u8, g as u8, b as u8]);
    let mut reference = b"opct".to_vec();
    reference.extend(table(&[(offset, 5, 0)]));
    let mut layer = vec![];
    append(&mut layer, b"cref", &reference);
    append(&mut bytes, b"jplh", &layer);
    append(&mut bytes, b"jp2c", &stream);
    let keyed = JpxFile::parse(&bytes).unwrap();
    assert!(keyed
        .decode_layer_rgba(0, stream.len() + 4, Default::default())
        .is_err());
    let actual = keyed
        .decode_layer_rgba(0, stream.len() + 5, Default::default())
        .unwrap();
    assert_eq!(actual.len(), expected.len());
    for (pixel, reference) in actual.iter().zip(expected) {
        assert_eq!(*pixel, reference);
    }
}

fn instructions(comp: &mut Vec<u8>, flags: u16, repeat: u16, tick: u32, words: &[u32]) {
    let mut bytes = flags.to_be_bytes().to_vec();
    bytes.extend(repeat.to_be_bytes());
    bytes.extend(tick.to_be_bytes());
    bytes.extend(words.iter().flat_map(|v| v.to_be_bytes()));
    append(comp, b"inst", &bytes);
}

fn gray_animation(width: u8, height: u8, build: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut bytes = prefix();
    let mut header = vec![];
    append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    append(&mut bytes, b"jp2h", &header);
    let mut comp = vec![];
    append(&mut comp, b"copt", &[0, 0, 0, height, 0, 0, 0, width, 255]);
    build(&mut comp);
    append(&mut bytes, b"comp", &comp);
    bytes
}

#[test]
fn composition_reuses_original_layer_and_restores_whole_frame() {
    const KEEP: u32 = 1 << 31;
    let mut bytes = gray_animation(3, 1, |comp| {
        instructions(
            comp,
            9,
            0,
            5,
            &[
                0,
                0,
                KEEP + 2,
                3, // persistent base, reused three instructions later
                1,
                0,
                KEEP,
                0, // start temporary frame
                2,
                0,
                3,
                0, // finish it
                2,
                0,
                0x7fff_ffff,
                0,
            ],
        );
    });
    for value in [10, 20, 30] {
        mono(&mut bytes, 1, &[value]);
    }
    let file = JpxFile::parse(&bytes).unwrap();
    let mut frames = file
        .animation(bytes.len(), 4, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(frames.dimensions(), (3, 1));
    assert_eq!(frames.repetitions(), None);
    let pixel = |v: u16| [v * 257, v * 257, v * 257, 65535];
    for (expected, ms) in [
        ([pixel(10), [0; 4], [0; 4]], Some(10)),
        ([pixel(10), pixel(20), pixel(30)], Some(15)),
        ([pixel(10), [0; 4], pixel(10)], None),
    ] {
        let frame = frames.next().unwrap().unwrap();
        assert_eq!(frame.pixels, expected);
        assert_eq!(frame.duration.map(|d| d.as_millis()), ms);
    }
    assert!(frames.next().is_none());
}

#[test]
fn composition_crops_then_rotates_mirrors_scales_and_clips() {
    let mut bytes = gray_animation(4, 2, |comp| {
        instructions(comp, 0x33, 0, 0, &[1, 0, 4, 2, 1, 0, 2, 2, 18]);
    });
    mono(&mut bytes, 3, &[9, 1, 2, 9, 3, 4]);
    let file = JpxFile::parse(&bytes).unwrap();
    let frame = file
        .animation(bytes.len(), 1, Default::default())
        .unwrap()
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(frame.duration, Some(std::time::Duration::ZERO));
    assert_eq!(
        frame.pixels.iter().map(|p| p[0] / 257).collect::<Vec<_>>(),
        [0, 1, 1, 3, 0, 2, 2, 4]
    );
}

#[test]
fn composition_blends_registered_opacity_over_background() {
    let mut bytes = gray_animation(5, 3, |comp| instructions(comp, 1, 1, 0, &[0, 0]));
    for value in [0, 255, 128] {
        mono(&mut bytes, 5, &[value; 15]);
    }
    append(
        &mut bytes,
        b"jplh",
        &registration(&[0, 1, 0, 1, 0, 0, 1, 1, 0, 0], 17),
    );
    let mut layer = registration(&[0, 1, 0, 1, 0, 1, 1, 1, 0, 0, 0, 2, 1, 1, 0, 0], 17);
    append(&mut layer, b"opct", &[0]);
    append(&mut bytes, b"jplh", &layer);
    let file = JpxFile::parse(&bytes).unwrap();
    for reduce in 0..=1 {
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.reduce = reduce;
        let mut frames = file.animation(bytes.len(), 2, opts).unwrap().unwrap();
        assert_eq!(
            frames.next().unwrap().unwrap().pixels,
            vec![[32896, 32896, 32896, 65535]; if reduce == 0 { 15 } else { 6 }]
        );
        assert!(frames.next().is_none());
    }
}

#[test]
fn composition_limits_apply_to_skips_loops_and_canvas() {
    let mut bytes = gray_animation(2, 1, |comp| instructions(comp, 8, 65535, 1, &[0, 1]));
    mono(&mut bytes, 1, &[1]);
    let file = JpxFile::parse(&bytes).unwrap();
    let mut options = jpeg2k::DecodeOptions::default();
    options.max_samples = Some(7);
    assert!(file.animation(bytes.len(), 3, options).is_err());
    let mut frames = file.animation(0, 3, Default::default()).unwrap().unwrap();
    assert!(frames
        .next()
        .unwrap()
        .unwrap_err()
        .to_string()
        .contains("instruction limit"));
    assert!(frames.next().is_none());
    for (flags, words) in [
        (4, &[0][..]),
        (1, &[0]),
        (32, &[5]),
        (16, &[1, 0, 1, 1]),
        (2, &[0, 1]),
        (0, &[0]),
    ] {
        let mut bytes = gray_animation(1, 1, |comp| instructions(comp, flags, 0, 0, words));
        mono(&mut bytes, 1, &[1]);
        let file = JpxFile::parse(&bytes).unwrap();
        let mut frames = file
            .animation(bytes.len(), 3, Default::default())
            .unwrap()
            .unwrap();
        assert!(frames.next().unwrap().is_err());
        assert!(frames.next().is_none());
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn primary_animation_uses_iso_layers_in_order() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let original = fs::read(root.join("testfiles_jpx/multi_img.jpx")).unwrap();
    let file = JpxFile::parse(&original).unwrap();
    assert!(file
        .animation(original.len(), 2, Default::default())
        .unwrap()
        .is_none());
    let mut bytes = original[..134].to_vec();
    let mut comp = vec![];
    append(&mut comp, b"copt", &[0, 0, 1, 14, 0, 0, 1, 224, 2]);
    instructions(&mut comp, 8, 65535, 20, &[1, 0]);
    append(&mut bytes, b"comp", &comp);
    for i in 0..2 {
        append(
            &mut bytes,
            b"jp2c",
            &file.codestream(i, original.len()).unwrap(),
        );
    }
    let animated = JpxFile::parse(&bytes).unwrap();
    for reduce in 0..=2 {
        let mut options = jpeg2k::DecodeOptions::default();
        options.reduce = reduce;
        let mut frames = animated
            .animation(bytes.len(), 2, options)
            .unwrap()
            .unwrap();
        assert_eq!(
            frames.dimensions(),
            (480 >> reduce, 270u32.div_ceil(1 << reduce))
        );
        assert_eq!(frames.repetitions(), Some(2));
        for i in 0..2 {
            let frame = frames.next().unwrap().unwrap();
            let expected = file.decode_layer_rgba(i, original.len(), options).unwrap();
            assert_eq!(frame.pixels.len(), expected.len());
            for (p, q) in frame.pixels.iter().zip(expected) {
                assert_eq!(*p, q.map(|v| v * 257));
            }
        }
        assert!(frames.next().is_none());
    }
}

#[test]
fn composition_rotations_reuse_the_uncropped_source_across_sets() {
    let mut bytes = gray_animation(3, 3, |comp| {
        for rotation in [1, 2, 3, 4, 17, 18, 19, 20] {
            instructions(comp, 0x28, 0, 1, &[1, 1, rotation]);
        }
    });
    mono(&mut bytes, 3, &[1, 2, 3, 4, 5, 6]);
    check_orientations(&bytes);
}

#[test]
fn writer_orients_reused_cropped_layers_before_sizing() {
    use jpeg2k::{encode_jpx, JpxLayer, JpxOrientation::*};
    let mut stream = Vec::new();
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    jpeg2k::encode(&[99, 1, 2, 3, 99, 4, 5, 6], 4, 2, &options, &mut stream).unwrap();
    let orientations = [
        Identity,
        Rotate90,
        Rotate180,
        Rotate270,
        FlipHorizontal,
        Transpose,
        FlipVertical,
        Transverse,
    ];
    let draws = orientations
        .into_iter()
        .enumerate()
        .map(|(i, orientation)| {
            let mut draw = if i == 0 {
                JpxLayer::new(&stream)
            } else {
                JpxLayer::reuse(i - 1)
            };
            draw.orientation = orientation;
            draw.crop = Some((1, 0, 3, 2));
            draw.duration = Some(std::time::Duration::from_millis(1));
            draw.persist = false;
            draw
        })
        .collect::<Vec<_>>();
    let mut bytes = vec![];
    encode_jpx(&draws, 3, 3, Some(0), &mut bytes).unwrap();
    check_orientations(&bytes);
}

fn check_orientations(bytes: &[u8]) {
    let file = JpxFile::parse(bytes).unwrap();
    let mut frames = file
        .animation(bytes.len(), 8, Default::default())
        .unwrap()
        .unwrap();
    for expected in [
        [1, 2, 3, 4, 5, 6, 0, 0, 0],
        [4, 1, 0, 5, 2, 0, 6, 3, 0],
        [6, 5, 4, 3, 2, 1, 0, 0, 0],
        [3, 6, 0, 2, 5, 0, 1, 4, 0],
        [3, 2, 1, 6, 5, 4, 0, 0, 0],
        [1, 4, 0, 2, 5, 0, 3, 6, 0],
        [4, 5, 6, 1, 2, 3, 0, 0, 0],
        [6, 3, 0, 5, 2, 0, 4, 1, 0],
    ] {
        let frame = frames.next().unwrap().unwrap();
        assert_eq!(
            frame.pixels.iter().map(|p| p[0] / 257).collect::<Vec<_>>(),
            expected
        );
    }
    assert!(frames.next().is_none());
}

fn presentation_extension(info: [u32; 6]) -> Vec<u8> {
    let mut ext = vec![];
    append(&mut ext, b"jlxi", &info.map(u32::to_be_bytes).concat());
    ext
}

#[test]
fn global_threads_select_replicas_and_restore_the_primary_background() {
    const KEEP: u32 = 1 << 31;
    let mut bytes = gray_animation(3, 1, |comp| {
        // An indefinite primary pause ends at the first LIFE-START.
        instructions(comp, 8, 0, 1, &[u32::MAX, 1]);
    });
    mono(&mut bytes, 1, &[10]);
    append(&mut bytes, b"jplh", &[]);
    let mut ext = presentation_extension([2, 2, 2, 2, 2, 15]);
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 7, 7, 0, 0],
    );
    for _ in 0..2 {
        append(&mut ext, b"jpch", &header);
    }
    for _ in 0..2 {
        append(&mut ext, b"jplh", &[]);
        instructions(&mut ext, 9, 0, 10, &[1, 0, KEEP + 1, 0]);
        instructions(&mut ext, 9, 0, 10, &[1, 0, KEEP + 1, 0]);
    }
    append(&mut bytes, b"jclx", &ext);
    // No instructions for this layer. Both global presentations skip it.
    let mut silent = extension(1, 1, 1);
    append(&mut silent, b"jpch", &header);
    append(&mut silent, b"jplh", &[]);
    append(&mut bytes, b"jclx", &silent);
    // Both global presentations select this sole thread. Reuse is local.
    let mut last = presentation_extension([0, 1, 1, 1, 0, 29]);
    append(&mut last, b"jpch", &header);
    append(&mut last, b"jplh", &[]);
    instructions(&mut last, 9, 0, 1, &[2, 0, 1, 1, 1, 0, 1, 0]);
    append(&mut bytes, b"jclx", &last);
    let mut streams = group(6, 0);
    for value in [20, 30, 40, 50, 60, 70] {
        let mut raw = vec![];
        let mut options = Jpeg2kOptions::default();
        options.precision = 8;
        jpeg2k::encode(&[value], 1, 1, &options, &mut raw).unwrap();
        append(&mut streams, b"jp2c", &raw);
    }
    append(&mut bytes, b"j2cx", &streams);
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.presentation_count(), 2);
    assert!(file
        .presentation(2, bytes.len(), 5, Default::default())
        .is_err());
    let mut primary = file
        .animation(bytes.len(), 1, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(primary.next().unwrap().unwrap().duration, None);
    assert!(primary.next().is_none());
    for (index, a, b) in [(0, 20, 40), (1, 30, 50)] {
        let mut frames = file
            .presentation(index, bytes.len(), 5, Default::default())
            .unwrap();
        let mut timeline = file
            .presentation(index, 0, 5, Default::default())
            .unwrap()
            .into_timeline();
        let mut layers = [0, 1 + index, 3 + index, 6, 6].into_iter();
        for (start, duration, pixels) in [
            (0, 15, [10, 0, 0]),
            (15, 10, [10, a, 0]),
            (25, 4, [10, b, 0]),
            (29, 1, [10, 0, 70]),
            (30, 1, [10, 70, 0]),
        ] {
            let frame = frames.next().unwrap().unwrap();
            let info = timeline.next().unwrap().unwrap();
            assert_eq!(info.instructions.len(), 1);
            assert_eq!(info.instructions[0].layer, layers.next().unwrap());
            assert_eq!((info.start, info.duration), (frame.start, frame.duration));
            assert_eq!(frame.start.unwrap().as_millis(), start);
            assert_eq!(frame.duration.unwrap().as_millis(), duration);
            assert_eq!(
                frame.pixels.iter().map(|p| p[0] / 257).collect::<Vec<_>>(),
                pixels
            );
        }
        assert!(frames.next().is_none());
        assert!(timeline.next().is_none());
    }
    let mut short = file
        .presentation(0, bytes.len(), 4, Default::default())
        .unwrap();
    assert!(short.nth(4).unwrap().is_err());
    assert!(short.next().is_none());
}

#[test]
fn thread_frame_counts_and_large_repetitions_are_bounded() {
    let mut base = gray_animation(1, 1, |_| {});
    mono(&mut base, 1, &[9]);
    let global = registration(&[0, 1, 0, 1, 0, 0, 1, 1, 0, 0], 17);
    append(&mut base, b"jplh", &global);
    for (frames, repeat) in [(2, 0), (1, 1), (0, 65535)] {
        let mut bytes = base.clone();
        let mut ext = presentation_extension([1_000_000_000, 0, 1, 1, frames, 100]);
        append(&mut ext, b"jplh", &global);
        instructions(&mut ext, 8, repeat, 1, &[1, 0]);
        append(&mut bytes, b"jclx", &ext);
        let file = JpxFile::parse(&bytes).unwrap();
        let mut playback = file
            .presentation(0, bytes.len(), 2, Default::default())
            .unwrap();
        assert_eq!(
            playback.next().unwrap().unwrap().start.unwrap().as_millis(),
            100
        );
        if frames == 0 {
            assert!(playback.next().unwrap().is_ok());
        }
        assert!(playback.next().unwrap().is_err());
        assert!(playback.next().is_none());
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn supplemental_frames_match_repeated_iso_layers() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let original = fs::read(root.join("testfiles_jpx/multi_img.jpx")).unwrap();
    let file = JpxFile::parse(&original).unwrap();
    assert_eq!(file.presentation_count(), 0);
    let mut bytes = original[..118].to_vec();
    composition(&mut bytes);
    append(
        &mut bytes,
        b"jp2c",
        &file.codestream(0, original.len()).unwrap(),
    );
    let mut ext = presentation_extension([0, 1, 1, 1, 2, 0]);
    append(&mut ext, b"jpch", &[]);
    append(&mut ext, b"jplh", &[]);
    instructions(&mut ext, 8, 65535, 40, &[1, 0]);
    append(&mut bytes, b"jclx", &ext);
    let mut streams = group(2, 0);
    for i in [1, 0] {
        append(
            &mut streams,
            b"jp2c",
            &file.codestream(i, original.len()).unwrap(),
        );
    }
    append(&mut bytes, b"j2cx", &streams);
    let grouped = JpxFile::parse(&bytes).unwrap();
    for reduce in 0..=2 {
        let mut options = jpeg2k::DecodeOptions::default();
        options.reduce = reduce;
        let mut frames = grouped.presentation(0, bytes.len(), 2, options).unwrap();
        for i in [1, 0] {
            let frame = frames.next().unwrap().unwrap();
            let expected = file.decode_layer_rgba(i, original.len(), options).unwrap();
            assert_eq!(frame.pixels.len(), expected.len());
            for (p, q) in frame.pixels.iter().zip(expected) {
                assert_eq!(*p, q.map(|v| v * 257));
            }
        }
        assert!(frames.next().is_none());
    }
}

#[test]
fn reduced_crop_preserves_codestream_phase_and_rotates_before_placement() {
    let mut bytes = gray_animation(7, 5, |comp| {
        // Absolute crop [2,6) x [2,6) selects the first 2 x 2 reduced samples.
        instructions(comp, 0x33, 0, 0, &[1, 0, 4, 4, 1, 1, 4, 4, 2]);
    });
    mono_at(
        &mut bytes,
        7,
        &(0..49).map(|i| i * 4).collect::<Vec<_>>(),
        (1, 1),
    );
    let file = JpxFile::parse(&bytes).unwrap();
    let mut options = jpeg2k::DecodeOptions::default();
    options.reduce = 1;
    let layer = file.decode_layer_rgba(0, bytes.len(), options).unwrap();
    assert_eq!(layer.len(), 9);
    let mut frames = file.animation(bytes.len(), 1, options).unwrap().unwrap();
    assert_eq!(frames.dimensions(), (4, 3));
    let pixels = frames.next().unwrap().unwrap().pixels;
    let sample = |i: usize| layer[i].map(|v| v * 257);
    assert_eq!(
        pixels,
        [
            [0; 4],
            sample(3),
            sample(0),
            [0; 4],
            [0; 4],
            sample(4),
            sample(1),
            [0; 4],
            [0; 4],
            [0; 4],
            [0; 4],
            [0; 4]
        ]
    );
}

#[test]
fn reduced_adjacent_layers_share_edges_and_keep_timing() {
    let mut bytes = gray_animation(9, 3, |comp| {
        instructions(
            comp,
            11,
            0,
            5,
            &[
                0,
                0,
                3,
                3,
                1 << 31,
                0,
                3,
                0,
                2,
                3,
                1 << 31,
                0,
                5,
                0,
                1,
                3,
                (1 << 31) + 1,
                0, // empty at half resolution
                6,
                0,
                u32::MAX,
                3,
                2,
                0, // clipped after scaling
            ],
        );
    });
    for value in [10, 20, 30, 40] {
        mono(&mut bytes, 4, &[value; 16]);
    }
    let file = JpxFile::parse(&bytes).unwrap();
    let mut options = jpeg2k::DecodeOptions::default();
    options.reduce = 1;
    let mut frames = file.animation(bytes.len(), 4, options).unwrap().unwrap();
    assert_eq!(frames.dimensions(), (5, 2));
    for (row, ms) in [([10, 10, 20, 0, 0], 5), ([10, 10, 20, 40, 40], 10)] {
        let frame = frames.next().unwrap().unwrap();
        assert_eq!(frame.duration.unwrap().as_millis(), ms);
        assert_eq!(
            frame.pixels.iter().map(|p| p[0] / 257).collect::<Vec<_>>(),
            row.repeat(2)
        );
    }
    assert!(frames.next().is_none());
    options.max_samples = Some(9 * 3 * 4 - 1);
    assert!(file.animation(bytes.len(), 4, options).is_err());
    options.max_samples = None;
    options.reduce = u8::MAX;
    assert!(file.animation(bytes.len(), 4, options).is_err());
}

#[test]
fn magnified_subsample_crop_extends_the_last_available_sample() {
    let mut bytes = gray_animation(4, 4, |comp| {
        instructions(comp, 18, 0, 0, &[4, 4, 3, 3, 1, 1]);
    });
    mono(&mut bytes, 4, &(0..16).map(|v| v * 10).collect::<Vec<_>>());
    let file = JpxFile::parse(&bytes).unwrap();
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.reduce = 1;
    let image = file.decode_layer_rgba(0, bytes.len(), opts).unwrap();
    let mut frames = file.animation(bytes.len(), 1, opts).unwrap().unwrap();
    assert_eq!(
        frames.next().unwrap().unwrap().pixels,
        [image[3].map(|v| v * 257); 4]
    );
}

#[test]
fn signed_palette_chroma_key_requires_sign_extension() {
    let mut bytes = prefix();
    let mut defaults = vec![];
    append(&mut defaults, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    // Signed 10-bit minimum, -1, zero and maximum.
    append(
        &mut defaults,
        b"pclr",
        &[0, 4, 1, 0x89, 0xfe, 0, 0xff, 0xff, 0, 0, 1, 0xff],
    );
    append(&mut defaults, b"cmap", &[0, 0, 1, 0]);
    append(&mut bytes, b"jp2h", &defaults);
    mono(&mut bytes, 4, &[0, 1, 2, 3]);
    let render = |word: i16| {
        let mut file = bytes.clone();
        let mut layer = vec![];
        let [hi, lo] = word.to_be_bytes();
        append(&mut layer, b"opct", &[2, 1, hi, lo]);
        append(&mut file, b"jplh", &layer);
        JpxFile::parse(&file)?.decode_layer_rgba(0, file.len(), Default::default())
    };
    for (i, key) in [-512, -1, 0, 511].into_iter().enumerate() {
        for (j, pixel) in render(key).unwrap().iter().enumerate() {
            assert_eq!(pixel[3], if i == j { 0 } else { 1023 });
        }
    }
    for bad in [-513, 512, 1023] {
        assert!(render(bad).is_err());
    }
}

#[test]
fn fragmented_color_group_uses_referenced_box_contents() {
    let mut stream = vec![];
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    jpeg2k::encode(&[42], 1, 1, &opts, &mut stream).unwrap();
    let mut file = prefix();
    // Override an RGB default with a fragmented grayscale group.
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 7, 7, 0, 0],
    );
    append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, 16]);
    append(&mut file, b"jp2h", &header);
    let mut group = vec![];
    append(&mut group, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    let mut reference = b"cgrp".to_vec();
    reference.extend(table(&[(0, 6, 1), (6, 9, 1)]));
    let mut layer = vec![];
    append(&mut layer, b"cref", &reference);
    append(&mut file, b"jplh", &layer);
    append(&mut file, b"jp2c", &stream);
    append(&mut file, b"dtbl", &references(&["color"]));
    let render = |data: &[u8], limit| {
        let mut parsed = JpxFile::parse(&file).unwrap();
        parsed.resolve_references(|_| Some(data));
        parsed.decode_layer_rgba(0, limit, Default::default())
    };
    let limit = stream.len() + group.len();
    assert_eq!(render(&group, limit).unwrap(), [[42, 42, 42, 255]]);
    assert!(render(&group, limit - 1).is_err());
    group[4..8].copy_from_slice(b"cref");
    assert!(render(&group, limit).is_err());
}

#[test]
fn externalization_preserves_fragmented_layer_color() {
    use jpeg2k::{encode_jpx, externalize_jpx_selected, JpxFragment, JpxFragmentStorage, JpxLayer};
    let mut stream = vec![];
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    jpeg2k::encode(&[100], 1, 1, &opts, &mut stream).unwrap();
    let mut file = vec![];
    encode_jpx(&[JpxLayer::new(&stream)], 1, 1, None, &mut file).unwrap();
    let layer = file.windows(4).position(|b| b == b"jplh").unwrap() - 4;
    let mut group = vec![];
    append(&mut group, b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    let make_layer = |start| {
        let mut reference = b"cgrp".to_vec();
        reference.extend(table(&[(start, 6, 0), (start + 14, 9, 0)]));
        let mut fields = vec![];
        append(&mut fields, b"cref", &reference);
        let mut header = vec![];
        append(&mut header, b"jplh", &fields);
        header
    };
    file.truncate(layer);
    let start = (layer + make_layer(0).len() + 8 + stream.len() + 8) as u64;
    file.extend(make_layer(start));
    append(&mut file, b"jp2c", &stream);
    append(&mut file, b"mdat", &group[..6]);
    append(&mut file, b"mdat", &group[6..]);
    let parts = [JpxFragment {
        url: "image.j2k",
        offset: 0,
        length: stream.len() as u32,
    }];
    let rewritten =
        externalize_jpx_selected(&file, &[Some(&parts)], JpxFragmentStorage::Local).unwrap();
    for data in [&file, &rewritten] {
        let mut parsed = JpxFile::parse(data).unwrap();
        parsed.resolve_references(|_| Some(&stream));
        assert_eq!(
            parsed
                .decode_layer_rgba(0, stream.len() + group.len(), Default::default())
                .unwrap(),
            [[100, 100, 100, 255]]
        );
    }
}

#[test]
fn inline_color_group_can_reference_a_color_specification() {
    let mut stream = vec![];
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    jpeg2k::encode(&[73], 1, 1, &opts, &mut stream).unwrap();
    let mut file = prefix();
    let mut header = vec![];
    append(
        &mut header,
        b"ihdr",
        &[0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 7, 7, 0, 0],
    );
    append(&mut file, b"jpch", &header);
    let offset = file.len() as u64 + 8;
    append(&mut file, b"free", &[1, 0, 0, 0, 0, 0, 17]);
    let mut reference = b"colr".to_vec();
    reference.extend(table(&[(offset, 7, 0)]));
    let mut group = vec![];
    append(&mut group, b"cref", &reference);
    let mut layer = vec![];
    append(&mut layer, b"cgrp", &group);
    append(&mut file, b"jplh", &layer);
    append(&mut file, b"jp2c", &stream);
    let parsed = JpxFile::parse(&file).unwrap();
    let limit = stream.len() + 7;
    assert_eq!(
        parsed
            .decode_layer_rgba(0, limit, Default::default())
            .unwrap(),
        [[73, 73, 73, 255]]
    );
    assert!(parsed
        .decode_layer_rgba(0, limit - 1, Default::default())
        .is_err());
}
