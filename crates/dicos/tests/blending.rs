use dicos::{
    parse_dataset, tag, transfer, write_dataset, AlphaLut, BlendingLut as Lut, BlendingWeights,
    DataPath, Dataset, Element, EnhancedPalettes, FrameAssignment, GrayImage, Palette,
    PaletteTransform, RgbLut, Value, VoiTransform, Vr,
};

const LE: &str = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
fn assignment(name: &str, path: DataPath, bits: Option<u16>) -> FrameAssignment {
    FrameAssignment {
        data_type: name.into(),
        path,
        bits_mapped: bits,
        voi: Vec::new(),
    }
}
fn gray() -> PaletteTransform {
    PaletteTransform {
        rgb: RgbLut::EqualRgb,
        alpha: Some(AlphaLut::Identity),
    }
}
fn image(frames: &[&[u16]], uid: &str) -> Dataset {
    let frames: Vec<_> = frames
        .iter()
        .map(|v| GrayImage::from_data(v.len() as u32, 1, v.to_vec()).unwrap())
        .collect();
    let mut ds = Dataset::new();
    ds.set_gray_frames(&frames, 8, uid).unwrap();
    ds
}
fn wire(ds: &Dataset, uid: &str) -> Dataset {
    let mut bytes = Vec::new();
    write_dataset(&mut bytes, ds, uid).unwrap();
    parse_dataset(bytes.as_slice(), uid).unwrap()
}
fn weights(primary: Lut, secondary: Lut) -> BlendingWeights {
    BlendingWeights { primary, secondary }
}

#[test]
fn annex_qq_three_frame_mapping() {
    // QQ.1-7 uses the upper 5 bits of velocity and 3 bits of variance.
    let routes = [
        assignment("FLOW_VARIANCE", DataPath::SecondaryLow, Some(3)),
        assignment("TISSUE_INTENSITY", DataPath::PrimarySingle, Some(8)),
        assignment("FLOW_VELOCITY", DataPath::SecondaryHigh, Some(5)),
    ];
    let paths = EnhancedPalettes {
        primary: Some(PaletteTransform {
            rgb: RgbLut::Table(Palette {
                first: 0,
                bits: 16,
                entries: vec![[65535, 0, 0], [0, 65535, 65535]],
            }),
            alpha: Some(AlphaLut::Table(vec![255, 128])),
        }),
        secondary: Some(PaletteTransform {
            rgb: RgbLut::Table(Palette {
                first: 0,
                bits: 8,
                entries: (0..=255).map(|i| [i, 0, 255 - i]).collect(),
            }),
            alpha: Some(AlphaLut::Table(vec![255; 256])),
        }),
    };
    let w = weights(Lut::Alpha1, Lut::Alpha2);
    for uid in [
        LE,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS,
        #[cfg(feature = "jpeg-xl")]
        transfer::JPEG_XL_LOSSLESS,
    ] {
        let mut ds = image(&[&[0, 1, 255], &[7, 255, 168], &[31, 255, 96]], uid);
        ds.set_frame_assignments(&routes).unwrap();
        ds.set_enhanced_palettes(&paths).unwrap();
        ds.set_blending_weights(&w).unwrap();
        let parsed = wire(&ds, uid);
        assert_eq!(parsed.frame_assignments().unwrap(), routes);
        assert_eq!(parsed.blending_weights().unwrap(), Some(w.clone()));
        let result = parsed
            .blend_named_frames(&[
                ("FLOW_VELOCITY", 1),
                ("FLOW_VARIANCE", 2),
                ("TISSUE_INTENSITY", 0),
            ])
            .unwrap();
        assert_eq!(
            result.data(),
            [
                [65535, 0, 65535],
                [65535, 32896, 32896],
                [171 * 257, 32896, 212 * 257]
            ],
            "{uid}"
        );
    }
}

