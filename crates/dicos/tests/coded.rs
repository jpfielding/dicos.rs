use dicos::{
    parse_dataset, tag, transfer, write_dataset, CodeValue, CodedEntry, Dataset, Element, Tag,
    Value, Vr,
};

const SHORT: CodedEntry<'static> = CodedEntry {
    value: CodeValue::Short("1234567890123456"),
    scheme: Some("99TEST"),
    version: Some("1"),
    meaning: "Sample",
};
const URI: CodedEntry<'static> = CodedEntry {
    value: CodeValue::Uri("urn:example:sample-identifier"),
    scheme: None,
    version: None,
    meaning: "Sample",
};

fn item(entry: CodedEntry<'_>) -> Dataset {
    let mut ds = Dataset::new();
    ds.set_coded_entry(&entry).unwrap();
    ds
}

#[test]
fn independent_implicit_code_dictionary() {
    // PS3.6 Table 6-1. Defined length, including sequences, so a missing
    // dictionary entry cannot fall back to the undefined length heuristic.
    let fields = [
        (0x0100, Vr::SH),
        (0x0101, Vr::LO),
        (0x0102, Vr::SH),
        (0x0103, Vr::SH),
        (0x0104, Vr::LO),
        (0x0105, Vr::CS),
        (0x0106, Vr::DT),
        (0x0107, Vr::DT),
        (0x0108, Vr::LT),
        (0x0109, Vr::SQ),
        (0x010a, Vr::CS),
        (0x010b, Vr::CS),
        (0x010c, Vr::UI),
        (0x010d, Vr::UI),
        (0x010e, Vr::UR),
        (0x010f, Vr::CS),
        (0x0110, Vr::SQ),
        (0x0112, Vr::LO),
        (0x0114, Vr::ST),
        (0x0115, Vr::ST),
        (0x0116, Vr::ST),
        (0x0117, Vr::UI),
        (0x0118, Vr::UI),
        (0x0119, Vr::UC),
        (0x0120, Vr::UR),
        (0x0121, Vr::SQ),
        (0x0122, Vr::LO),
        (0x0123, Vr::SQ),
        (0x0124, Vr::SQ),
    ];
    let mut raw = Vec::new();
    for (element, _) in fields {
        raw.extend_from_slice(&8u16.to_le_bytes());
        raw.extend_from_slice(&u16::to_le_bytes(element));
        raw.extend_from_slice(&0u32.to_le_bytes());
    }
    let ds = parse_dataset(raw.as_slice(), transfer::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
    for (element, vr) in fields {
        let key = Tag::new(8, element);
        assert_eq!(ds.get(key).unwrap().vr, vr, "{key}");
    }
    assert_eq!(Tag::new(8, 0x101).name(), "ExtendedCodeValue");
    assert_eq!(Tag::new(8, 0x108).name(), "ExtendedCodeMeaning");
}

#[test]
fn nested_extended_and_equivalent_codes_roundtrip() {
    let mut code = item(SHORT);
    let long = CodedEntry {
        value: CodeValue::Long("é1234567890123456"),
        ..SHORT
    };
    code.put_sequence(tag::EQUIVALENT_CODE_SEQUENCE, vec![item(long), item(URI)]);
    let extended = "é".repeat(64);
    let description = "First line\nSecond\\part";
    code.put_string(tag::EXTENDED_CODE_VALUE, Vr::LO, &extended);
    code.put_string(tag::EXTENDED_CODE_MEANING, Vr::LT, description);
    let mut root = Dataset::new();
    root.put_string(tag::SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 192");
    root.put_sequence(tag::BASIS_MATERIALS_CODE_SEQUENCE, vec![code]);
    for syntax in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        let mut bytes = vec![];
        write_dataset(&mut bytes, &root, syntax).unwrap();
        let ds = parse_dataset(bytes.as_slice(), syntax).unwrap();
        ds.validate_dicos_attributes().unwrap();
        let code = &ds.get_sequence(tag::BASIS_MATERIALS_CODE_SEQUENCE).unwrap()[0];
        code.validate_code_item().unwrap();
        assert_eq!(code.coded_entry().unwrap(), SHORT);
        assert_eq!(
            code.get_string(tag::EXTENDED_CODE_VALUE),
            Some(extended.as_str())
        );
        assert_eq!(
            code.get_string(tag::EXTENDED_CODE_MEANING),
            Some(description)
        );
        let equivalents = code.get_sequence(tag::EQUIVALENT_CODE_SEQUENCE).unwrap();
        assert_eq!(equivalents[0].coded_entry().unwrap(), long);
        assert_eq!(equivalents[1].coded_entry().unwrap(), URI);
    }
}

#[test]
fn extended_fields_have_independent_vr_and_vm_checks() {
    for (key, vr, bad) in [
        (tag::EXTENDED_CODE_VALUE, Vr::LO, "é".repeat(65)),
        (tag::EXTENDED_CODE_MEANING, Vr::LT, "a".repeat(10241)),
        (tag::EXTENDED_CODE_VALUE, Vr::LO, "one\\two".into()),
        (tag::EXTENDED_CODE_VALUE, Vr::UC, "value".into()),
        (tag::EXTENDED_CODE_MEANING, Vr::LO, "meaning".into()),
    ] {
        let mut code = Dataset::new();
        code.put_string(key, vr, bad);
        let mut root = Dataset::new();
        root.put_sequence(tag::ALGORITHM_ROUTING_CODE_SEQUENCE, vec![code]);
        let error = root.validate_dicos_attributes().unwrap_err().to_string();
        assert!(error.contains("(4010,1064)[0]"), "{error}");
        assert!(error.contains(key.name()));
    }
}

#[test]
fn replacement_is_atomic_and_preserves_extensions() {
    let mut code = item(SHORT);
    code.put_string(tag::EXTENDED_CODE_VALUE, Vr::LO, "custom");
    for bad in [
        CodedEntry {
            scheme: None,
            version: None,
            ..SHORT
        },
        CodedEntry {
            version: Some("v1"),
            ..URI
        },
        CodedEntry {
            value: CodeValue::Long("short"),
            ..SHORT
        },
        CodedEntry {
            value: CodeValue::Short("12345678901234567"),
            ..SHORT
        },
        CodedEntry {
            value: CodeValue::Uri("urn:example:bad url"),
            ..URI
        },
        CodedEntry {
            value: CodeValue::Long("https://example.org/code"),
            ..SHORT
        },
        CodedEntry {
            value: CodeValue::Uri("https://example.org/bad%2"),
            ..URI
        },
        CodedEntry {
            meaning: " ",
            ..SHORT
        },
        CodedEntry {
            meaning: "one\\two",
            ..SHORT
        },
    ] {
        assert!(code.set_coded_entry(&bad).is_err());
        assert_eq!(code.coded_entry().unwrap(), SHORT);
    }
    code.set_coded_entry(&URI).unwrap();
    assert_eq!(code.coded_entry().unwrap(), URI);
    assert_eq!(code.get_string(tag::EXTENDED_CODE_VALUE), Some("custom"));
    for key in [
        tag::CODING_SCHEME_DESIGNATOR,
        tag::CODING_SCHEME_VERSION,
        tag::CODE_VALUE,
    ] {
        assert!(!code.contains(key));
    }
    code.put_string(tag::CODE_VALUE, Vr::SH, "extra");
    assert!(code.coded_entry().is_err());
    code.remove(tag::CODE_VALUE);
    code.insert(Element::new(
        tag::CODE_MEANING,
        Vr::LO,
        Value::Strings(vec!["a".into(), "b".into()]),
    ));
    assert!(code.coded_entry().is_err());
}

#[test]
fn enhanced_encoding_conditions_apply_to_equivalents() {
    let mut code = item(SHORT);
    code.put_string(tag::CONTEXT_IDENTIFIER, Vr::CS, "123");
    code.put_string(tag::MAPPING_RESOURCE, Vr::CS, "DCMR");
    code.put_string(tag::CONTEXT_GROUP_VERSION, Vr::DT, "20240229");
    code.put_string(tag::CONTEXT_GROUP_EXTENSION_FLAG, Vr::CS, "Y");
    code.put_string(tag::CONTEXT_GROUP_LOCAL_VERSION, Vr::DT, "202504");
    code.put_string(tag::CONTEXT_GROUP_EXTENSION_CREATOR_UID, Vr::UI, "2.25.42");
    code.validate_code_item().unwrap();
    let mut parent = item(URI);
    for key in [
        tag::MAPPING_RESOURCE,
        tag::CONTEXT_GROUP_VERSION,
        tag::CONTEXT_GROUP_LOCAL_VERSION,
        tag::CONTEXT_GROUP_EXTENSION_CREATOR_UID,
    ] {
        let mut bad = code.clone();
        bad.remove(key);
        parent.put_sequence(tag::EQUIVALENT_CODE_SEQUENCE, vec![bad]);
        assert!(parent.validate_code_item().is_err());
    }
    for (key, vr, bad) in [
        (tag::CONTEXT_IDENTIFIER, Vr::CS, "0123"),
        (tag::CONTEXT_GROUP_VERSION, Vr::DT, "2024"),
        (tag::CONTEXT_GROUP_VERSION, Vr::DT, "20240230"),
        (tag::CONTEXT_GROUP_EXTENSION_FLAG, Vr::CS, "YES"),
        (tag::CONTEXT_UID, Vr::UI, "2..1"),
    ] {
        let mut ds = code.clone();
        ds.put_string(key, vr, bad);
        assert!(ds.validate_code_item().is_err(), "{key}");
    }
    parent.put_sequence(tag::EQUIVALENT_CODE_SEQUENCE, vec![]);
    assert!(parent.validate_code_item().is_err());
}
