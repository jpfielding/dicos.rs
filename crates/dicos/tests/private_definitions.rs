use dicos::{
    parse, parse_dicos, tag::*, write, write_dicos, write_implicit_vr, Dataset, DicosStorage,
    Element, Value, Vr,
};

const GROUP: u16 = 0x19;
const OWNER: &str = "EXAMPLE~1";

fn definition(offset: u16, vr: &str) -> Dataset {
    let mut d = Dataset::new();
    d.put_u16(PRIVATE_DATA_ELEMENT, Vr::US, offset);
    d.put_string(PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION, Vr::CS, vr);
    d.put_u32(PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, Vr::UL, 1);
    d.put_string(
        PRIVATE_DATA_ELEMENT_KEYWORD,
        Vr::UC,
        format!("Example{offset}"),
    );
    d.put_string(
        PRIVATE_DATA_ELEMENT_NAME,
        Vr::UC,
        format!("Example {offset}"),
    );
    d
}

fn file(defs: Vec<Dataset>) -> Dataset {
    let mut block = Dataset::new();
    block.put_u16(PRIVATE_GROUP_REFERENCE, Vr::US, GROUP);
    block.put_string(PRIVATE_CREATOR_REFERENCE, Vr::LO, OWNER);
    block.put_string(BLOCK_IDENTIFYING_INFORMATION_STATUS, Vr::CS, "UNSAFE");
    block.put_sequence(PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, defs);
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.123", "2.25.456")
        .unwrap();
    ds.put_sequence(PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, vec![block]);
    ds
}

fn implicit(ds: &Dataset) -> Vec<u8> {
    let mut bytes = vec![];
    write_implicit_vr(&mut bytes, ds).unwrap();
    bytes
}

#[test]
fn resolves_local_reservations_and_text_before_charset_conversion() {
    let mut ds = file(vec![
        definition(1, "SL"),
        definition(2, "LO"),
        definition(3, "AT"),
    ]);
    ds.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 100");
    ds.put_private(GROUP, OWNER, 1, Vr::SL, Value::I32(-123))
        .unwrap();
    ds.put_private(GROUP, OWNER, 3, Vr::AT, Value::Tags(vec![ROWS]))
        .unwrap();
    let mut child = Dataset::new();
    child
        .put_private(GROUP, "OTHER", 1, Vr::OB, Value::Bytes(vec![1, 2, 3, 4]))
        .unwrap();
    child.put_string(Tag::new(GROUP, 0xf3), Vr::LO, OWNER);
    child
        .put_private(GROUP, OWNER, 1, Vr::SL, Value::I32(789))
        .unwrap();
    child
        .put_private(GROUP, OWNER, 2, Vr::LO, Value::Str("café".into()))
        .unwrap();
    // The sequence precedes the definition on the wire.
    ds.put_sequence(CODING_SCHEME_IDENTIFICATION_SEQUENCE, vec![child]);
    let read = parse_dicos(implicit(&ds).as_slice()).unwrap();
    assert_eq!(
        read.get(Tag::new(GROUP, 0x1001)).unwrap().value,
        Value::I32(-123)
    );
    assert_eq!(read.get_tag(Tag::new(GROUP, 0x1003)), Some(ROWS));
    let nested = &read
        .get_sequence(CODING_SCHEME_IDENTIFICATION_SEQUENCE)
        .unwrap()[0];
    assert_eq!(
        nested.get(Tag::new(GROUP, 0xf301)).unwrap().value,
        Value::I32(789)
    );
    assert_eq!(nested.get_string(Tag::new(GROUP, 0xf302)), Some("café"));
    assert_eq!(nested.get(Tag::new(GROUP, 0x1001)).unwrap().vr, Vr::UN);
    let mut explicit = vec![];
    write_dicos(&mut explicit, &read).unwrap();
    let again = parse_dicos(explicit.as_slice()).unwrap();
    assert_eq!(
        again.get_sequence(CODING_SCHEME_IDENTIFICATION_SEQUENCE),
        read.get_sequence(CODING_SCHEME_IDENTIFICATION_SEQUENCE)
    );
}

#[test]
fn private_fixed_sequence_with_nested_definition_and_count_limits() {
    let mut sq = definition(1, "SQ");
    sq.put_u32(PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, Vr::UL, 1);
    let mut ds = file(vec![sq, definition(2, "UL")]);
    let mut child = Dataset::new();
    child
        .put_private(GROUP, OWNER, 2, Vr::UL, Value::U32(123456))
        .unwrap();
    let key = ds
        .put_private(GROUP, OWNER, 1, Vr::SQ, Value::Sequence(vec![child]))
        .unwrap();
    let mut bytes = implicit(&ds);
    let at = bytes
        .windows(8)
        .position(|w| w == b"\x19\0\x01\x10\xff\xff\xff\xff")
        .unwrap();
    bytes.truncate(bytes.len() - 8);
    let len = (bytes.len() - at - 8) as u32;
    bytes[at + 4..at + 8].copy_from_slice(&len.to_le_bytes());
    let parsed = parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.get_sequence(key), ds.get_sequence(key));
    bytes[at + 8] = 0;
    assert!(parse_dicos(bytes.as_slice()).is_err());
    assert_eq!(
        parse(bytes.as_slice()).unwrap().get(key).unwrap().vr,
        Vr::UN
    );
    ds.put_sequence(key, vec![]);
    assert!(ds.validate_dicos_file().is_err());
}