#[test]
fn concatenated_alpha_table_and_complement() {
    let mut ds = image(&[&[1, 255, 0], &[2, 0, 255]], LE);
    ds.set_frame_assignments(&[
        assignment("A", DataPath::PrimarySingle, None),
        assignment("B", DataPath::SecondarySingle, None),
    ])
    .unwrap();
    ds.set_enhanced_palettes(&EnhancedPalettes {
        primary: Some(gray()),
        secondary: Some(gray()),
    })
    .unwrap();
    for bits in [8, 12, 16] {
        let mut entries = vec![0; 65536];
        entries[0x0102] = u16::MAX >> (16 - bits);
        entries[0xff00] = entries[0x0102];
        let w = weights(Lut::Table { bits, entries }, Lut::OneMinus);
        ds.set_blending_weights(&w).unwrap();
        let item = &ds.get_sequence(tag::BLENDING_LUT_1_SEQUENCE).unwrap()[0];
        assert_eq!(
            item.get(tag::BLENDING_LUT_DESCRIPTOR).unwrap().value,
            Value::U16s(vec![0, 0, bits])
        );
        assert_eq!(
            item.get(tag::BLENDING_LUT_DATA)
                .unwrap()
                .value
                .as_bytes()
                .unwrap()
                .len(),
            131072
        );
        for uid in [
            LE,
            transfer::EXPLICIT_VR_BIG_ENDIAN,
            transfer::IMPLICIT_VR_LITTLE_ENDIAN,
            transfer::DEFLATED_EXPLICIT_VR,
        ] {
            let parsed = wire(&ds, uid);
            assert!(parsed.blending_weights().unwrap().as_ref() == Some(&w));
            assert_eq!(
                parsed
                    .blend_named_frames(&[("A", 0), ("B", 1)])
                    .unwrap()
                    .data(),
                [[257; 3], [65535; 3], [65535; 3]]
            );
        }
    }
}

