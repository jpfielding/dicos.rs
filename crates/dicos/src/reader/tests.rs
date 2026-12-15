use super::test_util::*;
use super::*;
use crate::tag;
use crate::transfer;

#[test]
fn parse_minimal_explicit_vr_le() {
    let elements = vec![
        Element::new(tag::PATIENT_NAME, Vr::PN, Value::Str("DOE^JOHN".into())),
        Element::new(tag::ROWS, Vr::US, Value::U16(512)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(256)),
        Element::new(tag::BITS_ALLOCATED, Vr::US, Value::U16(16)),
    ];

    let file_data = build_minimal_explicit_vr_le(&elements);
    let ds = parse(io::Cursor::new(file_data)).expect("parse should succeed");

    assert_eq!(ds.get_string(tag::PATIENT_NAME), Some("DOE^JOHN"));
    assert_eq!(ds.rows(), Some(512));
    assert_eq!(ds.columns(), Some(256));
    assert_eq!(ds.bits_allocated(), Some(16));
    assert_eq!(
        ds.transfer_syntax().uid(),
        transfer::EXPLICIT_VR_LITTLE_ENDIAN
    );
}

#[test]
fn parse_detects_missing_magic() {
    let mut buf = vec![0u8; 128]; // preamble
    buf.extend_from_slice(b"XXXX"); // wrong magic
    let result = parse(io::Cursor::new(buf));
    assert!(
        matches!(result, Err(DicosError::BadPreamble { .. })),
        "expected BadPreamble, got: {result:?}"
    );
}

#[test]
fn parse_too_short() {
    let buf = vec![0u8; 50]; // too short for preamble
    let result = parse(io::Cursor::new(buf));
    assert!(result.is_err());
}

#[test]
fn parse_numeric_types() {
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(1024)),
        Element::new(tag::RESCALE_INTERCEPT, Vr::DS, Value::Str("-1024".into())),
        Element::new(tag::RESCALE_SLOPE, Vr::DS, Value::Str("1.0".into())),
    ];

    let file_data = build_minimal_explicit_vr_le(&elements);
    let ds = parse(io::Cursor::new(file_data)).expect("parse should succeed");

    assert_eq!(ds.rows(), Some(1024));
    let ri = ds
        .get(tag::RESCALE_INTERCEPT)
        .and_then(|e| e.value.as_f64());
    assert_eq!(ri, Some(-1024.0));
}

#[test]
fn parse_multivalue_string_vr() {
    let elements = vec![Element::new(
        tag::IMAGE_TYPE,
        Vr::CS,
        Value::Str("ORIGINAL\\PRIMARY".into()),
    )];

    let file_data = build_minimal_explicit_vr_le(&elements);
    let ds = parse(io::Cursor::new(file_data)).expect("parse should succeed");

    let elem = ds.get(tag::IMAGE_TYPE).expect("image type should exist");
    match &elem.value {
        Value::Strings(values) => {
            assert_eq!(values, &vec!["ORIGINAL".to_string(), "PRIMARY".to_string()])
        }
        other => panic!("expected Value::Strings, got {other:?}"),
    }
    assert_eq!(ds.get_string(tag::IMAGE_TYPE), Some("ORIGINAL"));
}

#[test]
fn big_endian_dataset_and_nested_items_rewrite_as_little_endian() {
    let mut buf = build_meta(transfer::EXPLICIT_VR_BIG_ENDIAN);
    buf.extend_from_slice(b"\x00\x08\x00\x60CS\x00\x02CT");
    let sq = Tag::new(0x0008, 0x1111);
    buf.extend_from_slice(b"\x00\x08\x11\x11SQ\0\0\0\0\0\x12");
    buf.extend_from_slice(b"\xff\xfe\xe0\x00\0\0\0\x0a\0\x28\0\x10US\0\x02\x01\x02");
    // Undefined-length sequence and item, including big-endian delimiters.
    buf.extend_from_slice(b"\x00\x08\x11\x15SQ\0\0\xff\xff\xff\xff");
    buf.extend_from_slice(b"\xff\xfe\xe0\x00\xff\xff\xff\xff\0\x28\0\x11US\0\x02\x03\x04");
    buf.extend_from_slice(b"\xff\xfe\xe0\x0d\0\0\0\0\xff\xfe\xe0\xdd\0\0\0\0");
    buf.extend_from_slice(b"\0\x28\0\x10US\0\x02\0\x01\0\x28\0\x11US\0\x02\0\x02");
    buf.extend_from_slice(b"\0\x28\x01\0US\0\x02\0\x10");
    buf.extend_from_slice(b"\x7f\xe0\0\x10OW\0\0\0\0\0\x04\x12\x34\xff\xfe");
    let ds = parse(buf.as_slice()).unwrap();
    assert_eq!(ds.modality(), "CT");
    assert_eq!(ds.transfer_syntax().uid(), transfer::EXPLICIT_VR_BIG_ENDIAN);
    let Value::Sequence(items) = &ds.get(sq).unwrap().value else {
        panic!()
    };
    assert_eq!(items[0].rows(), Some(258));
    let Value::Sequence(items) = &ds.get(Tag::new(0x0008, 0x1115)).unwrap().value else {
        panic!()
    };
    assert_eq!(items[0].columns(), Some(772));
    assert_eq!(
        ds.pixel_data().unwrap().native_frame(0).unwrap(),
        &[0x1234, 0xfffe]
    );
    let mut out = Vec::new();
    crate::write(&mut out, &ds).unwrap();
    let rt = parse(out.as_slice()).unwrap();
    assert_eq!(
        rt.transfer_syntax().uid(),
        transfer::EXPLICIT_VR_LITTLE_ENDIAN
    );
    assert_eq!(rt.get(sq), ds.get(sq));
    assert_eq!(rt.pixel_data(), ds.pixel_data());
}

