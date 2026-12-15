use dicos::{tag, transfer, Concatenation, Dataset, DicosStorage, DimensionIndex, GrayImage, Vr};

fn source(syntax: &str) -> Dataset {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.1", "2.25.2")
        .unwrap();
    ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.3");
    ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.4");
    ds.put_string(tag::INSTANCE_NUMBER, Vr::IS, "7");
    let frames = (0..6)
        .map(|i| GrayImage::new(5, 3, 300 + i))
        .collect::<Vec<_>>();
    ds.set_gray_frames(&frames, 12, syntax).unwrap();
    ds.set_frame_dimensions(&[DimensionIndex::new(
        "2.25.5",
        tag::IN_STACK_POSITION_NUMBER,
        Some(tag::FRAME_CONTENT_SEQUENCE),
        &[6, 5, 4, 3, 2, 1],
    )])
    .unwrap();
    ds
}

fn split(ds: &Dataset) -> Vec<Dataset> {
    ds.split_concatenation("2.25.6", &[("2.25.7", 2), ("2.25.8", 1), ("2.25.9", 3)])
        .unwrap()
}

fn roundtrip(ds: &Dataset) -> Dataset {
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, ds).unwrap();
    dicos::parse(bytes.as_slice()).unwrap()
}

#[test]
fn frame_access_is_order_independent() {
    for syntax in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
    ] {
        let mut original = source(syntax);
        if original.is_encapsulated() {
            original.set_extended_offsets().unwrap();
        }
        let mut files = split(&original);
        for ds in &mut files {
            ds.validate_dicos_identity().unwrap();
            assert_eq!(
                ds.get_string(tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE),
                Some("2.25.1")
            );
            assert_eq!(
                ds.get_u32(tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION),
                Some(6)
            );
            assert_eq!(ds.get_u16(tag::IN_CONCATENATION_TOTAL_NUMBER), Some(3));
            if original.is_encapsulated() {
                let dicos::Value::U64s(offsets) =
                    &ds.get(tag::EXTENDED_OFFSET_TABLE).unwrap().value
                else {
                    panic!("expected OV offsets")
                };
                assert_eq!(offsets.len(), ds.number_of_frames() as usize);
                assert_eq!(offsets[0], 0);
            }
            *ds = roundtrip(ds);
        }
        files.reverse();
        let view = Concatenation::new(&files).unwrap();
        let merged = roundtrip(&view.reassemble().unwrap());
        merged.validate_dicos_identity().unwrap();
        assert_eq!(merged.get_string(tag::SOP_INSTANCE_UID), Some("2.25.1"));
        assert!(!merged.contains(tag::CONCATENATION_UID));
        assert_eq!(merged.number_of_frames(), 6);
        for i in 0..6 {
            assert_eq!(
                merged.gray_frame(i).unwrap(),
                original.gray_frame(i).unwrap()
            );
            assert_eq!(
                merged.frame_dimensions(i).unwrap(),
                original.frame_dimensions(i).unwrap()
            );
        }
        assert_eq!(view.number_of_frames(), 6);
        assert!(view.has_declared_total());
        assert!(view.frame(6).is_none());
        assert!(view.frame(usize::MAX).is_none());
        assert_eq!(
            view.parts()
                .map(|ds| ds.number_of_frames())
                .collect::<Vec<_>>(),
            [2, 1, 3]
        );
        for (i, local) in [0, 1, 0, 0, 1, 2].into_iter().enumerate() {
            let (ds, j) = view.frame(i).unwrap();
            assert_eq!(j, local);
            assert_eq!(ds.gray_frame(j).unwrap(), original.gray_frame(i).unwrap());
            assert_eq!(
                ds.frame_dimensions(j).unwrap(),
                original.frame_dimensions(i).unwrap()
            );
        }
    }
}

