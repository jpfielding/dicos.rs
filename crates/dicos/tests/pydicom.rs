//! Public Part 10 files from pydicom, pydicom-data and GDCMData. See README for setup.
#![cfg(feature = "all-codecs")]

use dicos::{codec_registry::decode_frame, parse_with_warnings, Dataset, DicosError};
use std::{fs, path::PathBuf};

// These fixtures have a second SOS or EOI directly after scan one.
// Relocate the height without changing any compressed samples or restarts.
fn defer_height(mut deferred: Vec<u8>, sof_code: u8) -> Vec<u8> {
    let sof = deferred
        .windows(2)
        .position(|m| m == [0xff, sof_code])
        .unwrap();
    let end = deferred
        .windows(2)
        .enumerate()
        .filter(|(_, m)| *m == [0xff, 0xda] || *m == [0xff, 0xd9])
        .nth(1)
        .unwrap()
        .0;
    let height = [deferred[sof + 5], deferred[sof + 6]];
    deferred[sof + 5..sof + 7].fill(0);
    deferred.splice(end..end, [0xff, 0xdc, 0, 4, height[0], height[1]]);
    deferred
}

fn read(name: &str) -> Vec<u8> {
    let root = PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").expect("see README"));
    for dir in [
        "pydicom/data/test_files",
        "pydicom/data/charset_files",
        "pydicom/data/palettes",
        "icc",
        "data_store/data",
        "gdcm",
        "philips",
        "charls",
        "openjpeg",
        "jxl",
        "pillow",
        "libjpeg",
    ] {
        let path = root.join(dir).join(name);
        if path.is_file() {
            return fs::read(path).unwrap();
        }
    }
    panic!("missing {name} under {}", root.display());
}