#[test]
fn parse_without_transfer_syntax_defaults_to_implicit_vr_le() {
    // A file missing TransferSyntaxUID in group 0002 must be treated as
    // Implicit VR Little Endian per DICOM PS3.5 §10.1.  After parsing, both
    // the reader state AND Dataset::transfer_syntax() must agree on that
    // value — this was the inconsistency tracked in issue #8.
    let buf = build_dicos_without_transfer_syntax();
    let ds = parse(io::Cursor::new(buf)).expect("parse should succeed");

    // The inferred TS must be materialized in the dataset.
    assert_eq!(
        ds.transfer_syntax().uid(),
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        "Dataset::transfer_syntax() should return Implicit VR LE when no TS tag was present"
    );

    // The dataset element should have been parsed correctly under implicit VR LE.
    assert_eq!(ds.rows(), Some(64));
}

// -- Integration tests against real DICOS files --

#[test]
fn parse_real_bag_ct_sample() {
    let path = testdata_path("bag_ct.dcs");
    if !path.exists() {
        eprintln!("skipping: {path:?} not found");
        return;
    }
    let file = std::fs::File::open(&path).expect("open test file");
    let reader = std::io::BufReader::new(file);
    let ds = parse(reader).expect("parse bag CT sample");

    assert!(ds.rows().is_some_and(|r| r > 0), "rows should be non-zero");
    assert!(
        ds.columns().is_some_and(|c| c > 0),
        "columns should be non-zero"
    );
    assert!(ds.bits_allocated().is_some_and(|b| b > 0));
    assert!(ds.get(tag::PIXEL_DATA).is_some(), "should have PixelData");
    assert_eq!(ds.modality(), "CT");
    assert_eq!(
        ds.get_string(tag::SOP_CLASS_UID),
        Some("1.2.840.10008.5.1.4.1.1.2")
    );
    assert!(ds.number_of_frames() >= 1);

    let ts = ds.transfer_syntax();
    assert!(!ts.uid().is_empty());
}

#[test]
fn parse_with_native_pixel_data() {
    // Build a small 2x2 native pixel data
    let pixels: Vec<u16> = vec![100, 200, 300, 400];
    let mut pixel_bytes = Vec::new();
    for p in &pixels {
        pixel_bytes.extend_from_slice(&p.to_le_bytes());
    }

    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
        Element::new(tag::BITS_ALLOCATED, Vr::US, Value::U16(16)),
        Element::new(tag::PIXEL_DATA, Vr::OW, Value::Bytes(pixel_bytes)),
    ];

    let file_data = build_minimal_explicit_vr_le(&elements);
    let ds = parse(io::Cursor::new(file_data)).expect("parse should succeed");

    assert_eq!(ds.rows(), Some(2));
    assert_eq!(ds.columns(), Some(2));

    // Raw OW bytes are normalized to PixelData::Native after parsing
    let pd = ds.pixel_data().expect("pixel_data() should return Some");
    let frames = pd.native_frames().expect("should be native pixel data");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0], vec![100u16, 200, 300, 400]);
}

// -----------------------------------------------------------------------
// Fixed-length SQ parsing tests (issue #3)
// -----------------------------------------------------------------------

/// A well-formed fixed-length SQ with one item containing a valid element
/// must parse correctly and return the expected value.
#[test]
fn parse_fixed_length_sq_valid_item() {
    // Build one item containing (0028,0010) Rows = 128.
    let inner = encode_explicit_elem(&Element::new(tag::ROWS, Vr::US, Value::U16(128)));
    let item_bytes = build_sq_item(&inner);
    let sq_bytes = build_fixed_sq(tag::REFERENCED_IMAGE_SEQUENCE, &item_bytes);

    let mut file = build_minimal_explicit_vr_le(&[]);
    file.extend_from_slice(&sq_bytes);

    let ds = parse(io::Cursor::new(file)).expect("valid fixed-length SQ should parse");
    let sq_elem = ds
        .get(tag::REFERENCED_IMAGE_SEQUENCE)
        .expect("SQ element must be present");

    match &sq_elem.value {
        Value::Sequence(items) => {
            assert_eq!(items.len(), 1, "expected exactly one item");
            assert_eq!(
                items[0].rows(),
                Some(128),
                "inner element should decode rows=128"
            );
        }
        other => panic!("expected Value::Sequence, got {other:?}"),
    }
}

/// A fixed-length SQ whose item length field claims more bytes than are
/// present in the buffer must return an error rather than silently returning
/// partial data.
///
/// This is the primary regression guard for issue #3: before the fix the
/// inner loop would `break` on the I/O error and return an empty Dataset
/// without surfacing the problem to the caller.
#[test]
fn parse_fixed_length_sq_item_length_exceeds_buffer_returns_error() {
    // Item claims 64 bytes of content but only 4 bytes follow.
    let mut items_bytes = Vec::new();
    items_bytes.extend_from_slice(&0xFFFEu16.to_le_bytes()); // item group
    items_bytes.extend_from_slice(&0xE000u16.to_le_bytes()); // item element
    items_bytes.extend_from_slice(&64u32.to_le_bytes()); // claimed length: 64
    items_bytes.extend_from_slice(&[0x00, 0x08, 0x60, 0x00]); // only 4 actual bytes

    // The SQ length matches what we actually wrote (tag 8 bytes + 4 payload bytes).
    let sq_bytes = build_fixed_sq(tag::REFERENCED_IMAGE_SEQUENCE, &items_bytes);

    let mut file = build_minimal_explicit_vr_le(&[]);
    file.extend_from_slice(&sq_bytes);

    let result = parse(io::Cursor::new(file));
    // The error must describe the length mismatch via the typed variant —
    // not a swallowed EOF surfaced as a generic I/O error.
    assert!(
        matches!(result, Err(DicosError::LengthExceedsBuffer { .. })),
        "expected LengthExceedsBuffer, got: {result:?}"
    );
}

