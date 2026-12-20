use super::*;

// Split a two-level grayscale stream into independent frame payloads,
// then assemble SOFs with different component groups and scan orders.
fn component_frames(uid: &str, img: &crate::GrayImage<u16>, id: u8) -> [Vec<u8>; 2] {
    let encoded = encode_hierarchical_planes(std::slice::from_ref(img), 8, 100, uid).unwrap();
    let mut rest = &encoded[2..];
    let mut frames = [Vec::new(), Vec::new()];
    let mut level = 0;
    loop {
        let seg = next(&mut rest).unwrap();
        let mut body = seg.body.to_vec();
        match seg.code {
            0xde => continue,
            0xdf => {
                level = 1;
                continue;
            }
            0xd9 => break,
            0xda => body[1] = id,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => body[6] = id,
            _ => (),
        }
        put(&mut frames[level], seg.code, &body);
        frames[level].extend(seg.entropy);
    }
    frames
}

fn schedule(sampling: u8, groups: &[&[&[u8]]]) -> Vec<u8> {
    let mut out = vec![255, 216];
    put(
        &mut out,
        0xde,
        &[8, 0, 13, 0, 17, 3, 9, sampling, 0, 128, 17, 0, 0, 17, 0],
    );
    for group in groups {
        let mut header = Vec::new();
        let mut scans = Vec::new();
        let mut code = 0;
        for mut part in group.iter().copied() {
            let sof = next(&mut part).unwrap();
            if header.is_empty() {
                code = sof.code;
                header.extend(&sof.body[..5]);
                header.push(group.len() as u8);
            }
            assert_eq!(code, sof.code);
            assert_eq!(&header[..5], &sof.body[..5]);
            header.extend(&sof.body[6..]);
            scans.extend_from_slice(part);
        }
        put(&mut out, 0xdd, &[0, 0]);
        if matches!(code, 0xc5..=0xc7 | 0xcd..=0xcf) {
            put(&mut out, 0xdf, &[0x11]);
        }
        put(&mut out, code, &header);
        out.extend(scans);
    }
    out.extend([255, 217]);
    out
}

#[test]
fn independent_component_schedules() {
    for p in super::super::PROCESSES
        .iter()
        .filter(|p| p.hierarchical_lossless() || p.hierarchical_dct())
    {
        let img = |w, h, id| {
            crate::GrayImage::from_data(
                w,
                h,
                (0..w * h).map(|i| ((i * 37 + id) % 256) as u16).collect(),
            )
            .unwrap()
        };
        let a = component_frames(p.uid, &img(17, 13, 9), 9);
        let b = component_frames(p.uid, &img(17, 13, 128), 128);
        let c = component_frames(p.uid, &img(17, 13, 0), 0);
        let expected = schedule(17, &[&[&a[0], &b[0], &c[0]], &[&a[1], &b[1], &c[1]]]);
        let expected = decode_hierarchical_planes(&expected, 17, 13).unwrap();
        let grouped = schedule(17, &[&[&b[0]], &[&c[0], &a[0]], &[&a[1], &b[1]], &[&c[1]]]);
        let staggered = schedule(17, &[&[&b[0]], &[&b[1]], &[&c[0], &a[0]], &[&a[1], &c[1]]]);
        for bytes in [grouped, staggered] {
            assert_eq!(identify(&bytes).unwrap().uid, p.uid);
            let mut ds = crate::Dataset::new();
            ds.install_rgb(
                17,
                13,
                8,
                p.uid,
                crate::PixelData::encapsulated(vec![bytes.clone()], vec![]),
            );
            let rgb = ds.rgb_frame(0).unwrap();
            ds.put_u16(crate::tag::BITS_STORED, crate::Vr::US, 7);
            assert!(ds.rgb_frame(0).is_err());
            assert!(decode(p, &bytes, 17, 13, 1, Some(8)).is_err());
            assert!(decode(p, &bytes, 17, 13, 3, Some(12)).is_err());
            let result = decode_hierarchical_planes(&bytes, 17, 13).unwrap();
            for (index, (src, dst)) in expected.iter().zip(result).enumerate() {
                assert_eq!(src.data(), dst.data());
                assert!(src
                    .data()
                    .iter()
                    .zip(rgb.data())
                    .all(|(&a, pixel)| a == pixel[index]));
            }
        }
        for bad in [
            schedule(17, &[&[&a[0]], &[&b[1]], &[&c[0]]]),
            schedule(17, &[&[&a[0]], &[&a[0]], &[&b[0], &c[0]]]),
            schedule(17, &[&[&a[0], &b[0], &c[0]], &[&a[1], &b[1]]]),
            schedule(17, &[&[&a[0], &b[0]], &[&a[1], &b[1]]]),
        ] {
            assert!(decode_hierarchical_planes(&bad, 17, 13).is_err());
        }
    }
}

