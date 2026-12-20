use super::*;
use crate::{encode_jpx, encode_planar32, ComponentPlane, Jpeg2kOptions, JpxLayer, PlanarImage};

fn fixture() -> (Vec<u8>, Vec<u8>) {
    let image = PlanarImage {
        origin: (0, 0),
        width: 1,
        height: 1,
        components: vec![ComponentPlane {
            width: 1,
            height: 1,
            signed: false,
            precision: 8,
            sampling: (1, 1),
            samples: vec![42],
        }],
    };
    let options = Jpeg2kOptions {
        num_decomp_levels: 0,
        ..Default::default()
    };
    let mut raw = vec![];
    encode_planar32(&image, &options, &mut raw).unwrap();
    let mut data = vec![];
    encode_jpx(&[JpxLayer::new(&raw); 2], 1, 1, Some(1), &mut data).unwrap();
    (data, raw)
}

#[test]
fn shared_resources_and_split_streams() {
    let (data, raw) = fixture();
    let whole = JpxFragment {
        url: "a",
        offset: 0,
        length: raw.len() as u32,
    };
    let parts = [
        JpxFragment {
            url: "b",
            offset: 1,
            length: 2,
        },
        JpxFragment {
            offset: 2,
            length: whole.length - 2,
            ..whole
        },
    ];
    for (storage, feature) in [
        (JpxFragmentStorage::Local, 15),
        (JpxFragmentStorage::Remote, 16),
    ] {
        let output = externalize_jpx(&data, &[&parts, &[whole]], storage).unwrap();
        let mut rest = &output[SIGNATURE.len()..];
        next_box(&mut rest).unwrap();
        let (kind, flags) = next_box(&mut rest).unwrap();
        assert_eq!(&kind, b"rreq");
        let width = flags[0] as usize;
        let features: Vec<_> = flags[3 + 2 * width..]
            .chunks_exact(width + 2)
            .map(|f| f[1])
            .collect();
        assert!(features.contains(&feature));
        assert!(!features.contains(&12));
        let mut file = JpxFile::parse(&output).unwrap();
        assert_eq!(file.data_references().collect::<Vec<_>>(), ["b", "a"]);
        assert!(file.codestream(0, raw.len()).is_err());
        file.resolve_references(|url| match url {
            "a" => Some(&raw),
            "b" => Some(&[0, 255, 79]),
            _ => None,
        });
        for i in 0..2 {
            assert_eq!(file.codestream(i, raw.len()).unwrap().as_ref(), raw);
            assert!(file.codestream(i, raw.len() - 1).is_err());
        }
        assert!(externalize_jpx(&output, &[&parts, &[whole]], storage).is_err());
    }
}

#[test]
fn invalid_ranges_and_counts() {
    let (data, raw) = fixture();
    let p = JpxFragment {
        url: "a",
        offset: 0,
        length: raw.len() as u32,
    };
    let storage = JpxFragmentStorage::Local;
    assert!(externalize_jpx(&data, &[&[p]], storage).is_err());
    assert!(externalize_jpx(&data, &[&[], &[p]], storage).is_err());
    for bad in [
        JpxFragment { url: "", ..p },
        JpxFragment { url: "a\0b", ..p },
        JpxFragment {
            offset: u64::MAX,
            ..p
        },
        JpxFragment {
            length: p.length - 1,
            ..p
        },
        JpxFragment {
            length: p.length + 1,
            ..p
        },
    ] {
        assert!(externalize_jpx(&data, &[&[bad], &[p]], storage).is_err());
    }
    assert!(externalize_jpx(
        &data,
        &[&[p, JpxFragment { length: 0, ..p }], &[p]],
        storage
    )
    .is_err());
}