/// A fixed-length SQ item whose body is a valid but empty byte slice
/// (zero-length item) must parse as an empty Dataset, not an error.
#[test]
fn parse_fixed_length_sq_empty_item_is_valid() {
    let item_bytes = build_sq_item(&[]);
    let sq_bytes = build_fixed_sq(tag::REFERENCED_IMAGE_SEQUENCE, &item_bytes);

    let mut file = build_minimal_explicit_vr_le(&[]);
    file.extend_from_slice(&sq_bytes);

    let ds = parse(io::Cursor::new(file)).expect("empty SQ item should parse");
    let sq_elem = ds
        .get(tag::REFERENCED_IMAGE_SEQUENCE)
        .expect("SQ element must be present");

    match &sq_elem.value {
        Value::Sequence(items) => {
            assert_eq!(items.len(), 1, "one item expected");
            assert!(items[0].is_empty(), "item dataset should be empty");
        }
        other => panic!("expected Value::Sequence, got {other:?}"),
    }
}

// -----------------------------------------------------------------------
// Nesting-depth guard (stack-overflow DoS protection)
// -----------------------------------------------------------------------

/// A pathologically deep tower of nested sequences must be rejected with a
/// depth error rather than recursing until the stack overflows.
#[test]
fn parse_rejects_excessive_sequence_nesting() {
    let mut payload = Vec::new();
    for _ in 0..(MAX_NESTING_DEPTH + 16) {
        payload = wrap_undefined_length_sq(&payload);
    }

    let mut file = build_minimal_explicit_vr_le(&[]);
    file.extend_from_slice(&payload);

    let result = parse(io::Cursor::new(file));
    assert!(
        matches!(result, Err(DicosError::NestingTooDeep { .. })),
        "deeply nested sequences must error on depth, got: {result:?}"
    );
}

/// Nesting up to (but not beyond) the limit must still parse successfully —
/// the guard must not reject legitimately structured files.
#[test]
fn parse_accepts_nesting_within_limit() {
    let mut payload = Vec::new();
    for _ in 0..(MAX_NESTING_DEPTH - 1) {
        payload = wrap_undefined_length_sq(&payload);
    }

    let mut file = build_minimal_explicit_vr_le(&[]);
    file.extend_from_slice(&payload);

    let ds = parse(io::Cursor::new(file)).expect("nesting within limit should parse");
    assert!(ds.get(tag::REFERENCED_IMAGE_SEQUENCE).is_some());
}

// -----------------------------------------------------------------------
// Truncation semantics
// -----------------------------------------------------------------------

/// A clean EOF exactly at an element boundary is a normal end-of-stream; a
/// partial tag one byte later is a `Truncated` error.
#[test]
fn clean_eof_at_boundary_vs_partial_header() {
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
    ];
    let data = build_minimal_explicit_vr_le(&elements);

    // Preamble (128) + "DICM" (4) = 132: a clean boundary with no elements.
    let at_magic =
        parse(io::Cursor::new(data[..132].to_vec())).expect("clean EOF after magic parses");
    assert!(at_magic.is_empty(), "no elements should be decoded yet");

    // One byte past the magic is a partial tag -> Truncated.
    let partial = parse(io::Cursor::new(data[..133].to_vec()));
    assert!(
        matches!(partial, Err(DicosError::Truncated { .. })),
        "a partial tag must be Truncated, got: {partial:?}"
    );
}

/// Every truncated prefix of a valid file must either error cleanly
/// (`Truncated`/`Io`/`BadPreamble`, never a panic) or, when it happens to
/// end at an element boundary, decode to strictly fewer elements than the
/// full file. A truncation must never silently equal the full parse.
#[test]
fn truncation_at_every_prefix_never_panics_or_silently_matches() {
    let elements = vec![
        Element::new(tag::PATIENT_NAME, Vr::PN, Value::Str("DOE^JOHN".into())),
        Element::new(tag::ROWS, Vr::US, Value::U16(4)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(4)),
        Element::new(tag::BITS_ALLOCATED, Vr::US, Value::U16(16)),
    ];
    let data = build_minimal_explicit_vr_le(&elements);
    let full_len = parse(io::Cursor::new(data.clone()))
        .expect("full parse should succeed")
        .len();

    for i in 0..data.len() {
        match parse(io::Cursor::new(data[..i].to_vec())) {
            Ok(ds) => assert!(
                ds.len() < full_len,
                "prefix {i} parsed Ok with the full element count ({}); \
                 a truncation silently matched the full parse",
                ds.len()
            ),
            Err(e) => assert!(
                matches!(
                    e,
                    DicosError::Truncated { .. }
                        | DicosError::Io(_)
                        | DicosError::BadPreamble { .. }
                ),
                "prefix {i} produced an unexpected error: {e:?}"
            ),
        }
    }

    assert_eq!(
        parse(io::Cursor::new(data)).unwrap().len(),
        full_len,
        "the full-length file must decode to the full element set"
    );
}

// -----------------------------------------------------------------------
// Parse warnings
// -----------------------------------------------------------------------

#[test]
fn parse_with_warnings_reports_odd_pixel_length() {
    // 2x2 image with an odd (5-byte) native pixel payload.
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
        Element::new(tag::PIXEL_DATA, Vr::OW, Value::Bytes(vec![1, 0, 2, 0, 3])),
    ];
    let data = build_minimal_explicit_vr_le(&elements);

    let (ds, warnings) = parse_with_warnings(io::Cursor::new(data)).expect("parse should succeed");
    assert!(ds.pixel_data().is_some());
    assert!(
        warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::OddPixelDataLength { length: 5 })),
        "expected OddPixelDataLength warning, got: {warnings:?}"
    );
}

#[test]
fn parse_with_warnings_reports_pixel_count_mismatch() {
    // 2x2 image (4 pixels expected) but only 2 pixels of data.
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
        Element::new(tag::PIXEL_DATA, Vr::OW, Value::Bytes(vec![1, 0, 2, 0])),
    ];
    let data = build_minimal_explicit_vr_le(&elements);

    let (_ds, warnings) = parse_with_warnings(io::Cursor::new(data)).expect("parse should succeed");
    assert!(
        warnings.iter().any(|w| matches!(
            w,
            ParseWarning::PixelCountMismatch {
                actual: 2,
                expected: 4
            }
        )),
        "expected PixelCountMismatch warning, got: {warnings:?}"
    );
}

