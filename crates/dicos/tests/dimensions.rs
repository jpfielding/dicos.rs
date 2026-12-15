use dicos::{tag, Dataset, DicosStorage, Element, Tag, Value, Vr};

fn indexed(pointer: Tag, indices: Vec<u32>) -> Dataset {
    let mut ds = Dataset::new();
    ds.put_string(tag::SOP_CLASS_UID, Vr::UI, DicosStorage::Ct.uid());
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "1");
    let mut dimension = Dataset::new();
    dimension.put_tag(tag::DIMENSION_INDEX_POINTER, pointer);
    dimension.put_tag(tag::FUNCTIONAL_GROUP_POINTER, tag::FRAME_CONTENT_SEQUENCE);
    dimension.put_string(tag::DIMENSION_ORGANIZATION_UID, Vr::UI, "2.25.123");
    ds.put_sequence(tag::DIMENSION_INDEX_SEQUENCE, vec![dimension]);
    let mut content = Dataset::new();
    content.insert(Element::new(
        tag::DIMENSION_INDEX_VALUES,
        Vr::UL,
        Value::U32s(indices),
    ));
    content.put_u32(tag::IN_STACK_POSITION_NUMBER, Vr::UL, 42);
    let mut frame = Dataset::new();
    frame.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![content]);
    ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![frame]);
    ds
}

#[test]
fn frame_coordinates_are_ordinals_and_pointers_survive_rewrite() {
    let mut ds = indexed(tag::IN_STACK_POSITION_NUMBER, vec![1]);
    let pointers = vec![tag::FRAME_CONTENT_SEQUENCE, tag::PLANE_POSITION_SEQUENCE];
    ds.insert(Element::new(
        tag::FRAME_INCREMENT_POINTER,
        Vr::AT,
        Value::Tags(pointers.clone()),
    ));
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.dicos_storage(), Some(DicosStorage::Ct));
    assert_eq!(parsed.get_tag(tag::FRAME_INCREMENT_POINTER), None);
    assert_eq!(
        parsed
            .get(tag::FRAME_INCREMENT_POINTER)
            .unwrap()
            .value
            .as_tags(),
        Some(pointers.as_slice())
    );
    let dims = parsed.frame_dimensions(0).unwrap();
    assert_eq!(dims.len(), 1);
    let dim = dims[0];
    assert_eq!(dim.organization_uid, "2.25.123");
    assert_eq!(dim.index, 1);
    let items = parsed
        .functional_group(0, dim.functional_group.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(items[0].get_u32(dim.pointer), Some(42));
    assert!(parsed.frame_dimensions(1).is_err());
}

#[test]
fn reject_inconsistent_index_metadata_without_reordering_or_guessing() {
    assert!(Dataset::new().frame_dimensions(0).unwrap().is_empty());
    for ds in [
        indexed(tag::IN_STACK_POSITION_NUMBER, vec![0]),
        indexed(tag::IN_STACK_POSITION_NUMBER, vec![1, 2]),
        indexed(tag::DIMENSION_INDEX_VALUES, vec![1]),
        indexed(tag::FRAME_CONTENT_SEQUENCE, vec![1]),
    ] {
        assert!(ds.frame_dimensions(0).is_err());
    }
    let mut ds = indexed(tag::STACK_ID, vec![1]);
    let mut shared = Dataset::new();
    shared.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![Dataset::new()]);
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    assert!(ds.frame_dimensions(0).is_err());
    ds.remove(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE);
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    assert!(ds.frame_dimensions(0).is_err());
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "bad");
    assert!(ds.frame_dimensions(0).is_err());
}

