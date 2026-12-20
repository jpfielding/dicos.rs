//! ISO JP2 rendered RGB comparisons with the independent reference TIFFs.
use std::{env, fs, io::BufReader, path::PathBuf};

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_jp2_rgb() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    for id in 1..=9 {
        let reference = fs::File::open(root.join(format!("reference_jp2/jp2_{id}.tif"))).unwrap();
        let mut decoder = tiff::decoder::Decoder::new(BufReader::new(reference)).unwrap();
        let (w, h) = decoder.dimensions().unwrap();
        assert_eq!(decoder.colortype().unwrap(), tiff::ColorType::RGB(8));
        let tiff::decoder::DecodingResult::U8(rgb) = decoder.read_image().unwrap() else {
            panic!("expected 8-bit RGB")
        };
        let input = fs::read(root.join(format!("testfiles_jp2/file{id}.jp2"))).unwrap();
        let pixels = jpeg2k::decode_rgb(&input, w, h, Default::default()).unwrap();
        assert_eq!(3 * pixels.len(), rgb.len());
        // Files 6 and 7 retain 12 and 16 bits in the decoder respectively.
        let shift = match id {
            6 => 4,
            7 => 8,
            _ => 0,
        };
        // Empirical rounding limits for YCC and ICC conversion.
        let (peak_limit, mse_limit) = match id {
            2 | 3 => (1, 0.46),
            5 => (1, 0.16),
            7 => (1, 0.18),
            8 => (1, 0.22),
            _ => (0, 0.0),
        };
        let mut sum = 0u64;
        for (&actual, &expected) in pixels.iter().flatten().zip(&rgb) {
            let diff = (actual >> shift).abs_diff(expected.into());
            assert!(diff <= peak_limit, "file{id}: error {diff}");
            sum += u64::from(diff).pow(2);
        }
        let mse = sum as f64 / rgb.len() as f64;
        assert!(mse <= mse_limit, "file{id}: MSE {mse}");
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_jp2_metadata() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let descriptions = root.join("descriptions_jp2");
    for id in 1..=9 {
        let input = fs::read(root.join(format!("testfiles_jp2/file{id}.jp2"))).unwrap();
        let expected = matches!(id, 5 | 7 | 8)
            .then(|| fs::read(descriptions.join(format!("file{id}.pf"))).unwrap());
        assert!(
            jpeg2k::jp2_icc_profile(&input).unwrap() == expected.as_deref(),
            "file{id} ICC"
        );
        let mut metadata = Vec::new();
        jpeg2k::visit_jp2_metadata(&input, |item| metadata.push(item)).unwrap();
        assert_eq!(metadata.len(), if matches!(id, 1 | 8) { 2 } else { 0 });
        for (index, item) in metadata.iter().enumerate() {
            let xml =
                fs::read(descriptions.join(format!("file{id}-xml{}.xml", index + 1))).unwrap();
            assert_eq!(*item, jpeg2k::Jp2Metadata::Xml(&xml[..]));
        }
    }
}