#[test]
fn parse_without_warnings_still_succeeds_on_clean_file() {
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
        Element::new(tag::BITS_ALLOCATED, Vr::US, Value::U16(16)),
        Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::Bytes(vec![1, 0, 2, 0, 3, 0, 4, 0]),
        ),
    ];
    let data = build_minimal_explicit_vr_le(&elements);

    let (ds, warnings) = parse_with_warnings(io::Cursor::new(data)).expect("parse should succeed");
    assert!(warnings.is_empty(), "clean file should have no warnings");
    let pd = ds.pixel_data().expect("pixel data present");
    assert_eq!(pd.native_frames().unwrap()[0], vec![1u16, 2, 3, 4]);
}

// ---------------------------------------------------------------------------
// Adversarial-review robustness / correctness regression tests
// ---------------------------------------------------------------------------

/// A Basic Offset Table declaring a gigantic length must not trigger a giant
/// upfront allocation; it should fail fast on the first missing entry.
#[test]
fn encapsulated_bot_length_bomb_is_rejected_without_huge_alloc() {
    // Geometry so the reader reaches the encapsulated pixel data element.
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
    ];
    let mut data = build_minimal_explicit_vr_le(&elements);

    // (7FE0,0010) OB undefined-length, then a BOT item whose declared length is
    // ~4 GB but with no body — a classic allocation-bomb shape.
    push_encapsulated_pixeldata_header(&mut data);
    data.extend_from_slice(&0xFFFEu16.to_le_bytes()); // Item tag
    data.extend_from_slice(&0xE000u16.to_le_bytes());
    data.extend_from_slice(&0xFFFF_FFFCu32.to_le_bytes()); // bot_len ~= 4 GB
                                                           // No further bytes: the first BOT entry read must truncate.

    let result = parse(io::Cursor::new(data));
    assert!(
        matches!(result, Err(DicosError::Truncated { .. })),
        "expected Truncated, got: {result:?}"
    );
}

/// With a Basic Offset Table present, a single frame may span multiple
/// fragments. Frame 0 = fragments 0+1 concatenated; frame 1 = fragment 2.
#[test]
fn encapsulated_multi_fragment_frame_uses_offset_table() {
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
    ];
    let mut data = build_minimal_explicit_vr_le(&elements);

    let frag0: &[u8] = &[0xAA, 0xBB];
    let frag1: &[u8] = &[0xCC, 0xDD, 0xEE, 0xFF];
    let frag2: &[u8] = &[0x11, 0x22];

    // BOT offsets are relative to the first fragment's Item Tag. Each fragment
    // occupies an 8-byte item header plus its body.
    let frame1_offset = (8 + frag0.len() as u32) + (8 + frag1.len() as u32);

    push_encapsulated_pixeldata_header(&mut data);
    push_basic_offset_table(&mut data, &[0, frame1_offset]);
    push_pixel_fragment(&mut data, frag0);
    push_pixel_fragment(&mut data, frag1);
    push_pixel_fragment(&mut data, frag2);
    push_sequence_delimitation(&mut data);

    let ds = parse(io::Cursor::new(data)).expect("parse should succeed");
    let pd = ds.pixel_data().expect("pixel data present");

    assert_eq!(pd.num_frames(), 2, "BOT declares two frames");
    // Frame 0 is the concatenation of fragments 0 and 1.
    let mut frame0 = frag0.to_vec();
    frame0.extend_from_slice(frag1);
    assert_eq!(pd.encapsulated_frame(0), Some(frame0.as_slice()));
    // Frame 1 is fragment 2 alone.
    assert_eq!(pd.encapsulated_frame(1), Some(frag2));
    // The BOT offsets are preserved on the PixelData.
    assert_eq!(pd.offsets(), &[0, frame1_offset]);
}

/// Matching counts require no marker heuristics.
#[test]
fn encapsulated_empty_bot_is_one_fragment_per_frame() {
    let elements = vec![
        Element::new(tag::NUMBER_OF_FRAMES, Vr::IS, Value::Str("2".into())),
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
    ];
    let mut data = build_minimal_explicit_vr_le(&elements);

    push_encapsulated_pixeldata_header(&mut data);
    push_basic_offset_table(&mut data, &[]); // empty BOT
    push_pixel_fragment(&mut data, &[0x01, 0x02]);
    push_pixel_fragment(&mut data, &[0x03, 0x04]);
    push_sequence_delimitation(&mut data);

    let ds = parse(io::Cursor::new(data)).expect("parse should succeed");
    let pd = ds.pixel_data().expect("pixel data present");
    assert_eq!(pd.num_frames(), 2);
    assert_eq!(pd.encapsulated_frame(0), Some([0x01, 0x02].as_slice()));
    assert_eq!(pd.encapsulated_frame(1), Some([0x03, 0x04].as_slice()));
}

/// 8-bit native pixel data (BitsAllocated=8) yields one sample per byte, not
/// one 16-bit sample per byte pair.
#[test]
fn native_8bit_pixel_data_is_one_sample_per_byte() {
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
        Element::new(tag::BITS_ALLOCATED, Vr::US, Value::U16(8)),
        Element::new(tag::PIXEL_DATA, Vr::OB, Value::Bytes(vec![10, 20, 30, 40])),
    ];
    let data = build_minimal_explicit_vr_le(&elements);

    let (ds, warnings) = parse_with_warnings(io::Cursor::new(data)).expect("parse should succeed");
    assert!(
        warnings.is_empty(),
        "8-bit decode should be clean: {warnings:?}"
    );
    let pd = ds.pixel_data().expect("pixel data present");
    // Four bytes -> four samples (not two 16-bit samples).
    assert_eq!(pd.native_frame(0), Some([10u16, 20, 30, 40].as_slice()));
}