#[test]
fn write_dimensions_preserves_content_pixels_and_order() {
    use dicos::{transfer, DimensionIndex, GrayImage};
    let mut ds = Dataset::new();
    let frames = [GrayImage::new(3, 2, 900), GrayImage::new(3, 2, 100)];
    ds.set_gray_frames(&frames, 12, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let mut shared = Dataset::new();
    shared.put_sequence(tag::PIXEL_MEASURES_SEQUENCE, vec![Dataset::new()]);
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    let per_frame = [42, 12].map(|position| {
        let mut frame = Dataset::new();
        let mut content = Dataset::new();
        content.put_string(tag::STACK_ID, Vr::SH, "CT");
        content.put_u32(tag::IN_STACK_POSITION_NUMBER, Vr::UL, position);
        frame.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![content]);
        frame.put_sequence(tag::PLANE_POSITION_SEQUENCE, vec![Dataset::new()]);
        frame
    });
    ds.put_sequence(
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        Vec::from(per_frame),
    );
    let group = Some(tag::FRAME_CONTENT_SEQUENCE);
    let stack = DimensionIndex::new("2.25.456", tag::STACK_ID, group, &[1, 1]);
    let mut position =
        DimensionIndex::new("2.25.456", tag::IN_STACK_POSITION_NUMBER, group, &[2, 1]);
    position.label = Some("Position");
    let plane = DimensionIndex::new("2.25.123", tag::PLANE_POSITION_SEQUENCE, None, &[7, 7]);
    ds.set_frame_dimensions(&[position]).unwrap();
    ds.set_frame_dimensions(&[stack, position, plane]).unwrap();
    for implicit in [false, true] {
        let mut bytes = Vec::new();
        if implicit {
            dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
        } else {
            dicos::write(&mut bytes, &ds).unwrap();
        }
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        let orgs = parsed
            .get_sequence(tag::DIMENSION_ORGANIZATION_SEQUENCE)
            .unwrap();
        assert_eq!(
            orgs.iter()
                .map(|o| o.get_string(tag::DIMENSION_ORGANIZATION_UID).unwrap())
                .collect::<Vec<_>>(),
            ["2.25.456", "2.25.123"]
        );
        for (i, frame) in frames.iter().enumerate() {
            let dims = parsed.frame_dimensions(i).unwrap();
            assert_eq!(
                dims.iter().map(|d| d.index).collect::<Vec<_>>(),
                [1, position.values[i], 7]
            );
            assert_eq!(dims[1].label, Some("Position"));
            assert_eq!(dims[2].functional_group, None);
            assert_eq!(
                dims[1].elements(&parsed, i).unwrap()[0].value.as_u32(),
                Some([42, 12][i])
            );
            let plane = dims[2].elements(&parsed, i).unwrap();
            assert_eq!(plane[0].tag, tag::PLANE_POSITION_SEQUENCE);
            assert_eq!(plane[0].vr, Vr::SQ);
            let content = &parsed
                .functional_group(i, tag::FRAME_CONTENT_SEQUENCE)
                .unwrap()
                .unwrap()[0];
            assert_eq!(
                content.get_u32(tag::IN_STACK_POSITION_NUMBER),
                Some([42, 12][i])
            );
            assert_eq!(content.get_string(tag::STACK_ID), Some("CT"));
            for key in [tag::PLANE_POSITION_SEQUENCE, tag::PIXEL_MEASURES_SEQUENCE] {
                assert!(parsed.functional_group(i, key).unwrap().is_some());
            }
            assert_eq!(&parsed.gray_frame(i).unwrap(), frame);
        }
    }
}

#[test]
fn write_private_dimensions_and_reject_bad_definitions_atomically() {
    use dicos::DimensionIndex;
    let mut ds = Dataset::new();
    let mut dim = DimensionIndex::new(
        "2.25.123",
        Tag::new(0x0011, 0x1010),
        Some(Tag::new(0x0013, 0x1001)),
        &[9],
    );
    dim.private_creator = Some("EXAMPLE");
    dim.functional_group_private_creator = Some("EXAMPLE_GROUP");
    ds.set_frame_dimensions(&[dim]).unwrap();
    let mut before = Vec::new();
    dicos::write(&mut before, &ds).unwrap();
    let parsed = dicos::parse(before.as_slice()).unwrap();
    let actual = parsed.frame_dimensions(0).unwrap()[0];
    assert_eq!(actual.private_creator, dim.private_creator);
    assert_eq!(
        actual.functional_group_private_creator,
        dim.functional_group_private_creator
    );
    assert_eq!(actual.index, 9);
    assert!(ds.set_frame_dimensions(&[]).is_err());
    for bad in [
        DimensionIndex { values: &[], ..dim },
        DimensionIndex {
            values: &[1, 2],
            ..dim
        },
        DimensionIndex {
            values: &[0],
            ..dim
        },
        DimensionIndex {
            label: Some("a\\b"),
            ..dim
        },
        DimensionIndex {
            private_creator: None,
            ..dim
        },
        DimensionIndex {
            functional_group_private_creator: None,
            ..dim
        },
        DimensionIndex {
            private_creator: Some("é"),
            ..dim
        },
        DimensionIndex {
            functional_group: Some(dim.pointer),
            ..dim
        },
        DimensionIndex {
            organization_uid: "2.03",
            ..dim
        },
        DimensionIndex {
            pointer: tag::STACK_ID,
            ..dim
        },
        DimensionIndex {
            pointer: tag::DIMENSION_INDEX_VALUES,
            ..dim
        },
    ] {
        assert!(ds.set_frame_dimensions(&[dim, bad]).is_err());
    }
    let mut after = Vec::new();
    dicos::write(&mut after, &ds).unwrap();
    assert_eq!(before, after);
}