#[test]
fn missing_totals_allow_only_a_contiguous_prefix() {
    let mut files = split(&source(transfer::EXPLICIT_VR_LITTLE_ENDIAN));
    assert!(Concatenation::new(&files[..2]).is_err());
    for ds in &mut files {
        ds.remove(tag::IN_CONCATENATION_TOTAL_NUMBER);
        ds.remove(tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION);
    }
    let prefix = Concatenation::new(&files[..2]).unwrap();
    assert_eq!(prefix.number_of_frames(), 3);
    assert!(!prefix.has_declared_total());
    assert!(prefix.reassemble().is_err());
    assert!(Concatenation::new(&files[1..]).is_err());
    files.remove(1);
    assert!(Concatenation::new(&files).is_err());
}

#[test]
fn inconsistent_parts_are_rejected() {
    let parts = split(&source(transfer::EXPLICIT_VR_LITTLE_ENDIAN));
    assert!(Concatenation::new(&[]).is_err());
    let check = |change: fn(&mut Dataset)| {
        let mut files = parts.clone();
        change(&mut files[1]);
        assert!(Concatenation::new(&files).is_err());
    };
    check(|ds| ds.put_u32(tag::CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, 1));
    check(|ds| ds.put_u32(tag::CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, 3));
    check(|ds| ds.put_u16(tag::IN_CONCATENATION_NUMBER, Vr::US, 3));
    check(|ds| ds.put_u16(tag::ROWS, Vr::US, 4));
    check(|ds| ds.put_string(tag::INSTANCE_NUMBER, Vr::IS, "3"));
    check(|ds| ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "5"));
    check(|ds| ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.14"));
    check(|ds| {
        ds.put_string(
            tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE,
            Vr::UI,
            "2.25.13",
        )
    });
    check(|ds| ds.put_string(tag::CONCATENATION_UID, Vr::UI, "2.25.14"));
    check(|ds| ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![]));
    check(|ds| ds.put_sequence(tag::DIMENSION_INDEX_SEQUENCE, vec![]));
    check(|ds| ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![]));
    check(|ds| {
        ds.remove(tag::MEDIA_STORAGE_SOP_INSTANCE_UID);
        ds.put_string(tag::SOP_INSTANCE_UID, Vr::UI, "2.25.7")
    });
    check(|ds| ds.put_u16(tag::IN_CONCATENATION_TOTAL_NUMBER, Vr::US, 2));
}

#[test]
fn bad_splits_fail_before_copying_frames() {
    let ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    for parts in [
        [("2.25.7", 1), ("2.25.8", 4)],
        [("2.25.7", 1), ("2.25.8", 6)],
        [("2.25.7", 0), ("2.25.8", 6)],
        [("2.25.7", 3), ("2.25.7", 3)],
        [("2.25.1", 3), ("2.25.7", 3)],
        [("2.25.6", 3), ("2.25.7", 3)],
        [("2.25.01", 3), ("2.25.7", 3)],
    ] {
        assert!(ds.split_concatenation("2.25.6", &parts).is_err())
    }
    assert!(ds.split_concatenation("2.25.6", &[("2.25.7", 6)]).is_err());
    assert!(split(&ds)[0]
        .split_concatenation("2.25.15", &[("2.25.16", 1), ("2.25.17", 1)])
        .is_err());
}