/// Absent BitsAllocated keeps the 16-bit pairing behavior but warns.
#[test]
fn native_missing_bits_allocated_warns() {
    let elements = vec![
        Element::new(tag::ROWS, Vr::US, Value::U16(2)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(2)),
        Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::Bytes(vec![1, 0, 2, 0, 3, 0, 4, 0]),
        ),
    ];
    let data = build_minimal_explicit_vr_le(&elements);

    let (ds, warnings) = parse_with_warnings(io::Cursor::new(data)).expect("parse should succeed");
    assert!(
        warnings.contains(&ParseWarning::BitsAllocatedMissing),
        "expected BitsAllocatedMissing warning, got: {warnings:?}"
    );
    let pd = ds.pixel_data().expect("pixel data present");
    assert_eq!(pd.native_frame(0), Some([1u16, 2, 3, 4].as_slice()));
}

#[test]
fn native_frames_share_only_one_final_padding_byte() {
    let data = build_minimal_explicit_vr_le(&[
        Element::new(tag::ROWS, Vr::US, Value::U16(1)),
        Element::new(tag::COLUMNS, Vr::US, Value::U16(3)),
        Element::new(tag::NUMBER_OF_FRAMES, Vr::IS, Value::Str("3".into())),
        Element::new(tag::BITS_ALLOCATED, Vr::US, Value::U16(8)),
        Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::Bytes(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 0]),
        ),
    ]);
    let (ds, warnings) = parse_with_warnings(data.as_slice()).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(
        ds.pixel_data().unwrap().native_frames().unwrap(),
        &[vec![1, 2, 3], vec![4, 5, 6], vec![7, 8, 9]]
    );
}

#[test]
fn numeric_values_preserve_empty_and_partial_data() {
    for vr in [Vr::US, Vr::SS, Vr::UL, Vr::SL, Vr::FL, Vr::FD] {
        for bytes in [vec![], vec![1, 2, 3]] {
            assert_eq!(parse_value(vr, bytes.clone()), Value::Bytes(bytes));
        }
    }
}

fn fragmented(ts: &str, count: Option<u8>, offsets: &[u32], parts: &[&[u8]]) -> Vec<u8> {
    let mut data = build_meta(ts);
    if let Some(n) = count {
        data.extend_from_slice(b"\x28\0\x08\0IS\x02\0");
        data.extend_from_slice(&[b'0' + n, b' ']);
    }
    push_encapsulated_pixeldata_header(&mut data);
    push_basic_offset_table(&mut data, offsets);
    for part in parts {
        push_pixel_fragment(&mut data, part);
    }
    push_sequence_delimitation(&mut data);
    data
}

#[test]
fn defined_length_jpeg_fragments_stay_inside_the_element() {
    let ts = transfer::JPEG_LOSSLESS_FIRST_ORDER;
    let mut bytes = fragmented(ts, None, &[], &[&[0xff, 0xd8], &[0xff, 0xd9]]);
    let start = build_meta(ts).len() + 12;
    let length = (bytes.len() - start) as u32;
    bytes[start - 4..start].copy_from_slice(&length.to_le_bytes());
    let ds = parse(bytes.as_slice()).unwrap();
    assert_eq!(
        ds.pixel_data().unwrap().encapsulated_frame(0).unwrap(),
        [0xff, 0xd8, 0xff, 0xd9]
    );

    // An early delimiter followed by more items cannot terminate the value.
    let mut early = bytes.clone();
    early[start + 8..start + 16].copy_from_slice(&[0xfe, 0xff, 0xdd, 0xe0, 0, 0, 0, 0]);
    assert!(parse(early.as_slice()).is_err());

    // A fragment may not use bytes after the declared end of Pixel Data.
    bytes[start + 12..start + 16].copy_from_slice(&30u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 8]);
    push_sequence_delimitation(&mut bytes);
    assert!(parse(bytes.as_slice()).is_err());
}

#[test]
fn single_frame_without_count_joins_all_fragments_and_limits_size() {
    let parts = [&[1u8; 24][..], &[2u8; 24]];
    for bot in [&[][..], &[0]] {
        let data = fragmented(transfer::JPEG_LS_LOSSLESS, None, bot, &parts);
        let ds = parse(data.as_slice()).unwrap();
        assert_eq!(
            ds.pixel_data().unwrap().encapsulated_frame(0).unwrap(),
            parts.concat()
        );
        assert!(matches!(
            parse_with_limit(data.as_slice(), 32),
            Err(DicosError::LengthExceedsLimit {
                length: 48,
                limit: 32
            })
        ));
    }
}

#[test]
fn empty_bot_preserves_fill_spanning_jpeg_fragments() {
    for ts in [
        transfer::JPEG_BASELINE,
        transfer::JPEG_LOSSLESS,
        transfer::JPEG_LS_LOSSLESS,
    ] {
        let first = [255, 255, 255, 216, 255, 217];
        let second = [255, 216, 255, 217];
        let data = fragmented(
            ts,
            Some(2),
            &[],
            &[&first, &[255, 255], &[255, 255], &second],
        );
        let ds = parse(data.as_slice()).unwrap();
        let pixels = ds.pixel_data().unwrap();
        assert_eq!(pixels.encapsulated_frame(0).unwrap(), first);
        assert_eq!(
            pixels.encapsulated_frame(1).unwrap(),
            [255, 255, 255, 255, 255, 216, 255, 217]
        );

        let bad = fragmented(
            ts,
            Some(2),
            &[],
            &[&first, &[255, 255], &[255, 224, 0, 2, 255, 217]],
        );
        assert!(parse(bad.as_slice()).is_err());
    }
}