#[test]
fn writing_rejects_inconsistent_functional_groups_before_mutation() {
    use dicos::DimensionIndex;
    let dim = DimensionIndex::new(
        "2.25.456",
        tag::STACK_ID,
        Some(tag::FRAME_CONTENT_SEQUENCE),
        &[1],
    );
    let original = indexed(tag::IN_STACK_POSITION_NUMBER, vec![1]);
    let mut shared = Dataset::new();
    shared.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![Dataset::new()]);
    let mut bad_frame = Dataset::new();
    bad_frame.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![Dataset::new(); 2]);
    for (key, items) in [
        (tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]),
        (
            tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![Dataset::new(); 2],
        ),
        (tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![bad_frame]),
        (tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![]),
    ] {
        let mut ds = original.clone();
        ds.put_sequence(key, items);
        let before = ds.clone();
        assert!(ds.set_frame_dimensions(&[dim]).is_err());
        assert_eq!(before, ds);
    }
}

#[test]
fn private_functional_groups_use_local_reservations() {
    let mut ds = Dataset::new();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let mut common = Dataset::new();
    let group = || Value::Sequence(vec![Dataset::new()]);
    common.put_private(0x19, "A", 7, Vr::SQ, group()).unwrap();
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![common]);
    let mut local = Dataset::new();
    local.put_private(0x19, "B", 7, Vr::SQ, group()).unwrap();
    local.put_private(0x19, "A", 8, Vr::SQ, group()).unwrap();
    ds.put_sequence(
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![Dataset::new(), local.clone()],
    );
    ds.validate_functional_groups().unwrap();
    let key = local.put_private(0x19, "A", 7, Vr::SQ, group()).unwrap();
    assert_eq!(key, Tag::new(0x19, 0x1107));
    ds.put_sequence(
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![Dataset::new(), local],
    );
    assert!(ds.validate_functional_groups().is_err());
}

