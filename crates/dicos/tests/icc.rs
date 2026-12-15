#![cfg(feature = "icc")]
use dicos::{
    tag, transfer::*, Dataset, Element, GrayImage, Palette, RgbImage, RgbImage32, Value, Vr,
};
use rusty_icc::{Profile, ProfileClass};

fn input_profile() -> Vec<u8> {
    let mut p = Profile::new_display_p3();
    p.header.class = ProfileClass::Input;
    p.encode()
}

#[test]
fn profile_bytes_and_rendering_survive_all_byte_orders() {
    let profile = input_profile();
    let image = RgbImage::from_data(3, 1, vec![[0, 0, 0], [2300, 1700, 1350], [4095; 3]]).unwrap();
    let mut ds = Dataset::new();
    ds.set_rgb_frames(std::slice::from_ref(&image), 12, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    ds.set_icc_profile(&profile, Some("DISPLAYP3")).unwrap();
    let rendered = ds.srgb_frame(0).unwrap();
    assert_eq!(rendered.data()[0], [0; 3]);
    assert!(rendered.data()[1][0] > 38000);
    assert!(rendered.data()[2].iter().all(|v| *v > 65500));
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        IMPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        assert_eq!(parsed.icc_profile().unwrap(), Some(profile.as_slice()));
        assert_eq!(parsed.get_string(tag::COLOR_SPACE), Some("DISPLAYP3"));
        assert_eq!(parsed.srgb_frame(0).unwrap(), rendered);
        assert_eq!(parsed.rgb_frame(0).unwrap(), image);
    }
    ds.set_icc_profile(&profile, None).unwrap();
    assert!(!ds.contains(tag::COLOR_SPACE));
}

#[test]
fn invalid_profiles_and_labels_are_atomic() {
    let mut ds = Dataset::new();
    let profile = input_profile();
    ds.set_icc_profile(&profile, Some("DISPLAYP3")).unwrap();
    let original = ds.clone();
    for (offset, value) in [
        (0, 1),
        (8, 3),
        (12, b'm'),
        (16, b'X'),
        (20, b'a'),
        (36, 0),
        (67, 9),
        (128, 255),
    ] {
        let mut bad = profile.clone();
        bad[offset] = value;
        assert!(ds.set_icc_profile(&bad, None).is_err(), "{offset}");
    }
    let mut bad = profile.clone();
    bad[20..24].copy_from_slice(b"Lab ");
    assert!(ds.set_icc_profile(&bad, None).is_err());
    assert!(ds.set_icc_profile(&profile[..128], None).is_err());
    assert!(ds.set_icc_profile(&profile, Some("RGB\\SRGB")).is_err());
    assert!(ds.set_icc_profile(&profile, Some("")).is_err());
    assert_eq!(ds, original);
    ds.insert(Element::new(
        tag::ICC_PROFILE,
        Vr::OW,
        Value::Bytes(profile),
    ));
    assert!(ds.icc_profile().is_err());
}

#[test]
fn explicit_srgb_and_palette_depth() {
    let mut ds = Dataset::new();
    let palette = Palette {
        bits: 16,
        first: 2,
        entries: vec![[128, 32768, 65535], [0, 300, 10001]],
    };
    ds.set_palette_frames(
        &[GrayImage::from_data(2, 1, vec![2, 3]).unwrap()],
        8,
        &palette,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    assert!(ds.srgb_frame(0).is_err());
    ds.put_string(tag::COLOR_SPACE, Vr::CS, "SRGB");
    assert_eq!(ds.srgb_frame(0).unwrap().data(), palette.entries);
    ds.set_rgb32_frames(
        &[RgbImage32::new(1, 1, [0, 1 << 31, u32::MAX])],
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    assert_eq!(ds.srgb_frame(0).unwrap().data(), [[0, 32768, 65535]]);
    ds.put_string(tag::COLOR_SPACE, Vr::CS, "UNKNOWN");
    assert!(ds.srgb_frame(0).is_err());
}

#[test]
fn lab_input_table_after_decompression() {
    use rusty_icc::{AbLut, Clut, ColorSpace, Curve, Lut, Tag};
    // A two-corner-per-axis Lab CLUT whose lightness depends only on green.
    let mut p = Profile::new_srgb();
    p.header.class = ProfileClass::Input;
    p.header.pcs = ColorSpace::Lab;
    for sig in [b"rTRC", b"gTRC", b"bTRC", b"rXYZ", b"gXYZ", b"bXYZ"] {
        p.remove_tag(*sig);
    }
    let linear = vec![Curve::Table(vec![]); 3];
    p.set_tag(
        *b"A2B0",
        Tag::Lut(Lut::AToB(AbLut {
            inputs: 3,
            outputs: 3,
            a: Some(linear.clone()),
            b: linear,
            clut: Some(Clut {
                grid: vec![2; 3],
                outputs: 3,
                precision: 2,
                data: (0..8)
                    .flat_map(|i| [if i & 2 == 0 { 0 } else { 65535 }, 32896, 32896])
                    .collect(),
            }),
            m: None,
            matrix: None,
        })),
    );
    let mut ds = Dataset::new();
    let rgb = RgbImage::from_data(3, 1, vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]]).unwrap();
    ds.set_rgb_frames(&[rgb], 8, DEFLATED_EXPLICIT_VR).unwrap();
    ds.set_icc_profile(&p.encode(), None).unwrap();
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    let image = parsed.srgb_frame(0).unwrap();
    assert!(image.data()[0].iter().all(|v| *v < 100));
    assert!(image.data()[1].iter().all(|v| *v > 65400));
    assert_eq!(image.data()[2], image.data()[0]);
}

