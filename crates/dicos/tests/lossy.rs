#![cfg(feature = "color-jpeg")]
use dicos::{tag, transfer, Dataset, GrayImage, RgbImage, Vr};

fn roundtrip(ds: &Dataset) -> Dataset {
    let mut data = Vec::new();
    dicos::write(&mut data, ds).unwrap();
    dicos::parse(data.as_slice()).unwrap()
}

fn check_ratio(ds: &Dataset, input_bytes: usize) {
    let encoded: usize = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frames()
        .unwrap()
        .iter()
        .map(Vec::len)
        .sum();
    let ratios = ds.get_strs(tag::LOSSY_IMAGE_COMPRESSION_RATIO).unwrap();
    let text = ratios.last().unwrap();
    assert!(text.len() <= 16);
    let expected = input_bytes as f64 / encoded as f64;
    assert!((text.parse::<f64>().unwrap() / expected - 1.).abs() < 1e-9);
}

#[test]
fn baseline_grayscale_layout_quality_and_atomic_errors() {
    let mut ds = Dataset::new();
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    let frames = [
        GrayImage::new(17, 9, 20),
        GrayImage::from_data(17, 9, (0..153).map(|v| v * 31 % 256).collect()).unwrap(),
    ];
    ds.set_jpeg_baseline_frames(&frames, 100).unwrap();
    check_ratio(&ds, 306);
    let parsed = roundtrip(&ds);
    assert_eq!(parsed.transfer_syntax().uid(), transfer::JPEG_BASELINE);
    assert_eq!(
        parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
        Some("MONOCHROME1")
    );
    assert_eq!(
        parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
        Some("ISO_10918_1")
    );
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    assert_eq!(parsed.bits_allocated(), Some(8));
    assert_eq!(parsed.pixel_representation(), Some(0));
    assert!(!parsed.contains(tag::PLANAR_CONFIGURATION));
    for (i, frame) in frames.iter().enumerate() {
        let decoded = parsed.gray_frame(i).unwrap();
        assert!(decoded
            .data()
            .iter()
            .zip(frame.data())
            .all(|(a, b)| a.abs_diff(*b) <= 2));
    }
    let before = ds.clone();
    for quality in [0, 101] {
        assert!(ds.set_jpeg_baseline_frames(&frames, quality).is_err());
    }
    assert!(ds.set_jpeg_baseline_frames(&[], 80).is_err());
    assert!(ds
        .set_jpeg_baseline_frames(&[frames[0].clone(), GrayImage::new(17, 9, 256)], 80)
        .is_err());
    assert_eq!(ds, before);
    ds.set_jpeg_baseline_frames(&frames, 1).unwrap();
    assert_ne!(ds.pixel_data(), before.pixel_data());
}

#[test]
fn incomplete_history_keeps_positions_and_rejects_conflicting_counts() {
    let mut ds = Dataset::new();
    ds.put_string(tag::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::DS, "4.5");
    let frames = [RgbImage::new(17, 13, [50, 55, 60])];
    ds.set_jpeg_baseline_rgb_frames(&frames, 80).unwrap();
    check_ratio(&ds, 17 * 13 * 3);
    let mut parsed = roundtrip(&ds);
    assert_eq!(
        parsed
            .get_strs(tag::LOSSY_IMAGE_COMPRESSION_METHOD)
            .unwrap(),
        ["", "ISO_10918_1"]
    );
    assert_eq!(
        parsed.get_strs(tag::LOSSY_IMAGE_COMPRESSION_RATIO).unwrap()[0],
        "4.5"
    );
    parsed.put_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::CS, "ISO_10918_1");
    let before = parsed.clone();
    assert!(parsed.set_jpeg_baseline_rgb_frames(&frames, 75).is_err());
    assert_eq!(parsed, before);
}