#[test]
fn inline_and_external_in_either_order() {
    let (data, raw) = fixture();
    let parts = [JpxFragment {
        url: "sample.j2k",
        offset: 0,
        length: raw.len() as u32,
    }];
    let storage = JpxFragmentStorage::Local;
    assert_eq!(
        externalize_jpx_selected(&data, &[None, None], storage).unwrap(),
        data
    );
    for i in 0..2 {
        let mut selected = [None; 2];
        selected[i] = Some(parts.as_slice());
        let out = externalize_jpx_selected(&data, &selected, storage).unwrap();
        // Independent box walk to verify stream ordering and requirement masks.
        let mut boxes = out.as_slice();
        let mut stream_types = Vec::new();
        while !boxes.is_empty() {
            let n = u32::from_be_bytes(boxes[..4].try_into().unwrap()) as usize;
            let (head, tail) = boxes.split_at(n);
            match &head[4..8] {
                b"rreq" => assert_eq!(
                    &head[8..],
                    &[1, 240, 240, 0, 4, 0, 2, 128, 0, 5, 64, 0, 15, 32, 0, 17, 16, 0, 0]
                ),
                b"jp2c" | b"ftbl" => stream_types.push(&head[4..8]),
                _ => {}
            }
            boxes = tail;
        }
        assert_eq!(stream_types[i], b"ftbl");
        assert_eq!(stream_types[1 - i], b"jp2c");
        let mut file = JpxFile::parse(&out).unwrap();
        assert_eq!(file.codestream(1 - i, raw.len()).unwrap().as_ref(), raw);
        assert!(file.codestream(i, raw.len()).is_err());
        file.resolve_references(|_| Some(&raw));
        assert_eq!(file.codestream(i, raw.len()).unwrap().as_ref(), raw);
    }
}

#[test]
fn additional_requirement_grows_mask() {
    let (_, raw) = fixture();
    let mut overlay = JpxLayer::new(&raw);
    overlay.alpha_codestream = Some(&raw);
    overlay.size = Some((2, 2));
    overlay.duration = None;
    // Two layers, Part 1, alpha, compositing, multi-stream, animation,
    // partial first layer and scaling occupy all eight mask bits.
    let mut data = vec![];
    encode_jpx(&[JpxLayer::new(&raw), overlay], 2, 2, None, &mut data).unwrap();
    let parts = [JpxFragment {
        url: "a",
        offset: 0,
        length: raw.len() as u32,
    }];
    let out = externalize_jpx_selected(
        &data,
        &[None, None, Some(&parts)],
        JpxFragmentStorage::Remote,
    )
    .unwrap();
    let flags = |data: &[u8]| {
        let mut rest = &data[SIGNATURE.len()..];
        next_box(&mut rest).unwrap();
        next_box(&mut rest).unwrap().1.to_vec()
    };
    assert_eq!(&flags(&data)[..5], &[1, 255, 255, 0, 8]);
    assert_eq!(&flags(&out)[..7], &[2, 255, 128, 255, 128, 0, 9]);
}

#[test]
fn externalize_remaining_stream_preserves_resource_indices() {
    let (data, raw) = fixture();
    let local = [JpxFragment {
        url: "a",
        offset: 0,
        length: raw.len() as u32,
    }];
    let remote = [JpxFragment {
        url: "b",
        offset: 1,
        ..local[0]
    }];
    for i in 0..2 {
        let mut select = [None; 2];
        select[i] = Some(local.as_slice());
        let first = externalize_jpx_selected(&data, &select, JpxFragmentStorage::Local).unwrap();
        assert_eq!(
            first,
            externalize_jpx_selected(&first, &[None, None], JpxFragmentStorage::Remote).unwrap()
        );
        select.swap(0, 1);
        let shared = externalize_jpx_selected(&first, &select, JpxFragmentStorage::Local).unwrap();
        assert_eq!(JpxFile::parse(&shared).unwrap().data_references().len(), 1);
        select[1 - i] = Some(&remote);
        let both = externalize_jpx_selected(&first, &select, JpxFragmentStorage::Remote).unwrap();
        let mut file = JpxFile::parse(&both).unwrap();
        assert_eq!(file.data_references().collect::<Vec<_>>(), ["a", "b"]);
        let second = [&[0][..], raw.as_slice()].concat();
        file.resolve_references(|url| Some(if url == "a" { &raw } else { &second }));
        for index in 0..2 {
            assert_eq!(file.codestream(index, raw.len()).unwrap().as_ref(), raw);
        }
        let mut bad = first.clone();
        let pos = bad.windows(4).position(|v| v == b"flst").unwrap() + 18;
        for id in [0u16, 2] {
            bad[pos..pos + 2].copy_from_slice(&id.to_be_bytes());
            assert!(externalize_jpx_selected(&bad, &select, JpxFragmentStorage::Remote).is_err());
        }
    }
}