#[test]
fn profile_size_excludes_ob_padding() {
    let mut profile = input_profile();
    profile.push(0);
    let size = profile.len() as u32;
    assert_eq!(size % 2, 1);
    profile[..4].copy_from_slice(&size.to_be_bytes());
    let mut ds = Dataset::new();
    ds.set_rgb_frames(
        &[RgbImage::new(1, 1, [100; 3])],
        8,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.set_icc_profile(&profile, None).unwrap();
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.srgb_frame(0).unwrap(), ds.srgb_frame(0).unwrap());
    profile.push(1);
    assert!(ds.set_icc_profile(&profile, None).is_err());
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn jpeg_xl_color_precision_and_dataset_profile() {
    let mut ds = Dataset::new();
    let wide = RgbImage32::new(513, 1, [0, 1 << 23, 0xffffff]);
    ds.set_jpeg_xl_rgb32_frames(&[wide], 24).unwrap();
    assert!(ds.jpeg_xl_icc_profile(0).unwrap().is_none());
    assert_eq!(
        ds.srgb_frame(0).unwrap(),
        RgbImage::new(513, 1, [0, 32768, 65535])
    );
    assert!(ds.srgb_frame(1).is_err());

    let image = RgbImage::new(1, 1, [2300, 1700, 1350]);
    ds.set_icc_profile(&input_profile(), Some("DISPLAYP3"))
        .unwrap();
    ds.set_rgb_frames(std::slice::from_ref(&image), 12, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let expected = ds.srgb_frame(0).unwrap().pixel(0, 0);
    ds.set_rgb_frames(&[image], 12, JPEG_XL_LOSSLESS).unwrap();
    let actual = ds.srgb_frame(0).unwrap().pixel(0, 0);
    for (x, y) in actual.into_iter().zip(expected) {
        assert!(x.abs_diff(y) <= 2, "{actual:?} vs {expected:?}");
    }
    ds.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, 1);
    assert!(ds.srgb_frame(0).is_err());
}

#[test]
fn named_color_spaces_match_little_cms() {
    use dicos::RgbColorSpace::*;
    let colors = [
        [0, 0, 0],
        [65535; 3],
        [31700, 10500, 11700],
        [21845, 43690, 12345],
        [1212, 3465, 5876],
        [32768; 3],
        [12000, 59000, 38000],
        [2047, 2048, 2049],
    ];
    let image = RgbImage::from_data(8, 1, colors.to_vec()).unwrap();
    // Little CMS 2.20, cmsCreateRGBProfile with ICC registry primaries
    // and curves, relative colorimetric RGB16 to sRGB, no optimization.
    for (space, label, expected) in [
        (Srgb, "SRGB", colors),
        (
            AdobeRgb,
            "ADOBERGB",
            [
                [0, 0, 0],
                [65535, 65535, 65535],
                [36832, 9307, 10707],
                [0, 44079, 6079],
                [0, 1318, 4073],
                [33030, 33030, 33029],
                [0, 59190, 37105],
                [414, 415, 415],
            ],
        ),
        (
            DisplayP3,
            "DISPLAYP3",
            [
                [0, 0, 0],
                [65534, 65535, 65535],
                [34488, 8272, 10959],
                [10180, 44326, 0],
                [684, 3547, 6094],
                [32768, 32769, 32768],
                [0, 60046, 35968],
                [2047, 2048, 2049],
            ],
        ),
        (
            RommRgb,
            "ROMMRGB",
            [
                [0, 0, 0],
                [65535, 65535, 65535],
                [48606, 0, 15260],
                [0, 50772, 0],
                [0, 4539, 8191],
                [37507, 37507, 37507],
                [0, 65535, 38743],
                [1652, 1654, 1655],
            ],
        ),
    ] {
        let mut ds = Dataset::new();
        ds.set_rgb_frames(std::slice::from_ref(&image), 16, EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        ds.set_rgb_color_space(space).unwrap();
        assert_eq!(ds.get_string(tag::COLOR_SPACE), Some(label));
        let profile = ds.icc_profile().unwrap().unwrap();
        assert_eq!(&profile[12..24], b"scnrRGB XYZ ");
        assert_eq!(profile[8], 4);
        let mut bytes = Vec::new();
        dicos::write(&mut bytes, &ds).unwrap();
        let mut ds = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(ds.rgb_frame(0).unwrap(), image);
        let tagged = ds.srgb_frame(0).unwrap();
        ds.remove(tag::ICC_PROFILE);
        let named = ds.srgb_frame(0).unwrap();
        assert_eq!(tagged, named);
        for (got, want) in named.data().iter().zip(expected) {
            assert!(
                got.iter().zip(want).all(|(x, y)| x.abs_diff(y) <= 4),
                "{space:?} {got:?} vs {want:?}"
            );
        }
    }
}

#[test]
fn wide_samples_are_converted_before_quantization() {
    // Little CMS 2.20, TYPE_RGB_FLT. Serialize and reopen both ROMM RGB
    // and sRGB profiles to use ICC fixed-point matrices. Quantizing the
    // input first changes the first red channel from 1643 to 1661.
    let samples = [
        [1972567547, 3452192905, 579489768],
        [2157504818, 3594412201, 1695607634],
    ];
    let mut ds = Dataset::new();
    // Place the two reference pixels across a transform batch boundary.
    let mut row = vec![[0; 3]; 511];
    row.extend(samples);
    ds.set_rgb32_frames(
        &[RgbImage32::from_data(513, 1, row).unwrap()],
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.set_rgb_color_space(dicos::RgbColorSpace::RommRgb)
        .unwrap();
    let check = |ds: &Dataset| {
        let result = ds.srgb_frame(0).unwrap();
        for (got, want) in result.data()[result.num_pixels() - 2..]
            .iter()
            .zip([[1643, 58563, 0], [2909, 60279, 23359]])
        {
            assert!(
                got.iter().zip(want).all(|(x, y)| x.abs_diff(y) <= 2),
                "{got:?} vs {want:?}"
            );
        }
    };
    check(&ds);
    #[cfg(feature = "jpeg2k")]
    {
        let mut options = dicos::Jpeg2kOptions::default();
        options.precision = 38;
        options.num_decomp_levels = 0;
        let wide = samples.map(|pixel| pixel.map(|v| u64::from(v) << 6));
        ds.set_jpeg2k_rgb64_frames(
            &[dicos::RgbImage64::from_data(2, 1, wide.to_vec()).unwrap()],
            &options,
        )
        .unwrap();
        check(&ds);
    }
}

#[cfg(feature = "jpegli")]
#[test]
fn jpeg_embedded_profile_renders_when_dataset_profile_absent() {
    let mut ds = Dataset::new();
    ds.set_rgb_frames(
        &[RgbImage::new(2, 1, [200, 125, 90])],
        8,
        JPEG_LOSSLESS_FIRST_ORDER,
    )
    .unwrap();
    let profile = input_profile();
    ds.set_icc_profile(&profile, None).unwrap();
    let expected = ds.srgb_frame(0).unwrap();
    ds.remove(tag::ICC_PROFILE);
    let mut frame = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap()
        .to_vec();
    let mut marker = vec![0xff, 0xe2];
    marker.extend(((profile.len() + 16) as u16).to_be_bytes());
    marker.extend(b"ICC_PROFILE\0\x01\x01");
    marker.extend(profile);
    frame.splice(2..2, marker);
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(dicos::PixelData::encapsulated(vec![frame], vec![])),
    ));
    assert!(matches!(
        ds.jpeg_icc_profile(0).unwrap(),
        Some(std::borrow::Cow::Borrowed(_))
    ));
    assert_eq!(ds.srgb_frame(0).unwrap(), expected);
}