#[test]
fn independent_component_grids_and_final_corrections() {
    for p in super::super::PROCESSES
        .iter()
        .filter(|p| p.hierarchical_lossless() || p.hierarchical_dct())
    {
        let y = crate::GrayImage::new(17, 13, 32);
        let cb = crate::GrayImage::new(9, 7, 64);
        let cr = crate::GrayImage::new(9, 7, 120);
        let a = component_frames(p.uid, &y, 9);
        let b = component_frames(p.uid, &cb, 128);
        let c = component_frames(p.uid, &cr, 0);
        let diff = if p.sof >= 0xc9 {
            transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC
        } else {
            transfer::JPEG_LOSSLESS_HIERARCHICAL
        };
        let correction = component_frames(diff, &cb, 128);
        let groups: &[&[&[u8]]] = &[
            &[&c[0], &b[0]],
            &[&a[0]],
            &[&correction[1]],
            &[&a[1]],
            &[&c[1]],
        ];
        let data = schedule(0x22, groups);
        let planes = decode_hierarchical_planes(&data, 17, 13).unwrap();
        for (src, dst) in [&y, &cb, &cr].iter().zip(planes) {
            assert_eq!(src.data(), dst.data());
        }
        let mut deferred = data.clone();
        deferred[7..9].fill(0);
        assert_eq!(
            decode_hierarchical_planes(&deferred, 17, 13).unwrap()[0].data(),
            y.data()
        );
        assert!(decode_hierarchical_planes(&schedule(0x11, groups), 17, 13).is_err());
        if p.hierarchical_dct() {
            let mut invalid = data[..data.len() - 2].to_vec();
            // A same-sized differential after the correction is illegal.
            invalid.extend(&correction[1]);
            invalid.extend([255, 217]);
            assert!(decode_hierarchical_planes(&invalid, 17, 13).is_err());
        }
    }
}

#[test]
fn deferred_height_per_frame() {
    let samples: Vec<_> = (0..17 * 11).map(|i| (i * 7 % 256) as u16).collect();
    for uid in [
        transfer::JPEG_LOSSLESS_HIERARCHICAL,
        transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
        transfer::JPEG_EXTENDED_HIERARCHICAL,
        transfer::JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
    ] {
        let p = process(uid).unwrap();
        let encoded = if p.hierarchical_dct() {
            dct::encode(p, &samples, 17, 11, 8, 92, None).unwrap()
        } else {
            p.encode_hierarchy(&samples, 17, 11, 8, false).unwrap()
        };
        let expected = decode_hierarchical_planes(&encoded, 17, 11).unwrap();
        let mut rest = &encoded[2..];
        let mut delayed = encoded[..2].to_vec();
        let mut lines = None;
        let mut markers = Vec::new();
        loop {
            let seg = next(&mut rest).unwrap();
            if seg.code == 0xd9 {
                delayed.extend([255, 217]);
                break;
            }
            let mut body = seg.body.to_vec();
            if matches!(seg.code,0xde|0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
                if seg.code != 0xde {
                    lines = Some([body[1], body[2]]);
                }
                body[1..3].fill(0);
            }
            put(&mut delayed, seg.code, &body);
            delayed.extend(seg.entropy);
            if seg.code == 0xda {
                if let Some(h) = lines.take() {
                    markers.push(delayed.len());
                    put(&mut delayed, 0xdc, &h);
                }
            }
        }
        assert_eq!(markers.len(), 2);
        let check = |bytes: &[u8]| decode_hierarchical_planes(bytes, 17, 11);
        assert_eq!(check(&delayed).unwrap()[0].data(), expected[0].data());
        let mut misplaced = delayed.clone();
        misplaced.splice(2..2, [255, 220, 0, 4, 0, 11]);
        assert!(check(&misplaced).is_err());
        for i in markers {
            let mut missing = delayed.clone();
            missing.drain(i..i + 6);
            assert!(check(&missing).is_err());
            let mut duplicate = delayed.clone();
            duplicate.splice(i..i, delayed[i..i + 6].iter().copied());
            assert!(check(&duplicate).is_err());
            let mut zero = delayed.clone();
            zero[i + 5] = 0;
            assert!(check(&zero).is_err());
        }
    }
}