#[test]
fn assignment_window_and_single_path() {
    let mut ds = image(&[&[0, 127, 128, 255]], LE);
    let mut a = assignment("TISSUE_INTENSITY", DataPath::PrimarySingle, None);
    a.voi.push(VoiTransform::window(128., 1.));
    ds.set_frame_assignments(&[a]).unwrap();
    ds.set_enhanced_palettes(&EnhancedPalettes {
        primary: Some(gray()),
        secondary: None,
    })
    .unwrap();
    let w = weights(Lut::Constant(0.5), Lut::OneMinus);
    ds.set_blending_weights(&w).unwrap();
    let parsed = wire(&ds, transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(parsed.blending_weights().unwrap(), Some(w));
    assert_eq!(
        parsed
            .blend_named_frames(&[("TISSUE_INTENSITY", 0)])
            .unwrap()
            .data(),
        [[0; 3], [0; 3], [32768; 3], [32768; 3]]
    );
    assert!(parsed.blend_named_frames(&[("UNKNOWN", 0)]).is_err());
    assert!(parsed
        .blend_named_frames(&[("TISSUE_INTENSITY", 1)])
        .is_err());
}

#[test]
fn invalid_metadata_is_atomic() {
    let mut ds = Dataset::new();
    ds.set_blending_weights(&weights(Lut::Alpha2, Lut::OneMinus))
        .unwrap();
    let a = assignment("A", DataPath::SecondarySingle, None);
    ds.set_frame_assignments(std::slice::from_ref(&a)).unwrap();
    let original = ds.clone();
    for bad in [
        weights(Lut::OneMinus, Lut::Constant(1.)),
        weights(Lut::Alpha1, Lut::Constant(f64::NAN)),
        weights(Lut::Constant(1.01), Lut::OneMinus),
        weights(
            Lut::Alpha1,
            Lut::Table {
                bits: 8,
                entries: vec![256; 256],
            },
        ),
        weights(
            Lut::Alpha1,
            Lut::Table {
                bits: 17,
                entries: vec![0; 256],
            },
        ),
        weights(
            Lut::Alpha1,
            Lut::Table {
                bits: 16,
                entries: vec![],
            },
        ),
    ] {
        assert!(ds.set_blending_weights(&bad).is_err());
        assert_eq!(ds, original);
    }
    for bad in [
        vec![assignment("A", DataPath::SecondaryHigh, None)],
        vec![assignment("B", DataPath::SecondarySingle, None), a.clone()],
        vec![assignment("A", DataPath::PrimarySingle, None), a.clone()],
        vec![assignment("B", DataPath::PrimaryPValues, None), a.clone()],
        vec![assignment("A", DataPath::SecondarySingle, Some(0))],
    ] {
        assert!(ds.set_frame_assignments(&bad).is_err());
        assert_eq!(ds, original);
    }
    let mut bad = Dataset::new();
    bad.put_string(tag::BLENDING_LUT_1_TRANSFER_FUNCTION, Vr::CS, "TABLE");
    bad.insert(Element::new(
        tag::BLENDING_LUT_DESCRIPTOR,
        Vr::US,
        Value::U16s(vec![256, 0, 8]),
    ));
    bad.insert(Element::new(
        tag::BLENDING_LUT_DATA,
        Vr::OW,
        Value::Bytes(vec![0; 256]),
    ));
    ds.put_sequence(tag::BLENDING_LUT_1_SEQUENCE, vec![bad]);
    assert!(ds.blending_weights().is_err());
    ds.remove(tag::BLENDING_LUT_1_SEQUENCE);
    assert!(ds.blending_weights().is_err());
}

#[test]
fn frame_types_route_by_name_across_functional_groups() {
    let mut ds = image(&[&[0, 255], &[255, 0]], LE);
    let group = |name: &str| {
        let mut item = Dataset::new();
        item.put_string(tag::DATA_TYPE, Vr::CS, name);
        let mut group = Dataset::new();
        group.put_sequence(tag::IMAGE_DATA_TYPE_SEQUENCE, vec![item]);
        group
    };
    ds.put_sequence(
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![group("B"), group("A")],
    );
    ds.set_frame_assignments(&[
        assignment("A", DataPath::PrimarySingle, None),
        assignment("B", DataPath::SecondarySingle, None),
    ])
    .unwrap();
    ds.set_enhanced_palettes(&EnhancedPalettes {
        primary: Some(gray()),
        secondary: Some(gray()),
    })
    .unwrap();
    ds.set_blending_weights(&weights(Lut::Constant(0.25), Lut::OneMinus))
        .unwrap();
    let mut parsed = wire(&ds, transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(parsed.frame_data_type(1).unwrap(), Some("A"));
    assert_eq!(
        parsed.blend_frames(&[0, 1]).unwrap().data(),
        [[16384; 3], [49151; 3]]
    );
    assert_eq!(
        parsed.blend_frames(&[0, 1]).unwrap(),
        parsed.blend_frames(&[1, 0]).unwrap()
    );
    assert!(parsed.blend_frames(&[1, 1]).is_err());
    assert!(parsed.blend_named_frames(&[("A", 0), ("B", 1)]).is_err());
    parsed.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![group("B")]);
    assert!(parsed.blend_frames(&[0, 1]).is_err());
    parsed.remove(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    assert_eq!(parsed.frame_data_type(1).unwrap(), Some("B"));
}

#[test]
fn every_alpha_pair_matches_integer_reference() {
    // Use integer arithmetic independent of the renderer's normalized f64 path.
    let frames: Vec<_> = [8, 0]
        .into_iter()
        .map(|shift| {
            let samples = (0..=u16::MAX).map(|i| (i >> shift) & 255).collect();
            GrayImage::from_data(256, 256, samples).unwrap()
        })
        .collect();
    let mut ds = Dataset::new();
    ds.set_gray_frames(&frames, 8, LE).unwrap();
    ds.set_frame_assignments(&[
        assignment("A", DataPath::PrimarySingle, None),
        assignment("B", DataPath::SecondarySingle, None),
    ])
    .unwrap();
    ds.set_enhanced_palettes(&EnhancedPalettes {
        primary: Some(gray()),
        secondary: Some(gray()),
    })
    .unwrap();
    let entries = (0..=65535u32)
        .map(|i| ((i * 37 + 53) % 4096) as u16)
        .collect();
    ds.set_blending_weights(&weights(Lut::Table { bits: 12, entries }, Lut::OneMinus))
        .unwrap();
    let result = ds.blend_named_frames(&[("A", 0), ("B", 1)]).unwrap();
    for (i, &pixel) in result.data().iter().enumerate() {
        let weight = (i * 37 + 53) % 4096;
        let value = (((i >> 8) * weight + (i & 255) * (4095 - weight)) * 257 + 2047) / 4095;
        assert_eq!(pixel, [value as u16; 3], "alpha pair {i:#06x}");
    }
}

#[test]
fn secondary_only_clamps_short_palette_and_rejects_absent_alpha() {
    let mut ds = image(&[&[0, 1, 255]], LE);
    ds.set_frame_assignments(&[assignment("B", DataPath::SecondarySingle, None)])
        .unwrap();
    ds.set_enhanced_palettes(&EnhancedPalettes {
        primary: None,
        secondary: Some(PaletteTransform {
            rgb: RgbLut::Table(Palette {
                first: 0,
                bits: 8,
                entries: vec![[0, 0, 255], [255, 0, 0]],
            }),
            alpha: Some(AlphaLut::Table(vec![255, 128])),
        }),
    })
    .unwrap();
    ds.set_blending_weights(&weights(Lut::Constant(0.), Lut::Alpha2))
        .unwrap();
    assert_eq!(
        ds.blend_named_frames(&[("B", 0)]).unwrap().data(),
        [[0, 0, 65535], [32896, 0, 0], [32896, 0, 0]]
    );
    ds.set_blending_weights(&weights(Lut::Alpha1, Lut::OneMinus))
        .unwrap();
    assert!(ds.blend_named_frames(&[("B", 0)]).is_err());
}

#[cfg(feature = "icc")]
#[test]
fn icc_applies_to_the_blended_output() {
    use dicos::{RgbColorSpace, RgbImage};
    let mut ds = image(&[&[0, 1], &[1, 0]], LE);
    let mut groups = Vec::new();
    for name in ["A", "B"] {
        let mut item = Dataset::new();
        item.put_string(tag::DATA_TYPE, Vr::CS, name);
        let mut group = Dataset::new();
        group.put_sequence(tag::IMAGE_DATA_TYPE_SEQUENCE, vec![item]);
        groups.push(group);
    }
    ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, groups);
    ds.set_frame_assignments(&[
        assignment("A", DataPath::PrimarySingle, None),
        assignment("B", DataPath::SecondarySingle, None),
    ])
    .unwrap();
    let palette = PaletteTransform {
        rgb: RgbLut::Table(Palette {
            first: 0,
            bits: 8,
            entries: vec![[240, 40, 80], [40, 240, 80]],
        }),
        alpha: Some(AlphaLut::Opaque),
    };
    ds.set_enhanced_palettes(&EnhancedPalettes {
        primary: Some(palette.clone()),
        secondary: Some(palette),
    })
    .unwrap();
    ds.set_blending_weights(&weights(Lut::Constant(0.75), Lut::OneMinus))
        .unwrap();
    assert!(ds.blend_frames_srgb(&[0, 1]).is_err());
    ds.set_rgb_color_space(RgbColorSpace::DisplayP3).unwrap();
    let mut reference = Dataset::new();
    let wanted = RgbImage::from_data(2, 1, vec![[190, 90, 80], [90, 190, 80]]).unwrap();
    reference.set_rgb_frames(&[wanted], 8, LE).unwrap();
    reference
        .set_rgb_color_space(RgbColorSpace::DisplayP3)
        .unwrap();
    let srgb = ds.blend_frames_srgb(&[0, 1]).unwrap();
    assert_ne!(srgb, ds.blend_frames(&[0, 1]).unwrap());
    assert_eq!(srgb, reference.srgb_frame(0).unwrap());
}