#[test]
fn empty_bot_accepts_split_end_marker_and_padding() {
    for (ts, marker) in [
        (transfer::JPEG_LS_LOSSLESS, 0xd8),
        (transfer::JPEG_LOSSLESS, 0xd8),
        (transfer::JPEG_2000_LOSSLESS, 0x4f),
    ] {
        let first = [0xff, marker, 1, 0xff];
        let second = [0xff, marker, 2, 3];
        let data = fragmented(
            ts,
            Some(2),
            &[],
            &[&first, &[0xd9, 0], &second, &[0xff, 0xd9]],
        );
        let ds = parse(data.as_slice()).unwrap();
        let pd = ds.pixel_data().unwrap();
        assert_eq!(pd.num_frames(), 2);
        assert_eq!(
            pd.encapsulated_frame(0).unwrap(),
            &[0xff, marker, 1, 0xff, 0xd9, 0]
        );
        assert_eq!(
            pd.encapsulated_frame(1).unwrap(),
            &[0xff, marker, 2, 3, 0xff, 0xd9]
        );
        assert!(pd.offsets().is_empty());
    }
}

#[test]
fn rejects_ambiguous_fragments_and_invalid_offsets() {
    let parts: &[&[u8]] = &[&[0xff, 0xd8], &[1, 2], &[0xff, 0xd9]];
    for bot in [&[][..], &[0, 9], &[0, 0], &[0, 10, 20], &[10, 20]] {
        let data = fragmented(transfer::JPEG_LS_LOSSLESS, Some(2), bot, parts);
        assert!(
            matches!(parse(data.as_slice()), Err(DicosError::Validation(_))),
            "{bot:?}"
        );
    }
}

#[test]
fn skipped_undefined_item_stops_before_following_elements() {
    let mut bytes = build_meta(transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    let mut sq = wrap_undefined_length_sq(&[]);
    sq.drain(4..8); // implicit VR
    bytes.extend_from_slice(&sq);
    bytes.extend_from_slice(&[0x28, 0, 0x10, 0, 2, 0, 0, 0, 32, 0]);
    assert_eq!(parse(bytes.as_slice()).unwrap().rows(), Some(32));
    bytes.drain(bytes.len() - 18..bytes.len() - 10);
    assert!(parse(bytes.as_slice()).is_err());
}

#[test]
fn implicit_dicos_dictionary_and_nested_items_survive_rewrite() {
    let mut bytes = build_meta(transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    // (4010,103A) CS and (4010,1047) SQ with a defined-length item.
    bytes.extend_from_slice(&[0x10, 0x40, 0x3a, 0x10, 4, 0, 0, 0, b'V', b'0', b'4', b' ']);
    bytes.extend_from_slice(&[
        0x10, 0x40, 0x47, 0x10, 20, 0, 0, 0, 0xfe, 0xff, 0x00, 0xe0, 12, 0, 0, 0,
    ]);
    bytes.extend_from_slice(&[0x10, 0x40, 0x09, 0x10, 4, 0, 0, 0, b'T', b'E', b'S', b'T']);
    let ds = parse(bytes.as_slice()).unwrap();
    assert_eq!(ds.get_string(tag::DICOS_VERSION), Some("V04"));
    assert_eq!(
        ds.get_sequence(tag::OOI_OWNER_SEQUENCE).unwrap()[0].get_string(tag::OOI_OWNER_TYPE),
        Some("TEST")
    );
    let mut out = Vec::new();
    crate::write(&mut out, &ds).unwrap();
    let reread = parse(out.as_slice()).unwrap();
    assert_eq!(
        reread.get_sequence(tag::OOI_OWNER_SEQUENCE),
        ds.get_sequence(tag::OOI_OWNER_SEQUENCE)
    );
}

#[test]
fn long_binary_vrs_preserve_every_bit() {
    let mut ds = Dataset::new();
    for (i, (vr, value)) in [
        (Vr::SV, Value::I64(i64::MIN)),
        (Vr::UV, Value::U64(u64::MAX)),
        (Vr::OV, Value::U64s(vec![1 << 48])),
        (Vr::UV, Value::U64s(vec![1, 2])),
        (Vr::SV, Value::I64s(vec![-1, i64::MAX])),
        (Vr::LT, Value::Str(r"a\b".into())),
    ]
    .into_iter()
    .enumerate()
    {
        ds.insert(Element::new(Tag::new(0x7777, 0x1000 + i as u16), vr, value));
    }
    let mut out = Vec::new();
    crate::write(&mut out, &ds).unwrap();
    let reread = parse(out.as_slice()).unwrap();
    for elem in ds.iter() {
        assert_eq!(reread.get(elem.tag), Some(elem));
    }
}

#[test]
fn extended_offsets_exclude_padding_and_validate_item_boundaries() {
    let mut ds = Dataset::new();
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
    let frames = vec![vec![1, 2, 3], vec![4, 5]];
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(frames.clone(), vec![])),
    ));
    ds.set_extended_offsets().unwrap();
    assert_eq!(
        ds.get(tag::EXTENDED_OFFSET_TABLE).unwrap().value,
        Value::U64s(vec![0, 12])
    );
    assert_eq!(
        ds.get(tag::EXTENDED_OFFSET_TABLE_LENGTHS).unwrap().value,
        Value::U64s(vec![3, 2])
    );
    let mut bytes = Vec::new();
    crate::write(&mut bytes, &ds).unwrap();
    let parsed = parse(bytes.as_slice()).unwrap();
    assert_eq!(
        parsed.pixel_data().unwrap().encapsulated_frames(),
        Some(frames.as_slice())
    );
    let mut output = Vec::new();
    crate::write(&mut output, &parsed).unwrap();
    assert_eq!(output, bytes);
    for (id, off) in [(1, 8), (2, 0)] {
        let mut bad = bytes.clone();
        let pos = bad
            .windows(6)
            .position(|w| w == [0xe0, 0x7f, id, 0, b'O', b'V'])
            .unwrap()
            + 12
            + off;
        bad[pos..pos + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse(bad.as_slice()).is_err());
    }
}