#[test]
fn relocate_local_fragments_after_externalization() {
    let (data, raw) = fixture();
    let part = [JpxFragment {
        url: "unused",
        offset: 0,
        length: raw.len() as u32,
    }];
    let storage = JpxFragmentStorage::Local;
    for i in 0..2 {
        let mut selected = [None; 2];
        selected[i] = Some(part.as_slice());
        let mut src = externalize_jpx_selected(&data, &selected, storage).unwrap();
        let dt = src.windows(4).position(|w| w == b"dtbl").unwrap() - 4;
        let size = u32::from_be_bytes(src[dt..dt + 4].try_into().unwrap()) as usize;
        src.drain(dt..dt + size);
        let flag = src.windows(3).position(|w| w == [0, 15, 32]).unwrap();
        src[flag + 1] = 13;
        let pos = src.windows(4).position(|w| w == b"flst").unwrap() + 6;
        let split = raw.len() / 2;
        let box_start = pos - 18;
        let mut list = 2u16.to_be_bytes().to_vec();
        let start = src.len() + 14 + 8;
        for (offset, len) in [(start, split), (start + split + 8, raw.len() - split)] {
            list.extend((offset as u64).to_be_bytes());
            list.extend((len as u32).to_be_bytes());
            list.extend([0, 0]);
        }
        let mut inner = Vec::new();
        append_box(&mut inner, b"flst", &list).unwrap();
        let mut table = Vec::new();
        append_box(&mut table, b"ftbl", &inner).unwrap();
        src.splice(box_start..pos + 14, table);
        append_box(&mut src, b"mdat", &raw[..split]).unwrap();
        append_box(&mut src, b"mdat", &raw[split..]).unwrap();
        selected.swap(0, 1);
        let out = externalize_jpx_selected(&src, &selected, storage).unwrap();
        assert_eq!(out.windows(4).filter(|v| *v == b"mdat").count(), 2);
        assert_eq!(
            externalize_jpx_selected(&out, &[None, None], storage).unwrap(),
            out
        );
        let mut file = JpxFile::parse(&out).unwrap();
        assert_eq!(file.codestream(i, raw.len()).unwrap().as_ref(), raw);
        file.resolve_references(|_| Some(&raw));
        assert_eq!(file.codestream(1 - i, raw.len()).unwrap().as_ref(), raw);
        let past = src.len() as u64;
        src[pos..pos + 8].copy_from_slice(&past.to_be_bytes());
        assert!(externalize_jpx_selected(&src, &selected, storage).is_err());
    }
}

#[test]
fn nested_groups_update_lengths_and_clear_stale_stride() {
    let (mut data, raw) = fixture();
    let mut nested = vec![];
    let info = [3u32.to_be_bytes(), ((raw.len() + 8) as u32).to_be_bytes()].concat();
    append_box(&mut nested, b"j2ci", &info).unwrap();
    for _ in 0..3 {
        append_box(&mut nested, b"jp2c", &raw).unwrap();
    }
    let mut outer = vec![];
    append_box(&mut outer, b"j2ci", &info).unwrap();
    append_box(&mut outer, b"j2cx", &nested).unwrap();
    append_box(&mut data, b"j2cx", &outer).unwrap();
    let part = [JpxFragment {
        url: "a",
        offset: 0,
        length: raw.len() as u32,
    }];
    let out = externalize_jpx_selected(
        &data,
        &[None, None, Some(&part), None, None],
        JpxFragmentStorage::Local,
    )
    .unwrap();
    let mut parsed = JpxFile::parse(&out).unwrap();
    assert_eq!(parsed.codestream_count(), 5);
    assert!(parsed.codestream(2, raw.len()).is_err());
    parsed.resolve_references(|_| Some(&raw));
    for i in 0..5 {
        assert_eq!(parsed.codestream(i, raw.len()).unwrap().as_ref(), raw);
    }
}