#[test]
fn floating_point_preserves_special_values() {
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let values = [f64::NAN, 1.0, -0., f64::INFINITY, -1., f64::NEG_INFINITY];
    ds.set_double_float_frames(&values.map(|v| GrayImage::new(2, 1, v)))
        .unwrap();
    let files: Vec<_> = split(&ds).iter().map(roundtrip).collect();
    let view = Concatenation::new(&files).unwrap();
    let merged = roundtrip(&view.reassemble().unwrap());
    for (i, v) in values.iter().enumerate() {
        assert_eq!(
            merged.double_float_frame(i).unwrap()[0].to_bits(),
            v.to_bits()
        );
        let (part, j) = view.frame(i).unwrap();
        assert_eq!(
            part.double_float_frame(j).unwrap()[1].to_bits(),
            v.to_bits()
        );
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn split_whole_part2_collections() {
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let frames: Vec<_> = (0..6).map(|i| ds.gray_frame(i).unwrap()).collect();
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.precision = 12;
    opts.part2_transform = dicos::Jpeg2kComponentTransform::ReversibleDependency(vec![1, 1]);
    ds.set_jpeg2k_mc_gray_frames(&frames, &opts).unwrap();
    let selection = dicos::FrameSelection::Simple(&[1, 2, 5, 6]);
    let derived = roundtrip(&ds.extract_frames(selection, "2.25.99", "Test").unwrap());
    assert_eq!(derived.pixel_data().unwrap().num_frames(), 2);
    for (i, j) in [0, 1, 4, 5].into_iter().enumerate() {
        assert_eq!(derived.gray_frame(i).unwrap(), frames[j]);
    }
    let selection = dicos::FrameSelection::Simple(&[2, 3, 4, 5]);
    let mixed = ds.extract_frames(selection, "2.25.98", "Test").unwrap();
    assert_eq!(mixed.pixel_data().unwrap().num_frames(), 3);
    assert_eq!(
        mixed.pixel_data().unwrap().encapsulated_frame(1),
        ds.pixel_data().unwrap().encapsulated_frame(1)
    );
    let mixed = roundtrip(&mixed);
    for (i, f) in frames[1..5].iter().enumerate() {
        assert_eq!(&mixed.gray_frame(i).unwrap(), f);
    }
    assert_eq!(ds.pixel_data().unwrap().num_frames(), 3);
    // Only the middle collection straddles the split.
    let halves = ds
        .split_concatenation("2.25.6", &[("2.25.7", 3), ("2.25.8", 3)])
        .unwrap();
    let stream = |part: usize, index: usize| {
        halves[part]
            .pixel_data()
            .unwrap()
            .encapsulated_frame(index)
            .unwrap()
    };
    assert_eq!(
        stream(0, 0),
        ds.pixel_data().unwrap().encapsulated_frame(0).unwrap()
    );
    assert_eq!(
        stream(1, 1),
        ds.pixel_data().unwrap().encapsulated_frame(2).unwrap()
    );
    let joined = Concatenation::new(&halves).unwrap().reassemble().unwrap();
    assert_eq!(joined.pixel_data().unwrap().num_frames(), 4);
    for (i, expected) in frames.iter().enumerate() {
        assert_eq!(&joined.gray_frame(i).unwrap(), expected);
        assert_eq!(
            joined.frame_dimensions(i).unwrap(),
            ds.frame_dimensions(i).unwrap()
        );
    }
    let mut parts = ds
        .split_concatenation("2.25.6", &[("2.25.7", 2), ("2.25.8", 4)])
        .unwrap();
    for (i, part) in parts.iter_mut().enumerate() {
        let mut bytes = Vec::new();
        dicos::write_fragmented(&mut bytes, part, 16).unwrap();
        *part = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(part.pixel_data().unwrap().num_frames(), i + 1);
    }
    parts.reverse();
    let view = Concatenation::new(&parts).unwrap();
    let merged = view.reassemble().unwrap();
    assert!(!merged.contains(tag::EXTENDED_OFFSET_TABLE));
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, &merged).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.pixel_data(), roundtrip(&ds).pixel_data());
    for (i, frame) in frames.iter().enumerate() {
        let (part, local) = view.frame(i).unwrap();
        assert_eq!(&part.gray_frame(local).unwrap(), frame);
        assert_eq!(&parsed.gray_frame(i).unwrap(), frame);
        assert_eq!(
            parsed.frame_dimensions(i).unwrap(),
            ds.frame_dimensions(i).unwrap()
        );
    }
    for count in [Some("3"), Some("7"), None] {
        ds.remove(tag::NUMBER_OF_FRAMES);
        if let Some(n) = count {
            ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, n);
        }
        assert!(ds.validate_dicos_file().is_err());
        let mut out = Vec::new();
        assert!(dicos::write_dicos(&mut out, &ds).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn split_preserves_repeated_overlay_frames() {
    use dicos::OverlayKind::*;
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_IMAGE_FRAME,
    ] {
        let mut ds = source(uid);
        let masks = (0..6)
            .map(|i| {
                GrayImage::from_data(3, 3, (0..9).map(|j| j == i % 3 || j == 8).collect()).unwrap()
            })
            .collect::<Vec<_>>();
        ds.set_overlay(0x601e, RegionOfInterest, [-1, 2], Some(0), &masks)
            .unwrap();
        ds.set_overlay(
            0x6000,
            Graphics,
            [1, 1],
            None,
            &[GrayImage::new(1, 1, true)],
        )
        .unwrap();
        let mut files = ds
            .split_concatenation("2.25.6", &[("2.25.7", 3), ("2.25.8", 3)])
            .unwrap();
        for file in &mut files {
            *file = roundtrip(file);
            assert_eq!(file.overlay(0x601e).unwrap().frame_count(), 3);
        }
        files.reverse();
        let view = Concatenation::new(&files).unwrap();
        let merged = roundtrip(&view.reassemble().unwrap());
        for (i, expected) in masks.iter().enumerate() {
            let (part, j) = view.frame(i).unwrap();
            for (image, index) in [(part, j), (&merged, i)] {
                let plane = image.overlay(0x601e).unwrap();
                assert_eq!(plane.origin, [-1, 2]);
                assert!(plane
                    .frame(index)
                    .unwrap()
                    .eq(expected.data().iter().copied()));
                assert!(image
                    .overlay(0x6000)
                    .unwrap()
                    .frame(index)
                    .unwrap()
                    .eq([true]));
            }
        }
    }
}

#[test]
fn reject_overlays_that_would_move_to_different_frames() {
    use dicos::OverlayKind::Graphics;
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let mask = GrayImage::new(2, 2, true);
    for masks in [
        vec![mask.clone()],
        (0..6).map(|i| GrayImage::new(2, 2, i < 3)).collect(),
    ] {
        ds.set_overlay(0x6000, Graphics, [1, 1], Some(0), &masks)
            .unwrap();
        assert!(ds
            .split_concatenation("2.25.6", &[("2.25.7", 3), ("2.25.8", 3)])
            .is_err());
    }
    let mut parts = split(&source(transfer::EXPLICIT_VR_LITTLE_ENDIAN));
    for part in &mut parts {
        part.set_overlay(
            0x6000,
            Graphics,
            [1, 1],
            Some(0),
            std::slice::from_ref(&mask),
        )
        .unwrap();
    }
    let view = Concatenation::new(&parts).unwrap();
    assert!(view.reassemble().is_err());
}

#[test]
fn identical_masks_become_shared_across_unequal_parts() {
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.set_overlay(
        0x6000,
        dicos::OverlayKind::Graphics,
        [1, 1],
        Some(0),
        &vec![GrayImage::new(3, 3, true); 6],
    )
    .unwrap();
    let mut parts = split(&ds);
    let view = Concatenation::new(&parts).unwrap();
    let merged = view.reassemble().unwrap();
    for part in parts.iter().chain([&merged]) {
        let plane = part.overlay(0x6000).unwrap();
        assert_eq!(plane.first_frame(), None);
        for i in 0..part.number_of_frames() as usize {
            assert!(plane.frame(i).unwrap().eq([true; 9]));
        }
    }
    for part in &mut parts {
        part.put_string(tag::NUMBER_OF_FRAMES_IN_OVERLAY, Vr::IS, "2");
    }
    assert!(Concatenation::new(&parts).is_err());
}

#[test]
fn embedded_masks_follow_the_stored_pixels() {
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.set_overlay(
        0x6000,
        dicos::OverlayKind::Graphics,
        [1, 1],
        Some(0),
        &vec![GrayImage::new(5, 3, false); 6],
    )
    .unwrap();
    ds.remove(tag::OVERLAY_DATA);
    ds.put_u16(tag::OVERLAY_BITS_ALLOCATED, Vr::US, 16);
    ds.put_u16(tag::OVERLAY_BIT_POSITION, Vr::US, 15);
    let dicos::Value::PixelData(dicos::PixelData::Native { frames }) =
        &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
    else {
        unreachable!()
    };
    for (i, frame) in frames.iter_mut().enumerate() {
        frame[i] |= 1 << 15;
    }
    assert!(ds
        .split_concatenation("2.25.6", &[("2.25.7", 4), ("2.25.8", 2)])
        .is_err());
    let parts = ds
        .split_concatenation("2.25.6", &[("2.25.7", 3), ("2.25.8", 3)])
        .unwrap();
    let view = Concatenation::new(&parts).unwrap();
    let merged = view.reassemble().unwrap();
    assert_eq!(merged.pixel_data(), ds.pixel_data());
    for i in 0..6 {
        let (part, j) = view.frame(i).unwrap();
        for (image, index) in [(part, j), (&merged, i)] {
            assert!(image
                .overlay(0x6000)
                .unwrap()
                .frame(index)
                .unwrap()
                .eq((0..15).map(|x| x == i)));
        }
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn one_part2_collection_can_span_three_files() {
    use dicos::{RgbImage32, YbrImage};
    let uid = transfer::JPEG_2000_MC_LOSSLESS;
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let values = [i32::MIN, -1, 0, 1, 555, i32::MAX];
    let signed = values.map(|v| GrayImage::new(5, 3, v));
    let rgb = values.map(|v| RgbImage32::new(5, 3, [v as u32, !v as u32, 7]));
    let ybr = values.map(|v| YbrImage::new(5, 3, [v as u8 as u16, 25, 192]));
    for mode in 0..3 {
        match mode {
            0 => ds.set_signed_gray32_frames(&signed, uid).unwrap(),
            1 => ds.set_rgb32_frames(&rgb, uid).unwrap(),
            _ => ds.set_ybr_full_frames(&ybr, 8, uid).unwrap(),
        }
        assert_eq!(ds.pixel_data().unwrap().num_frames(), 1);
        let mut parts = split(&ds);
        for part in &mut parts {
            let mut bytes = vec![];
            dicos::write_fragmented(&mut bytes, part, 32).unwrap();
            *part = dicos::parse_dicos(bytes.as_slice()).unwrap();
        }
        parts.reverse();
        let joined = Concatenation::new(&parts).unwrap().reassemble().unwrap();
        assert_eq!(joined.transfer_syntax().uid(), uid);
        assert_eq!(joined.pixel_data().unwrap().num_frames(), 3);
        assert!(!joined.contains(tag::EXTENDED_OFFSET_TABLE));
        for i in 0..6 {
            match mode {
                0 => assert_eq!(
                    joined.gray32_frame(i).unwrap().data(),
                    [values[i] as u32; 15]
                ),
                1 => assert_eq!(joined.rgb32_frame(i).unwrap(), rgb[i]),
                _ => assert_eq!(joined.ybr_frame(i).unwrap(), ybr[i]),
            }
        }
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn partial_annex_j_color_outputs_describe_reconstructed_rgb() {
    use dicos::{
        FrameSelection, Jpeg2kComponentTransform::*, Jpeg2kOptions, Jpeg2kQuantization,
        Jpeg2kQuantizationStep, RgbImage,
    };
    let frames: Vec<_> = (0..6u16)
        .map(|i| RgbImage::new(5, 3, [100 + i, 800 - i, 300 * i]))
        .collect();
    for photo in ["YBR_RCT", "YBR_ICT"] {
        let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 12;
        opts.part2_transform = ReversibleDependency(vec![1, 1]);
        if photo == "YBR_ICT" {
            opts.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
                exponent: 12,
                mantissa: 0,
            });
            opts.part2_transform = IrreversibleDependency(vec![0.5]);
        }
        ds.set_jpeg2k_mc_rgb_frames(&frames, &opts).unwrap();
        // Simulate a sender labeling an Annex J transform like a Part 1 transform.
        let pi = tag::PHOTOMETRIC_INTERPRETATION;
        ds.put_string(pi, Vr::CS, photo);
        let original: Vec<_> = (0..6).map(|i| ds.rgb_frame(i).unwrap()).collect();
        let whole = ds
            .extract_frames(FrameSelection::Simple(&[1, 2]), "2.25.91", "Test")
            .unwrap();
        assert_eq!(whole.get_string(pi), Some(photo));
        let mixed = roundtrip(
            &ds.extract_frames(FrameSelection::Simple(&[1, 2, 4]), "2.25.92", "Test")
                .unwrap(),
        );
        assert_eq!(mixed.get_string(pi), Some("RGB"));
        for (i, j) in [0, 1, 3].into_iter().enumerate() {
            assert_eq!(mixed.rgb_frame(i).unwrap(), original[j]);
        }
        let parts = split(&ds);
        // Compare before serialization adds even-length fragment padding.
        assert_eq!(
            parts[0].pixel_data().unwrap().encapsulated_frame(0),
            ds.pixel_data().unwrap().encapsulated_frame(0)
        );
        let parts: Vec<_> = parts.iter().map(roundtrip).collect();
        for part in &parts {
            assert_eq!(part.get_string(pi), Some("RGB"));
            assert_eq!(
                part.get_string(tag::LOSSY_IMAGE_COMPRESSION),
                ds.get_string(tag::LOSSY_IMAGE_COMPRESSION)
            );
        }
        let joined = Concatenation::new(&parts).unwrap().reassemble().unwrap();
        for (i, expected) in original.iter().enumerate() {
            assert_eq!(&joined.rgb_frame(i).unwrap(), expected);
        }
        assert_eq!(ds.get_string(pi), Some(photo));
    }
}

#[test]
fn reject_group_conflicts_even_outside_selected_frames() {
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let key = tag::PIXEL_MEASURES_SEQUENCE;
    let mut item = Dataset::new();
    item.put_sequence(key, vec![Dataset::new()]);
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![item.clone()]);
    let mut groups = vec![Dataset::new(); 6];
    groups[5] = item;
    ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, groups);
    assert!(ds.validate_functional_groups().is_err());
    assert!(ds
        .extract_frames(dicos::FrameSelection::Simple(&[1]), "2.25.88", "Test")
        .is_err());
    assert!(ds
        .split_concatenation("2.25.6", &[("2.25.7", 3), ("2.25.8", 3)])
        .is_err());
}

#[test]
fn shared_logical_metadata_survives_unequal_parts() {
    use dicos::{FrameOfInterest, FrameSelection};
    let times = |ds: &Dataset| ds.frame_times_ms().unwrap().unwrap().collect::<Vec<_>>();
    for variable in [false, true] {
        let mut ds = source(transfer::ENCAPSULATED_UNCOMPRESSED);
        ds.set_representative_frame_index(Some(5)).unwrap();
        let mark = FrameOfInterest {
            index: 5,
            description: Some("Last"),
            kind: None,
        };
        ds.set_frames_of_interest(&[mark, FrameOfInterest { index: 0, ..mark }, mark])
            .unwrap();
        ds.set_display_frame_range(3..5).unwrap();
        ds.put_string(tag::FRAME_LABEL_VECTOR, Vr::SH, r"a\b\c\d\e\f");
        ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_LABEL_VECTOR);
        if variable {
            ds.set_frame_time_vector_ms(10., &[0., 1., 2., 3., 4., 5.])
                .unwrap();
        } else {
            ds.set_frame_time_ms(10., 0.3).unwrap();
        }
        let original = times(&ds);
        let mut files = split(&ds);
        for (part, range) in files.iter_mut().zip([0..2, 2..3, 3..6]) {
            let mut bytes = vec![];
            dicos::write_dicos(&mut bytes, part).unwrap();
            *part = dicos::parse_dicos(bytes.as_slice()).unwrap();
            assert_eq!(part.logical_frame_range().unwrap(), range);
            assert_eq!(times(part), original[range]);
            assert_eq!(part.representative_frame_index().unwrap(), Some(5));
            assert_eq!(part.frames_of_interest().unwrap().count(), 3);
        }
        assert!(files[0].display_frame_range().unwrap().is_empty());
        assert_eq!(files[2].display_frame_range().unwrap(), 0..2);
        let clip = files[2]
            .extract_frames(FrameSelection::Simple(&[1, 3]), "2.25.123", "Test")
            .unwrap();
        assert_eq!(clip.representative_frame_index().unwrap(), Some(1));
        assert_eq!(
            clip.frames_of_interest().unwrap().collect::<Vec<_>>(),
            [FrameOfInterest { index: 1, ..mark }; 2]
        );
        assert_eq!(clip.display_frame_range().unwrap(), 0..1);
        assert_eq!(clip.get_strs(tag::FRAME_LABEL_VECTOR).unwrap(), ["d", "f"]);
        assert_eq!(times(&clip), [original[3], original[5]]);
        let merged = Concatenation::new(&files).unwrap().reassemble().unwrap();
        assert_eq!(times(&merged), original);
        assert_eq!(merged.display_frame_range().unwrap(), 3..5);
        assert_eq!(merged.frames_of_interest().unwrap().count(), 3);
        for part in &mut files {
            part.remove(tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION);
            part.remove(tag::IN_CONCATENATION_TOTAL_NUMBER);
        }
        let prefix = Concatenation::new(&files[..2]).unwrap();
        assert!(!prefix.has_declared_total());
        assert_eq!(times(&files[1]), original[2..3]);
    }
}