#[test]
fn checked_dimension_organizations_and_values() {
    use tag::*;
    let mut ds = indexed(IN_STACK_POSITION_NUMBER, vec![5]);
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.1", "2.25.2")
        .unwrap();
    ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
    let reject = |bad: &Dataset| {
        assert!(bad.validate_functional_groups().is_err());
        let mut bytes = Vec::new();
        assert!(dicos::write_dicos(&mut bytes, bad).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, bad).unwrap();
        assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
    };
    reject(&ds);
    let mut org = Dataset::new();
    org.put_string(DIMENSION_ORGANIZATION_UID, Vr::UI, "2.25.123");
    ds.put_sequence(DIMENSION_ORGANIZATION_SEQUENCE, vec![org]);
    ds.validate_dicos_file().unwrap();
    for key in [
        DIMENSION_INDEX_SEQUENCE,
        PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
    ] {
        let mut bad = ds.clone();
        bad.remove(key);
        reject(&bad);
    }
    for values in [vec![0], vec![1, 2]] {
        let mut bad = ds.clone();
        let mut source = indexed(IN_STACK_POSITION_NUMBER, values);
        bad.insert(source.remove(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE).unwrap());
        reject(&bad);
    }
    let axis = &ds.get_sequence(DIMENSION_INDEX_SEQUENCE).unwrap()[0];
    let mut bad = ds.clone();
    for edit in [
        DIMENSION_ORGANIZATION_UID,
        DIMENSION_INDEX_POINTER,
        FUNCTIONAL_GROUP_POINTER,
    ] {
        let mut item = axis.clone();
        match edit {
            DIMENSION_ORGANIZATION_UID => item.put_string(edit, Vr::UI, "2.25.124"),
            DIMENSION_INDEX_POINTER => item.put_tag(edit, Tag::new(0x19, 0x1001)),
            _ => item.put_tag(edit, IN_STACK_POSITION_NUMBER),
        }
        bad.put_sequence(DIMENSION_INDEX_SEQUENCE, vec![item]);
        reject(&bad);
    }
    ds.remove(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    ds.put_string(DIMENSION_ORGANIZATION_TYPE, Vr::CS, "TILED_FULL");
    ds.validate_dicos_file().unwrap();
    assert!(ds.frame_dimensions(0).unwrap().is_empty());
    ds.remove(DIMENSION_INDEX_SEQUENCE);
    ds.validate_dicos_file().unwrap();
}

#[test]
fn resolve_dimension_creators_in_each_group_and_item() {
    use dicos::DimensionIndex;
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.1", "2.25.2")
        .unwrap();
    ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.4");
    ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.5");
    ds.put_string(tag::INSTANCE_NUMBER, Vr::IS, "1");
    ds.set_gray_frames(
        &[
            dicos::GrayImage::new(2, 1, 10),
            dicos::GrayImage::new(2, 1, 20),
        ],
        8,
        dicos::transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let group = Tag::new(0x19, 0x1002);
    let pointer = Tag::new(0x21, 0x1007);
    let mut axis = DimensionIndex::new("2.25.3", pointer, Some(group), &[8, 9]);
    axis.private_creator = Some("VALUE");
    axis.functional_group_private_creator = Some("GROUP");
    let mut whole = DimensionIndex::new("2.25.3", group, None, &[8, 9]);
    whole.private_creator = Some("GROUP");
    let mut shared = Dataset::new();
    shared
        .put_private(
            group.group,
            "OTHER",
            2,
            Vr::SQ,
            Value::Sequence(vec![Dataset::new()]),
        )
        .unwrap();
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    let mut first = Dataset::new();
    first
        .put_private(pointer.group, "OTHER", 7, Vr::UL, Value::U32(99))
        .unwrap();
    let mut second = first.clone();
    let mut third = Dataset::new();
    first
        .put_private(pointer.group, "VALUE", 7, Vr::UL, Value::U32(42))
        .unwrap();
    third
        .put_private(pointer.group, "VALUE", 7, Vr::UL, Value::U32(37))
        .unwrap();
    second
        .put_private(pointer.group, "VALUE", 8, Vr::UL, Value::U32(123))
        .unwrap();
    let mut frame = Dataset::new();
    frame
        .put_private(group.group, "UNRELATED", 2, Vr::SQ, Value::Sequence(vec![]))
        .unwrap();
    frame
        .put_private(
            group.group,
            "GROUP",
            2,
            Vr::SQ,
            Value::Sequence(vec![first, second, third]),
        )
        .unwrap();
    ds.put_sequence(
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![frame, Dataset::new()],
    );
    ds.set_frame_dimensions(&[axis, whole]).unwrap();
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    let parts = parsed
        .split_concatenation("2.25.6", &[("2.25.7", 1), ("2.25.8", 1)])
        .unwrap();
    let joined = dicos::Concatenation::new(&parts)
        .unwrap()
        .reassemble()
        .unwrap();
    for image in [&ds, &parsed, &joined] {
        let dims = image.frame_dimensions(0).unwrap();
        let values = dims[0].elements(image, 0).unwrap();
        assert_eq!(
            values
                .iter()
                .map(|e| (e.tag.element, e.value.as_u32()))
                .collect::<Vec<_>>(),
            [(0x1107, Some(42)), (0x1007, Some(37))]
        );
        let groups = dims[1].elements(image, 0).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].tag, Tag::new(0x19, 0x1102));
        assert!(matches!(&groups[0].value, Value::Sequence(items) if items.len() == 3));
        let mut incomplete = dims[0];
        incomplete.private_creator = None;
        assert!(incomplete.elements(image, 0).is_err());
        for dim in dims {
            assert!(dim.elements(image, 1).unwrap().is_empty());
            assert!(dim.elements(image, 2).is_err());
        }
    }
    let mut shared = Dataset::new();
    shared
        .put_private(
            group.group,
            "GROUP",
            2,
            Vr::SQ,
            Value::Sequence(vec![Dataset::new()]),
        )
        .unwrap();
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    let dim = ds.frame_dimensions(0).unwrap()[1];
    assert!(dim.elements(&ds, 0).is_err());
    assert_eq!(dim.elements(&ds, 1).unwrap()[0].tag, group);
}