#[test]
fn relocate_nested_header_and_metadata_references() {
    let (mut src, raw) = fixture();
    let first =
        |bytes: &[u8], kind: &[u8; 4]| bytes.windows(4).position(|w| w == kind).unwrap() - 4;
    let layer = first(&src, b"jplh");
    let color = first(&src, b"cgrp");
    let original = src[color + 8..color + 23].to_vec();
    let mut flst = 1u16.to_be_bytes().to_vec();
    flst.extend([0; 8]);
    flst.extend(15u32.to_be_bytes());
    flst.extend([0; 2]);
    let mut reference = b"cgrp".to_vec();
    append_box(&mut reference, b"flst", &flst).unwrap();
    let mut cref = vec![];
    append_box(&mut cref, b"cref", &reference).unwrap();
    {
        let pos = layer;
        let size = u32::from_be_bytes(src[pos..pos + 4].try_into().unwrap());
        src[pos..pos + 4].copy_from_slice(&(size + cref.len() as u32 - 23).to_be_bytes());
    }
    src.splice(color..color + 23, cref.clone());
    let offset = src.len() + 8;
    append_box(&mut src, b"xml ", &original).unwrap();
    src[color + 22..color + 30].copy_from_slice(&(offset as u64).to_be_bytes());
    cref[8..12].copy_from_slice(b"xml ");
    cref[22..30].copy_from_slice(&(offset as u64).to_be_bytes());
    let mut inner = vec![];
    append_box(&mut inner, b"asoc", &cref).unwrap();
    append_box(&mut src, b"asoc", &inner).unwrap();
    let part = [JpxFragment {
        url: "raw",
        offset: 0,
        length: raw.len() as u32,
    }];
    let rewrite =
        |src: &[u8]| externalize_jpx_selected(src, &[None, Some(&part)], JpxFragmentStorage::Local);
    let out = rewrite(&src).unwrap();
    let relocated = first(&out, b"xml ") + 8;
    assert_ne!(relocated, offset);
    for pos in [first(&out, b"cref"), first(&out, b"asoc") + 16] {
        assert_eq!(&out[pos + 22..pos + 30], &(relocated as u64).to_be_bytes());
    }
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(
        file.decode_layer_rgba(0, out.len(), Default::default())
            .unwrap(),
        [[42, 42, 42, 255]]
    );
    // A URL can be used solely by metadata before a stream is externalized.
    let mut external = src.clone();
    external[color + 22..color + 30].fill(0);
    external[color + 34..color + 36].copy_from_slice(&1u16.to_be_bytes());
    let mut urls = 1u16.to_be_bytes().to_vec();
    append_url(&mut urls, "metadata").unwrap();
    let mut table = vec![];
    append_box(&mut table, b"dtbl", &urls).unwrap();
    let at = first(&external, b"jp2c");
    external.splice(at..at, table);
    let target = first(&external, b"xml ") + 8;
    let patch = first(&external, b"asoc") + 16 + 22;
    external[patch..patch + 8].copy_from_slice(&(target as u64).to_be_bytes());
    let output = rewrite(&external).unwrap();
    let mut file = JpxFile::parse(&output).unwrap();
    assert_eq!(
        file.data_references().collect::<Vec<_>>(),
        ["metadata", "raw"]
    );
    file.resolve_references(|url| (url == "metadata").then_some(original.as_slice()));
    assert_eq!(
        file.decode_layer_rgba(0, output.len(), Default::default())
            .unwrap(),
        [[42, 42, 42, 255]]
    );
    src[color + 22..color + 30].copy_from_slice(&(color as u64).to_be_bytes());
    assert!(rewrite(&src).is_err());
}