#[test]
fn checked_part_rejects_impossible_offsets_and_totals() {
    use tag::*;
    let files = split(&source(transfer::EXPLICIT_VR_LITTLE_ENDIAN));
    let bad = |change: fn(&mut Dataset)| {
        let mut ds = files[1].clone();
        change(&mut ds);
        let mut bytes = vec![];
        assert!(dicos::write_dicos(&mut bytes, &ds).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, &ds).unwrap();
        assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
    };
    bad(|ds| {
        ds.remove(CONCATENATION_UID);
    });
    bad(|ds| {
        ds.remove(SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE);
    });
    bad(|ds| {
        ds.remove(CONCATENATION_FRAME_OFFSET_NUMBER);
    });
    bad(|ds| ds.put_u16(IN_CONCATENATION_NUMBER, Vr::US, 0));
    bad(|ds| ds.put_u16(IN_CONCATENATION_NUMBER, Vr::US, 1));
    bad(|ds| ds.put_u16(IN_CONCATENATION_TOTAL_NUMBER, Vr::US, 2));
    bad(|ds| ds.put_u32(CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, 0));
    bad(|ds| ds.put_u32(CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, u32::MAX));
    bad(|ds| ds.put_u32(TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION, Vr::UL, 3));
    bad(|ds| ds.put_u16(REPRESENTATIVE_FRAME_NUMBER, Vr::US, 7));
    bad(|ds| ds.put_string(FRAME_LABEL_VECTOR, Vr::SH, "only local"));
    bad(|ds| ds.put_string(SLICE_LOCATION_VECTOR, Vr::DS, r"1\2\3\4\5\1e999"));
}

#[test]
fn conflicting_stack_positions_across_part_boundaries() {
    use dicos::{FrameGeometry, GeometrySpace, StackPosition};
    let mut ds = source(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let planes: Vec<_> = (0..6)
        .map(|z| FrameGeometry {
            position: [0., 0., f64::from(z)],
            row_direction: [1., 0., 0.],
            column_direction: [0., 1., 0.],
            pixel_spacing: [1., 1.],
        })
        .collect();
    ds.set_frame_geometries(GeometrySpace::Patient, &planes)
        .unwrap();
    let positions: Vec<_> = (1..=6)
        .rev()
        .map(|position| StackPosition { id: "A", position })
        .collect();
    ds.set_frame_stack_positions(&positions).unwrap();
    let mut parts = split(&ds);
    let merged = Concatenation::new(&parts).unwrap().reassemble().unwrap();
    assert_eq!(merged.frame_stack_position(2).unwrap(), Some(positions[2]));
    parts[1].set_frame_stack_positions(&[positions[0]]).unwrap();
    parts[1].validate_functional_groups().unwrap();
    parts.reverse();
    assert!(Concatenation::new(&parts).is_err());
}
