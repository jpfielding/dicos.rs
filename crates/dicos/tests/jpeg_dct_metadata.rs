#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{Color, DctMethod, DctOptions},
    jpeg_markers::{read_icc_profile, write_icc_profile, write_marker, Metadata},
    transfer::*,
};

fn compare(options: &mut DctOptions, uid: &str, encode: impl Fn(&DctOptions) -> Vec<u8>) {
    let plain = encode(options);
    let profile: Vec<_> = (0..70_000).map(|i| i as u8).collect();
    let exif = b"Exif\0\0";
    let comment = b"binary\xff\xd9";
    options.metadata.add_marker(0xe1, exif).unwrap();
    options.metadata.add_icc_profile(&profile).unwrap();
    options.metadata.add_marker(0xfe, comment).unwrap();

    let expected = write_marker(&plain, 0xe1, exif).unwrap();
    let expected = write_icc_profile(&expected, &profile).unwrap();
    let expected = write_marker(&expected, 0xfe, comment).unwrap();
    let actual = encode(options);
    assert!(actual == expected, "{uid}, {} bits", options.precision);
    assert!(read_icc_profile(&actual).unwrap().as_deref() == Some(profile.as_slice()));
    options.metadata.clear();
    assert_eq!(encode(options), plain);
}

#[test]
fn in_encoder_metadata_matches_postprocessing() {
    let y = Image::new(13, 9, 101u16);
    let cb = Image::new(7, 5, 43u16);
    let cr = Image::new(7, 5, 237u16);
    let rgb = Image::new(13, 9, [7, 91, 129]);
    for bits in [8, 12] {
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            if bits == 12 && uid == JPEG_BASELINE {
                continue;
            }
            let mut options = DctOptions::new(bits, 90);
            compare(&mut options, uid, |o| o.encode_gray(&y, uid).unwrap());
            compare(&mut options, uid, |o| {
                o.encode_rgb(&rgb, uid, Color::Rgb).unwrap()
            });
            compare(&mut options, uid, |o| {
                o.encode_ycbcr_planes([&y, &cb, &cr], uid, Color::Ycbcr420)
                    .unwrap()
            });
            options.method = DctMethod::Float;
            compare(&mut options, uid, |o| o.encode_gray(&y, uid).unwrap());
        }
    }
}

#[test]
fn rejected_metadata_leaves_existing_markers_intact() {
    let mut metadata = Metadata::default();
    metadata.add_marker(0xfe, b"keep").unwrap();
    assert!(metadata.add_icc_profile(&[]).is_err());
    metadata.add_icc_profile(b"original").unwrap();
    assert!(metadata.add_icc_profile(b"duplicate").is_err());
    assert!(metadata.add_marker(0xe0, b"JFIF\0").is_err());
    assert!(metadata.add_marker(0xee, b"Adobe").is_err());
    assert!(metadata.add_marker(0xe2, b"ICC_PROFILE\0").is_err());
    assert!(metadata.add_marker(0xda, b"").is_err());
    assert!(metadata.add_marker(0xfe, &vec![0; 65_534]).is_err());

    let mut options = DctOptions::new(8, 90);
    let gray = Image::new(8, 8, 71u16);
    let plain = options.encode_gray(&gray, JPEG_BASELINE).unwrap();
    let expected = write_marker(&plain, 0xfe, b"keep").unwrap();
    options.metadata = metadata;
    assert_eq!(
        options.encode_gray(&gray, JPEG_BASELINE).unwrap(),
        write_icc_profile(&expected, b"original").unwrap()
    );
}

#[test]
fn grayscale_dataset_carries_options_across_frames() {
    use dicos::{Dataset, GrayImage};
    let mut opts = DctOptions::new(12, 90);
    opts.metadata.add_icc_profile(b"profile").unwrap();
    let frames = [GrayImage::new(8, 8, 199), GrayImage::new(8, 8, 2048)];
    let mut ds = Dataset::new();
    for uid in [JPEG_EXTENDED, JPEG_FULL_PROGRESSION] {
        ds.set_jpeg_dct_frames_with_options(&frames, uid, &opts)
            .unwrap();
        for (i, frame) in frames.iter().enumerate() {
            let data = ds.pixel_data().unwrap().encapsulated_frame(i).unwrap();
            assert_eq!(data, opts.encode_gray(frame, uid).unwrap());
            assert_eq!(
                ds.jpeg_icc_profile(i).unwrap().unwrap().as_ref(),
                b"profile"
            );
        }
    }
}