fn fixture(name: &str) -> Dataset {
    let (ds, warnings) =
        parse_with_warnings(read(name).as_slice()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(warnings.is_empty(), "{name}: {warnings:?}");
    ds
}

fn pixels(name: &str, width: u16, height: u16, frames: usize) -> Vec<u16> {
    let ds = fixture(name);
    assert_eq!(
        (ds.columns(), ds.rows()),
        (Some(width), Some(height)),
        "{name}"
    );
    let data = ds.pixel_data().unwrap();
    assert_eq!(data.num_frames(), frames, "{name}");
    // Rewriting can change byte order, padding and fragment boundaries.
    // The stored samples and complete compressed frames must survive.
    let mut bytes = Vec::new();
    assert_eq!(dicos::write(&mut bytes, &ds).unwrap(), bytes.len() as u64);
    let rewritten = dicos::parse(bytes.as_slice()).unwrap();
    let output = rewritten.pixel_data().unwrap();
    assert_eq!(output.num_frames(), frames, "{name}");
    assert_eq!(
        rewritten.pixel_representation(),
        ds.pixel_representation(),
        "{name}"
    );
    let mut words = Vec::new();
    for i in 0..frames {
        if let Some(frame) = data.native_frame(i) {
            assert!(output.native_frame(i) == Some(frame), "{name} frame {i}");
            words.extend_from_slice(frame);
        } else {
            assert!(
                output.encapsulated_frame(i) == data.encapsulated_frame(i),
                "{name} frame {i}"
            );
            words.extend(
                decode_frame(
                    data.encapsulated_frame(i).unwrap(),
                    width.into(),
                    height.into(),
                    ds.transfer_syntax().uid(),
                )
                .unwrap_or_else(|e| panic!("{name} frame {i}: {e}")),
            );
        }
        assert_eq!(
            words.len(),
            (i + 1) * width as usize * height as usize,
            "{name} frame {i}"
        );
    }
    words
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_ct_and_lossless_mr() {
    let ct = pixels("CT_small.dcm", 128, 128, 1);
    assert_eq!(ct.into_iter().map(u32::from).sum::<u32>(), 14_826_310);
    for (prefix, frames, sum, variants) in [
        (
            "MR_small",
            1,
            2_125_338,
            &[
                "implicit",
                "bigendian",
                "expb",
                "jp2klossless",
                "RLE",
                "jpeg_ls_lossless",
            ][..],
        ),
        (
            "emri_small",
            10,
            4_493_276,
            &["big_endian", "jpeg_2k_lossless", "RLE", "jpeg_ls_lossless"][..],
        ),
    ] {
        let reference = pixels(&format!("{prefix}.dcm"), 64, 64, frames);
        assert_eq!(reference.iter().copied().map(u32::from).sum::<u32>(), sum);
        for variant in variants {
            let name = format!("{prefix}_{variant}.dcm");
            let actual = pixels(&name, 64, 64, frames);
            for (i, (a, b)) in actual.iter().zip(&reference).enumerate() {
                assert_eq!(a, b, "{name} sample {i}");
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_lossless_jpeg() {
    // FNV-1a of libjpeg-turbo 3.2.1 djpeg samples widened to little-endian u16.
    // JPEG-LL has a single frame split across two items with an empty BOT.
    for (name, w, h, expected) in [
        (
            "GE_RHAPSODE-16-MONO2-JPEG-Fragments.dcm",
            512,
            512,
            0x6cc3_3764_3157_547b,
        ),
        ("JPEG-LL.dcm", 256, 1024, 0xfb85_47fb_401a_1ab5),
        (
            "JPGLosslessP14SV1_1s_1f_8b.dcm",
            1024,
            768,
            0x666c_353f_3689_52a6,
        ),
    ] {
        let samples = pixels(name, w, h, 1);
        let ds = fixture(name);
        let native = ds
            .jpeg_lossless_frame(0)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(native.planes[0].samples == samples, "{name}");
        let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        let header = dicos::jpeg_markers::read_header(frame).unwrap();
        assert_eq!((header.marker, header.width, header.height), (0xc3, w, h));
        let stride = usize::from(w) + 1;
        let mut output = vec![0xabcd; stride * usize::from(h)];
        jpegli::decode_into(frame, w.into(), h.into(), 1, &mut output, stride).unwrap();
        for (row, expected) in output
            .chunks_exact(stride)
            .zip(samples.chunks_exact(w.into()))
        {
            assert_eq!(&row[..stride - 1], expected);
            assert_eq!(row[stride - 1], 0xabcd);
        }
        let deferred = defer_height(frame.to_vec(), 0xc3);
        assert!(
            decode_frame(&deferred, w.into(), h.into(), ds.transfer_syntax().uid()).unwrap()
                == samples,
            "{name} deferred height"
        );
        let hash = samples
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        assert_eq!(hash, expected, "{name}");
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn truncated_volume_is_rejected() {
    let bytes = read("emri_small_jpeg_2k_lossless_too_short.dcm");
    assert!(matches!(
        dicos::parse(bytes.as_slice()),
        Err(DicosError::Truncated { .. })
    ));
}

#[test]
#[ignore = "requires pydicom test files"]
fn fragmented_public_mr_frames_decode_without_offsets() {
    use dicos::{tag, Element, PixelData, Value, Vr};

    let reference = pixels("MR_small.dcm", 64, 64, 1);
    for name in ["MR_small_jp2klossless.dcm", "MR_small_jpeg_ls_lossless.dcm"] {
        let mut ds = fixture(name);
        let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        // Write two copies with different item boundaries. Each item has
        // even length, so no padding is inserted inside either codestream.
        let parts = vec![
            frame[..64].to_vec(),
            frame[64..].to_vec(),
            frame[..128].to_vec(),
            frame[128..].to_vec(),
        ];
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(parts, vec![])),
        ));
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        let pd = parsed.pixel_data().unwrap();
        assert_eq!(pd.num_frames(), 2);
        for i in 0..2 {
            let decoded = decode_frame(
                pd.encapsulated_frame(i).unwrap(),
                64,
                64,
                parsed.transfer_syntax().uid(),
            )
            .unwrap();
            assert_eq!(decoded, reference, "{name} frame {i}");
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_jpeg2000_reference_pairs() {
    for (name, w, h) in [
        ("MR2", 1024, 1024),
        ("RG1", 1841, 1955),
        ("RG3", 1760, 1760),
        ("693", 512, 512),
    ] {
        for kind in ["R", "I"] {
            let compressed = format!("{name}_J2K{kind}.dcm");
            let actual = pixels(&compressed, w, h, 1);
            let reference = pixels(&format!("{name}_UNC{kind}.dcm"), w, h, 1);
            // The I references are the uncompressed reconstructions. 693
            // uses three layers with 5/3. The other I files use floating
            // point 9/7, where synthesis rounding can differ by one.
            if kind == "R" || name == "693" {
                assert!(actual == reference, "{compressed}");
            } else {
                let mut differences = 0;
                for (i, (a, b)) in actual.iter().zip(reference).enumerate() {
                    assert!(a.abs_diff(b) <= 1, "{compressed} sample {i}: {a} vs {b}");
                    differences += usize::from(*a != b);
                }
                assert!(
                    differences * 100 < actual.len(),
                    "{compressed}: {differences} differences"
                );
            }
        }
    }
    let signed = pixels("JPEG2000.dcm", 256, 1024, 1);
    let ds = fixture("JPEG2000.dcm");
    let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert!(decode_frame(frame, 256, 1024, dicos::transfer::JPEG_2000_LOSSLESS).is_err());
    assert!(signed == pixels("JPEG2000_UNC.dcm", 256, 1024, 1));
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_ultrasound_and_scanner_images() {
    for (suffix, frames) in [("", 1), ("_2frame", 2)] {
        let reference = pixels(&format!("OBXXXX1A{suffix}.dcm"), 800, 600, frames);
        for encoding in ["expb", "rle"] {
            let name = format!("OBXXXX1A_{encoding}{suffix}.dcm");
            assert!(pixels(&name, 800, 600, frames) == reference, "{name}");
        }
    }
    assert!(
        pixels("gdcm-US-ALOKA-16.dcm", 640, 480, 1)
            == pixels("gdcm-US-ALOKA-16_big.dcm", 640, 480, 1)
    );
    pixels("MR-SIEMENS-DICOM-WithOverlays.dcm", 484, 484, 1);
    pixels("bad_sequence.dcm", 512, 512, 1);
}

#[test]
#[ignore = "requires GDCMData test files"]
fn public_ct_near_lossless() {
    let reference = pixels("D_CLUNIE_CT1_JLSL.dcm", 512, 512, 1);
    let near = pixels("D_CLUNIE_CT1_JLSN.dcm", 512, 512, 1);
    // NEAR=4 in the JPEG-LS scan header. Compare signed CT samples.
    assert!(near != reference);
    assert!(near
        .iter()
        .zip(reference)
        .all(|(&a, b)| (a as i16).abs_diff(b as i16) <= 4));
}

fn color(name: &str, index: usize) -> dicos::RgbImage {
    let ds = fixture(name);
    let image = ds
        .rgb_frame(index)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let rewritten = dicos::parse(bytes.as_slice()).unwrap();
    assert!(
        rewritten.rgb_frame(index).unwrap() == image,
        "{name} rewrite"
    );
    image
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_rgb_layouts_and_rle() {
    let pixels = fixture("color-px.dcm").rgb_frame(0).unwrap();
    let reference = fixture("color-pl.dcm");
    assert_eq!(reference.get_u16(dicos::tag::PLANAR_CONFIGURATION), Some(1));
    let mut planar = Dataset::new();
    planar
        .set_planar_rgb_frames(&[pixels], 8, dicos::transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    assert!(
        planar.pixel_data().unwrap().native_frame(0)
            == reference.pixel_data().unwrap().native_frame(0)
    );
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &planar).unwrap();
    // Pixel Data is the last element in this public file.
    let original = read("color-pl.dcm");
    let len = reference
        .pixel_data()
        .unwrap()
        .native_frame(0)
        .unwrap()
        .len();
    assert!(bytes.ends_with(&original[original.len() - len..]));
    for precision in ["", "_16bit"] {
        for (suffix, n) in [("", 1), ("_2frame", 2)] {
            for i in 0..n {
                let reference = color(&format!("SC_rgb{precision}{suffix}.dcm"), i);
                for codec in ["expb", "rle"] {
                    let name = format!("SC_rgb_{codec}{precision}{suffix}.dcm");
                    assert!(color(&name, i) == reference, "{name} frame {i}");
                }
            }
        }
    }
    for (a, b) in [
        ("color-pl", "color-px"),
        ("SC_rgb_small_odd_big_endian", "SC_rgb_small_odd"),
        ("SC_ybr_full_422_uncompressed", "SC_ybr_full_uncompressed"),
        ("SC_rgb_jpeg_gdcm", "SC_rgb"),
        ("SC_rgb_gdcm_KY", "SC_rgb_gdcm2k_uncompressed"),
        ("US1_J2KR", "US1_UNCR"),
    ] {
        assert!(
            color(&format!("{a}.dcm"), 0) == color(&format!("{b}.dcm"), 0),
            "{a}"
        );
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_lossy_color_reconstructions() {
    for (source, reference, tolerance) in [
        ("US1_J2KI", "US1_UNCI", 1),
        ("SC_rgb_dcmtk_+eb+cr", "SC_rgb_dcmtk_ebcr_dcmd", 0),
        ("SC_rgb_dcmtk_+eb+cy+np", "SC_rgb_dcmtk_ebcynp_dcmd", 2),
        ("SC_rgb_dcmtk_+eb+cy+s2", "SC_rgb_dcmtk_ebcys2_dcmd", 2),
    ] {
        let actual = color(&format!("{source}.dcm"), 0);
        let expected = color(&format!("{reference}.dcm"), 0);
        assert_eq!(
            (actual.width(), actual.height()),
            (expected.width(), expected.height())
        );
        for (&a, &b) in actual
            .data()
            .iter()
            .flatten()
            .zip(expected.data().iter().flatten())
        {
            assert!(a.abs_diff(b) <= tolerance, "{source} {a} vs {b}");
        }
    }
    let volume = fixture("color3d_jpeg_baseline.dcm");
    assert_eq!(volume.number_of_frames(), 120);
    let times = volume
        .frame_times_ms()
        .unwrap()
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(times.len(), 120);
    assert!((times[119] - 3966.627).abs() < 1e-9);
    let step = dicos::FrameExtraction {
        source_uid: volume.get_string(dicos::tag::SOP_INSTANCE_UID).unwrap(),
        selection: dicos::FrameSelection::TimeRange {
            start: 0.03,
            end: 0.1,
        },
    };
    assert_eq!(
        step.source_indices(&volume).unwrap().collect::<Vec<_>>(),
        [1, 2, 3]
    );
    let clip = volume
        .extract_frames(step.selection, "2.25.1", "Test")
        .unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &clip).unwrap();
    let clip = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(clip.number_of_frames(), 3);
    for (actual, expected) in clip.frame_times_ms().unwrap().unwrap().zip(&times[1..4]) {
        assert!((actual - expected).abs() < 1e-9);
    }
    for i in 0..3 {
        assert!(clip.rgb_frame(i).unwrap() == volume.rgb_frame(i + 1).unwrap());
    }
    for frame in 0..120 {
        assert_eq!(volume.rgb_frame(frame).unwrap().num_pixels(), 640 * 480);
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_palette_ultrasound() {
    // FNV-1a over little-endian RGB words from pydicom apply_color_lut.
    for (name, hash, variants) in [
        (
            "OBXXXX1A",
            0x8679_67c2_9213_aa72,
            &["OBXXXX1A_expb", "OBXXXX1A_rle"][..],
        ),
        (
            "gdcm-US-ALOKA-16",
            0x05e3_9f94_f5ee_c899,
            &["gdcm-US-ALOKA-16_big"][..],
        ),
    ] {
        let reference = color(&format!("{name}.dcm"), 0);
        let actual = rgb_hash(&reference);
        assert_eq!(actual, hash, "{name}");
        use dicos::{tag, transfer};
        let source = fixture(&format!("{name}.dcm"));
        let palette = source.palette().unwrap();
        let indices = source.palette_indices(0).unwrap();
        let bits = source.get_u16(tag::BITS_STORED).unwrap();
        for uid in [
            transfer::RLE_LOSSLESS,
            transfer::JPEG_LOSSLESS_FIRST_ORDER,
            transfer::JPEG_LOSSLESS_ARITHMETIC,
            transfer::JPEG_LOSSLESS_HIERARCHICAL,
            transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
            transfer::JPEG_LS_LOSSLESS,
            transfer::JPEG_2000_LOSSLESS,
        ] {
            let mut ds = Dataset::new();
            ds.set_palette_frames(std::slice::from_ref(&indices), bits, &palette, uid)
                .unwrap();
            let mut bytes = Vec::new();
            dicos::write(&mut bytes, &ds).unwrap();
            let parsed = dicos::parse(bytes.as_slice()).unwrap();
            assert!(parsed.palette().unwrap() == palette, "{name} {uid}");
            assert!(
                parsed.palette_indices(0).unwrap() == indices,
                "{name} {uid}"
            );
            assert_eq!(
                rgb_hash(&parsed.rgb_frame(0).unwrap()),
                hash,
                "{name} {uid}"
            );
        }
        for variant in variants {
            assert!(
                color(&format!("{variant}.dcm"), 0) == reference,
                "{variant}"
            );
        }
    }
}
fn rgb_hash(reference: &dicos::RgbImage) -> u64 {
    pixel_hash(reference.data())
}

fn pixel_hash<const N: usize>(data: &[[u16; N]]) -> u64 {
    gray_hash(data.as_flattened())
}

fn gray_hash(data: &[u16]) -> u64 {
    data.iter()
        .copied()
        .flat_map(u16::to_le_bytes)
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_multitile_jp2() {
    // OpenJPEG reconstruction of 16 tiles, six resolution parts each, in RLCP order.
    for name in ["GDCMJ2K_TextGBR.dcm", "HardcopyColor_YBR_RCT_J2K_PC1.dcm"] {
        let img = color(name, 0);
        assert_eq!((img.width(), img.height()), (400, 400));
        assert_eq!(rgb_hash(&img), 0x1b55_1f28_de98_9652);
    }
}

#[test]
#[ignore = "requires GDCMData vendor files"]
fn public_vendor_monochrome() {
    use dicos::{tag, Vr};
    // OpenJPEG PGX and libjpeg-turbo PGM samples, hashed as little-endian words.
    for (name, dimensions, expected) in [
        (
            "TOSHIBA_J2K_SIZ0_PixRep1.dcm",
            (512, 512),
            0x4e85_544e_5f83_ef35,
        ),
        (
            "TOSHIBA_J2K_SIZ1_PixRep0.dcm",
            (512, 512),
            0x4e85_544e_5f83_ef35,
        ),
        (
            "JPEGDefinedLengthSequenceOfFragments.dcm",
            (512, 512),
            0x12e3_fe7e_fe87_9964,
        ),
        ("DCMTK_JPEGExt_12Bits.dcm", (160, 64), 0xdd21_baa6_df81_0b39),
        (
            "FUJI-ffff-MONO1-J2K.dcm",
            (1670, 2010),
            0xbd74_fec8_752a_c865,
        ),
        (
            "KODAK_CompressedIcon.dcm",
            (2048, 2500),
            0xf4eb_828a_dbfd_dba3,
        ),
    ] {
        let ds = fixture(name);
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        for key in [
            tag::BITS_ALLOCATED,
            tag::BITS_STORED,
            tag::HIGH_BIT,
            tag::PIXEL_REPRESENTATION,
        ] {
            assert_eq!(parsed.get_u16(key), ds.get_u16(key), "{name}");
        }
        for file in [&ds, &parsed] {
            let image = file.gray_frame(0).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((image.width(), image.height()), dimensions);
            assert_eq!(gray_hash(image.data()), expected, "{name}");
            if name == "JPEGDefinedLengthSequenceOfFragments.dcm" {
                let classic = file.xray_exposure().unwrap();
                assert_eq!(classic.current_ma, Some(309));
                assert_eq!(classic.exposure_mas, Some(269));
                let ct = file.get_sequence(tag::CT_EXPOSURE_SEQUENCE).unwrap()[0]
                    .ct_exposure()
                    .unwrap();
                assert_eq!(ct.current_ma, Some(499.));
                assert_eq!(ct.time_ms, Some(0.8705501618122977));
                assert_eq!(ct.exposure_mas, Some(269.));
                assert_eq!(ct.modulation, ["ZDOM_ACS"]);
                assert!(file.frame_ct_exposures(0).unwrap().is_empty());
            }
            if name == "KODAK_CompressedIcon.dcm" {
                let icon = file.icon_image().unwrap().unwrap();
                assert_eq!(icon.transfer_syntax().uid(), file.transfer_syntax().uid());
                let thumb = icon.gray_frame(0).unwrap();
                assert_eq!((thumb.width(), thumb.height()), (104, 128));
                assert_eq!(gray_hash(thumb.data()), 0x31ef_1c13_6b70_9453);
            }
        }
    }
    for (name, bits) in [
        ("TOSHIBA_J2K_SIZ1_PixRep0.dcm", 15),
        ("DCMTK_JPEGExt_12Bits.dcm", 11),
        ("FUJI-ffff-MONO1-J2K.dcm", 16),
    ] {
        let mut ds = fixture(name);
        ds.put_u16(tag::BITS_STORED, Vr::US, bits);
        ds.put_u16(tag::HIGH_BIT, Vr::US, bits - 1);
        assert!(ds.gray_frame(0).is_err(), "{name}");
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_rgb32() {
    for (suffix, count) in [("", 1), ("_2frame", 2)] {
        let mut reference = Vec::new();
        for variant in ["", "_expb", "_rle"] {
            let name = format!("SC_rgb{variant}_32bit{suffix}.dcm");
            let ds = fixture(&name);
            let mut bytes = Vec::new();
            dicos::write(&mut bytes, &ds).unwrap();
            let rewritten = dicos::parse(bytes.as_slice()).unwrap();
            assert_eq!(ds.number_of_frames() as usize, count);
            for i in 0..count {
                let image = ds.rgb32_frame(i).unwrap();
                assert!(
                    image == rewritten.rgb32_frame(i).unwrap(),
                    "{name} rewrite {i}"
                );
                if variant.is_empty() {
                    if i == 0 {
                        assert_eq!(image.pixel(0, 0), [u32::MAX, 0, 0]);
                    }
                    reference.push(image);
                } else {
                    assert!(image == reference[i], "{name} frame {i}");
                }
            }
        }
    }
}

#[test]
#[ignore = "requires CharLS conformance streams"]
fn public_interleaved_jpegls() {
    use dicos::{tag, transfer, Element, PixelData, Value, Vr};
    let ppm = read("test8.ppm");
    let rgb = ppm.strip_prefix(b"P6\n256 256\n255\n").unwrap();
    let samples: Vec<_> = (0..3)
        .flat_map(|c| rgb[c..].iter().step_by(3).map(|&v| u16::from(v)))
        .collect();
    for mode in [jpegls::InterleaveMode::Line, jpegls::InterleaveMode::Sample] {
        for near in [0, 3] {
            let name = format!("t8c{}e{near}.jls", mode as u8);
            let bytes = read(&name);
            let header = jpegls::read_header(&bytes).unwrap();
            assert_eq!(
                (header.width, header.height, header.bits_per_sample),
                (256, 256, 8)
            );
            assert_eq!(header.first_scan.interleave_mode, mode);
            assert_eq!(header.first_scan.near, near);
            let mut output = vec![u16::MAX; 256 * 769];
            jpegls::decode_into(&bytes, &mut output, 769, jpegls::InterleaveMode::Sample).unwrap();
            for (row, expected) in output.chunks_exact(769).zip(rgb.chunks_exact(768)) {
                assert_eq!(row[768], u16::MAX);
                assert!(row
                    .iter()
                    .zip(expected)
                    .all(|(a, &b)| a.abs_diff(u16::from(b)) <= u16::from(near)));
            }
            let mut opts = jpegls::EncodeOptions::default();
            opts.interleave_mode = mode;
            opts.near = near;
            let mut encoded = Vec::new();
            jpegls::encode_image(&samples, 256, 256, 3, &opts, &mut encoded).unwrap();
            assert!(encoded == bytes, "{name} encoding");
            let mut ds = Dataset::new();
            ds.set_rgb_frames(
                &[dicos::RgbImage::new(256, 256, [0; 3])],
                8,
                transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            )
            .unwrap();
            ds.put_string(
                tag::TRANSFER_SYNTAX_UID,
                Vr::UI,
                if near == 0 {
                    transfer::JPEG_LS_LOSSLESS
                } else {
                    transfer::JPEG_LS_NEAR_LOSSLESS
                },
            );
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(PixelData::encapsulated(vec![bytes], vec![0])),
            ));
            ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.1", "2.25.2")
                .unwrap();
            let mut file = Vec::new();
            dicos::write_dicos(&mut file, &ds).unwrap();
            let img = dicos::parse_dicos(file.as_slice())
                .unwrap()
                .rgb_frame(0)
                .unwrap();
            assert!(
                img.data()
                    .iter()
                    .flatten()
                    .zip(rgb)
                    .all(|(v, &r)| v.abs_diff(u16::from(r)) <= u16::from(near)),
                "{name} decoding"
            );
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_one_bit_segmentations() {
    // Independent pydicom pixel_array reconstruction, u16 little endian.
    let hashes = [
        0x5884_89f8_3678_0ffcu64,
        0xbb6b_d173_d3fa_7f04,
        0xde83_1e41_608a_7c3d,
    ];
    for (suffix, n) in [("", 3), ("_1frame", 1)] {
        for order in ["", "_expb"] {
            let name = format!("liver{order}{suffix}.dcm");
            let words = pixels(&name, 512, 512, n);
            for (frame, hash) in words.chunks_exact(512 * 512).zip(hashes) {
                let actual = frame
                    .iter()
                    .copied()
                    .flat_map(u16::to_le_bytes)
                    .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
                    });
                assert_eq!(actual, hash, "{name}");
            }
        }
    }
}

#[test]
#[ignore = "requires CharLS restart streams"]
fn public_jpegls_restart_intervals() {
    use jpegls::InterleaveMode::*;
    let ppm = read("test8.ppm");
    let rgb = ppm.strip_prefix(b"P6\n256 256\n255\n").unwrap();
    let planar: Vec<_> = (0..3)
        .flat_map(|c| rgb[c..].iter().step_by(3).map(|&v| u16::from(v)))
        .collect();
    let pgm = read("test16.pgm");
    let mono: Vec<_> = pgm
        .strip_prefix(b"P5\n256 256\n4095\n")
        .unwrap()
        .chunks_exact(2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .collect();
    for (name, mode, rows, channels) in [
        ("test8_ilv_none_rm_7.jls", Planar, 7, 3),
        ("test8_ilv_line_rm_7.jls", Line, 7, 3),
        ("test8_ilv_sample_rm_7.jls", Sample, 7, 3),
        ("test8_ilv_sample_rm_300.jls", Sample, 300, 3),
        ("test16_rm_5.jls", Planar, 5, 1),
    ] {
        let src = if channels == 1 { &mono } else { &planar };
        let reference = read(name);
        let decoded = jpegls::decode_image(&reference).unwrap_or_else(|e| panic!("{name} {e}"));
        assert!(decoded.samples == *src, "{name} reference");
        // Move only the height into DNL. Keep CharLS entropy data and
        // restart markers unchanged, including the first planar scan.
        let deferred = defer_height(reference.clone(), 0xf7);
        assert!(
            jpegls::decode_image(&deferred).unwrap().samples == *src,
            "{name} deferred height"
        );
        // Both frames must survive checked encapsulation, including the
        // entropy stuffing and restarts before the deferred height.
        {
            use dicos::{tag, transfer, Element, PixelData, Value, Vr};
            let mut ds = Dataset::new();
            ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.1", "2.25.2")
                .unwrap();
            if channels == 1 {
                ds.set_gray_frames(
                    &[dicos::GrayImage::new(256, 256, 0)],
                    12,
                    transfer::EXPLICIT_VR_LITTLE_ENDIAN,
                )
                .unwrap();
            } else {
                ds.set_rgb_frames(
                    &[dicos::RgbImage::new(256, 256, [0; 3])],
                    8,
                    transfer::EXPLICIT_VR_LITTLE_ENDIAN,
                )
                .unwrap();
            }
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
            ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(PixelData::encapsulated(
                    vec![reference.clone(), deferred],
                    vec![],
                )),
            ));
            let mut file = Vec::new();
            dicos::write_dicos(&mut file, &ds).unwrap();
            let parsed = dicos::parse_dicos(file.as_slice()).unwrap();
            for i in 0..2 {
                let native = parsed.jpegls_frame(i).unwrap();
                assert!(native.image().samples == *src, "{name} frame {i}");
                assert_eq!(
                    native.image().scan_parameters[0].restart_interval_rows,
                    rows.into()
                );
            }
            if channels == 1 {
                assert!(parsed.gray_frame(1).unwrap().data() == mono);
            } else {
                assert!(parsed
                    .rgb_frame(1)
                    .unwrap()
                    .data()
                    .iter()
                    .flatten()
                    .copied()
                    .eq(rgb.iter().copied().map(u16::from)));
            }
        }
        let mut opts = jpegls::EncodeOptions::default();
        opts.interleave_mode = mode;
        opts.restart_interval_rows = rows;
        let mut bytes = Vec::new();
        jpegls::encode_image(src, 256, 256, channels, &opts, &mut bytes).unwrap();
        assert!(
            jpegls::decode_image(&bytes).unwrap().samples == *src,
            "{name} round trip"
        );
        // APP markers and component IDs differ. Compare all bytes from RST0
        // through the end of the first scan, including restart index rollover.
        if rows < 256 {
            fn interval(data: &[u8]) -> &[u8] {
                let start = data.windows(2).position(|w| w == [0xff, 0xd0]).unwrap();
                let rest = &data[start..];
                let end = rest
                    .windows(2)
                    .position(|w| w == [0xff, 0xda] || w == [0xff, 0xd9])
                    .unwrap();
                &rest[..end]
            }
            assert!(interval(&bytes) == interval(&reference), "{name} entropy");
        }
    }
}

#[test]
#[ignore = "requires CharLS color streams"]
fn public_jpegls_hp_transforms() {
    use jpegls::ColorTransform::*;
    let ppm = read("banny.ppm");
    let rgb = &ppm[ppm.len() - 225 * 225 * 3..];
    let planar: Vec<_> = (0..3)
        .flat_map(|c| rgb[c..].iter().step_by(3).map(|&v| u16::from(v)))
        .collect();
    for transform in [Hp1, Hp2, Hp3] {
        let name = format!("banny-hp{}.jls", transform as u8);
        let reference = read(&name);
        let image = jpegls::decode_image(&reference).unwrap();
        assert!(image.samples == planar, "{name} reference");
        let mut opts = jpegls::EncodeOptions::default();
        opts.interleave_mode = jpegls::InterleaveMode::Line;
        opts.color_transform = transform;
        let mut encoded = Vec::new();
        jpegls::encode_image(&planar, 225, 225, 3, &opts, &mut encoded).unwrap();
        fn scan(data: &[u8]) -> &[u8] {
            &data[data.windows(2).position(|w| w == [0xff, 0xda]).unwrap()..]
        }
        assert!(scan(&encoded) == scan(&reference), "{name} entropy");
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_extended_jpeg() {
    // FNV-1a over the 12-bit djpeg 3.2.1 reconstruction in little-endian words.
    let samples = pixels("JPGExtended.dcm", 256, 1024, 1);
    let hash = samples
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
    assert_eq!(hash, 0x55ea_d43f_2558_5a5c);
    // Same frame with invalid sequential SOS end-of-spectrum (0 instead of 63).
    let bad = fixture("JPEG-lossy.dcm");
    let data = bad.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert!(decode_frame(data, 256, 1024, dicos::transfer::JPEG_EXTENDED).is_err());
}

#[test]
#[ignore = "requires CharLS conformance streams"]
fn public_subsampled_jpegls() {
    let mut source = Vec::new();
    for (name, width, height) in [
        ("test8r.pgm", 256, 256),
        ("test8gr4.pgm", 256, 64),
        ("test8bs2.pgm", 128, 128),
    ] {
        let bytes = read(name);
        let header = format!("P5\n{width} {height}\n255\n");
        let data = bytes.strip_prefix(header.as_bytes()).unwrap();
        assert_eq!(data.len(), width * height);
        source.extend(data.iter().copied().map(u16::from));
    }
    let sampling = [(2, 4), (2, 1), (1, 2)];
    for near in [0, 3] {
        let name = format!("t8sse{near}.jls");
        let stream = read(&name);
        let uid = if near == 0 {
            dicos::transfer::JPEG_LS_LOSSLESS
        } else {
            dicos::transfer::JPEG_LS_NEAR_LOSSLESS
        };
        let mut ds = encapsulated_dataset(stream.clone(), uid, 256, 256, "RGB");
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        let mut bytes = Vec::new();
        dicos::write_dicos(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        let native = parsed.jpegls_frame(0).unwrap();
        if near != 0 {
            ds.put_string(
                dicos::tag::TRANSFER_SYNTAX_UID,
                dicos::Vr::UI,
                dicos::transfer::JPEG_LS_LOSSLESS,
            );
            assert!(ds.jpegls_frame(0).is_err());
        }
        let image = native.image();
        assert_eq!(image.near, near);
        assert_eq!(image.interleave_mode, 1);
        assert_eq!(
            image
                .planes
                .iter()
                .map(|p| (p.width, p.height, p.sampling))
                .collect::<Vec<_>>(),
            [(256, 256, (2, 4)), (256, 64, (2, 1)), (128, 128, (1, 2))]
        );
        assert_eq!(image.samples.len(), source.len());
        assert!(image
            .samples
            .iter()
            .zip(&source)
            .all(|(&a, &b)| a.abs_diff(b) <= u16::from(near)));
        let expanded = jpegls::decode_image(&stream).unwrap();
        for y in 0..256 {
            for x in 0..256 {
                let i = y * 256 + x;
                assert_eq!(expanded.samples[i], image.samples[i]);
                assert_eq!(
                    expanded.samples[65536 + i],
                    image.samples[65536 + y / 4 * 256 + x]
                );
                assert_eq!(
                    expanded.samples[131072 + i],
                    image.samples[81920 + y / 2 * 128 + x / 2]
                );
            }
        }
        let mut opts = jpegls::EncodeOptions::default();
        opts.interleave_mode = jpegls::InterleaveMode::Line;
        opts.near = near;
        opts.precision = Some(8);
        ds.set_jpegls_rgb_planes(&[&source], 256, 256, sampling, &opts)
            .unwrap();
        ds.validate_dicos_file().unwrap();
        assert_eq!(ds.transfer_syntax().uid(), uid);
        let encoded = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert!(
            encoded == stream,
            "{name} first mismatch {:?}",
            encoded.iter().zip(&stream).position(|(a, b)| a != b)
        );
    }
}

#[test]
#[ignore = "requires CharLS conformance streams"]
fn public_custom_jpegls() {
    let pgm = read("test8bs2.pgm");
    let source: Vec<_> = pgm
        .strip_prefix(b"P5\n128 128\n255\n")
        .unwrap()
        .iter()
        .copied()
        .map(u16::from)
        .collect();
    for near in [0, 3] {
        let name = format!("t8nde{near}.jls");
        let stream = read(&name);
        let image = jpegls::decode_image(&stream).unwrap();
        assert_eq!(image.samples.len(), source.len());
        assert!(
            image
                .samples
                .iter()
                .zip(&source)
                .all(|(&a, &b)| a.abs_diff(b) <= u16::from(near)),
            "{name}"
        );
        let mut opts = jpegls::EncodeOptions::default();
        opts.near = near;
        opts.presets = Some(jpegls::PresetParameters {
            max_value: 255,
            thresholds: [9; 3],
            reset: 31,
        });
        let mut encoded = Vec::new();
        jpegls::encode_image(&source, 128, 128, 1, &opts, &mut encoded).unwrap();
        assert!(
            encoded == stream,
            "{name} first mismatch {:?}",
            encoded.iter().zip(&stream).position(|(a, b)| a != b)
        );
    }
}

#[test]
#[ignore = "requires Pillow JP2 fixtures"]
fn public_jp2_opacity() {
    // OpenJPEG 2.5.4 PGX planes interleaved as RGBA after the repair below.
    for (file, size, expected) in [
        ("00r1_graya_la.jp2", 32, 0x4988_8fb9_1a4c_5b25),
        ("rgb_trns_ycbc.jp2", 64, 0x7bbf_7831_c72b_0883),
    ] {
        let mut bytes = read(file);
        if file == "00r1_graya_la.jp2" {
            // Pillow overflow regression. The first XRsiz is 129 but the
            // packet data contains a full-width plane. Reject the original.
            assert!(jpeg2k::decode_rgba(&bytes, size, size, Default::default()).is_err());
            assert_eq!(bytes[150], 129);
            bytes[150] = 1;
        }
        let pixels = jpeg2k::decode_rgba(&bytes, size, size, Default::default())
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(pixel_hash(&pixels), expected, "{file}");
        assert!(jpeg2k::decode_rgb(&bytes, size, size, Default::default()).is_err());
    }
}

#[test]
#[ignore = "requires OpenJPEG conformance streams"]
fn public_jp2_icc_profiles() {
    // OpenJPEG native planes converted to sRGB with Little CMS 2.20,
    // double input/output, perceptual intent, cmsFLAGS_NOOPTIMIZE.
    for (name, w, h, hash) in [
        ("file5.jp2", 768, 512, 0xe290_9f41_1ba2_2478),
        ("file8.jp2", 700, 400, 0x3dca_d330_1eee_4d51),
    ] {
        let rgb = jpeg2k::decode_rgb(&read(name), w, h, Default::default()).unwrap();
        assert_eq!(pixel_hash(&rgb), hash, "{name}");
    }

    // 16-bit sampled TRCs. Little CMS rounds table interpolation differently.
    let rgb = jpeg2k::decode_rgb(&read("file7.jp2"), 480, 640, Default::default()).unwrap();
    for (i, expected) in [
        (0, [41116, 42708, 46220]),
        (127, [31164, 40880, 49757]),
        (6500, [44235, 46936, 50042]),
        (70000, [8014, 9428, 15019]),
        (110000, [31177, 35797, 38738]),
        (140000, [62700, 61366, 58419]),
        (190000, [23172, 19419, 17966]),
        (214800, [65535, 46487, 37925]),
        (275000, [36711, 29638, 25437]),
        (301901, [9122, 890, 8529]),
        (307199, [29901, 26816, 20224]),
    ] {
        for (v, reference) in rgb[i].into_iter().zip(expected) {
            assert!(v.abs_diff(reference) <= 7, "pixel {i}: {v} vs {reference}");
        }
    }
    for (channel, target) in [9023104436, 8389264362, 8624900051].into_iter().enumerate() {
        let sum: u64 = rgb.iter().map(|p| u64::from(p[channel])).sum();
        assert!(sum.abs_diff(target) < rgb.len() as u64 / 20);
    }
}

#[test]
#[ignore = "requires OpenJPEG conformance streams"]
fn public_jp2_planar_encoding() {
    use jpeg2k::Jp2ColorSpace;
    for name in [
        "file1.jp2",
        "file3.jp2",
        "file5.jp2",
        "file6.jp2",
        "file7.jp2",
        "file8.jp2",
    ] {
        let file = read(name);
        let color = match name {
            "file1.jp2" => Jp2ColorSpace::Srgb,
            "file3.jp2" => Jp2ColorSpace::Sycc,
            "file6.jp2" => Jp2ColorSpace::Gray,
            _ => {
                // Keep the original restricted profile, including its tone curves.
                let start = file.windows(4).position(|v| v == b"colr").unwrap() + 4;
                assert_eq!(file[start], 2);
                let profile = &file[start + 3..];
                let len = u32::from_be_bytes(profile[..4].try_into().unwrap()) as usize;
                Jp2ColorSpace::RestrictedIcc(&profile[..len])
            }
        };
        let image = jpeg2k::decode_planar(&file, Default::default()).unwrap();
        let mut encoded = Vec::new();
        jpeg2k::encode_jp2_planar(&image, color, &Default::default(), &mut encoded).unwrap();
        assert!(
            jpeg2k::decode_planar(&encoded, Default::default()).unwrap() == image,
            "{name}"
        );
        let rgb = |bytes: &[u8]| {
            jpeg2k::decode_rgb(bytes, image.width, image.height, Default::default()).unwrap()
        };
        assert!(rgb(&file) == rgb(&encoded), "{name}");
    }
}

#[test]
#[ignore = "requires OpenJPEG file9.jp2"]
fn public_jp2_mixed_palette() {
    // Derive a 5/6/8-bit palette in memory. No compressed samples change.
    let mut file = read("file9.jp2");
    let palette = file.windows(4).position(|w| w == b"pclr").unwrap() + 4;
    assert_eq!(file[palette..palette + 6], [1, 0, 3, 7, 7, 7]);
    file[palette + 3..palette + 6].copy_from_slice(&[4, 5, 7]);
    for row in file[palette + 6..palette + 6 + 256 * 3].chunks_exact_mut(3) {
        for (value, max) in row.iter_mut().zip([31u16, 63, 255]) {
            *value = ((u16::from(*value) * max + 127) / 255) as u8;
        }
    }
    // OpenJPEG 2.5.4 opj_decompress -o mixed.pgx, interleaved after
    // scaling each unsigned plane to [0,255] with nearest rounding.
    let rgb = jpeg2k::decode_rgb(&file, 768, 512, Default::default()).unwrap();
    assert_eq!(pixel_hash(&rgb), 0x7c8e_11f5_16db_dc5d);
}

#[test]
#[ignore = "requires OpenJPEG conformance streams"]
fn public_jp2_colors() {
    // OpenJPEG 2.5.4 opj_decompress -r 2, including palette and packed headers.
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.reduce = 2;
    for (name, w, h, hash) in [
        ("file1.jp2", 768, 512, 0x3377_52d6_cf1b_328a),
        ("file9.jp2", 768, 512, 0xab20_44fb_9060_317f),
        ("g2_colr.j2c", 256, 149, 0x631e_7d7c_4da4_8366),
    ] {
        let pixels = jpeg2k::decode_rgb(&read(name), w, h, opts).unwrap();
        assert_eq!(pixel_hash(&pixels), hash, "{name}");
    }
    // FNV-1a over little-endian u16 RGB from OpenJPEG 2.5.4 opj_decompress
    // PPM output, replicating each PGM gray value across three channels.
    for (name, width, height, expected) in [
        ("file1.jp2", 768, 512, 0x2dbe_f88c_fb26_dbf7),
        ("file2.jp2", 480, 640, 0xd63d_1178_1ba7_9e05),
        ("file3.jp2", 480, 640, 0xd04d_b0dd_efe4_1eb3),
        ("file4.jp2", 768, 512, 0x5c95_0709_dc81_f539),
        ("file6.jp2", 768, 512, 0x1816_45e9_ee6a_1efe),
        ("file9.jp2", 768, 512, 0x121a_62f7_be14_aee8),
    ] {
        let pixels = jpeg2k::decode_rgb(&read(name), width, height, Default::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(pixel_hash(&pixels), expected, "{name}");
    }
}

#[test]
#[ignore = "requires OpenJPEG conformance streams"]
fn public_packed_jpeg2000_headers() {
    let ppm = read("g2_colr.ppm");
    let expected = &ppm[ppm.len() - 256 * 149 * 3..];
    for name in ["g1_colr.j2c", "g2_colr.j2c", "g3_colr.j2c", "g4_colr.j2c"] {
        let samples = jpeg2k::decode_rgb(&read(name), 256, 149, Default::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            samples
                .iter()
                .flatten()
                .copied()
                .eq(expected.iter().copied().map(u16::from)),
            "{name}"
        );
    }
}

#[test]
#[ignore = "requires OpenJPEG conformance streams"]
fn public_jpeg2000_progression_changes() {
    let ppm = read("e1_colr.ppm");
    let rgb = jpeg2k::decode_rgb(&read("e1_colr.j2c"), 256, 149, Default::default()).unwrap();
    let expected = &ppm[ppm.len() - 256 * 149 * 3..];
    assert!(rgb
        .iter()
        .flatten()
        .copied()
        .eq(expected.iter().copied().map(u16::from)));
    let pgx = read("c1p0_03_0.pgx");
    let signed = pgx.strip_prefix(b"PG ML -4 256 256\n").unwrap();
    for name in ["p0_03.j2k", "p0_15.j2k"] {
        let (samples, _, _) = jpeg2k::decode(&read(name), 256, 256).unwrap();
        assert!(
            samples
                .iter()
                .copied()
                .eq(signed.iter().map(|&v| v as i8 as u16)),
            "{name}"
        );
    }
}

#[test]
#[ignore = "requires OpenJPEG conformance streams"]
fn public_native_jpeg2000_planes() {
    let decode = |name| jpeg2k::decode_planar(&read(name), Default::default()).unwrap();
    // All absent tiles in b2 contain zero samples on its offset component grid.
    let mono = decode("b2_mono.j2c");
    assert_eq!(
        (mono.width, mono.height, mono.origin),
        (1518, 537, (1, 160))
    );
    assert_eq!(mono.components[0].sampling, (5, 3));
    for name in ["a1_mono.j2c", "c1_mono.j2c", "c2_mono.j2c"] {
        assert!(
            mono.components[0].samples == decode(name).components[0].samples,
            "{name}"
        );
    }
    let ppm = read("g2_colr.ppm");
    for (name, step) in [("a4_colr.j2c", (17, 7)), ("e2_colr.j2c", (4, 4))] {
        let image = decode(name);
        assert_eq!(image.components.len(), 3);
        for (c, plane) in image.components.iter().enumerate() {
            assert_eq!(
                (plane.width, plane.height, plane.sampling),
                (256, 149, step)
            );
            assert!(plane
                .samples
                .iter()
                .copied()
                .eq(ppm[ppm.len() - 256 * 149 * 3 + c..]
                    .iter()
                    .step_by(3)
                    .copied()
                    .map(u16::from)));
        }
    }

    let two = decode("p1_07.j2k");
    assert_eq!(two.components.len(), 2);
    for (i, plane) in two.components.iter().enumerate() {
        let pgx = read(&format!("c1p1_07_{i}.pgx"));
        let raw = &pgx[pgx.iter().position(|&b| b == b'\n').unwrap() + 1..];
        assert_eq!(plane.sampling, [(4, 1), (1, 1)][i]);
        assert!(plane
            .samples
            .iter()
            .copied()
            .eq(raw.iter().copied().map(u16::from)));
    }

    let four = decode("p0_06.j2k");
    assert_eq!(four.components.len(), 4);
    for (i, plane) in four.components.iter().enumerate() {
        // Independent class 1 reference and Table C.6 limits from OpenJPEG's
        // tests/conformance/CMakeLists.txt at 8314119b067c0fc77834731168daaebd379fdb12.
        let reference = read(&format!("c1p0_06_{i}.pgx"));
        let bytes = &reference[reference.iter().position(|&b| b == b'\n').unwrap() + 1..];
        assert_eq!(bytes.len(), plane.samples.len() * 2);
        let mut squared = 0u64;
        for (&sample, pair) in plane.samples.iter().zip(bytes.chunks_exact(2)) {
            let error = sample.abs_diff(u16::from_be_bytes([pair[0], pair[1]]));
            assert!(error <= [635, 403, 378, 0][i]);
            squared += u64::from(error).pow(2);
        }
        assert!(squared <= [11287, 6124, 3968, 0][i] * plane.samples.len() as u64);

        let pgx = read(&format!("opj_c1p0_06_{i}.pgx"));
        let raw = &pgx[pgx.iter().position(|&b| b == b'\n').unwrap() + 1..];
        assert_eq!(plane.precision, 12);
        assert_eq!(plane.sampling, [(1, 1), (2, 1), (1, 2), (2, 2)][i]);
        assert_eq!(raw.len(), plane.samples.len() * 2);
        let mut differences = 0;
        for (v, b) in plane.samples.iter().zip(raw.chunks_exact(2)) {
            let delta = v.abs_diff(u16::from_be_bytes([b[0], b[1]]));
            assert!(delta <= 1);
            differences += usize::from(delta != 0);
        }
        // Component three uses reversible 5/3. The others use 9/7.
        if i == 3 {
            assert_eq!(differences, 0);
        } else {
            assert!(differences * 1000 < plane.samples.len());
        }
    }
}

#[test]
#[ignore = "requires Philips enhanced ASL samples"]
fn public_frame_timing() {
    use dicos::{DicomDateTime, FrameTiming};
    let starts = [
        "20210804164146.55",
        "20210804164220.43",
        "20210804164254.30",
        "20210804164328.17",
        "20210804164402.04",
        "20210804164435.92",
        "20210804164509.79",
        "20210804164543.66",
    ];
    for (name, count, times, reference, duration) in [
        (
            "201_pCASL_real.dcm",
            16,
            &["20210804163214.90"][..],
            "20210804163137.92000",
            282100.0061035156,
        ),
        (
            "402_SOURCE_-_3D_pCASL_6mm.dcm",
            224,
            &starts[..],
            "20210804164111.33000",
            296381.0119628906,
        ),
    ] {
        let ds = fixture(name);
        assert_eq!(ds.number_of_frames() as usize, count);
        let mut copy = ds.clone();
        let mut timings = Vec::new();
        for i in 0..count {
            let position = i % times.len();
            let expected = FrameTiming {
                acquisition_start: DicomDateTime::parse(times[position]),
                reference_time: DicomDateTime::parse(reference),
                duration_ms: Some(duration),
                temporal_position: Some(position as u32 + 1),
                acquisition_number: None,
            };
            assert_eq!(ds.frame_timing(i).unwrap(), expected);
            timings.push(expected);
        }
        copy.set_frame_timings(&timings).unwrap();
        let mut bytes = vec![];
        dicos::write(&mut bytes, &copy).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        for (i, expected) in timings.iter().enumerate() {
            assert_eq!(parsed.frame_timing(i).unwrap(), *expected);
        }
        assert_eq!(parsed.pixel_data(), ds.pixel_data());
        for input in [&ds, &parsed] {
            if count == 16 {
                input.validate_functional_groups().unwrap();
            } else {
                // The 224-frame source contains zero in the fourth dimension.
                assert!(matches!(
                    input.validate_functional_groups(),
                    Err(DicosError::InvalidValue {
                        group: 0x0020,
                        element: 0x9157,
                        ..
                    })
                ));
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_frame_dimensions() {
    use dicos::tag;

    // Pointer pairs and stored frame order independently read with pydicom.
    for (name, positions) in [
        ("eCT_Supplemental.dcm", &[2, 1][..]),
        ("liver.dcm", &[1, 2, 3]),
        ("liver_expb.dcm", &[1, 2, 3]),
        ("liver_1frame.dcm", &[]),
        ("liver_expb_1frame.dcm", &[]),
    ] {
        let ds = fixture(name);
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let rewritten = dicos::parse(bytes.as_slice()).unwrap();
        for input in [&ds, &rewritten] {
            if positions.is_empty() {
                // Single-frame derivatives retain all three per-frame items.
                assert_eq!(input.number_of_frames(), 1);
                assert!(input.validate_functional_groups().is_err());
                assert!(input.frame_dimensions(0).is_err());
                continue;
            }
            input.validate_functional_groups().unwrap();
            assert_eq!(input.number_of_frames() as usize, positions.len());
            for (frame, &position) in positions.iter().enumerate() {
                if name == "eCT_Supplemental.dcm" {
                    assert_eq!(
                        input.frame_timing(frame).unwrap().acquisition_number,
                        Some(1)
                    );
                }
                let dims = input.frame_dimensions(frame).unwrap();
                assert_eq!(dims.len(), 2);
                assert_eq!([dims[0].index, dims[1].index], [1, position]);
                assert_eq!(dims[0].organization_uid, dims[1].organization_uid);
                for dim in &dims {
                    let items = input
                        .functional_group(frame, dim.functional_group.unwrap())
                        .unwrap()
                        .unwrap();
                    let expected = items[0].get(dim.pointer).unwrap();
                    let elements = dim.elements(input, frame).unwrap();
                    assert_eq!(elements.len(), 1);
                    assert!(std::ptr::eq(elements[0], expected));
                }
                let measures = input
                    .functional_group(frame, tag::PIXEL_MEASURES_SEQUENCE)
                    .unwrap()
                    .unwrap();
                assert!(measures[0].contains(tag::PIXEL_SPACING));
                if name.starts_with("eCT") {
                    assert_eq!(
                        input.frame_stack_position(frame).unwrap(),
                        Some(dicos::StackPosition { id: "1", position })
                    );
                    assert_eq!(dims[0].pointer, tag::STACK_ID);
                    assert_eq!(dims[1].pointer, tag::IN_STACK_POSITION_NUMBER);
                    assert_eq!(dims[1].functional_group, Some(tag::FRAME_CONTENT_SEQUENCE));
                    let group = input
                        .functional_group(frame, tag::FRAME_CONTENT_SEQUENCE)
                        .unwrap()
                        .unwrap();
                    assert_eq!(group[0].get_u32(dims[1].pointer), Some(position));
                } else {
                    assert_eq!(dims[0].pointer, tag::REFERENCED_SEGMENT_NUMBER);
                    assert_eq!(
                        dims[0].functional_group,
                        Some(tag::SEGMENT_IDENTIFICATION_SEQUENCE)
                    );
                    assert_eq!(dims[1].label, Some("ImagePositionPatient"));
                    assert_eq!(dims[1].pointer, tag::IMAGE_POSITION_PATIENT);
                    assert_eq!(dims[1].functional_group, Some(tag::PLANE_POSITION_SEQUENCE));
                }
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_deflated_dataset() {
    let name = "image_dfl.dcm";
    let words = pixels(name, 512, 512, 1);
    assert_eq!(
        words.iter().copied().map(u64::from).sum::<u64>(),
        33_322_688
    );
    let mut corrupted = read(name);
    *corrupted.last_mut().unwrap() ^= 1;
    assert!(dicos::parse(corrupted.as_slice()).is_err());
}

#[test]
#[ignore = "requires pydicom-data parametric maps"]
fn public_floating_point_maps() {
    let single = fixture("parametric_map_float.dcm");
    let double = fixture("parametric_map_double_float.dcm");
    let f = single.float_frame(0).unwrap();
    let d = double.double_float_frame(0).unwrap();
    assert_eq!((f.len(), d.len()), (128 * 128, 128 * 128));
    assert_eq!(f[0], 0.9201278);
    assert_eq!(d[0], 0.9201277955271565);
    assert!(f.iter().zip(d).all(|(&x, &y)| x == y as f32));
    assert!((d.iter().sum::<f64>() - 9617.0853491556).abs() < 1e-9);
    for ds in [&single, &double] {
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        if ds.bits_allocated() == Some(32) {
            assert_eq!(parsed.float_frame(0).unwrap(), f);
        } else {
            assert_eq!(parsed.double_float_frame(0).unwrap(), d);
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_checked_rle_frames() {
    use dicos::tag::*;
    for name in [
        "MR_small_RLE",
        "emri_small_RLE",
        "OBXXXX1A_rle",
        "OBXXXX1A_rle_2frame",
        "SC_rgb_rle",
        "SC_rgb_rle_2frame",
        "SC_rgb_rle_16bit",
        "SC_rgb_rle_16bit_2frame",
    ] {
        let source = fixture(&format!("{name}.dcm"));
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        for key in [
            TRANSFER_SYNTAX_UID,
            ROWS,
            COLUMNS,
            NUMBER_OF_FRAMES,
            SAMPLES_PER_PIXEL,
            PHOTOMETRIC_INTERPRETATION,
            PLANAR_CONFIGURATION,
            BITS_ALLOCATED,
            BITS_STORED,
            HIGH_BIT,
            PIXEL_REPRESENTATION,
            PIXEL_DATA,
        ] {
            if let Some(elem) = source.get(key) {
                ds.insert(elem.clone());
            }
        }
        // Both public 16-bit RGB files label encapsulated Pixel Data OW.
        // Correct only the wrapper, leaving the original frames intact.
        if name.starts_with("SC_rgb_rle_16bit") {
            let mut pixel = ds.get(PIXEL_DATA).unwrap().clone();
            assert_eq!(pixel.vr, dicos::Vr::OW);
            assert!(ds.validate_dicos_file().is_err());
            pixel.vr = dicos::Vr::OB;
            ds.insert(pixel);
        }
        let mut bytes = Vec::new();
        dicos::write_dicos(&mut bytes, &ds).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.pixel_data().unwrap().encapsulated_frames(),
            source.pixel_data().unwrap().encapsulated_frames(),
            "{name}"
        );
        parsed.decompress_rle().unwrap();
        parsed.compress_rle().unwrap();
        parsed.validate_dicos_file().unwrap();
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_single_channel_rle() {
    for (base, compressed, count) in [
        ("MR_small", "MR_small_RLE", 1),
        ("emri_small", "emri_small_RLE", 10),
        ("OBXXXX1A", "OBXXXX1A_rle", 1),
        ("OBXXXX1A_2frame", "OBXXXX1A_rle_2frame", 2),
        ("rtdose", "rtdose_rle", 15),
        ("rtdose_1frame", "rtdose_rle_1frame", 1),
    ] {
        let reference = fixture(&format!("{base}.dcm"));
        let ds = fixture(&format!("{compressed}.dcm"));
        assert_eq!(ds.number_of_frames() as usize, count);
        if base == "MR_small" {
            let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
            let samples = reference.pixel_data().unwrap().native_frame(0).unwrap();
            let (mut hi, mut lo) = ([0xaa; 40], [0x55; 40]);
            jpegrle::decode_region_into(frame, 64, 64, 9..17, 13..17, 10, &mut [&mut hi, &mut lo])
                .unwrap();
            for y in 0..4 {
                for x in 0..8 {
                    let i = y * 10 + x;
                    assert_eq!(
                        u16::from_be_bytes([hi[i], lo[i]]),
                        samples[(13 + y) * 64 + 9 + x]
                    );
                }
                assert_eq!(&hi[y * 10 + 8..y * 10 + 10], &[0xaa; 2]);
                assert_eq!(&lo[y * 10 + 8..y * 10 + 10], &[0x55; 2]);
            }
        }
        let mut native = ds.clone();
        native.decompress_rle().unwrap();
        assert!(
            native.pixel_data() == reference.pixel_data(),
            "{base} native samples"
        );
        native.compress_rle().unwrap();
        let mut file = Vec::new();
        dicos::write(&mut file, &native).unwrap();
        let mut rewritten = dicos::parse(file.as_slice()).unwrap();
        rewritten.decompress_rle().unwrap();
        assert!(
            rewritten.pixel_data() == reference.pixel_data(),
            "{base} recoded samples"
        );
        for i in 0..count {
            if ds.get_string(dicos::tag::PHOTOMETRIC_INTERPRETATION) == Some("PALETTE COLOR") {
                assert!(ds.gray_frame(i).is_err());
                assert!(
                    ds.rgb_frame(i).unwrap() == reference.rgb_frame(i).unwrap(),
                    "{base} frame {i}"
                );
            } else if ds.bits_allocated() == Some(32) {
                let expected = reference.gray32_frame(i).unwrap();
                assert_eq!(ds.gray32_frame(i).unwrap(), expected);
                assert!(ds.gray_frame(i).is_err());
                for uid in [
                    dicos::transfer::RLE_LOSSLESS,
                    dicos::transfer::JPEG_2000_LOSSLESS,
                ] {
                    let mut encoded = Dataset::new();
                    encoded
                        .set_gray32_frames(std::slice::from_ref(&expected), uid)
                        .unwrap();
                    assert_eq!(encoded.gray32_frame(0).unwrap(), expected);
                }
            } else {
                assert!(
                    ds.gray_frame(i).unwrap() == reference.gray_frame(i).unwrap(),
                    "{base} frame {i}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_big_endian_dose_word_order() {
    for suffix in ["", "_1frame"] {
        let reference = fixture(&format!("rtdose{suffix}.dcm"));
        let mut legacy = fixture(&format!("rtdose_expb{suffix}.dcm"));
        assert_ne!(
            legacy.gray32_frame(0).unwrap(),
            reference.gray32_frame(0).unwrap()
        );
        legacy.swap_32bit_pixel_words().unwrap();
        let mut file = Vec::new();
        dicos::write(&mut file, &legacy).unwrap();
        let rewritten = dicos::parse(file.as_slice()).unwrap();
        assert_eq!(
            rewritten.transfer_syntax().uid(),
            dicos::transfer::EXPLICIT_VR_LITTLE_ENDIAN
        );
        for i in 0..reference.number_of_frames() as usize {
            assert_eq!(
                rewritten.gray32_frame(i).unwrap(),
                reference.gray32_frame(i).unwrap()
            );
        }
    }
}

#[test]
#[ignore = "requires public pydicom character set fixtures"]
fn character_sets() {
    use dicos::{tag::PATIENT_NAME, Tag};
    for (name, expected) in [
        ("chrArab", "قباني^لنزار"),
        ("chrFren", "Buc^Jérôme"),
        ("chrFrenMulti", "Buc^Jérôme"),
        ("chrGerm", "Äneas^Rüdiger"),
        ("chrGreek", "Διονυσιος"),
        ("chrH31", "Yamada^Tarou=山田^太郎=やまだ^たろう"),
        ("chrH32", "ﾔﾏﾀﾞ^ﾀﾛｳ=山田^太郎=やまだ^たろう"),
        ("chrHbrw", "שרון^דבורה"),
        ("chrI2", "Hong^Gildong=洪^吉洞=홍^길동"),
        ("chrJapMulti", "やまだ^たろう"),
        ("chrJapMultiExplicitIR6", "やまだ^たろう"),
        ("chrKoreanMulti", "김희중"),
        ("chrRuss", "Люкceмбypг"),
        ("chrSQEncoding", "ﾔﾏﾀﾞ^ﾀﾛｳ=山田^太郎=やまだ^たろう"),
        ("chrSQEncoding1", "ﾔﾏﾀﾞ^ﾀﾛｳ=山田^太郎=やまだ^たろう"),
        ("chrX1", "Wang^XiaoDong=王^小東="),
        ("chrX2", "Wang^XiaoDong=王^小东="),
    ] {
        let original = fixture(&format!("{name}.dcm"));
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &original).unwrap_or_else(|e| panic!("{name}: {e}"));
        let rewritten = dicos::parse(bytes.as_slice()).unwrap();
        for ds in [&original, &rewritten] {
            let item = if name.starts_with("chrSQ") {
                &ds.get_sequence(Tag::new(0x0032, 0x1064)).unwrap()[0]
            } else {
                ds
            };
            assert_eq!(item.get_string(PATIENT_NAME), Some(expected), "{name}");
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_ybr_full_preserves_independent_components() {
    use dicos::{tag, transfer, YbrImage};
    let source = fixture("SC_ybr_full_uncompressed.dcm");
    assert_eq!(source.get_u16(tag::PLANAR_CONFIGURATION), Some(0));
    let words = source.pixel_data().unwrap().native_frame(0).unwrap();
    let pixels = bytemuck::cast_slice::<u16, [u16; 3]>(words);
    let frame = YbrImage::from_data(100, 100, pixels.to_vec()).unwrap();
    let expected = source.rgb_frame(0).unwrap();
    let reference = fixture("SC_ybr_full_422_uncompressed.dcm");
    assert_eq!(source.ybr_frame(0).unwrap(), frame);
    assert_eq!(reference.ybr_frame(0).unwrap(), frame);
    let mut packed = Dataset::new();
    packed
        .set_ybr_full_422_frames(
            std::slice::from_ref(&frame),
            8,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        )
        .unwrap();
    assert_eq!(
        packed.pixel_data().unwrap().native_frame(0),
        reference.pixel_data().unwrap().native_frame(0)
    );
    // Widen the independent full and packed references by repeating each
    // byte three times. Compare the entire packed value before decoding.
    let wide = YbrImage::from_data(
        100,
        100,
        pixels
            .iter()
            .map(|p| p.map(|v| u32::from(v) * 0x010101))
            .collect(),
    )
    .unwrap();
    packed
        .set_ybr_full_422_frames_u32(
            std::slice::from_ref(&wide),
            24,
            transfer::ENCAPSULATED_UNCOMPRESSED,
        )
        .unwrap();
    let raw = packed.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    let packed_words = reference.pixel_data().unwrap().native_frame(0).unwrap();
    assert!(raw
        .iter()
        .copied()
        .eq(packed_words.iter().flat_map(|&v| [v as u8; 3])));
    assert_eq!(packed.ybr32_frame(0).unwrap(), wide);
    for uid in [transfer::JPEG_LS_LOSSLESS, transfer::JPEG_2000_LOSSLESS] {
        let mut encoded = Dataset::new();
        encoded
            .set_ybr_full_frames(std::slice::from_ref(&frame), 8, uid)
            .unwrap();
        let stream = encoded.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        if uid == transfer::JPEG_LS_LOSSLESS {
            let image = jpegls::decode_image(stream).unwrap();
            assert!(image
                .samples
                .iter()
                .copied()
                .eq((0..3).flat_map(|c| pixels.iter().map(move |p| p[c]))));
        } else {
            let planes = jpeg2k::decode_planar(stream, Default::default()).unwrap();
            for (c, plane) in planes.components.iter().enumerate() {
                assert!(plane
                    .samples
                    .iter()
                    .copied()
                    .eq(pixels.iter().map(|p| p[c])));
            }
        }
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &encoded).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_FULL")
        );
        assert!(parsed.rgb_frame(0).unwrap() == expected, "{uid}");
        assert_eq!(parsed.ybr_frame(0).unwrap(), frame);
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_image_references() {
    use dicos::tag;
    let report = fixture("test-SR.dcm");
    let references: Vec<_> = report
        .get_sequence(tag::CONTENT_SEQUENCE)
        .unwrap()
        .iter()
        .filter_map(|item| item.get_sequence(tag::REFERENCED_SOP_SEQUENCE))
        .flatten()
        .map(|item| item.sop_reference().unwrap())
        .collect();
    assert_eq!(references.len(), 2);
    assert!(references[0].frame_numbers.is_empty());
    assert_eq!(references[1].instance_uid, "1.2.3.4.5.0");
    assert_eq!(references[1].frame_numbers, [5, 2]);
    for name in ["liver.dcm", "liver_expb.dcm"] {
        let ds = fixture(name);
        let mut rebuilt_frames = Dataset::new();
        rebuilt_frames.put_string(tag::NUMBER_OF_FRAMES, dicos::Vr::IS, "3");
        let rows = (0..3)
            .map(|i| ds.frame_derivations(i).unwrap().unwrap().to_vec())
            .collect();
        rebuilt_frames.set_frame_derivations(rows).unwrap();
        rebuilt_frames.validate_functional_groups().unwrap();
        let hierarchy = ds.common_instance_references().unwrap();
        assert_eq!(hierarchy.len(), 3);
        let mut rebuilt = Dataset::new();
        rebuilt.put_string(
            tag::STUDY_INSTANCE_UID,
            dicos::Vr::UI,
            ds.get_string(tag::STUDY_INSTANCE_UID).unwrap(),
        );
        rebuilt.set_common_instance_references(&hierarchy).unwrap();
        assert_eq!(
            rebuilt.get_sequence(tag::REFERENCED_SERIES_SEQUENCE),
            ds.get_sequence(tag::REFERENCED_SERIES_SEQUENCE)
        );
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        for source in [&ds, &parsed] {
            let instances = source
                .get_sequence(tag::REFERENCED_SERIES_SEQUENCE)
                .unwrap()[0]
                .get_sequence(tag::REFERENCED_INSTANCE_SEQUENCE)
                .unwrap();
            let groups = source
                .get_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
                .unwrap();
            assert_eq!(instances.len(), 3);
            assert_eq!(groups.len(), 3);
            for (i, group) in groups.iter().enumerate() {
                let steps = source.frame_derivations(i).unwrap().unwrap();
                assert_eq!(
                    steps,
                    group.get_sequence(tag::DERIVATION_IMAGE_SEQUENCE).unwrap()
                );
                assert_eq!(steps, rebuilt_frames.frame_derivations(i).unwrap().unwrap());
                let references = steps[0].source_image_references().unwrap();
                assert_eq!(references.len(), 1);
                let reference = references.into_iter().next().unwrap();
                assert_eq!(reference, instances[i].sop_reference().unwrap());
                assert_eq!(reference, hierarchy[i].sop_reference());
                assert!(reference
                    .instance_uid
                    .ends_with(["433.1", "432.1", "431.1"][i]));
            }
            let mut reference = dicos::SopReference::from_target(source).unwrap();
            reference.segment_numbers = vec![1];
            reference.validate_target(source).unwrap();
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_encapsulated_uncompressed_layouts() {
    use dicos::{tag, transfer};
    let uid = transfer::ENCAPSULATED_UNCOMPRESSED;
    for name in [
        "SC_rgb_small_odd.dcm",
        "SC_rgb_16bit_2frame.dcm",
        "CT_small.dcm",
        "liver.dcm",
        "OBXXXX1A.dcm",
    ] {
        let source = fixture(name);
        let mut ds = Dataset::new();
        let bits = source.get_u16(tag::BITS_STORED).unwrap();
        let frames = 0..source.number_of_frames() as usize;
        let photo = source.get_string(tag::PHOTOMETRIC_INTERPRETATION).unwrap();
        match photo {
            "RGB" => {
                let images: Vec<_> = frames
                    .clone()
                    .map(|i| source.rgb_frame(i).unwrap())
                    .collect();
                ds.set_rgb_frames(&images, bits, uid).unwrap();
            }
            "PALETTE COLOR" => {
                let images: Vec<_> = frames
                    .clone()
                    .map(|i| source.palette_indices(i).unwrap())
                    .collect();
                ds.set_palette_frames(&images, bits, &source.palette().unwrap(), uid)
                    .unwrap();
            }
            _ => {
                let images: Vec<_> = frames
                    .clone()
                    .map(|i| source.gray_frame(i).unwrap())
                    .collect();
                if source.pixel_representation() == Some(1) {
                    let signed: Vec<_> = images
                        .into_iter()
                        .map(|img| {
                            dicos::GrayImage::from_data(
                                img.width(),
                                img.height(),
                                img.into_data().into_iter().map(|v| v as i16).collect(),
                            )
                            .unwrap()
                        })
                        .collect();
                    ds.set_signed_gray_frames(&signed, bits, uid).unwrap();
                } else {
                    ds.set_gray_frames(&images, bits, uid).unwrap();
                }
            }
        }
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        for i in frames {
            if photo.starts_with("MONOCHROME") {
                assert!(
                    source.gray_frame(i).unwrap() == parsed.gray_frame(i).unwrap(),
                    "{name} {i}"
                );
            } else {
                assert!(
                    source.rgb_frame(i).unwrap() == parsed.rgb_frame(i).unwrap(),
                    "{name} {i}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_signed_jpeg_encoding_options() {
    use dicos::{tag, GrayImage, JpegLosslessEncodeOptions, JpegLsEncodeOptions};
    for (name, bits) in [("693_UNCR.dcm", 14), ("JPEG2000_UNC.dcm", 16)] {
        let src = fixture(name);
        assert_eq!(src.pixel_representation(), Some(1));
        assert_eq!(src.get_u16(tag::BITS_STORED), Some(bits));
        let image = src.gray_frame(0).unwrap();
        let frames = [GrayImage::from_data(
            image.width(),
            image.height(),
            image.data().iter().map(|&v| v as i16).collect(),
        )
        .unwrap()];
        let mut ds = Dataset::new();
        let mut lossless = JpegLosslessEncodeOptions::default();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.1", "2.25.2")
            .unwrap();
        lossless.precision = bits as u8;
        lossless.restart_interval_rows = 4;
        for optimize in [false, true] {
            lossless.optimize_huffman = optimize;
            for predictor in 1..=7 {
                lossless.predictor = predictor;
                ds.set_signed_jpeg_lossless_gray_frames(&frames, &lossless)
                    .unwrap();
                ds.validate_dicos_file().unwrap();
                assert!(
                    ds.gray_frame(0).unwrap() == image,
                    "{name} predictor {predictor} optimize {optimize}"
                );
            }
        }
        let mut ls = JpegLsEncodeOptions::default();
        ls.precision = Some(bits as u8);
        ls.near = 3;
        ds.set_signed_jpegls_gray_frames(&frames, &ls).unwrap();
        let mut bytes = Vec::new();
        dicos::write_dicos(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(parsed.pixel_representation(), Some(1));
        assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(bits));
        let actual = parsed.gray_frame(0).unwrap();
        for (&v, &expected) in actual.data().iter().zip(frames[0].data()) {
            assert!((v as i16).abs_diff(expected) <= 3, "{name}");
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_grayscale_dct_writers() {
    use dicos::tag;
    for (file, bits) in [("vlut_04.dcm", 8), ("emri_small.dcm", 12)] {
        let source = fixture(file);
        let images: Vec<_> = (0..source.number_of_frames() as usize)
            .map(|i| source.gray_frame(i).unwrap())
            .collect();
        let mut previous = u64::MAX;
        for quality in [35, 90, 100] {
            let mut ds = Dataset::new();
            if bits == 8 {
                ds.set_jpeg_baseline_frames(&images, quality).unwrap();
            } else {
                ds.set_jpeg_extended_frames(&images, bits, quality).unwrap();
            }
            let mut bytes = Vec::new();
            dicos::write(&mut bytes, &ds).unwrap();
            let parsed = dicos::parse(bytes.as_slice()).unwrap();
            assert_eq!(
                parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
                Some("ISO_10918_1")
            );
            assert_eq!(parsed.number_of_frames(), source.number_of_frames());
            let mut error = 0u64;
            for (i, image) in images.iter().enumerate() {
                let decoded = parsed.gray_frame(i).unwrap();
                for (&a, &b) in image.data().iter().zip(decoded.data()) {
                    let diff = a.abs_diff(b);
                    if quality == 100 {
                        assert!(diff <= 1, "{file} frame {i}");
                    }
                    error += u64::from(diff);
                }
            }
            assert!(error < previous, "{file} quality {quality}");
            previous = error;
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_jpeg_frame_metadata_conflicts() {
    for (compressed, original, count) in [
        ("693_J2KI.dcm", "693_UNCI.dcm", 1),
        ("693_J2KR.dcm", "693_UNCR.dcm", 1),
        ("emri_small_jpeg_ls_lossless.dcm", "emri_small.dcm", 10),
        ("emri_small_jpeg_2k_lossless.dcm", "emri_small.dcm", 10),
    ] {
        let ds = fixture(compressed);
        let reference = fixture(original);
        for i in 0..count {
            let actual = ds.gray_frame(i).unwrap();
            let expected = reference.gray_frame(i).unwrap();
            assert!(actual == expected, "{compressed} frame {i}");
        }
    }

    // Independent pylibjpeg-libjpeg output, hashed as little-endian u16.
    assert_eq!(
        gray_hash(fixture("bad_sequence.dcm").gray_frame(0).unwrap().data()),
        0x89d101612ec42985
    );
    // OpenJPEG unsigned PGX words, then the same words sign-extended from bit 12.
    let name = "J2K_pixelrep_mismatch.dcm";
    assert_eq!(gray_hash(&pixels(name, 512, 512, 1)), 0x5035624fbb859d02);
    assert_eq!(
        gray_hash(fixture(name).gray_frame(0).unwrap().data()),
        0x67ce3c8fce962aa2
    );
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_baseline_direct_ybr() {
    for name in [
        "SC_ybr_full_uncompressed.dcm",
        "SC_ybr_full_422_uncompressed.dcm",
    ] {
        let original = fixture(name).ybr_frame(0).unwrap();
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_ybr_frames(std::slice::from_ref(&original), 100)
            .unwrap();
        let mut bytes = vec![];
        dicos::write(&mut bytes, &ds).unwrap();
        let decoded = dicos::parse(bytes.as_slice())
            .unwrap()
            .ybr_frame(0)
            .unwrap();
        assert_eq!(
            (decoded.width(), decoded.height()),
            (original.width(), original.height())
        );
        for channel in 0..3 {
            // Chroma interpolation can change pixels along color boundaries.
            let error: u64 = decoded
                .data()
                .iter()
                .zip(original.data())
                .map(|(a, b)| u64::from(a[channel].abs_diff(b[channel])))
                .sum();
            assert!(
                error <= original.num_pixels() as u64,
                "{name} channel {channel}: total absolute error {error}"
            );
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_baseline_direct_rgb() {
    for name in [
        "SC_rgb.dcm",
        "SC_rgb_small_odd.dcm",
        "SC_rgb_dcmtk_ebcr_dcmd.dcm",
    ] {
        let original = color(name, 0);
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_rgb_frames_with_color(
            std::slice::from_ref(&original),
            100,
            dicos::JpegBaselineColor::Rgb,
        )
        .unwrap();
        let mut bytes = vec![];
        dicos::write(&mut bytes, &ds).unwrap();
        let decoded = dicos::parse(bytes.as_slice())
            .unwrap()
            .rgb_frame(0)
            .unwrap();
        let worst = decoded
            .data()
            .iter()
            .flatten()
            .zip(original.data().iter().flatten())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 3, "{name}: max error {worst}");
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_implicit_vr_writer() {
    for name in [
        "CT_small.dcm",
        "693_UNCR.dcm",
        "MR_small.dcm",
        "emri_small.dcm",
        "SC_rgb.dcm",
        "SC_rgb_small_odd_big_endian.dcm",
        "SC_rgb_16bit_2frame.dcm",
        "liver_expb.dcm",
        "rtdose_expb.dcm",
        "OBXXXX1A_2frame.dcm",
        "vlut_04.dcm",
    ] {
        let mut ds = fixture(name);
        if name == "rtdose_expb.dcm" {
            ds.swap_32bit_pixel_words().unwrap();
        }
        let mut file = vec![];
        dicos::write_implicit_vr(&mut file, &ds).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (parsed, warnings) = parse_with_warnings(file.as_slice()).unwrap();
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
        assert_eq!(
            parsed.transfer_syntax().uid(),
            dicos::transfer::IMPLICIT_VR_LITTLE_ENDIAN
        );
        assert_eq!(parsed.number_of_frames(), ds.number_of_frames());
        for elem in ds.iter().filter(|e| e.vr == dicos::Vr::SQ) {
            assert_eq!(
                parsed.get_sequence(elem.tag).map(<[_]>::len),
                ds.get_sequence(elem.tag).map(<[_]>::len),
                "{name} {}",
                elem.tag
            );
        }
        for i in 0..ds.number_of_frames() as usize {
            if ds.bits_allocated() == Some(32) {
                assert!(
                    parsed.gray32_frame(i).unwrap() == ds.gray32_frame(i).unwrap(),
                    "{name} {i}"
                );
            } else if ds.get_u16(dicos::tag::SAMPLES_PER_PIXEL) == Some(3)
                || ds.get_string(dicos::tag::PHOTOMETRIC_INTERPRETATION) == Some("PALETTE COLOR")
            {
                assert!(
                    parsed.rgb_frame(i).unwrap() == ds.rgb_frame(i).unwrap(),
                    "{name} {i}"
                );
            } else {
                assert!(
                    parsed.gray_frame(i).unwrap() == ds.gray_frame(i).unwrap(),
                    "{name} {i}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_reattached_fragments_preserve_frames() {
    for name in [
        "SC_rgb_dcmtk_+eb+cr.dcm",
        "JPGExtended.dcm",
        "JPEG-LL.dcm",
        "GE_RHAPSODE-16-MONO2-JPEG-Fragments.dcm",
        "emri_small_jpeg_ls_lossless.dcm",
        "D_CLUNIE_CT1_JLSN.dcm",
        "emri_small_jpeg_2k_lossless.dcm",
        "693_J2KI.dcm",
    ] {
        let ds = fixture(name);
        let mut file = Vec::new();
        dicos::write_fragmented(&mut file, &ds, 126).unwrap();
        let (parsed, warnings) = parse_with_warnings(file.as_slice()).unwrap();
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
        let pd = parsed.pixel_data().unwrap();
        assert_eq!(pd.offsets().len(), ds.number_of_frames() as usize);
        for i in 0..pd.num_frames() {
            assert!(
                pd.encapsulated_frame(i) == ds.pixel_data().unwrap().encapsulated_frame(i),
                "{name} frame {i}"
            );
            if ds.get_u16(dicos::tag::SAMPLES_PER_PIXEL) == Some(3) {
                assert!(
                    parsed.rgb_frame(i).unwrap() == ds.rgb_frame(i).unwrap(),
                    "{name} frame {i}"
                );
            } else {
                assert!(
                    parsed.gray_frame(i).unwrap() == ds.gray_frame(i).unwrap(),
                    "{name} frame {i}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_implicit_jpeg_headers_and_unknown_sequence() {
    use dicos::{tag, transfer, ParseWarning, Tag, Vr};
    let (ds, warnings) = parse_with_warnings(read("SC_rgb_jpeg.dcm").as_slice()).unwrap();
    assert_eq!(warnings, [ParseWarning::ImplicitVrInJpegDataset]);
    assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_BASELINE);
    // Exact djpeg -dct int hash with a valid APP14 transform of 0 for RGB
    // prepended to the reference input. Rust reads the original stream.
    let image = ds.rgb_frame(0).unwrap();
    assert_eq!(rgb_hash(&image), 0x08e7_3034_c55c_e18e);
    let mut out = vec![];
    dicos::write_fragmented(&mut out, &ds, 128).unwrap();
    let (parsed, warnings) = parse_with_warnings(out.as_slice()).unwrap();
    assert!(warnings.is_empty());
    assert!(parsed.rgb_frame(0).unwrap() == image);

    let ds = fixture("UN_sequence.dcm");
    let key = Tag::new(0x4453, 0x100c);
    assert_eq!(ds.get(key).unwrap().vr, Vr::UN);
    let item = &ds.get_sequence(key).unwrap()[0];
    let series = &item.get_sequence(tag::REFERENCED_SERIES_SEQUENCE).unwrap()[0];
    let sop = &series.get_sequence(tag::REFERENCED_SOP_SEQUENCE).unwrap()[0];
    assert_eq!(
        sop.get_string(tag::REFERENCED_SOP_CLASS_UID),
        Some("1.2.840.10008.5.1.4.1.1.2")
    );
    out.clear();
    dicos::write(&mut out, &ds).unwrap();
    let parsed = dicos::parse(out.as_slice()).unwrap();
    assert_eq!(parsed.get(key), ds.get(key));
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_raw_datasets() {
    use dicos::{parse_dataset, tag, transfer, write_dataset};
    let le = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    let implicit = transfer::IMPLICIT_VR_LITTLE_ENDIAN;
    let mut little = parse_dataset(read("ExplVR_LitEndNoMeta.dcm").as_slice(), le).unwrap();
    let mut big = parse_dataset(
        read("ExplVR_BigEndNoMeta.dcm").as_slice(),
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    )
    .unwrap();
    little.remove(tag::TRANSFER_SYNTAX_UID);
    big.remove(tag::TRANSFER_SYNTAX_UID);
    assert_eq!(big, little);
    for (name, uid) in [
        ("ExplVR_LitEndNoMeta.dcm", le),
        ("ExplVR_BigEndNoMeta.dcm", transfer::EXPLICIT_VR_BIG_ENDIAN),
    ] {
        let mut bytes = vec![];
        write_dataset(&mut bytes, &little, uid).unwrap();
        assert_eq!(bytes, read(name), "{name}");
    }
    assert_eq!(little.iter().count(), 24);
    assert_eq!(little.get_string(tag::MODALITY), Some("RTPLAN"));

    let bytes = read("no_meta.dcm");
    // The fixture has one stray ASCII space before the first element.
    let ct = parse_dataset(bytes.strip_prefix(b" ").unwrap(), le).unwrap();
    let words = ct.gray_frame(0).unwrap();
    let hash = words
        .data()
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    assert_eq!(hash, 0xd3129fe277454b08);

    // pydicom apply_color_lut over the native 8-bit indices, as LE u16 triplets.
    let palette = parse_dataset(read("OT-PAL-8-face.dcm").as_slice(), implicit).unwrap();
    assert_eq!(rgb_hash(&palette.rgb_frame(0).unwrap()), 0xc6546e28de5ecf82);
    let structure = parse_dataset(read("rtstruct.dcm").as_slice(), implicit).unwrap();
    let rois = structure.get_sequence(tag::ROI_CONTOUR_SEQUENCE).unwrap();
    assert_eq!(rois.len(), 3);
    let contours = rois[0].get_sequence(tag::CONTOUR_SEQUENCE).unwrap();
    assert_eq!(
        contours
            .iter()
            .map(|d| d.get_strs(tag::CONTOUR_DATA).unwrap().len())
            .collect::<Vec<_>>(),
        [15, 18, 18]
    );

    for (ds, uid) in [(&ct, le), (&structure, implicit), (&palette, implicit)] {
        let mut raw = Vec::new();
        write_dataset(&mut raw, ds, uid).unwrap();
        let parsed = parse_dataset(raw.as_slice(), uid).unwrap();
        assert!(
            parsed == *ds,
            "changed elements: {:?}",
            ds.iter()
                .filter(|e| parsed.get(e.tag) != Some(e))
                .map(|e| e.tag)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
#[ignore = "requires pydicom-data segmentation files"]
fn public_segmentation_codes() {
    use dicos::{tag, CodeValue, CodedEntry};
    for name in [
        "liver.dcm",
        "liver_expb.dcm",
        "liver_1frame.dcm",
        "liver_expb_1frame.dcm",
    ] {
        let ds = fixture(name);
        let segment = &ds.get_sequence(tag::SEGMENT_SEQUENCE).unwrap()[0];
        for (key, value, meaning) in [
            (
                tag::SEGMENTED_PROPERTY_CATEGORY_CODE_SEQUENCE,
                "T-D0050",
                "Tissue",
            ),
            (
                tag::SEGMENTED_PROPERTY_TYPE_CODE_SEQUENCE,
                "T-62000",
                "Liver",
            ),
        ] {
            let code = &segment.get_sequence(key).unwrap()[0];
            code.validate_code_item().unwrap();
            assert_eq!(
                code.coded_entry().unwrap(),
                CodedEntry {
                    value: CodeValue::Short(value),
                    scheme: Some("SRT"),
                    version: None,
                    meaning
                },
                "{name}"
            );
        }
    }
}

#[test]
#[ignore = "requires OpenJPEG HTJ2K samples"]
fn public_htj2k() {
    use dicos::{tag, transfer, Element, PixelData, Value, Vr};
    let mono = read("byte_causal.jhc");
    let samples = decode_frame(&mono, 20, 20, transfer::HTJ2K_LOSSLESS).unwrap();
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.high_throughput = true;
    let plane = jpeg2k::decode_planar64(&mono, opts)
        .unwrap()
        .components
        .remove(0);
    assert!(plane
        .samples
        .iter()
        .copied()
        .eq(samples.iter().map(|&v| u64::from(v))));
    assert_eq!(
        pixel_hash(bytemuck::cast_slice::<u16, [u16; 1]>(&samples)),
        0x7377_4001_5a80_cdf3
    );
    for (name, uid, photo) in [
        ("Bretagne1_ht.j2k", transfer::HTJ2K_LOSSLESS, "YBR_RCT"),
        ("Bretagne1_ht_lossy.j2k", transfer::HTJ2K, "YBR_ICT"),
    ] {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
        for (key, value) in [
            (tag::COLUMNS, 640),
            (tag::ROWS, 480),
            (tag::BITS_ALLOCATED, 8),
            (tag::BITS_STORED, 8),
            (tag::HIGH_BIT, 7),
            (tag::PIXEL_REPRESENTATION, 0),
            (tag::SAMPLES_PER_PIXEL, 3),
            (tag::PLANAR_CONFIGURATION, 0),
        ] {
            ds.put_u16(key, Vr::US, value);
        }
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![read(name)], vec![])),
        ));
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.validate_dicos_file().unwrap();
        let mut mislabeled = ds.clone();
        mislabeled.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
        assert!(mislabeled.validate_dicos_file().is_err(), "{name}");
        let image = ds.rgb_frame(0).unwrap();
        let wide = jpeg2k::decode_planar64(&read(name), opts).unwrap();
        assert_eq!(wide.components.len(), 3);
        for (c, plane) in wide.components.iter().enumerate() {
            assert_eq!((plane.width, plane.height), (640, 480));
            let delta = plane
                .samples
                .iter()
                .zip(image.data())
                .map(|(v, p)| v.abs_diff(p[c].into()))
                .max()
                .unwrap();
            assert!(
                delta <= u64::from(uid == transfer::HTJ2K),
                "{name} channel {c} delta {delta}"
            );
        }
        if uid == transfer::HTJ2K_LOSSLESS {
            assert_eq!(rgb_hash(&image), 0x3a1a_66b3_fb03_c699);
            let reduced = ds.rgb_frame_reduced(0, 2).unwrap();
            assert_eq!((reduced.width(), reduced.height()), (160, 120));
            assert_eq!(rgb_hash(&reduced), 0xfdc8_867a_ecc8_3760);
        } else {
            let ppm = read("Bretagne1_ht_lossy.ppm");
            let expected = &ppm[ppm.len() - 640 * 480 * 3..];
            let mut differences = 0;
            for (&actual, &reference) in image.data().iter().flatten().zip(expected) {
                let error = actual.abs_diff(u16::from(reference));
                assert!(error <= 1, "{name} differs by {error}");
                differences += usize::from(error != 0);
            }
            assert!(
                differences < expected.len() / 1000,
                "{differences} differences"
            );
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::HTJ2K_LOSSLESS);
            assert!(ds.rgb_frame(0).is_err());
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        }
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
        assert!(ds.rgb_frame(0).is_err());
    }
}

fn encapsulated_dataset(data: Vec<u8>, uid: &str, w: u16, h: u16, photo: &str) -> Dataset {
    use dicos::{tag, Element, PixelData, Value, Vr};
    let mut ds = Dataset::new();
    let gray = photo == "MONOCHROME2";
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
    for (key, value) in [
        (tag::COLUMNS, w),
        (tag::ROWS, h),
        (tag::BITS_ALLOCATED, 8),
        (tag::BITS_STORED, 8),
        (tag::HIGH_BIT, 7),
        (tag::PIXEL_REPRESENTATION, 0),
        (tag::SAMPLES_PER_PIXEL, if gray { 1 } else { 3 }),
    ] {
        ds.put_u16(key, Vr::US, value);
    }
    if !gray {
        ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
    }
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(PixelData::encapsulated(vec![data], vec![])),
    ));
    ds
}

#[test]
#[ignore = "requires libjxl conformance streams"]
fn public_jpeg_xl() {
    use dicos::codec_registry::sniff_codec;
    use dicos::{tag, transfer::*, Element, PixelData, Value, Vr};
    // Check samples spread across each lossy image against libjxl 0.13.0.
    fn check(samples: &[u16], expected: &[u16]) {
        for (index, &value) in expected.iter().enumerate() {
            let actual = samples[index * 7919];
            assert!(
                actual.abs_diff(value) <= 1,
                "sample {index}: got {actual}, expected {value}"
            );
        }
    }
    // libjxl 0.13.0, little-endian u16 words. The reconstructed JPEG is hashed as bytes.
    for (name, uid, w, h, photo) in [
        (
            "grayscale_jpeg.jxl",
            JPEG_XL_JPEG_RECOMPRESSION,
            200,
            200,
            "MONOCHROME2",
        ),
        ("grayscale.jxl", JPEG_XL, 200, 200, "MONOCHROME2"),
        ("delta_palette.jxl", JPEG_XL_LOSSLESS, 555, 751, "RGB"),
        ("bicycles.jxl", JPEG_XL, 1024, 631, "XYB"),
        ("animation_spline.jxl", JPEG_XL, 320, 320, "XYB"),
        ("alpha_triangles.jxl", JPEG_XL, 1024, 1024, "RGB"),
    ] {
        let data = read(name);
        assert_eq!(sniff_codec(&data).unwrap().transfer_syntax_uid(), JPEG_XL);
        let mut ds = encapsulated_dataset(data, uid, w, h, photo);
        let mut checked = ds.clone();
        checked
            .set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        if matches!(name, "animation_spline.jxl" | "alpha_triangles.jxl") {
            assert!(checked.validate_dicos_file().is_err(), "{name}");
        } else {
            let mut bytes = Vec::new();
            dicos::write_dicos(&mut bytes, &checked).unwrap_or_else(|e| panic!("{name}: {e}"));
            dicos::parse_dicos(bytes.as_slice()).unwrap();
        }
        match name {
            "grayscale_jpeg.jxl" => {
                let jpeg = ds.reconstruct_jpeg_frame(0).unwrap();
                assert_eq!(
                    jpeg.iter()
                        .fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b))
                            .wrapping_mul(0x0100_0000_01b3)),
                    0x0dc0_6bc3_ea64_783e
                );
                check(
                    ds.gray_frame(0).unwrap().data(),
                    &[255, 84, 255, 205, 165, 255],
                );
                // libjxl also produces grayscale JPEG recompressions with
                // adaptive smoothing enabled. Remove the skip flag from the
                // pinned fixture and split its codestream across jxlp boxes.
                let original = read(name);
                let mut modified = original[..296].to_vec();
                assert_eq!(&original[300..304], b"jxlc");
                assert_eq!(&original[549..551], &[0xe0, 0x5b]);
                let mut frame = original[550..].to_vec();
                frame[0] &= 0xc0;
                for (id, payload) in [(0u32, &original[304..549]), (0x8000_0001, &frame[..])] {
                    modified.extend_from_slice(&(12 + payload.len() as u32).to_be_bytes());
                    modified.extend_from_slice(b"jxlp");
                    modified.extend_from_slice(&id.to_be_bytes());
                    modified.extend_from_slice(payload);
                }
                assert!(dicos::reconstruct_jpeg_from_jpeg_xl(&modified).unwrap() == jpeg);
                ds.insert(Element::new(
                    tag::PIXEL_DATA,
                    Vr::OB,
                    Value::PixelData(PixelData::encapsulated(vec![modified], vec![])),
                ));
                assert!(ds.reconstruct_jpeg_frame(0).unwrap() == jpeg);
                assert!(ds.reconstruct_jpeg_frame(1).is_err());

                ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
                ds.put_string(tag::SOP_INSTANCE_UID, Vr::UI, "2.25.123");
                ds.put_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::CS, "ISO_10918_1");
                let split = ds
                    .pixel_data()
                    .unwrap()
                    .encapsulated_frame(0)
                    .unwrap()
                    .to_vec();
                for (uid, last) in [(JPEG_XL_JPEG_RECOMPRESSION, read(name)), (JPEG_XL, split)] {
                    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
                    ds.insert(Element::new(
                        tag::PIXEL_DATA,
                        Vr::OB,
                        Value::PixelData(PixelData::encapsulated(vec![read(name), last], vec![])),
                    ));
                    let mut restored = ds.clone();
                    restored.insert(Element::new(
                        tag::EXTENDED_OFFSET_TABLE,
                        Vr::OV,
                        Value::U64s(vec![0, 16]),
                    ));
                    restored.restore_jpeg_baseline().unwrap();
                    assert_eq!(restored.transfer_syntax().uid(), JPEG_BASELINE);
                    assert!(!restored.contains(tag::EXTENDED_OFFSET_TABLE));
                    assert_eq!(restored.get_string(tag::SOP_INSTANCE_UID), Some("2.25.123"));
                    assert_eq!(
                        restored.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
                        Some("ISO_10918_1")
                    );
                    let mut file = Vec::new();
                    dicos::write(&mut file, &restored).unwrap();
                    let parsed = dicos::parse(file.as_slice()).unwrap();
                    for index in 0..2 {
                        assert!(
                            restored
                                .pixel_data()
                                .unwrap()
                                .encapsulated_frame(index)
                                .unwrap()
                                == jpeg
                        );
                        assert!(
                            parsed.gray_frame(index).unwrap()
                                == restored.gray_frame(index).unwrap()
                        );
                    }
                }
                ds.insert(Element::new(
                    tag::PIXEL_DATA,
                    Vr::OB,
                    Value::PixelData(PixelData::encapsulated(
                        vec![read(name), read("grayscale.jxl")],
                        vec![],
                    )),
                ));
                let before = ds.clone();
                assert!(ds.restore_jpeg_baseline().is_err());
                assert!(before == ds);
            }
            "grayscale.jxl" => {
                check(
                    ds.gray_frame(0).unwrap().data(),
                    &[0, 58, 30, 167, 127, 255],
                );
                assert!(ds.reconstruct_jpeg_frame(0).is_err());
                ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, JPEG_XL_LOSSLESS);
                assert!(ds.gray_frame(0).is_err());
            }
            "delta_palette.jxl" => {
                assert_eq!(rgb_hash(&ds.rgb_frame(0).unwrap()), 0x581f_ae5d_9ae9_a2c7)
            }
            "bicycles.jxl" => check(
                bytemuck::cast_slice(ds.rgb_frame(0).unwrap().data()),
                &[196, 190, 172, 201, 148, 85, 155, 207],
            ),
            _ => assert!(ds.rgb_frame(0).is_err()),
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_reindex_frame_dimensions() {
    use dicos::{tag, DimensionIndex};
    for name in ["eCT_Supplemental.dcm", "liver.dcm", "liver_expb.dcm"] {
        let source = fixture(name);
        let count = source.number_of_frames() as usize;
        let frames: Vec<_> = (0..count)
            .map(|i| source.frame_dimensions(i).unwrap())
            .collect();
        let positions: Vec<_> = frames.iter().map(|f| f[1].index).collect();
        let stacks = vec![1; count];
        // Change the dimension ranking without sorting the stored frames.
        let mut ds = source.clone();
        let dimensions = [
            (frames[0][1], positions.as_slice()),
            (frames[0][0], stacks.as_slice()),
        ]
        .map(|(dim, values)| DimensionIndex {
            label: dim.label,
            ..DimensionIndex::new(
                dim.organization_uid,
                dim.pointer,
                dim.functional_group,
                values,
            )
        });
        ds.set_frame_dimensions(&dimensions).unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        for (i, original) in frames.iter().enumerate() {
            assert_eq!(
                parsed.frame_dimensions(i).unwrap(),
                [original[1], original[0]]
            );
            assert_eq!(
                parsed
                    .functional_group(i, tag::PIXEL_MEASURES_SEQUENCE)
                    .unwrap(),
                source
                    .functional_group(i, tag::PIXEL_MEASURES_SEQUENCE)
                    .unwrap()
            );
            assert!(parsed.gray_frame(i).unwrap() == source.gray_frame(i).unwrap());
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_split_concatenation() {
    for name in ["eCT_Supplemental.dcm", "liver.dcm", "liver_expb.dcm"] {
        let mut source = fixture(name);
        let count = source.number_of_frames();
        // Add a logical pointer in memory, outside the first part.
        source
            .set_representative_frame_index(Some(count as usize - 1))
            .unwrap();
        let files: Vec<_> = source
            .split_concatenation("2.25.500", &[("2.25.501", 1), ("2.25.502", count - 1)])
            .unwrap()
            .iter()
            .rev()
            .map(|part| {
                let mut file = Vec::new();
                dicos::write(&mut file, part).unwrap();
                dicos::parse(file.as_slice()).unwrap()
            })
            .collect();
        let view = dicos::Concatenation::new(&files).unwrap();
        let merged = view.reassemble().unwrap();
        assert_eq!(
            merged.get_string(dicos::tag::SOP_INSTANCE_UID),
            source.get_string(dicos::tag::SOP_INSTANCE_UID)
        );
        let representative = merged.representative_frame_index().unwrap().unwrap();
        assert_eq!(representative, count as usize - 1);
        let (part, index) = view.frame(representative).unwrap();
        assert_eq!(
            part.logical_frame_range().unwrap().start + index,
            representative
        );
        assert_eq!(
            files[1].representative_frame_index().unwrap(),
            Some(representative)
        );
        assert!(merged.pixel_data() == source.pixel_data());
        assert_eq!(view.number_of_frames(), count as usize);
        for i in 0..view.number_of_frames() {
            let (part, j) = view.frame(i).unwrap();
            assert_eq!(
                part.frame_dimensions(j).unwrap(),
                source.frame_dimensions(i).unwrap()
            );
            assert!(
                part.gray_frame(j).unwrap() == source.gray_frame(i).unwrap(),
                "{name} frame {i}"
            );
        }
    }
}

#[test]
#[ignore = "requires libjxl flower JPEGs losslessly recompressed with cjxl"]
fn public_jpeg_xl_reconstruction() {
    use dicos::{tag, transfer};
    let ybr = "YBR_FULL_422";
    for (name, w, h, photo) in [
        // None denotes progressive JPEG. These cannot use the Baseline UID.
        ("1x1_exif_xmp", 1, 1, None),
        ("flower.png.im_q85_420_progr", 2268, 1512, None),
        ("flower.png.im_q85_420_R13B", 2268, 1512, Some(ybr)),
        ("flower.png.im_q85_422", 2268, 1512, Some(ybr)),
        ("flower.png.im_q85_440", 2268, 1512, Some(ybr)),
        ("flower.png.im_q85_444", 2268, 1512, Some(ybr)),
        ("flower.png.im_q85_gray", 2268, 1512, Some("MONOCHROME2")),
        ("flower.png.im_q85_rgb", 2268, 1512, Some("RGB")),
        ("flower_small.q85_420_non_interleaved", 510, 532, Some(ybr)),
        (
            "flower_small.q85_420_partially_interleaved",
            510,
            532,
            Some(ybr),
        ),
    ] {
        let gray = photo == Some("MONOCHROME2");
        let jpeg = read(&format!("{name}.jpg"));
        let source = read(&format!("{name}.jxl"));
        let parts = dicos::with_jpeg_xl_parts(&source, 4093).unwrap();
        let joined = dicos::with_jpeg_xl_codestream_box(&parts).unwrap();
        let color = if gray { "MONOCHROME2" } else { "XYB" };
        for framed in [parts, joined] {
            let image =
                encapsulated_dataset(framed, transfer::JPEG_XL_JPEG_RECOMPRESSION, w, h, color);
            assert!(image.reconstruct_jpeg_frame(0).unwrap() == jpeg, "{name}");
        }
        let mut ds =
            encapsulated_dataset(source, transfer::JPEG_XL_JPEG_RECOMPRESSION, w, h, color);
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.validate_dicos_file()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(ds.reconstruct_jpeg_frame(0).unwrap() == jpeg, "{name}");
        if photo.is_none() {
            let original = ds.clone();
            assert!(ds.restore_jpeg_baseline().is_err());
            assert!(ds == original);
        } else {
            ds.restore_jpeg_baseline().unwrap();
            assert_eq!(ds.transfer_syntax().uid(), transfer::JPEG_BASELINE);
            assert_eq!(
                ds.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                photo,
                "{name}"
            );
            assert!(
                ds.pixel_data().unwrap().encapsulated_frame(0).unwrap() == jpeg,
                "{name}"
            );
            #[cfg(feature = "jpeg-xl-encode")]
            {
                ds.recompress_jpeg_baseline()
                    .unwrap_or_else(|err| panic!("{name}: {err}"));
                assert!(ds.reconstruct_jpeg_frame(0).unwrap() == jpeg, "{name}");
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_image_planes() {
    use dicos::{tag, GeometrySpace::Patient};
    // Independent pydicom readings of Image Plane and functional group attributes.
    let mr = [-83.9063, -91.2, 6.6406];
    for (name, position, spacing) in [
        (
            "CT_small.dcm",
            [-158.135803, -179.035797, -75.699997],
            0.661468,
        ),
        ("MR_small.dcm", mr, 0.3125),
        ("MR_small_implicit.dcm", mr, 0.3125),
        ("MR_small_bigendian.dcm", mr, 0.3125),
    ] {
        let mut ds = fixture(name);
        let plane = ds.frame_geometry(0, Patient).unwrap().unwrap();
        assert_eq!(plane.position, position, "{name}");
        assert_eq!(plane.pixel_spacing, [spacing; 2]);
        assert_eq!(plane.normal(), [0., 0., 1.]);
        ds.set_image_plane(plane).unwrap();
        assert_eq!(ds.frame_geometry(0, Patient).unwrap(), Some(plane));
    }
    for (name, xy, z, spacing, dx, thickness) in [
        (
            "eCT_Supplemental.dcm",
            [99.5, -301.5],
            &[-159., -149.][..],
            0.388672,
            -1.,
            10.,
        ),
        (
            "liver.dcm",
            [-235.2, -226.8],
            &[-128.69, -127.69, -126.69][..],
            0.810547,
            1.,
            1.,
        ),
        (
            "liver_expb.dcm",
            [-235.2, -226.8],
            &[-128.69, -127.69, -126.69][..],
            0.810547,
            1.,
            1.,
        ),
    ] {
        let mut ds = fixture(name);
        assert_eq!(ds.number_of_frames() as usize, z.len());
        let planes: Vec<_> = z
            .iter()
            .enumerate()
            .map(|(i, &z)| {
                let plane = ds.frame_geometry(i, Patient).unwrap().unwrap();
                assert_eq!(plane.position, [xy[0], xy[1], z]);
                assert_eq!(
                    plane.pixel_center(3., 2.),
                    [xy[0] + 3. * spacing * dx, xy[1] + 2. * spacing, z]
                );
                plane
            })
            .collect();
        ds.set_frame_geometries(Patient, &planes).unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        for (i, plane) in planes.into_iter().enumerate() {
            assert_eq!(parsed.frame_geometry(i, Patient).unwrap(), Some(plane));
            assert_eq!(
                parsed
                    .functional_group(i, tag::PIXEL_MEASURES_SEQUENCE)
                    .unwrap()
                    .unwrap()[0]
                    .get_f64(tag::SLICE_THICKNESS),
                Some(thickness)
            );
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_modality_transforms() {
    // FNV-1a over little-endian f64 samples from pydicom 3.0.1 apply_modality_lut.
    // For Enhanced CT the transform is in the shared functional group.
    for (name, frame, expected) in [
        ("mlut_18.dcm", 0, 0x468db04cc9a9ba49),
        ("CT_small.dcm", 0, 0x177c2dc0c2ec8af4),
        ("MR_small.dcm", 0, 0xad274dbe7b9daeef),
        ("eCT_Supplemental.dcm", 0, 0xe73e6cbc07f4b2f6),
        ("eCT_Supplemental.dcm", 1, 0x2b84412b3f50e917),
        ("693_UNCR.dcm", 0, 0x632d0cb3c54e7a32),
        ("MR2_UNCR.dcm", 0, 0x3d0f63759bcc08b0),
        ("MR2_UNCI.dcm", 0, 0x0e31783fd3f2272c),
        ("MR2_J2KR.dcm", 0, 0x3d0f63759bcc08b0),
    ] {
        let ds = fixture(name);
        let image = ds.modality_frame(frame).unwrap();
        let hash = image
            .data()
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        assert_eq!(hash, expected, "{name} frame {frame}");
        if name == "mlut_18.dcm" {
            // First word is 0x0fff in signed 12-bit storage. The unused high
            // bits are clear, so indexing the table before sign extension fails.
            assert_eq!(ds.gray_frame(0).unwrap().data()[0] as i16, -1);
            let transform = ds.modality_transform(0).unwrap();
            let mut rewritten = ds.clone();
            rewritten.set_modality_transform(&transform).unwrap();
            let mut bytes = Vec::new();
            dicos::write_implicit_vr(&mut bytes, &rewritten).unwrap();
            let parsed = dicos::parse(bytes.as_slice()).unwrap();
            assert!(parsed.modality_transform(0).unwrap() == transform);
            assert!(parsed.modality_frame(0).unwrap() == image);
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_voi_transforms() {
    // pydicom 3.0.1 apply_voi or apply_windowing after apply_modality_lut.
    // Normalize by the output domain and round to u16 (stabilize half ties).
    for (name, frame, index, expected) in [
        ("vlut_04.dcm", 0, 0, 0xb8790201763afb0d),
        ("MR_small.dcm", 0, 0, 0xd5dac17ebd2a9827),
        (
            "MR-SIEMENS-DICOM-WithOverlays.dcm",
            0,
            0,
            0x094230c85b170dd5,
        ),
        (
            "MR-SIEMENS-DICOM-WithOverlays.dcm",
            0,
            1,
            0x76a7f0cd69eb2cac,
        ),
        ("693_UNCR.dcm", 0, 0, 0x5fadfa287c605685),
        ("MR2_UNCR.dcm", 0, 0, 0x1acf93ff39d19d50),
        ("eCT_Supplemental.dcm", 0, 0, 0x08175f648dd30777),
        ("eCT_Supplemental.dcm", 1, 0, 0x43f384444d155ebd),
    ] {
        let ds = fixture(name);
        let choices = ds.voi_transforms(frame).unwrap();
        let image = ds.voi_frame(frame, &choices[index]).unwrap();
        let hash = normalized_hash(image.data());
        assert_eq!(hash, expected, "{name} frame {frame} preset {index}");
    }
}

fn normalized_hash(values: &[f64]) -> u64 {
    values
        .iter()
        .flat_map(|x| ((x * 65535. + 0.5000001).floor() as u16).to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_presentation_transforms() {
    // pydicom 3.0.1 apply_presentation_lut on the normalized modality/VOI
    // output, including a 1.0 endpoint for inversion. RG1/3 imply INVERSE.
    for (name, expected) in [
        ("RG3_UNCR.dcm", 0x33dcb8d5bff8ffab),
        ("RG3_J2KR.dcm", 0x33dcb8d5bff8ffab),
        ("RG1_UNCR.dcm", 0xe8fc8da6821f3dea),
        ("RG1_J2KR.dcm", 0xe8fc8da6821f3dea),
        ("emri_small.dcm", 0xd5d58dda6cfe5282),
        ("emri_small_jpeg_ls_lossless.dcm", 0xd5d58dda6cfe5282),
        ("emri_small_RLE.dcm", 0xd5d58dda6cfe5282),
        ("eCT_Supplemental.dcm", 0x08175f648dd30777),
    ] {
        let ds = fixture(name);
        let presets = ds.voi_transforms(0).unwrap();
        let image = ds.presentation_frame(0, presets.first()).unwrap();
        assert_eq!(normalized_hash(image.data()), expected, "{name}");
    }
}

#[cfg(feature = "jpeg-xl-encode")]
#[test]
#[ignore = "requires pydicom test files"]
fn public_jpeg_baseline_recompression() {
    for name in [
        "SC_rgb_dcmtk_+eb+cy+s2.dcm",
        "SC_rgb_dcmtk_+eb+cr.dcm",
        "SC_rgb_jpeg.dcm",
        "SC_rgb_jpeg_app14_dcmd.dcm",
        "SC_rgb_dcmtk_+eb+cy+np.dcm",
        "SC_jpeg_no_color_transform_2.dcm",
        "SC_jpeg_no_color_transform.dcm",
        // Ten frames have an extra stuffed FF before the EOI marker.
        "color3d_jpeg_baseline.dcm",
    ] {
        let original = dicos::parse(read(name).as_slice()).unwrap();
        let mut ds = original.clone();
        ds.recompress_jpeg_baseline()
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let mut bytes = vec![];
        dicos::write(&mut bytes, &ds).unwrap();
        let mut parsed = dicos::parse(bytes.as_slice()).unwrap();
        // Check the displayed color as well as the reconstruction bytes.
        // VarDCT rendering and Baseline IDCT/upsampling round differently.
        let source = original.rgb_frame(0).unwrap();
        let rendered = parsed.rgb_frame(0).unwrap();
        assert!(
            source
                .data()
                .iter()
                .flatten()
                .zip(rendered.data().iter().flatten())
                .all(|(a, b)| a.abs_diff(*b) <= 8),
            "{name}"
        );
        parsed.restore_jpeg_baseline().unwrap();
        assert!(
            parsed.pixel_data().unwrap().encapsulated_frames()
                == original.pixel_data().unwrap().encapsulated_frames(),
            "{name}"
        );
    }
    // YBR_FULL is not allowed in .111. The GDCM file declares RGB but
    // subsamples its components, which JXL cannot code as reversible RGB.
    for name in ["SC_rgb_small_odd_jpeg.dcm", "SC_rgb_jpeg_lossy_gdcm.dcm"] {
        let mut ds = fixture(name);
        let original = ds.clone();
        assert!(ds.recompress_jpeg_baseline().is_err());
        assert!(ds == original);
    }
}

#[test]
#[ignore = "requires pydicom palettes, Display P3 and ICC v4 preference profiles"]
fn public_icc_color() {
    use dicos::{transfer::*, GrayImage, RgbImage};
    // Little CMS 2.20, TYPE_RGB_16, perceptual, cmsFLAGS_NOOPTIMIZE.
    fn compare(actual: &[[u16; 3]], expected: &[[u16; 3]], tolerance: u16) {
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().zip(expected) {
            assert!(
                a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= tolerance),
                "{a:?} vs {b:?}"
            );
        }
    }
    let colors = [
        [0, 0, 0],
        [65535, 65535, 65535],
        [65535, 0, 0],
        [0, 65535, 0],
        [0, 0, 65535],
        [31700, 10500, 11700],
        [21845, 43690, 12345],
        [1212, 3465, 5876],
        [32768, 32768, 32768],
        [12000, 59000, 38000],
    ];
    let mut ds = Dataset::new();
    let image = RgbImage::from_data(10, 1, colors.to_vec()).unwrap();
    ds.set_rgb_frames(std::slice::from_ref(&image), 16, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    for name in [
        "hotiron",
        "hotmetalblue",
        "pet",
        "pet20step",
        "spring",
        "summer",
        "fall",
        "winter",
    ] {
        let source = fixture(&format!("{name}.dcm"));
        let profile = source.icc_profile().unwrap().unwrap();
        ds.set_icc_profile(profile, None).unwrap();
        let converted = ds.srgb_frame(0).unwrap();
        compare(
            converted.data(),
            &[
                [0, 0, 0],
                [65535, 65531, 65535],
                [65535, 0, 0],
                [131, 65532, 19],
                [0, 0, 65535],
                [31702, 10498, 11699],
                [21852, 43688, 12347],
                [1215, 3473, 5880],
                [32771, 32766, 32773],
                [12029, 58998, 38005],
            ],
            16,
        );
        assert_eq!(ds.rgb_frame(0).unwrap(), image);
    }
    let palette = fixture("hotiron.dcm").palette().unwrap();
    let indices = GrayImage::from_data(7, 1, vec![0, 1, 15, 73, 150, 201, 255]).unwrap();
    ds.set_palette_frames(&[indices], 16, &palette, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    compare(
        ds.srgb_frame(0).unwrap().data(),
        &[
            [0, 0, 0],
            [517, 0, 0],
            [7711, 0, 0],
            [37523, 0, 0],
            [65535, 11305, 0],
            [65535, 37519, 10284],
            [65535, 65531, 65535],
        ],
        6,
    );

    // Display P3 uses an ICC v4 display profile with type 3 parametric TRCs.
    let p3 = read("DisplayP3-v4.icc");
    let planes = jpeg2k::PlanarImage {
        width: 10,
        height: 1,
        origin: (0, 0),
        components: (0..3)
            .map(|i| jpeg2k::ComponentPlane {
                width: 10,
                height: 1,
                precision: 16,
                signed: false,
                sampling: (1, 1),
                samples: colors.iter().map(|p| p[i]).collect(),
            })
            .collect(),
    };
    let mut jp2 = Vec::new();
    jpeg2k::encode_jp2_planar(
        &planes,
        jpeg2k::Jp2ColorSpace::RestrictedIcc(&p3),
        &Default::default(),
        &mut jp2,
    )
    .unwrap();
    compare(
        &jpeg2k::decode_rgb(&jp2, 10, 1, Default::default()).unwrap(),
        &[
            [0, 0, 0],
            [65535, 65535, 65535],
            [65535, 0, 0],
            [0, 65535, 0],
            [13, 0, 65535],
            [34487, 8271, 10958],
            [10179, 44325, 0],
            [685, 3546, 6094],
            [32768, 32768, 32768],
            [0, 60046, 35968],
        ],
        1,
    );

    // The public v4 profile is class 'spac', usable in an unrestricted
    // JPEG 2000 color box but not as a DICOM RGB input device profile.
    let profile = read("sRGB_v4_ICC_preference.icc");
    assert!(ds.set_icc_profile(&profile, None).is_err());
    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }
    let mut colr = vec![3, 0, 0];
    colr.extend_from_slice(&profile);
    let mut stream = vec![];
    jpeg2k::encode_rgb(&colors, 10, 1, &Default::default(), &mut stream).unwrap();
    let mut file = boxed(b"jP  ", b"\r\n\x87\n");
    file.extend(boxed(b"ftyp", b"jpx \0\0\0\0jpx "));
    let mut header = boxed(b"ihdr", &[0, 0, 0, 1, 0, 0, 0, 10, 0, 3, 15, 7, 0, 0]);
    header.extend(boxed(b"colr", &colr));
    file.extend(boxed(b"jp2h", &header));
    file.extend(boxed(b"jp2c", &stream));
    let rendered = jpeg2k::decode_rgb(&file, 10, 1, Default::default()).unwrap();
    let expected = [
        [0, 0, 0],
        [65535, 65535, 65535],
        [62120, 0, 0],
        [0, 50855, 0],
        [0, 2824, 50261],
        [31673, 11055, 11380],
        [17228, 40202, 9862],
        [557, 3178, 6319],
        [32619, 32621, 32620],
        [0, 48659, 31179],
    ];
    compare(&rendered, &expected, 5);

    // The seventh Little CMS input is exactly representable as 2/8/16 bits.
    let mut header = boxed(b"ihdr", &[0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 7, 7, 0, 0]);
    header.extend(boxed(b"colr", &colr));
    header.extend(boxed(b"pclr", &[0, 1, 3, 1, 7, 15, 1, 170, 0x30, 0x39]));
    header.extend(boxed(b"cmap", &[0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2]));
    let mut file = boxed(b"jP  ", b"\r\n\x87\n");
    file.extend(boxed(b"ftyp", b"jpx \0\0\0\0jpx "));
    file.extend(boxed(b"jp2h", &header));
    let mut options = jpeg2k::Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 0;
    stream.clear();
    jpeg2k::encode(&[0], 1, 1, &options, &mut stream).unwrap();
    file.extend(boxed(b"jp2c", &stream));
    let mixed = jpeg2k::decode_rgb(&file, 1, 1, Default::default()).unwrap();
    compare(&mixed, &expected[6..7], 5);

    #[cfg(feature = "jpeg-xl-encode")]
    {
        use dicos::{tag, Vr};
        let config = jixel::EncodeConfig::default()
            .with_num_threads(1)
            .with_lossless(true)
            .with_icc_profile(profile.clone());
        let bytes =
            jixel::encode_image_16bit(bytemuck::cast_slice(&colors), 10, 1, &config).unwrap();
        let decoder = dicos::JpegXlDecoder::new(&bytes).unwrap();
        assert!(decoder.original_icc() == Some(profile.as_slice()));
        let mut ds = encapsulated_dataset(bytes, JPEG_XL_LOSSLESS, 10, 1, "RGB");
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);
        ds.put_u16(tag::BITS_STORED, Vr::US, 16);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 15);
        assert!(ds.jpeg_xl_icc_profile(0).unwrap().as_deref() == Some(profile.as_slice()));
        assert!(ds.jpeg_xl_icc_profile(1).is_err());
        assert_eq!(ds.rgb_frame(0).unwrap().data(), colors);
        compare(ds.srgb_frame(0).unwrap().data(), &expected, 5);

        // For XYB with the same lookup profile, the native API exposes
        // linear RGB. Invert the sRGB transfer function to compare all pixels.
        let config = config.with_lossless(false).with_quality(90.);
        let bytes =
            jixel::encode_image_16bit(bytemuck::cast_slice(&colors), 10, 1, &config).unwrap();
        let mut ds = encapsulated_dataset(bytes, JPEG_XL, 10, 1, "XYB");
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);
        ds.put_u16(tag::BITS_STORED, Vr::US, 16);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 15);
        let linear = ds.rgb_frame(0).unwrap();
        let srgb = ds.srgb_frame(0).unwrap();
        for (&l, &s) in linear
            .data()
            .iter()
            .flatten()
            .zip(srgb.data().iter().flatten())
        {
            let x = f64::from(s) / 65535.;
            let y = if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            };
            // The decoder approximates the sRGB curve. Allow one 12-bit
            // step after inversion (observed maximum 8 in 16-bit units).
            assert!(l.abs_diff((y * 65535.).round() as u16) <= 16, "{l} vs {s}");
        }
    }
}

#[test]
#[ignore = "requires libjxl conformance streams"]
fn public_jpeg_xl_srgb() {
    use dicos::transfer::JPEG_XL;
    // libjxl 0.13.0, original output and sRGB/D65 output respectively.
    let ds = encapsulated_dataset(read("bike.jxl"), JPEG_XL, 2048, 2560, "XYB");
    let original = ds.rgb_frame(0).unwrap();
    let srgb = ds.srgb_frame(0).unwrap();
    for (image, scale, expected) in [
        (
            original,
            1,
            [255, 252, 252, 253, 252, 19, 236, 253, 133, 157, 251, 55],
        ),
        (
            srgb,
            257,
            [255, 252, 252, 254, 252, 34, 238, 253, 144, 167, 251, 71],
        ),
    ] {
        for (i, value) in expected.into_iter().enumerate() {
            let idx = i * 179123;
            let actual = image.data()[idx / 3][idx % 3];
            assert!(
                actual.abs_diff(value * scale) <= scale,
                "{idx}: {actual} vs {value} * {scale}"
            );
        }
    }
}

#[test]
#[ignore = "requires OpenJPEG file3.jp2"]
fn public_jpeg2000_sampled_ybr() {
    use dicos::{tag, transfer::JPEG_2000, Vr};
    // Use just the JPEG 2000 codestream in a DICOM frame. The JP2 file
    // contains independent Y, Cb and Cr planes with 2x2 chroma decimation.
    let file = read("file3.jp2");
    let k = file.windows(4).position(|w| w == b"jp2c").unwrap();
    let len = u32::from_be_bytes(file[k - 4..k].try_into().unwrap()) as usize;
    let data = file[k + 4..k - 4 + len].to_vec();
    let mut ds = encapsulated_dataset(data, JPEG_2000, 480, 640, "YBR_FULL");
    let mut bytes = vec![];
    dicos::write_fragmented(&mut bytes, &ds, 4096).unwrap();
    ds = dicos::parse(bytes.as_slice()).unwrap();
    // OpenJPEG 2.5.4 opj_decompress -r 0 through 3. The JP2 renderer
    // truncates color offsets, while the dataset reader rounds to nearest.
    for (reduce, hash) in [
        0xd04d_b0dd_efe4_1eb3,
        0x8207_f199_004e_3cd7,
        0xd13e_7418_0e64_91ce,
        0xd3f2_e0cf_ee78_6e0e,
    ]
    .into_iter()
    .enumerate()
    {
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.reduce = reduce as u8;
        let expected = jpeg2k::decode_rgb(&file, 480, 640, opts).unwrap();
        assert_eq!(pixel_hash(&expected), hash, "resolution {reduce}");
        // Decode each codestream component separately with opj_decompress
        // -c 0, 1 or 2 to PGX, then replicate each chroma sample over 2x2.
        let component_hashes = [
            0x3704_b2a2_4fbe_00f0,
            0xded0_daff_4247_041a,
            0xa2c0_35d9_4b02_3c09,
            0xd1ec_4dd4_3d31_9515,
        ];
        let ybr = ds.ybr_frame_reduced(0, opts.reduce).unwrap();
        assert_eq!(pixel_hash(ybr.data()), component_hashes[reduce]);
        let rgb = ds.rgb_frame_reduced(0, opts.reduce).unwrap();
        assert_eq!((rgb.width(), rgb.height()), (480 >> reduce, 640 >> reduce));
        assert!(rgb
            .data()
            .iter()
            .flatten()
            .zip(expected.iter().flatten())
            .all(|(a, b)| a.abs_diff(*b) <= 1));
    }
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
    assert!(ds.rgb_frame(0).is_err());
}

#[test]
#[ignore = "requires libjxl alpha and animation conformance streams"]
fn standalone_jpeg_xl() {
    use dicos::{JpegXlAnimation, JpegXlDecoder};
    // The two checksum-pinned libjxl NPY v1 reference images are contiguous
    // little-endian f32 arrays in display order. Compare without clipping.
    fn reference(name: &str) -> Vec<u8> {
        let mut bytes = read(name);
        assert_eq!(&bytes[..8], b"\x93NUMPY\x01\0");
        let offset = 10 + usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        let header = std::str::from_utf8(&bytes[10..offset]).unwrap();
        assert!(header.contains("'<f4'") && header.contains("'fortran_order': False"));
        bytes.drain(..offset);
        bytes
    }
    fn errors(actual: impl Iterator<Item = f32>, reference: &[u8]) -> (f64, f64) {
        let mut peak = 0f64;
        let mut sum = 0f64;
        let mut count = 0;
        for (value, bytes) in actual.zip(reference.chunks_exact(4)) {
            let diff = f64::from(value - f32::from_le_bytes(bytes.try_into().unwrap()));
            peak = peak.max(diff.abs());
            sum += diff * diff;
            count += 1;
        }
        assert_eq!(count * 4, reference.len());
        (peak, (sum / count as f64).sqrt())
    }
    // 9-bit RGBA. Include colors outside the nominal range and at zero alpha.
    let still = JpegXlDecoder::new(&read("alpha_triangles.jxl")).unwrap();
    assert_eq!(still.dimensions(), (1024, 1024));
    assert_eq!(still.frame_count(), 1);
    assert_eq!(still.animation(), None);
    assert_eq!(still.duration_ticks(0), None);
    assert_eq!(still.alpha_associated(), Some(false));
    let frame = still.rgba_frame(0).unwrap();
    let expected = reference("alpha_triangles.npy");
    assert_eq!(expected.len(), 1024 * 1024 * 4 * 4);
    let (peak, rms) = errors(frame.data().iter().flatten().copied(), &expected);
    assert!(
        peak <= 0.001953125 && rms <= 0.001953125,
        "peak {peak}, RMS {rms}"
    );
    assert!(still.rgba_frame(1).is_err());

    let animation = JpegXlDecoder::new(&read("animation_spline.jxl")).unwrap();
    assert_eq!(animation.dimensions(), (320, 320));
    assert_eq!(animation.frame_count(), 60);
    assert_eq!(animation.alpha_associated(), None);
    assert_eq!(
        animation.animation(),
        Some(JpegXlAnimation {
            ticks_per_second_numerator: 100,
            ticks_per_second_denominator: 1,
            loop_count: 0,
        })
    );
    assert_eq!(animation.duration_ticks(60), None);
    let bytes = reference("animation_spline.npy");
    assert_eq!(bytes.len(), 60 * 320 * 320 * 3 * 4);
    let check_frame = |i: usize, frame: dicos::img::Image<[f32; 4]>| {
        let stride = 320 * 320 * 3 * 4;
        let expected = &bytes[i * stride..(i + 1) * stride];
        assert_eq!((frame.width(), frame.height()), (320, 320));
        assert!(frame.data().iter().all(|p| p[3] == 1.));
        let (peak, rms) = errors(
            frame.data().iter().flat_map(|p| p[..3].iter().copied()),
            expected,
        );
        assert!(
            peak <= 0.004 && rms <= 0.0001,
            "frame {i}, peak {peak}, RMS {rms}"
        );
    };
    for i in 0..60 {
        assert_eq!(animation.duration_ticks(i), Some(2));
        check_frame(i, animation.rgba_frame(i).unwrap());
    }

    #[cfg(feature = "jpeg-xl-reference")]
    {
        let source = read("animation_spline.jxl");
        let mut index = dicos::JpegXlFrameIndex::new(&source).unwrap();
        assert_eq!(index.len(), 60);
        assert_eq!(index.dimensions(), (320, 320));
        // A stride coprime to 60 visits every frame, repeatedly seeking backward.
        for step in 0..60 {
            let i = (59 + 23 * step) % 60;
            assert_eq!(index.duration_ticks(i), Some(2));
            check_frame(i, index.rgba_frame(i).unwrap());
        }
    }
}

#[test]
#[ignore = "requires public pydicom color palettes"]
fn public_color_palettes() {
    // pydicom 3.0.1 apply_color_lut over all 256 indices, hashed as LE RGB words.
    let indices = dicos::GrayImage::from_data(256, 1, (0..256).collect()).unwrap();
    for (name, hash) in [
        ("fall", 0x2ade_788c_5bf1_a125),
        ("spring", 0xb87f_b626_96b9_0d25),
        ("summer", 0x8247_505e_fb0f_257c),
        ("winter", 0xb01a_3a6c_57aa_61e5),
        ("hotiron", 0xdbfa_0531_2bfe_9d43),
        ("hotmetalblue", 0x5267_dd9d_83ed_cac7),
        ("pet", 0xa5bc_f4c1_29d9_c61e),
        ("pet20step", 0x754f_35ad_05db_25d5),
    ] {
        let palette = fixture(&format!("{name}.dcm")).palette().unwrap();
        assert_eq!(pixel_hash(&palette.entries), hash, "{name}");
        let mut ds = Dataset::new();
        ds.set_segmented_palette_frames(
            std::slice::from_ref(&indices),
            8,
            &palette,
            dicos::transfer::JPEG_LS_LOSSLESS,
        )
        .unwrap();
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let decoded = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(rgb_hash(&decoded.rgb_frame(0).unwrap()), hash, "{name}");
    }
}

#[test]
#[ignore = "requires libjpeg-turbo and image-rs JPEG fixtures"]
fn public_progressive_and_arithmetic_jpeg() {
    use dicos::transfer::{JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION};
    // FNV-1a over RGB words from libjpeg-turbo 3.2.1 djpeg -dct int.
    for (name, uid, w, h, hash) in [
        (
            "testimgari.jpg",
            JPEG_EXTENDED_ARITHMETIC,
            227,
            149,
            0x8706_3cf6_37c4_36f0,
        ),
        (
            "jpg-progressive.jpg",
            JPEG_FULL_PROGRESSION,
            32,
            32,
            0x66c8_259b_4900_ac6a,
        ),
        (
            "progressive3.jpg",
            JPEG_FULL_PROGRESSION,
            650,
            470,
            0xf363_f02c_cbfa_791b,
        ),
    ] {
        let data = read(name);
        assert_eq!(
            dicos::codec_registry::sniff_codec(&data)
                .unwrap()
                .transfer_syntax_uid(),
            uid
        );
        let rgb = dicos::jpeg_extended::decode_rgb(&data, w, h).unwrap();
        assert_eq!(rgb_hash(&rgb), hash, "{name}");
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_hierarchical_dct_writers() {
    use dicos::transfer::*;
    for (file, bits) in [("vlut_04.dcm", 8), ("emri_small.dcm", 12)] {
        let ds = fixture(file);
        let images: Vec<_> = (0..ds.number_of_frames() as usize)
            .map(|i| ds.gray_frame(i).unwrap())
            .collect();
        let mut reference = None;
        for uid in [
            JPEG_EXTENDED_HIERARCHICAL,
            JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION_HIERARCHICAL,
            JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC,
            JPEG_FULL_PROGRESSION_HIERARCHICAL,
            JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
        ] {
            let mut out = Dataset::new();
            out.set_jpeg_dct_frames(&images, bits, 100, uid).unwrap();
            let mut bytes = Vec::new();
            dicos::write_fragmented(&mut bytes, &out, 1024).unwrap();
            let parsed = dicos::parse(bytes.as_slice()).unwrap();
            assert_eq!(parsed.number_of_frames(), ds.number_of_frames());
            let mut decoded = Vec::new();
            for (i, frame) in images.iter().enumerate() {
                let image = parsed.gray_frame(i).unwrap();
                let delta = frame
                    .data()
                    .iter()
                    .zip(image.data())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(delta <= 5, "{file} {uid} frame {i} delta {delta}");
                decoded.push(image);
            }
            // Different entropy and progression modes must preserve identical
            // quantized coefficients for the same quality setting.
            assert!(
                reference.get_or_insert_with(|| decoded.clone()) == &decoded,
                "{file} {uid}"
            );
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_supplemental_palette() {
    // Independent pydicom + struct reference. Below 1024 the rescale and
    // LINEAR window give clamp((stored - 1022) / 101). Otherwise index
    // the three OW tables directly, clamping at entry 99.
    let ds = fixture("eCT_Supplemental.dcm");
    let palette = ds.supplemental_palette().unwrap();
    assert_eq!((palette.first, palette.entries.len()), (1024, 100));
    for (frame, expected) in [0xe16f4ee093677e4d, 0xfbda6a4aa9391b65]
        .into_iter()
        .enumerate()
    {
        let choices = ds.voi_transforms(frame).unwrap();
        let rgb = ds.supplemental_rgb_frame(frame, Some(&choices[0])).unwrap();
        assert_eq!(rgb_hash(&rgb), expected, "frame {frame}");
    }
}

#[test]
#[ignore = "requires pydicom-data Siemens MR file"]
fn siemens_palette_icon() {
    let ds = fixture("MR-SIEMENS-DICOM-WithOverlays.dcm");
    let icon = ds.icon_image().unwrap().unwrap();
    let indices = icon.palette_indices(0).unwrap();
    assert_eq!((indices.width(), indices.height()), (64, 64));
    assert_eq!(
        indices.data().iter().copied().map(u32::from).sum::<u32>(),
        150265
    );
    let rgb = icon.rgb_frame(0).unwrap();
    assert!(rgb
        .data()
        .iter()
        .zip(indices.data())
        .all(|(p, &index)| *p == [index; 3]));
    let mut parent = Dataset::new();
    parent.set_icon_image(icon.clone()).unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &parent).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(
        parsed.icon_image().unwrap().unwrap().rgb_frame(0).unwrap(),
        rgb
    );
}

#[test]
#[ignore = "requires pydicom-data Siemens MR file"]
fn siemens_graphics_overlay() {
    let ds = fixture("MR-SIEMENS-DICOM-WithOverlays.dcm");
    assert_eq!(ds.overlay_groups().collect::<Vec<_>>(), [0x6000]);
    let plane = ds.overlay(0x6000).unwrap();
    assert_eq!(plane.kind, dicos::OverlayKind::Graphics);
    assert_eq!(plane.origin, [1, 1]);
    assert_eq!(plane.dimensions(), (484, 484));
    // FNV-1a of pydicom 2.4.4 overlay_array(0x6000).tobytes().
    let hash = plane
        .frame(0)
        .unwrap()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(hash, 0x93f6_dd1f_143f_e99a);
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert!(parsed
        .overlay(0x6000)
        .unwrap()
        .frame(0)
        .unwrap()
        .eq(plane.frame(0).unwrap()));
}

#[test]
#[ignore = "requires GDCMData overlay examples"]
fn legacy_vendor_overlays() {
    use dicos::{tag, transfer};
    let hash = |ds: &Dataset, group| {
        ds.overlay(group)
            .unwrap()
            .frame(0)
            .unwrap()
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            })
    };
    let data = read("SIEMENS_GBS_III-16-ACR_NEMA_1-ULis2Bytes.dcm");
    let ds = dicos::parse_dataset(data.as_slice(), transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
    assert_eq!(ds.get_string(tag::RECOGNITION_CODE), Some("ACR-NEMA 1.0"));
    let mut converted = ds.clone();
    // Independent NumPy extraction of bits 12..15 of the 256 x 256 image.
    for (g, expected) in [
        (0x6000, 0xf7003067e6d2d385),
        (0x6002, 0x28415861dc77609d),
        (0x6004, 0x35cc28935bf4cb3d),
        (0x6006, 0x086923a53d74147d),
    ] {
        assert_eq!(ds.overlay(g).unwrap().origin, [1, 1]);
        assert_eq!(hash(&ds, g), expected);
        converted.separate_overlay(g).unwrap();
    }
    assert_eq!(converted.pixel_data(), ds.pixel_data());
    let mut raw = vec![];
    dicos::write_dataset(&mut raw, &converted, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
    let parsed = dicos::parse_dataset(raw.as_slice(), transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
    assert_eq!(parsed.overlay_groups().count(), 4);
    for group in ds.overlay_groups() {
        assert_eq!(hash(&parsed, group), hash(&ds, group));
    }
    // pydicom 2.4.4 ignores the four trailing zero bytes.
    let ds = fixture("PHILIPS_Brilliance_ExtraBytesInOverlay.dcm");
    assert_eq!(hash(&ds, 0x6000), 0x1084f404f9b9dab0);
}

#[test]
#[ignore = "requires GDCMData vendor files"]
fn public_geiis_thumbnails() {
    use dicos::{Tag, Vr};
    // CT and Siemens match djpeg 3.2.1 exactly. MR uses the floating IDCT:
    // 15,698 samples matched djpeg and the other 686 differed by one.
    // Pin the recovered Rust output here (djpeg hash 0xffef_9288_db84_d9a2).
    for (name, expected) in [
        (
            "GE_CT_With_Private_compressed-icon.dcm",
            0xceb6_833f_c69d_a507u64,
        ),
        (
            "MR_GE_with_Private_Compressed_Icon_0009_1110.dcm",
            0xe569_52fc_c436_e02f,
        ),
        ("Bug_Siemens_PrivateIconNoItem.dcm", 0xb4d1_8299_7e30_8f9b),
    ] {
        let mut ds = fixture(name);
        let image = ds.gray_frame(0).unwrap();
        if name.starts_with("Bug") {
            assert_eq!(gray_hash(image.data()), 0xa850_a84c_6985_1784);
        }
        let thumb = ds.geiis_icon_frame().unwrap().unwrap();
        assert_eq!((thumb.width(), thumb.height()), (128, 128));
        assert_eq!(gray_hash(thumb.data()), expected, "{name}");
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let rewritten = dicos::parse(bytes.as_slice()).unwrap();
        assert!(rewritten.gray_frame(0).unwrap() == image);
        assert!(rewritten.geiis_icon_frame().unwrap().unwrap() == thumb);
        // Fill before SOI must not turn private OB into native image words.
        let mut padded = rewritten;
        let key = Tag::new(9, 0x1110);
        let dicos::Value::Sequence(items) = &mut padded.get_mut(key).unwrap().value else {
            panic!()
        };
        let dicos::Value::Bytes(jpeg) =
            &mut items[0].get_mut(dicos::tag::PIXEL_DATA).unwrap().value
        else {
            panic!()
        };
        jpeg.splice(..0, [255; 4]);
        let expected_bytes = jpeg.clone();
        bytes.clear();
        dicos::write(&mut bytes, &padded).unwrap();
        let padded = dicos::parse(bytes.as_slice()).unwrap();
        let item = &padded.get_sequence(key).unwrap()[0];
        assert!(
            item.get(dicos::tag::PIXEL_DATA).unwrap().value.as_bytes() == Some(&expected_bytes[..])
        );
        assert!(
            padded.geiis_icon_frame().unwrap().unwrap() == thumb,
            "{name}"
        );
        assert!(padded.gray_frame(0).unwrap() == image);
        ds.put_string(Tag::new(9, 0x11), Vr::LO, "OTHER");
        assert!(ds.geiis_icon_frame().unwrap().is_none());

        // Relocate both reservations independently, keeping the original
        // JPEG and leaving unrelated creators in the old slots.
        let mut sequence = ds.remove(Tag::new(9, 0x1110)).unwrap();
        let dicos::Value::Sequence(items) = &mut sequence.value else {
            panic!()
        };
        let item = &mut items[0];
        let marker = item.remove(Tag::new(0x7fd1, 0x1010)).unwrap();
        item.put_string(Tag::new(0x7fd1, 0x10), Vr::LO, "OTHER");
        item.put_string(Tag::new(0x7fd1, 0xfd), Vr::LO, "GEIIS");
        let key = item
            .put_private(0x7fd1, "GEIIS", 0x10, marker.vr, marker.value)
            .unwrap();
        assert_eq!(key, Tag::new(0x7fd1, 0xfd10));
        ds.put_string(Tag::new(9, 0xfe), Vr::LO, "GEIIS");
        ds.put_private(9, "GEIIS", 0x10, sequence.vr, sequence.value)
            .unwrap();
        bytes.clear();
        dicos::write(&mut bytes, &ds).unwrap();
        let moved = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(moved.geiis_icon_frame().unwrap().unwrap(), thumb, "{name}");
    }
}

#[test]
#[ignore = "requires pydicom-data CT and parametric maps"]
fn public_real_world_values() {
    for name in [
        "parametric_map_float.dcm",
        "parametric_map_double_float.dcm",
    ] {
        let ds = fixture(name);
        let maps = ds.real_world_mappings(0).unwrap();
        assert_eq!(maps.len(), 1);
        assert_eq!(maps[0].explanation, "feature_001");
        assert_eq!(maps[0].units.value, dicos::CodeValue::Short("1"));
        let image = ds.real_world_frame(0, 0).unwrap();
        let expected: Vec<_> = if ds.bits_allocated() == Some(32) {
            ds.float_frame(0)
                .unwrap()
                .iter()
                .copied()
                .map(f64::from)
                .collect()
        } else {
            ds.double_float_frame(0).unwrap().to_vec()
        };
        for (&actual, stored) in image.data().iter().zip(expected) {
            if (0.0..=1.0).contains(&stored) {
                assert_eq!(actual, stored);
            } else {
                assert!(actual.is_nan());
            }
        }
    }
    let ds = fixture("eCT_Supplemental.dcm");
    // Independent sums of the little-endian source words minus 1024 per pixel.
    for (frame, expected) in [-167609453., -170012051.].into_iter().enumerate() {
        let maps = ds.real_world_mappings(frame).unwrap();
        assert_eq!(maps[0].label, "RCBF");
        assert_eq!(maps[0].units.value, dicos::CodeValue::Short("ml/100ml/s"));
        assert_eq!(
            ds.real_world_frame(frame, 0)
                .unwrap()
                .data()
                .iter()
                .sum::<f64>(),
            expected
        );
    }
}

#[test]
#[ignore = "requires pydicom and pydicom-data"]
fn public_signed_pixel_padding() {
    for name in ["CT_small.dcm", "693_J2KI.dcm"] {
        let ds = fixture(name);
        assert_eq!(
            ds.pixel_padding().unwrap(),
            Some(dicos::PixelPadding::Integer {
                value: -2000,
                limit: None
            }),
            "{name}"
        );
    }
}

#[test]
#[ignore = "requires GDCMData test files"]
fn projection_spacing_matches_independent_pydicom_readings() {
    for (name, mm) in [
        ("FUJI-ffff-MONO1-J2K.dcm", 0.15),
        ("KODAK_CompressedIcon.dcm", 0.168),
    ] {
        let ds = fixture(name);
        let spacing = ds.pixel_spacing().unwrap();
        assert_eq!(spacing.pixel, Some([mm; 2]));
        assert_eq!(spacing.imager, Some([mm; 2]));
        assert_eq!(spacing.nominal_scanned, None);
    }
    let ds = fixture("HardcopyColor_YBR_RCT_J2K_PC1.dcm");
    let spacing = ds.pixel_spacing().unwrap();
    assert_eq!(spacing.pixel, None);
    assert_eq!(spacing.imager, Some([0.3527778; 2]));
    assert_eq!(spacing.nominal_scanned, spacing.imager);
}

#[test]
#[ignore = "requires GDCMData and pydicom test files"]
fn aspect_ratio_survives_rle_and_part10_rewrite() {
    for (name, pair) in [
        ("DCMTK_JPEGExt_12Bits.dcm", [5, 2]),
        ("color-px.dcm", [4, 3]),
        ("color-pl.dcm", [4, 3]),
    ] {
        let mut ds = fixture(name);
        assert_eq!(ds.pixel_aspect_ratio().unwrap(), Some(pair));
        if !ds.is_encapsulated() {
            ds.compress_rle().unwrap();
        }
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(&bytes[..]).unwrap();
        assert_eq!(parsed.pixel_aspect_ratio().unwrap(), Some(pair));
    }
}

#[test]
#[ignore = "requires pydicom and GDCMData test files"]
fn public_acquisition_time_offsets_and_precision() {
    for (name, suffix, effective, fraction) in [
        ("HardcopyColor_YBR_RCT_J2K_PC1.dcm", None, Some(-300), None),
        (
            "JPEGDefinedLengthSequenceOfFragments.dcm",
            Some(480),
            Some(480),
            None,
        ),
        ("emri_small_jpeg_ls_lossless.dcm", None, None, Some("06")),
        ("OBXXXX1A_rle.dcm", None, None, Some("350000")),
    ] {
        let ds = fixture(name);
        let time = ds
            .date_time(dicos::tag::ACQUISITION_DATE_TIME)
            .unwrap()
            .unwrap();
        assert_eq!(time.offset_minutes, suffix, "{name}");
        assert_eq!(
            time.effective_offset_minutes(&ds).unwrap(),
            effective,
            "{name}"
        );
        assert_eq!(time.fraction, fraction, "{name}");
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.date_time(dicos::tag::ACQUISITION_DATE_TIME).unwrap(),
            Some(time)
        );
        assert_eq!(
            parsed.timezone_offset_minutes().unwrap(),
            ds.timezone_offset_minutes().unwrap()
        );
    }
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES"]
fn extracted_indices_match_native_mr_frames() {
    let native = fixture("emri_small.dcm");
    for variant in ["big_endian", "RLE", "jpeg_2k_lossless", "jpeg_ls_lossless"] {
        let mut source = fixture(&format!("emri_small_{variant}.dcm"));
        // The public frames are unmodified. Add synthetic pointers in memory.
        source.set_representative_frame_index(Some(5)).unwrap();
        let marked = dicos::FrameOfInterest {
            index: 9,
            description: Some("last"),
            kind: None,
        };
        source
            .set_frames_of_interest(&[
                marked,
                dicos::FrameOfInterest {
                    index: 2,
                    description: None,
                    kind: Some("TRIGGER"),
                },
                dicos::FrameOfInterest {
                    index: 9,
                    description: None,
                    kind: Some("RWAVE"),
                },
            ])
            .unwrap();
        let derived = source
            .extract_frames(
                dicos::FrameSelection::Calculated(&[[2, u32::MAX, 4]]),
                "2.25.1",
                "Test",
            )
            .unwrap();
        let mut bytes = Vec::new();
        assert_eq!(
            derived.transfer_syntax().uid(),
            source.transfer_syntax().uid()
        );
        dicos::write(&mut bytes, &derived).unwrap();
        let derived = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(derived.representative_frame_index().unwrap(), Some(1));
        assert_eq!(
            derived.frames_of_interest().unwrap().collect::<Vec<_>>(),
            [
                dicos::FrameOfInterest { index: 2, ..marked },
                dicos::FrameOfInterest {
                    index: 2,
                    description: None,
                    kind: Some("RWAVE")
                },
            ]
        );
        assert_eq!(derived.number_of_frames(), 3);
        let expected = if variant == "big_endian" {
            dicos::transfer::EXPLICIT_VR_LITTLE_ENDIAN
        } else {
            source.get_string(dicos::tag::TRANSFER_SYNTAX_UID).unwrap()
        };
        assert_eq!(derived.transfer_syntax().uid(), expected);
        let extraction = derived.frame_extractions().unwrap()[0];
        let indices = extraction
            .source_indices(&source)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(indices, [1, 5, 9]);
        for (new, i) in indices.into_iter().enumerate() {
            if source.is_encapsulated() {
                assert_eq!(
                    derived.get(dicos::tag::PIXEL_DATA).unwrap().vr,
                    dicos::Vr::OB
                );
                assert!(
                    derived.pixel_data().unwrap().encapsulated_frame(new)
                        == source.pixel_data().unwrap().encapsulated_frame(i)
                );
            }
            assert!(
                derived.gray_frame(new).unwrap() == native.gray_frame(i).unwrap(),
                "{variant} frame {i}"
            );
        }
    }
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES"]
fn public_implicit_registry_metadata() {
    use dicos::{Tag, Vr};
    let plan = fixture("rtplan.dcm");
    let beam = &plan.get_sequence(Tag::new(0x300a, 0xb0)).unwrap()[0];
    assert_eq!(beam.get_string(Tag::new(0x300a, 0xc0)), Some("1"));
    let points = beam.get_sequence(Tag::new(0x300a, 0x111)).unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0].get_string(Tag::new(0x300a, 0x11e)), Some("0.0"));
    let dose = fixture("rtdose.dcm");
    assert_eq!(dose.get_string(Tag::new(0x3004, 2)), Some("RELATIVE"));
    assert_eq!(dose.get_string(Tag::new(0x3004, 14)), Some("1.0000000e-6"));
    let ecg = fixture("waveform_ecg.dcm");
    let mut bytes = Vec::new();
    dicos::write_implicit_vr(&mut bytes, &ecg).unwrap();
    let decoded = dicos::parse(bytes.as_slice()).unwrap();
    let waveforms = Tag::new(0x5400, 0x0100);
    let items = decoded.get_sequence(waveforms).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].get_u16(Tag::new(0x003a, 5)), Some(12));
    let data = Tag::new(0x5400, 0x1010);
    assert_eq!(items[0].get(data).unwrap().vr, Vr::OW);
    assert!(items[0].get(data) == ecg.get_sequence(waveforms).unwrap()[0].get(data));
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES"]
fn extracted_dose_grid_preserves_patient_positions_and_pixels() {
    use dicos::{tag, FrameSelection::Simple, GeometrySpace::Patient};
    let reference = fixture("rtdose.dcm");
    for name in ["rtdose.dcm", "rtdose_expb.dcm", "rtdose_rle.dcm"] {
        let mut source = fixture(name);
        // This legacy fixture reverses the two OW words in every sample.
        // See public_big_endian_dose_word_order.
        if name == "rtdose_expb.dcm" {
            source.swap_32bit_pixel_words().unwrap();
        }
        for frames in [&[3, 6, 15][..], &[8]] {
            let derived = source
                .extract_frames(Simple(frames), "2.25.987", "Example")
                .unwrap();
            let mut bytes = Vec::new();
            dicos::write(&mut bytes, &derived).unwrap();
            let parsed = dicos::parse(bytes.as_slice()).unwrap();
            if frames.len() == 1 {
                assert!(!parsed.contains(tag::FRAME_INCREMENT_POINTER));
                assert!(!parsed.contains(tag::GRID_FRAME_OFFSET_VECTOR));
            } else {
                assert_eq!(
                    parsed.get_strs(tag::GRID_FRAME_OFFSET_VECTOR).unwrap(),
                    ["0", "15", "60"]
                );
            }
            for (index, &number) in frames.iter().enumerate() {
                let original = number as usize - 1;
                let position = parsed
                    .frame_geometry(index, Patient)
                    .unwrap()
                    .unwrap()
                    .position;
                assert_eq!(&position[..2], &[189.43125, 199.43125]);
                assert!((position[2] - (-761.87 + original as f64 * 5.)).abs() < 1e-9);
                assert_eq!(
                    parsed.gray32_frame(index).unwrap(),
                    reference.gray32_frame(original).unwrap()
                );
            }
        }
    }
}

#[test]
#[ignore = "requires OpenJPEG file9.jp2"]
fn public_palette_exact_reduction() {
    use dicos::{tag, transfer, Element, Value, Vr};
    // Move the original codestream and palette from JP2 into DICOM.
    let file = read("file9.jp2");
    let start = file.windows(4).position(|w| w == b"jp2c").unwrap();
    let length = u32::from_be_bytes(file[start - 4..start].try_into().unwrap()) as usize;
    let stream = file[start + 4..start - 4 + length].to_vec();
    let mut ds = encapsulated_dataset(
        stream,
        transfer::JPEG_2000_LOSSLESS,
        768,
        512,
        "MONOCHROME2",
    );
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "PALETTE COLOR");
    let table = file.windows(4).position(|w| w == b"pclr").unwrap() + 4;
    assert_eq!(&file[table..table + 6], &[1, 0, 3, 7, 7, 7]);
    let entries = &file[table + 6..table + 6 + 768];
    for (c, (descriptor, data)) in [
        (
            tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR,
            tag::RED_PALETTE_COLOR_LUT_DATA,
        ),
        (
            tag::GREEN_PALETTE_COLOR_LUT_DESCRIPTOR,
            tag::GREEN_PALETTE_COLOR_LUT_DATA,
        ),
        (
            tag::BLUE_PALETTE_COLOR_LUT_DESCRIPTOR,
            tag::BLUE_PALETTE_COLOR_LUT_DATA,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        ds.insert(Element::new(
            descriptor,
            Vr::US,
            Value::U16s(vec![256, 0, 8]),
        ));
        ds.insert(Element::new(
            data,
            Vr::OW,
            Value::Bytes(entries.chunks_exact(3).map(|v| v[c]).collect()),
        ));
    }
    let mut bytes = Vec::new();
    dicos::write_fragmented(&mut bytes, &ds, 4096).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    // OpenJPEG 2.5.4 full-resolution PPM, sampling every 2^r pixels on each axis.
    for (r, hash) in [
        0x121a62f7be14aee8,
        0xf123efcaf34f79a3,
        0x1435ec962d906bf0,
        0x5f7a1a4cb312b690,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            rgb_hash(&parsed.rgb_frame_reduced(0, r as u8).unwrap()),
            hash
        );
    }
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES"]
fn public_standard_attributes_separate_recovery_from_validation() {
    use dicos::{tag, DicosError};
    for name in [
        "CT_small.dcm",
        "MR_small_bigendian.dcm",
        "MR_small_RLE.dcm",
        "emri_small_jpeg_2k_lossless.dcm",
        "emri_small_jpeg_ls_lossless.dcm",
        "rtplan.dcm",
        "waveform_ecg.dcm",
        "reportsi_with_empty_number_tags.dcm",
    ] {
        let (ds, _) = parse_with_warnings(read(name).as_slice()).unwrap();
        ds.validate_standard_attributes()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // The dose grids are readable but their nested reference contains a
    // multi-digit UID component beginning with zero.
    for name in ["rtdose.dcm", "rtdose_expb.dcm", "rtdose_rle.dcm"] {
        let ds = fixture(name);
        let DicosError::InvalidValue {
            group,
            element,
            reason,
        } = ds.validate_standard_attributes().unwrap_err()
        else {
            panic!("expected a nested reference error for {name}");
        };
        assert_eq!(
            dicos::Tag::new(group, element),
            tag::REFERENCED_SOP_INSTANCE_UID
        );
        assert!(reason.contains("(300C,0002)[0]/ReferencedSOPInstanceUID"));
        assert!(ds.gray32_frame(0).is_ok());
    }
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES"]
fn public_signed_mr_words_across_transfer_syntaxes() {
    use dicos::{tag, DicosStorage, Value, Vr};
    for name in [
        "MR_small.dcm",
        "MR_small_implicit.dcm",
        "MR_small_bigendian.dcm",
        "MR_small_RLE.dcm",
        "MR_small_jp2klossless.dcm",
        "MR_small_jpeg_ls_lossless.dcm",
    ] {
        let source = fixture(name);
        // Copy the public fields into a synthetic checked file. Even the
        // nonnegative endpoints use SS for this signed image.
        let mut ds = Dataset::new();
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.insert(source.get(tag::PIXEL_REPRESENTATION).unwrap().clone());
        for (key, n) in [
            (tag::SMALLEST_IMAGE_PIXEL_VALUE, 0),
            (tag::LARGEST_IMAGE_PIXEL_VALUE, 4000),
        ] {
            let elem = source.get(key).unwrap();
            assert_eq!(elem.vr, Vr::SS, "{name}");
            assert_eq!(elem.value, Value::I16(n), "{name}");
            ds.insert(elem.clone());
        }
        ds.validate_dicos_file().unwrap();
        ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);
        assert!(ds.validate_dicos_file().is_err());
    }
}

#[test]
#[ignore = "requires pydicom and GDCMData test files"]
fn public_content_dates_and_times() {
    use dicos::{tag, DicomDate, DicomTime};
    for (name, date, time) in [
        ("HardcopyColor_YBR_RCT_J2K_PC1.dcm", "20151213", "113123"),
        (
            "JPEGDefinedLengthSequenceOfFragments.dcm",
            "20100525",
            "091611.070000",
        ),
        ("emri_small_jpeg_ls_lossless.dcm", "20000101", "120000"),
        ("OBXXXX1A_rle.dcm", "20110525", "145628.350000"),
    ] {
        let source = fixture(name);
        let d = source.date(tag::CONTENT_DATE).unwrap().unwrap();
        let t = source.time(tag::CONTENT_TIME).unwrap().unwrap();
        assert_eq!(Some(d), DicomDate::parse(date), "{name}");
        assert_eq!(Some(t), DicomTime::parse(time), "{name}");
        let mut copy = source.clone();
        copy.set_date(tag::CONTENT_DATE, d).unwrap();
        copy.set_time(tag::CONTENT_TIME, t).unwrap();
        let mut bytes = vec![];
        dicos::write(&mut bytes, &copy).unwrap();
        let parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.get_string(tag::CONTENT_DATE), Some(date), "{name}");
        assert_eq!(parsed.get_string(tag::CONTENT_TIME), Some(time), "{name}");
    }
}

#[test]
#[ignore = "requires GDCMData test files"]
fn public_siemens_calibration_history() {
    use dicos::{DicomDate, DicomTime, EquipmentCalibration};
    let mut ds = fixture("Bug_Siemens_PrivateIconNoItem.dcm");
    let expected = [EquipmentCalibration {
        date: DicomDate::parse("20081225"),
        time: DicomTime::parse("190252.000000"),
    }];
    assert_eq!(ds.calibrations().unwrap(), expected);
    ds.set_calibrations(&expected).unwrap();
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.calibrations().unwrap(), expected);
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_checked_jpeg_headers() {
    use dicos::{tag, transfer, Element, PixelData, Value, Vr};
    for (name, uid, precision) in [
        ("JPGExtended.dcm", transfer::JPEG_EXTENDED, 12),
        ("JPEG-lossy.dcm", transfer::JPEG_EXTENDED, 12),
        (
            "JPGLosslessP14SV1_1s_1f_8b.dcm",
            transfer::JPEG_LOSSLESS_FIRST_ORDER,
            8,
        ),
        ("SC_rgb_dcmtk_+eb+cy+s2.dcm", transfer::JPEG_BASELINE, 8),
    ] {
        let source = fixture(name);
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        let color = uid == transfer::JPEG_BASELINE;
        ds.put_string(
            tag::PHOTOMETRIC_INTERPRETATION,
            Vr::CS,
            if color { "YBR_FULL_422" } else { "MONOCHROME2" },
        );
        if color {
            ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
        }
        for (key, n) in [
            (tag::ROWS, source.rows().unwrap()),
            (tag::COLUMNS, source.columns().unwrap()),
            (tag::SAMPLES_PER_PIXEL, if color { 3 } else { 1 }),
            (tag::BITS_ALLOCATED, if precision > 8 { 16 } else { 8 }),
            (tag::BITS_STORED, precision),
            (tag::HIGH_BIT, precision - 1),
            (tag::PIXEL_REPRESENTATION, 0),
        ] {
            ds.put_u16(key, Vr::US, n);
        }
        let frame = source
            .pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap()
            .to_vec();
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![frame], vec![])),
        ));
        let mut out = vec![];
        if name == "JPEG-lossy.dcm" {
            assert!(dicos::write_dicos(&mut out, &ds).is_err());
            assert!(out.is_empty());
        } else {
            dicos::write_dicos(&mut out, &ds).unwrap_or_else(|e| panic!("{name}: {e}"));
            let parsed = dicos::parse_dicos(out.as_slice()).unwrap();
            if color {
                assert_eq!(parsed.rgb_frame(0).unwrap(), source.rgb_frame(0).unwrap());
            } else {
                assert_eq!(parsed.gray_frame(0).unwrap(), source.gray_frame(0).unwrap());
            }
        }
    }
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_philips_equipment_history() {
    use dicos::{tag, CodeValue, DicosStorage, FrameSelection, GrayImage};
    let source = fixture("PHILIPS_Brilliance_ExtraBytesInOverlay.dcm");
    let history = source.contributing_equipment().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].get_string(tag::MANUFACTURER), Some("PHILIPS"));
    let purpose = history[0]
        .get_sequence(tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE)
        .unwrap()[0]
        .coded_entry()
        .unwrap();
    assert_eq!(purpose.value, CodeValue::Short("109102"));
    assert_eq!(purpose.scheme, Some("DCM"));

    // Reuse only the equipment entry in a synthetic multi-frame instance.
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.11", "2.25.12")
        .unwrap();
    ds.put_string(tag::STUDY_INSTANCE_UID, dicos::Vr::UI, "2.25.13");
    ds.put_string(tag::SERIES_INSTANCE_UID, dicos::Vr::UI, "2.25.14");
    ds.set_gray_frames(
        &[GrayImage::new(2, 1, 0), GrayImage::new(2, 1, 1)],
        8,
        dicos::transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.put_sequence(tag::CONTRIBUTING_EQUIPMENT_SEQUENCE, history.to_vec());
    let derived = ds
        .extract_frames(FrameSelection::Simple(&[1]), "2.25.15", "Extractor")
        .unwrap();
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &derived).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    let result = parsed.contributing_equipment().unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0], history[0]);
    assert_eq!(result[1].get_string(tag::MANUFACTURER), Some("Extractor"));
}

#[test]
#[ignore = "requires pydicom and GDCMData files"]
fn public_lossy_compression_history() {
    use dicos::LossyCompressionStep;
    for (name, method, ratio) in [
        ("JPGExtended.dcm", None, Some(76.)),
        ("D_CLUNIE_CT1_JLSN.dcm", None, Some(6.)),
        ("US1_J2KI.dcm", None, Some(16.)),
        ("US1_UNCI.dcm", Some("ISO_15444_1"), Some(16.)),
        ("SC_rgb_jpeg_app14_dcmd.dcm", Some("ISO_10918_1"), None),
        (
            "SC_rgb_small_odd_jpeg.dcm",
            Some("ISO_10918_1"),
            Some(0.084906),
        ),
    ] {
        let ds = fixture(name);
        assert_eq!(ds.has_lossy_compression().unwrap(), Some(true), "{name}");
        assert_eq!(
            ds.lossy_compression_steps().unwrap(),
            [LossyCompressionStep { method, ratio }],
            "{name}"
        );
    }
    let ds = fixture("liver_1frame.dcm");
    assert_eq!(ds.has_lossy_compression().unwrap(), Some(false));
    assert!(ds.lossy_compression_steps().unwrap().is_empty());
}

#[test]
#[ignore = "requires pydicom test files"]
fn public_source_image_references() {
    use dicos::{tag, CodeValue};
    for (jpeg, original) in [
        ("SC_rgb_dcmtk_+eb+cy+s2.dcm", "SC_rgb.dcm"),
        ("SC_rgb_small_odd_jpeg.dcm", "SC_rgb_small_odd.dcm"),
    ] {
        let ds = fixture(jpeg);
        let sources = ds.source_image_references().unwrap();
        assert_eq!(sources.len(), 1);
        sources[0].validate_target(&fixture(original)).unwrap();
        let derivation = ds.get_sequence(tag::DERIVATION_CODE_SEQUENCE).unwrap()[0]
            .coded_entry()
            .unwrap();
        assert_eq!(derivation.value, CodeValue::Short("113040"));
        let source = &ds.get_sequence(tag::SOURCE_IMAGE_SEQUENCE).unwrap()[0];
        let purpose = source
            .get_sequence(tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE)
            .unwrap()[0]
            .coded_entry()
            .unwrap();
        assert_eq!(purpose.value, CodeValue::Short("121320"));
    }
    // This public file uses (0008,0016/0018) inside the source item.
    let malformed = fixture("SC_rgb_small_odd.dcm");
    assert!(malformed.source_image_references().is_err());
}

#[test]
#[ignore = "requires Pillow JPEG ICC fixtures"]
fn public_jpeg_icc_segments() {
    use dicos::{tag, transfer, Element, PixelData, Value, Vr};
    let frame = |name, uid: &str| {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![read(name)], vec![])),
        ));
        ds
    };
    let ds = frame("icc_profile_big.jpg", transfer::JPEG_FULL_PROGRESSION);
    let profile = ds.jpeg_icc_profile(0).unwrap().unwrap();
    let bytes = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    assert_eq!(
        dicos::jpeg_markers::read_icc_profile(bytes)
            .unwrap()
            .unwrap(),
        profile
    );
    assert_eq!(profile.len(), 399788);
    assert_eq!(&profile[36..40], b"acsp");
    let hash = profile.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &v| {
        (h ^ u64::from(v)).wrapping_mul(0x0100_0000_01b3)
    });
    assert_eq!(hash, 0x4420914dbcbc43fd);
    // Two APP2 markers both claim to be the sole segment.
    let duplicate = frame("icc-after-SOF.jpg", transfer::JPEG_BASELINE);
    assert!(duplicate.jpeg_icc_profile(0).is_err());
}

#[cfg(feature = "rle")]
#[test]
#[ignore = "requires pydicom test files"]
fn public_rgb32_rle_frames() {
    let wide = fixture("SC_rgb_rle_32bit_2frame.dcm");
    let reference = fixture("SC_rgb_rle_2frame.dcm");
    for i in 0..2 {
        let rgb = wide.rgb32_frame(i).unwrap();
        let expected = reference.rgb_frame(i).unwrap();
        assert_eq!(rgb.data().len(), 10000);
        assert_eq!(expected.data().len(), rgb.data().len());
        for (pixel, original) in rgb.data().iter().zip(expected.data()) {
            assert_eq!(*pixel, original.map(|v| u32::from(v) * 0x01010101));
        }
    }
}