#[test]
fn native_binary_frames_share_bytes() {
    let mut ds = Dataset::new();
    ds.put_u16(tag::ROWS, Vr::US, 1);
    ds.put_u16(tag::COLUMNS, Vr::US, 5);
    ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 1);
    let frames = vec![vec![1, 0, 1, 0, 1], vec![0, 0, 1, 1, 1]];
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::native(frames.clone())),
    ));
    let mut out = Vec::new();
    crate::write(&mut out, &ds).unwrap();
    assert!(out.ends_with(&[0x95, 3]));
    let parsed = parse(out.as_slice()).unwrap();
    assert_eq!(
        parsed.pixel_data().unwrap().native_frames().unwrap(),
        frames
    );
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::native_single(vec![2; 5])),
    ));
    assert!(crate::write(&mut Vec::new(), &ds).is_err());
}

#[test]
fn implicit_functional_groups_and_signed_padding() {
    let mut bytes = build_meta(transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    bytes.extend_from_slice(&[0x28, 0, 3, 1, 2, 0, 0, 0, 1, 0]);
    bytes.extend_from_slice(&[0x28, 0, 0x20, 1, 2, 0, 0, 0, 0, 0x80]);
    // Shared Functional Groups > Pixel Measures > Slice Thickness
    bytes.extend_from_slice(&[
        0, 0x52, 0x29, 0x92, 34, 0, 0, 0, 0xfe, 0xff, 0, 0xe0, 26, 0, 0, 0,
    ]);
    bytes.extend_from_slice(&[
        0x28, 0, 0x10, 0x91, 18, 0, 0, 0, 0xfe, 0xff, 0, 0xe0, 10, 0, 0, 0,
    ]);
    bytes.extend_from_slice(&[0x18, 0, 0x50, 0, 2, 0, 0, 0, b'2', b' ']);
    let ds = parse(bytes.as_slice()).unwrap();
    assert_eq!(
        ds.get(tag::PIXEL_PADDING_VALUE).unwrap().value,
        Value::I16(i16::MIN)
    );
    let group = &ds
        .get_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()[0];
    let measures = &group.get_sequence(tag::PIXEL_MEASURES_SEQUENCE).unwrap()[0];
    assert_eq!(measures.get_string(tag::SLICE_THICKNESS), Some("2"));
}

#[test]
fn implicit_dimension_attributes_preserve_tag_pairs_and_ul_order() {
    let mut bytes = build_meta(transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    bytes.extend_from_slice(&[
        0x20, 0, 0x57, 0x91, 8, 0, 0, 0, 1, 0, 0, 0, 0x78, 0x56, 0x34, 0x12,
    ]);
    bytes.extend_from_slice(&[
        0x28, 0, 9, 0, 8, 0, 0, 0, 0, 0x52, 0x30, 0x92, 0x20, 0, 0x57, 0x91,
    ]);
    let ds = parse(bytes.as_slice()).unwrap();
    assert_eq!(
        ds.get_u32s(tag::DIMENSION_INDEX_VALUES),
        Some(&[1, 0x12345678][..])
    );
    assert_eq!(
        ds.get(tag::FRAME_INCREMENT_POINTER).unwrap().value,
        Value::Tags(vec![
            tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            tag::DIMENSION_INDEX_VALUES
        ])
    );
    for data in [vec![], vec![1, 2], vec![1, 2, 3, 4, 5]] {
        assert_eq!(parse_value(Vr::AT, data.clone()), Value::Bytes(data));
    }
}

#[test]
fn encapsulated_total_counts_only_intermediate_padding_and_tracks_edits() {
    let key = tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH;
    for extended in [false, true] {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
        ds.insert(Element::new(key, Vr::UV, Value::U64(999)));
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(
                vec![vec![1, 2, 3], vec![4, 5, 6]],
                vec![],
            )),
        ));
        if extended {
            ds.set_extended_offsets().unwrap();
        }
        let mut bytes = Vec::new();
        crate::write(&mut bytes, &ds).unwrap();
        let mut parsed = parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.get(key).unwrap().value, Value::U64(7));
        let pd = parsed.pixel_data().unwrap();
        assert_eq!(pd.encapsulated_frame(1), Some(&[4, 5, 6][..]));
        assert_eq!(pd.encapsulated_value_length(), Some(7));
        let mut out = vec![];
        crate::write(&mut out, &parsed).unwrap();
        assert_eq!(out, bytes);
        let pos = bytes
            .windows(6)
            .position(|w| w == [0xe0, 0x7f, 3, 0, b'U', b'V'])
            .unwrap()
            + 12;
        bytes[pos..pos + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse(bytes.as_slice()).is_err());
        if let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
            &mut parsed.get_mut(tag::PIXEL_DATA).unwrap().value
        {
            frames[1].push(7);
        }
        let mut edited = vec![];
        crate::write(&mut edited, &parsed).unwrap();
        assert_eq!(
            parse(edited.as_slice()).unwrap().get(key).unwrap().value,
            Value::U64(8)
        );
    }
}

