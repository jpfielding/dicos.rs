//! ISO/IEC 15444-4 Annex H fixtures have no composition instructions.
//! Compare the independent renderer's implicit stack against an explicit
//! single-frame composition of the original codestreams, in layer order.
use jpeg2000_decoder::render_jpx_composition;
use jpeg2k::{encode_jpx, JpxFile, JpxLayer};
use std::{env, fs, path::PathBuf};

fn fixture(path: &str) -> Vec<u8> {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").expect("ISO files directory"));
    fs::read(root.join(path)).unwrap()
}

// 0.3.2 treats signed binary16 storage as signed integer color and adds
// 32768. Undo that bias and interpret the words independently of jpeg2k.
// This checks the samples, not the external renderer's pxfm support.
fn binary16(sample: u16) -> f32 {
    let word = sample ^ 0x8000;
    let exponent = (word >> 10) & 31;
    let fraction = f32::from(word & 1023);
    assert_ne!(exponent, 31, "nonfinite value in ISO float image");
    let magnitude = if exponent == 0 {
        fraction * 2f32.powi(-24)
    } else {
        (1024. + fraction) * 2f32.powi(i32::from(exponent) - 25)
    };
    if word >= 32768 {
        -magnitude
    } else {
        magnitude
    }
}

fn compare(name: &str, max_rmse: f64) {
    let bytes = fixture(&format!("testfiles_jpx/{name}.jpx"));
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.presentation_count(), 0);
    assert_eq!(file.layer_count(), if name == "float" { 1 } else { 2 });
    let streams: Vec<_> = (0..file.layer_count())
        .map(|i| file.codestream(i, bytes.len()).unwrap())
        .collect();
    let mut layers: Vec<_> = streams.iter().map(|s| JpxLayer::new(s)).collect();
    layers[0].floating_point = name == "float";
    let (w, h) = file.layer_dimensions(0, bytes.len()).unwrap();
    let mut explicit = vec![];
    encode_jpx(&layers, w, h, None, &mut explicit).unwrap();
    let ours = JpxFile::parse(&explicit).unwrap();
    let mut frames = ours
        .animation_f32(explicit.len(), layers.len(), Default::default())
        .unwrap()
        .unwrap();
    let frame = frames.next().unwrap().unwrap();
    assert!(frames.next().is_none());
    assert_eq!(frame.pixels.len(), (w * h) as usize);

    // The independent reader rejects the original reboxing cgrp/cref.
    // Render our contiguous rewrite directly with its explicit composition.
    let input = if name == "reboxing" {
        &explicit
    } else {
        &bytes
    };
    let expected = render_jpx_composition(input, &Default::default()).unwrap();
    assert_eq!(
        (expected.width(), expected.height(), expected.precision()),
        (w, h, 16)
    );
    assert_eq!(expected.channels().len(), 4);

    // Cross-check the visible ISO reference pixels too. H.2 includes
    // only the background TIFF for reboxing, excluding its gray overlay.
    let tiff = fixture(match name {
        "multi_img" => "reference_jpx/multi_img-1.tif",
        "reboxing" => "reference_jpx/reboxing.tif",
        _ => "reference_jpx/float.tif",
    });
    let mut squared = 0.;
    for (i, pixel) in frame.pixels.iter().enumerate() {
        assert_eq!(pixel[3], 1.);
        assert_eq!(expected.channels()[3].samples()[i], u16::MAX);
        for (c, &v) in pixel[..3].iter().enumerate() {
            let sample = expected.channels()[c].samples()[i];
            let diff = if name == "float" {
                let pos = 158 + 4 * (3 * i + c);
                let iso = f32::from_le_bytes(tiff[pos..pos + 4].try_into().unwrap());
                assert!((v - iso).abs() < 0.005);
                let diff = (v - binary16(sample)).abs();
                assert!(
                    diff < 0.009 * v.abs().max(2f32.powi(-14)),
                    "{i}/{c}: {diff}"
                );
                diff
            } else {
                let iso = if name == "multi_img" {
                    Some(tiff[8 + 4 * i + c])
                } else if i % 480 >= 240 || i / 480 >= 135 {
                    Some(tiff[158 + 3 * i + c])
                } else {
                    None
                };
                if let Some(value) = iso {
                    assert!((v * 255. - f32::from(value)).abs() <= 1.001);
                }
                let diff = (v - f32::from(sample) / 65535.).abs();
                let limit = if name == "multi_img" { 1.001 } else { 5.001 };
                assert!(diff * 255. <= limit, "{i}/{c}: {diff}");
                diff
            };
            squared += f64::from(diff).powi(2);
        }
    }
    let rmse = (squared / f64::from(w * h * 3)).sqrt();
    assert!(rmse < max_rmse, "{name}: {rmse}");
}

// Empirical regression limits for these irreversible streams.
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn multi_img_composition() {
    compare("multi_img", 0.0006);
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn reboxing_composition_after_resolving_fragments() {
    compare("reboxing", 0.0025);
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn float_composition_from_binary16_words() {
    compare("float", 0.005);
}