#[test]
fn declared_stride_and_explicit_vr_conflicts() {
    let mut def = definition(1, "US");
    def.insert(Element::new(
        PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY,
        Vr::UL,
        Value::U32s(vec![2, 6, 2]),
    ));
    let mut ds = file(vec![def]);
    for n in 1..=8 {
        ds.put_private(GROUP, OWNER, 1, Vr::US, Value::U16s(vec![7; n]))
            .unwrap();
        assert_eq!(ds.validate_dicos_file().is_ok(), matches!(n, 2 | 4 | 6));
        assert_eq!(
            parse_dicos(implicit(&ds).as_slice()).is_ok(),
            matches!(n, 2 | 4 | 6)
        );
    }
    let key = ds
        .put_private(GROUP, OWNER, 1, Vr::SS, Value::I16s(vec![-1, 1]))
        .unwrap();
    let mut bytes = vec![];
    assert!(write_dicos(&mut bytes, &ds).is_err());
    assert!(bytes.is_empty());
    write(&mut bytes, &ds).unwrap();
    assert!(parse_dicos(bytes.as_slice()).is_err());
    assert_eq!(
        parse(bytes.as_slice()).unwrap().get(key).unwrap().vr,
        Vr::SS
    );
}

#[test]
fn ambiguous_or_malformed_definitions() {
    let mut ds = file(vec![definition(1, "US"), definition(1, "SS")]);
    let key = ds
        .put_private(GROUP, OWNER, 1, Vr::US, Value::U16(7))
        .unwrap();
    let bytes = implicit(&ds);
    assert!(parse_dicos(bytes.as_slice()).is_err());
    assert_eq!(
        parse(bytes.as_slice()).unwrap().get(key).unwrap().vr,
        Vr::UN
    );
    let mut invalid_stride = definition(1, "FL");
    invalid_stride.insert(Element::new(
        PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY,
        Vr::UL,
        Value::U32s(vec![1, 0, 0]),
    ));
    for def in [
        invalid_stride,
        definition(256, "UL"),
        definition(1, "SQ"),
        definition(1, "USX"),
    ] {
        assert!(file(vec![def]).validate_dicos_file().is_err());
    }
    // Referenced-only definitions do not require a corresponding local tag.
    assert!(file(vec![definition(255, "FD")])
        .validate_dicos_file()
        .is_ok());
}

#[test]
fn mixed_status_requires_ordered_offsets_and_known_actions() {
    let mut block = Dataset::new();
    block.put_u16(PRIVATE_GROUP_REFERENCE, Vr::US, GROUP);
    block.put_string(PRIVATE_CREATOR_REFERENCE, Vr::LO, OWNER);
    block.put_string(BLOCK_IDENTIFYING_INFORMATION_STATUS, Vr::CS, "MIXED");
    let check = |block: &Dataset| {
        let mut ds = file(vec![]);
        ds.put_sequence(
            PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
            vec![block.clone()],
        );
        ds.validate_dicos_file().is_ok()
    };
    assert!(!check(&block));
    for (offsets, valid) in [
        (vec![0, 0], false),
        (vec![3, 1], false),
        (vec![256], false),
        (vec![0, 255], true),
    ] {
        block.insert(Element::new(
            NONIDENTIFYING_PRIVATE_ELEMENTS,
            Vr::US,
            Value::U16s(offsets),
        ));
        assert_eq!(check(&block), valid);
    }
    let mut action = Dataset::new();
    action.put_u16(IDENTIFYING_PRIVATE_ELEMENTS, Vr::US, 7);
    for code in ["C", "D", "Z", "X", "U"] {
        action.put_string(DEIDENTIFICATION_ACTION, Vr::CS, code);
        block.put_sequence(DEIDENTIFICATION_ACTION_SEQUENCE, vec![action.clone()]);
        assert_eq!(check(&block), code != "C");
    }
}

#[test]
fn rejects_incomplete_words_and_mistyped_values() {
    let mut ds = file(vec![definition(1, "UL")]);
    for value in [Value::U16(1), Value::Bytes(vec![1, 2])] {
        ds.put_private(GROUP, OWNER, 1, Vr::UL, value).unwrap();
        assert!(ds.validate_dicos_file().is_err());
        assert!(parse_dicos(implicit(&ds).as_slice()).is_err());
    }
}

#[test]
fn oversized_explicit_private_values_resolve_only_with_a_definition() {
    let mut def = definition(1, "SL");
    def.put_u32(PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, Vr::UL, 16384);
    let mut ds = file(vec![def]);
    let key = ds
        .put_private(GROUP, OWNER, 1, Vr::SL, Value::I32s(vec![-123; 16384]))
        .unwrap();
    let unknown = ds
        .put_private(GROUP, OWNER, 2, Vr::SL, Value::I32s(vec![-123; 16384]))
        .unwrap();
    let mut bytes = vec![];
    write_dicos(&mut bytes, &ds).unwrap();
    let parsed = parse_dicos(&bytes[..]).unwrap();
    assert_eq!(parsed.get(key), ds.get(key));
    let opaque = parsed.get(unknown).unwrap();
    assert_eq!(opaque.vr, Vr::UN);
    assert_eq!(
        opaque.value.as_bytes().unwrap(),
        (-123i32).to_le_bytes().repeat(16384)
    );
}

#[test]
fn implicit_bulk_definitions_keep_one_array_per_value() {
    for (name, vr, value) in [
        ("OL", Vr::OL, Value::U32s(vec![u32::MAX])),
        ("OV", Vr::OV, Value::U64s(vec![1, u64::MAX])),
        ("OF", Vr::OF, Value::F32s(vec![-1.25])),
        ("OD", Vr::OD, Value::F64s(vec![0.5, f64::INFINITY])),
    ] {
        let mut ds = file(vec![definition(1, name)]);
        ds.put_private(GROUP, OWNER, 1, vr, value.clone()).unwrap();
        let read = parse_dicos(implicit(&ds).as_slice()).unwrap();
        assert_eq!(read.get(Tag::new(GROUP, 0x1001)).unwrap().value, value);
    }
}