#[test]
fn implicit_reference_item_preserves_order_through_explicit_rewrite() {
    let mut bytes = build_meta(transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    // Referenced SOP Sequence with one defined-length item.
    bytes.extend_from_slice(&[
        8, 0, 0x99, 0x11, 56, 0, 0, 0, 0xfe, 0xff, 0, 0xe0, 48, 0, 0, 0,
    ]);
    bytes.extend_from_slice(b"\x08\0\x50\x11\x04\0\0\x001.2\0");
    bytes.extend_from_slice(b"\x08\0\x55\x11\x04\0\0\x001.3\0");
    bytes.extend_from_slice(b"\x08\0\x60\x11\x04\0\0\x005\\2 ");
    bytes.extend_from_slice(&[0x62, 0, 11, 0, 4, 0, 0, 0, 2, 1, 1, 0]);
    let ds = parse(bytes.as_slice()).unwrap();
    let mut out = Vec::new();
    crate::write(&mut out, &ds).unwrap();
    let rewritten = parse(out.as_slice()).unwrap();
    for dataset in [&ds, &rewritten] {
        let item = &dataset.get_sequence(tag::REFERENCED_SOP_SEQUENCE).unwrap()[0];
        let reference = item.sop_reference().unwrap();
        assert_eq!(reference.class_uid, "1.2");
        assert_eq!(reference.instance_uid, "1.3");
        assert_eq!(reference.frame_numbers, [5, 2]);
        assert_eq!(reference.segment_numbers, [258, 1]);
    }
}

#[test]
fn unknown_sequence_uses_implicit_little_endian_and_restores_outer_encoding() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = build_meta(uid);
        let big = uid == transfer::EXPLICIT_VR_BIG_ENDIAN;
        let word = |n: u16| {
            if big {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        bytes.extend(word(0x0011));
        bytes.extend(word(0x1001));
        bytes.extend(b"UN\0\0\xff\xff\xff\xff");
        // Defined length item with an implicit little-endian US value.
        bytes.extend([
            254, 255, 0, 224, 10, 0, 0, 0, 0x28, 0, 0x10, 0, 2, 0, 0, 0, 0x34, 0x12,
        ]);
        bytes.extend([254, 255, 221, 224, 0, 0, 0, 0]);
        bytes.extend(word(0x0028));
        bytes.extend(word(0x0011));
        bytes.extend(b"US");
        bytes.extend(word(2));
        bytes.extend(word(0x4321));
        let ds = parse(bytes.as_slice()).unwrap();
        let key = Tag::new(0x0011, 0x1001);
        assert_eq!(ds.get_sequence(key).unwrap()[0].rows(), Some(0x1234));
        assert_eq!(ds.columns(), Some(0x4321));
        let mut file = Vec::new();
        crate::write(&mut file, &ds).unwrap();
        assert!(file
            .windows(10)
            .any(|w| w == [0x28, 0, 0x10, 0, 2, 0, 0, 0, 0x34, 0x12]));
        assert_eq!(parse(file.as_slice()).unwrap().get(key), ds.get(key));
    }
}

#[test]
fn implicit_jpeg_recovery_is_limited_to_first_small_registered_header() {
    let mut bytes = build_meta(transfer::JPEG_BASELINE);
    bytes.extend([8, 0, 8, 0, 4, 0, 0, 0]);
    bytes.extend(b"TEST");
    bytes.extend([0x28, 0, 0x10, 0, 2, 0, 0, 0, 15, 0]);
    let (ds, warnings) = parse_with_warnings(bytes.as_slice()).unwrap();
    assert_eq!(warnings, [ParseWarning::ImplicitVrInJpegDataset]);
    assert_eq!(ds.rows(), Some(15));
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_BASELINE);
    let mut bad = build_meta(transfer::JPEG_BASELINE);
    bad.extend([8, 0, 8, 0, 4, 0, 1, 0]);
    assert!(parse(bad.as_slice()).is_err());
    let mut mixed = build_meta(transfer::JPEG_BASELINE);
    mixed.extend(b"\x08\0\x08\0CS\x04\0TEST");
    mixed.extend([0x28, 0, 0x10, 0, 2, 0, 0, 0, 15, 0]);
    assert!(parse(mixed.as_slice()).is_err());
}

#[test]
fn empty_bot_ignores_marker_pairs_inside_segments() {
    for (ts, start, segment) in [
        (transfer::JPEG_BASELINE, 0xd8, 0xe1),
        (transfer::JPEG_LOSSLESS, 0xd8, 0xfe),
        (transfer::JPEG_LS_LOSSLESS, 0xd8, 0xfe),
        (transfer::JPEG_2000_LOSSLESS, 0x4f, 0x64),
        (transfer::JPEG_2000_MC, 0x4f, 0x64),
    ] {
        // Two apparent frame boundaries inside one length-delimited segment.
        let first = [
            0xff, start, 0xff, segment, 0, 12, 0, 0, 0xff, 0xd9, 0xff, start, 0xff, 0xd9, 0xff,
            start, 0xff, 0xd9,
        ];
        let second = [0xff, start, 0xff, 0xd9];
        let mut parts: Vec<_> = first.chunks(2).collect();
        parts.push(&second);
        let data = fragmented(ts, Some(2), &[], &parts);
        let parsed = parse(data.as_slice()).unwrap();
        let pixels = parsed.pixel_data().unwrap();
        assert_eq!(pixels.num_frames(), 2);
        assert_eq!(pixels.encapsulated_frame(0).unwrap(), first);
        assert_eq!(pixels.encapsulated_frame(1).unwrap(), second);
    }
}

#[test]
fn bare_private_jpeg_requires_geiis_and_a_bounded_end_marker() {
    let reader = DicosReader::new(io::empty(), 1024);
    let mut item = b"\xd1\x7f\x10\0LO\x06\0GEIIS \xd1\x7f\x10\x10UL\x04\0\x1a\0\0\0".to_vec();
    push_encapsulated_pixeldata_header(&mut item);
    let jpeg = b"\xff\xd8\xff\xe0\0\x02\xff\xd9";
    item.extend_from_slice(jpeg);
    let parsed = reader.parse_item(&item, 0).unwrap();
    assert_eq!(parsed.geiis_jpeg(), Some(jpeg.as_slice()));
    let mut filled = item.clone();
    let start = item.len() - jpeg.len();
    filled.splice(start..start, [0xff; 4]);
    let parsed = reader.parse_item(&filled, 0).unwrap();
    assert_eq!(parsed.geiis_jpeg(), Some(&filled[start..]));
    let mut checked = DicosReader::new(io::empty(), 1024);
    checked.checked = true;
    assert!(checked.parse_item(&filled, 0).is_err());
    filled[start] = 0;
    assert!(reader.parse_item(&filled, 0).is_err());
    assert!(reader.parse_item(&item[..item.len() - 2], 0).is_err());
    item.extend_from_slice(b"\0\0");
    assert!(reader.parse_item(&item, 0).is_err());
    item.truncate(item.len() - 2);
    item[8] = b'X';
    assert!(reader.parse_item(&item, 0).is_err());
}
