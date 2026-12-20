#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{encode_hierarchical_planes_with_metadata, Color, DctMethod, DctOptions},
    jpeg_markers::{read_jfif_density, DensityUnit, JfifDensity, Metadata},
    transfer::{JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_HIERARCHICAL, JPEG_FULL_PROGRESSION},
    GrayImage, RgbImage,
};

const DENSITY: JfifDensity = JfifDensity {
    unit: DensityUnit::DotsPerCentimeter,
    x: 120,
    y: 240,
};

#[test]
fn density_is_emitted_once_on_both_dct_paths() {
    let gray = GrayImage::new(21, 17, 57);
    let rgb = RgbImage::new(21, 17, [23, 47, 88]);
    for (bits, uid) in [
        (8, JPEG_BASELINE),
        (12, JPEG_EXTENDED),
        (8, JPEG_FULL_PROGRESSION),
    ] {
        for method in [DctMethod::Integer, DctMethod::Float] {
            let mut options = DctOptions::new(bits, 90);
            options.method = method;
            options.metadata.set_density(DENSITY).unwrap();
            options.metadata.add_marker(0xfe, b"comment").unwrap();
            let mono = options.encode_gray(&gray, uid).unwrap();
            let ybr = options.encode_rgb(&rgb, uid, Color::Ycbcr420).unwrap();
            for bytes in [mono, ybr] {
                assert_eq!(read_jfif_density(&bytes).unwrap(), Some(DENSITY));
            }
            assert!(options.encode_rgb(&rgb, uid, Color::Rgb).is_err());
        }
    }
}

#[test]
fn hierarchy_density_and_metadata_reset() {
    let mut metadata = Metadata::new();
    metadata.set_density(DENSITY).unwrap();
    assert!(metadata
        .set_density(JfifDensity { x: 0, ..DENSITY })
        .is_err());
    assert_eq!(metadata.density(), Some(DENSITY));
    let gray = GrayImage::new(32, 32, 70);
    let data = encode_hierarchical_planes_with_metadata(
        &[gray],
        8,
        90,
        JPEG_EXTENDED_HIERARCHICAL,
        &[0x11],
        false,
        &metadata,
    )
    .unwrap();
    assert_eq!(read_jfif_density(&data).unwrap(), Some(DENSITY));
    metadata.clear();
    assert_eq!(metadata, Metadata::new());
}