#[test]
fn expand_each_axis_with_integer_truncation() {
    let base = Level {
        size: Size { w: 2, h: 2 },
        pixels: vec![0, 1, 2, 5],
    };
    let expand = |exp, w, h| {
        (0..w * h)
            .map(|i| base.predict(i, Size { w, h }, 1, exp))
            .collect::<Vec<_>>()
    };
    assert_eq!(expand(0x10, 4, 2), [0, 0, 1, 1, 2, 3, 5, 5]);
    assert_eq!(expand(0x01, 2, 4), [0, 1, 1, 3, 2, 5, 2, 5]);
    // The center is floor((floor(1/2)+floor(7/2))/2) = 1, not 2.
    assert_eq!(expand(0x11, 3, 3), [0, 0, 1, 1, 1, 3, 2, 3, 5]);
}

#[test]
fn scheduled_headers_preserve_group_order_and_native_sampling() {
    let y = crate::GrayImage::new(37, 19, 20);
    let c = crate::GrayImage::new(19, 10, 70);
    let groups: &[&[usize]] = &[&[0], &[2, 1], &[0], &[1, 0, 2]];
    let data = encode_hierarchical_ybr_with_schedule(
        [&y, &c, &c],
        8,
        90,
        Color::Ycbcr420,
        transfer::JPEG_EXTENDED_HIERARCHICAL,
        groups,
    )
    .unwrap();
    let mut rest = &data[2..];
    let mut frames = Vec::new();
    let mut selectors = Vec::new();
    loop {
        let seg = next(&mut rest).unwrap();
        match seg.code {
            0xc1 | 0xc5 => frames.push((seg.code, seg.body)),
            0xda => selectors.push(seg.body[1]),
            0xd9 => break,
            _ => (),
        }
    }
    assert_eq!(
        frames,
        [
            (0xc1, &[8, 0, 5, 0, 10, 1, 1, 17, 0][..]),
            (0xc1, &[8, 0, 5, 0, 10, 2, 3, 17, 0, 2, 17, 0][..]),
            (0xc5, &[8, 0, 10, 0, 19, 1, 1, 17, 0][..]),
            (
                0xc5,
                &[8, 0, 19, 0, 37, 3, 2, 17, 0, 1, 34, 0, 3, 17, 0][..]
            ),
        ]
    );
    assert_eq!(selectors, [1, 3, 2, 1, 2, 1, 3]);
}