#[cfg(feature = "all-codecs")]
#[test]
fn successive_lossy_steps_keep_one_ordered_pair_per_encode() {
    use dicos::{Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep, JpegLsEncodeOptions};
    let mut ds = Dataset::new();
    let frames = [GrayImage::new(32, 32, 180)];
    ds.set_jpeg_baseline_frames(&frames, 90).unwrap();
    let mut ls = JpegLsEncodeOptions::default();
    ls.precision = Some(8);
    ls.near = 2;
    ds.set_jpegls_gray_frames(&frames, &ls).unwrap();
    check_ratio(&ds, 1024);
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.quantization = Jpeg2kQuantization::ScalarExpounded(vec![Jpeg2kQuantizationStep {
        exponent: 12,
        mantissa: 512,
    }]);
    ds.set_jpeg2k_frames(&frames, &opts).unwrap();
    check_ratio(&ds, 2048);
    ds.set_jpeg_extended_frames(&frames, 12, 80).unwrap();
    check_ratio(&ds, 2048);
    let mut parsed = roundtrip(&ds);
    let steps = ds.lossy_compression_steps().unwrap();
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[1].method, Some("ISO_14495_1"));
    let ratios = parsed
        .get(tag::LOSSY_IMAGE_COMPRESSION_RATIO)
        .unwrap()
        .clone();
    parsed
        .set_gray_frames(&frames, 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    assert_eq!(
        parsed
            .get_strs(tag::LOSSY_IMAGE_COMPRESSION_METHOD)
            .unwrap(),
        ["ISO_10918_1", "ISO_14495_1", "ISO_15444_1", "ISO_10918_1"]
    );
    assert_eq!(
        parsed
            .get_strs(tag::LOSSY_IMAGE_COMPRESSION_RATIO)
            .unwrap()
            .len(),
        4
    );
    assert_eq!(parsed.lossy_compression_steps().unwrap(), steps);
    assert_eq!(
        parsed.get(tag::LOSSY_IMAGE_COMPRESSION_RATIO),
        Some(&ratios)
    );
}

#[test]
fn baseline_declared_sample_layout_must_match() {
    let mut ds = Dataset::new();
    ds.set_jpeg_baseline_frames(&[GrayImage::new(8, 8, 200)], 95)
        .unwrap();
    for (key, value) in [
        (tag::PIXEL_REPRESENTATION, 1),
        (tag::BITS_ALLOCATED, 16),
        (tag::BITS_STORED, 7),
    ] {
        let mut bad = ds.clone();
        bad.put_u16(key, Vr::US, value);
        assert!(bad.gray_frame(0).is_err());
    }
}

#[test]
fn oversized_history_keeps_method_and_ratio_positions() {
    let mut ds = Dataset::new();
    for (key, vr, previous) in [
        (tag::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::CS, "ISO_14495_1"),
        (tag::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::DS, "1.2345678901"),
    ] {
        ds.insert(dicos::Element::new(
            key,
            vr,
            dicos::Value::Strings(vec![previous.into(); 6000]),
        ));
    }
    ds.set_jpeg_baseline_frames(&[GrayImage::new(8, 8, 42)], 90)
        .unwrap();
    let parsed = roundtrip(&ds);
    let methods = parsed
        .get_strs(tag::LOSSY_IMAGE_COMPRESSION_METHOD)
        .unwrap();
    let ratios = parsed.get_strs(tag::LOSSY_IMAGE_COMPRESSION_RATIO).unwrap();
    assert_eq!(methods.len(), 6001);
    assert_eq!(ratios.len(), methods.len());
    assert_eq!(methods[5999], "ISO_14495_1");
    assert_eq!(ratios[5999], "1.2345678901");
    assert_eq!(methods[6000], "ISO_10918_1");
    // The serialized fragment can include a pad byte outside the JPEG codestream.
    check_ratio(&ds, 64);
    assert_eq!(
        ratios,
        ds.get_strs(tag::LOSSY_IMAGE_COMPRESSION_RATIO).unwrap()
    );
}

#[test]
fn invalid_history_is_never_overwritten_by_an_encoder() {
    let frames = [GrayImage::new(8, 8, 20)];
    for (key, vr, text) in [
        (tag::LOSSY_IMAGE_COMPRESSION, Vr::CS, "YES"),
        (tag::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::CS, "jpeg"),
        (tag::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::DS, "1E999"),
        (tag::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::DS, "-1"),
    ] {
        let mut ds = Dataset::new();
        ds.put_string(key, vr, text);
        let before = ds.clone();
        assert!(ds.set_jpeg_baseline_frames(&frames, 90).is_err(), "{key}");
        assert_eq!(ds, before);
    }
}

#[test]
fn derived_jpeg_links_to_original_without_reencoding() {
    let frames = [GrayImage::new(16, 16, 80)];
    let mut original = Dataset::new();
    original
        .set_dicos_identity(dicos::DicosStorage::Ct, "2.25.7", "2.25.8")
        .unwrap();
    original.put_string(tag::IMAGE_TYPE, Vr::CS, r"ORIGINAL\PRIMARY");
    original
        .set_gray_frames(&frames, 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let mut copy = original.clone();
    copy.set_jpeg_baseline_frames(&frames, 90).unwrap();
    let encoded = copy.pixel_data().unwrap().clone();
    copy.record_lossy_derivation("2.25.9").unwrap();
    assert_eq!(copy.pixel_data(), Some(&encoded));
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &copy).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.get_string(tag::SOP_INSTANCE_UID), Some("2.25.9"));
    parsed.source_image_references().unwrap()[0]
        .validate_target(&original)
        .unwrap();
    assert_eq!(parsed.lossy_compression_steps().unwrap().len(), 1);
    assert_eq!(parsed.gray_frame(0).unwrap(), frames[0]);
}