#[test]
fn explicit_axes_and_terminal_predictive_step() {
    for p in super::super::PROCESSES
        .iter()
        .filter(|p| p.hierarchical_dct() || p.hierarchical_lossless())
    {
        for bits in [8, 12] {
            let plane = |w, h| {
                crate::GrayImage::from_data(
                    w,
                    h,
                    (0..w * h)
                        .map(|v| ((v * 131 + v * v * 23) % (1 << bits)) as u16)
                        .collect(),
                )
                .unwrap()
            };
            let y = plane(17, 13);
            let cb = plane(9, 7);
            let cr = plane(9, 7);
            for steps in [&[0x10, 1, 0][..], &[0, 1, 0x10], &[0x11]] {
                let bytes = encode_hierarchical_ybr_with_expansions(
                    [&y, &cb, &cr],
                    bits,
                    64,
                    Color::Ycbcr420,
                    p.uid,
                    steps,
                    p.hierarchical_dct(),
                )
                .unwrap();
                let mut rest = &bytes[2..];
                let mut axes = Vec::new();
                let mut exp = 0;
                let mut last = 0;
                loop {
                    let seg = next(&mut rest).unwrap();
                    match seg.code {
                        0xdf => exp = seg.body[0],
                        0xc5..=0xc7 | 0xcd..=0xcf => {
                            axes.push(exp);
                            exp = 0;
                            last = seg.code;
                        }
                        0xd9 => break,
                        _ => (),
                    }
                }
                assert_eq!(axes, steps);
                assert_eq!(last, if p.sof >= 0xc9 { 0xcf } else { 0xc7 });
                let decoded = decode_hierarchical_planes(&bytes, 17, 13).unwrap();
                for (a, b) in decoded.iter().zip([&y, &cb, &cr]) {
                    assert_eq!(a.data(), b.data(), "{} {bits} {steps:?}", p.uid);
                }
            }
        }
    }
}

#[test]
fn reject_invalid_expansions_and_quantizers() {
    let planes = [crate::GrayImage::new(7, 5, 127)];
    for p in super::super::PROCESSES
        .iter()
        .filter(|p| p.hierarchical_dct() || p.hierarchical_lossless())
    {
        let encode = |steps: &[u8], correction| {
            encode_hierarchical_planes_with_expansions(&planes, 8, 70, p.uid, steps, correction)
        };
        for steps in [&[][..], &[0x12], &[0; 255]] {
            assert!(encode(steps, false).is_err());
        }
        if p.hierarchical_lossless() {
            assert!(encode(&[0], true).is_err());
        }
        let bytes = encode(&[0, 0x10, 1], false).unwrap();
        decode_hierarchical_planes(&bytes, 7, 5).unwrap();
        for bad in [vec![], vec![0; 65], vec![4; 65], vec![1; 64], vec![16; 128]] {
            let mut stream = vec![255, 216];
            put(&mut stream, 0xdb, &bad);
            stream.extend(&bytes[2..]);
            assert!(decode_hierarchical_planes(&stream, 7, 5).is_err());
        }
    }
}

#[test]
fn metadata_precedes_dhp_once_across_levels() {
    let mut metadata = Metadata::new();
    metadata.add_marker(0xfe, b"levels").unwrap();
    metadata.add_icc_profile(&vec![17; 65536]).unwrap();
    let planes = [crate::GrayImage::new(17, 13, 32)];
    let chroma = crate::GrayImage::new(9, 7, 80);
    let ybr = [&planes[0], &chroma, &chroma];
    let uid = transfer::JPEG_LOSSLESS_HIERARCHICAL;
    let exp = &[0x11, 0x11];
    let color = Color::Ycbcr420;
    for (plain, annotated) in [
        (
            encode_hierarchical_planes_with_expansions(&planes, 8, 0, uid, exp, false),
            encode_hierarchical_planes_with_metadata(&planes, 8, 0, uid, exp, false, &metadata),
        ),
        (
            encode_hierarchical_ybr_with_expansions(ybr, 8, 0, color, uid, exp, false),
            encode_hierarchical_ybr_with_metadata(ybr, 8, 0, color, uid, exp, false, &metadata),
        ),
    ] {
        let plain = plain.unwrap();
        let mut expected = plain[..2].to_vec();
        assert_eq!(&plain[2..4], &[255, 0xde]);
        for (code, body) in metadata.segments() {
            put(&mut expected, code, body);
        }
        expected.extend_from_slice(&plain[2..]);
        assert_eq!(annotated.unwrap(), expected);
    }
}
