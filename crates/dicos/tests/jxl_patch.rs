#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

fn animation(mixed: bool, visible: bool) -> Vec<u8> {
    animation_with_selector(
        mixed,
        visible,
        Alpha {
            alpha_associated: false,
        },
    )
}

fn animation_with_selector(
    mixed: bool,
    visible: bool,
    selector: dicos::JpegXlExtraChannelType,
) -> Vec<u8> {
    animation_with_source(mixed, visible, selector, 0)
}

fn animation_with_source(
    mixed: bool,
    visible: bool,
    selector: dicos::JpegXlExtraChannelType,
    slot: u8,
) -> Vec<u8> {
    let colors = 3;
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let mut extras = vec![JpegXlExtraChannel {
        ty: selector,
        bit_depth: depth,
        dim_shift: 3,
        ..Default::default()
    }];
    let mut bg = vec![GrayImage::new(7, 19, 32u32); colors];
    bg.push(GrayImage::new(1, 3, 255));
    let mut fg: Vec<_> = (0..colors)
        .map(|c| {
            let samples = (0..7 * 19u32)
                .map(|i| 80 + c as u32 * 28 + (i * (17 + c as u32) + i * i * 3) % 11)
                .collect();
            GrayImage::from_data(7, 19, samples).unwrap()
        })
        .collect();
    fg.push(GrayImage::from_data(1, 3, vec![127, 219, 165]).unwrap());
    if mixed {
        extras.insert(
            0,
            JpegXlExtraChannel {
                ty: dicos::JpegXlExtraChannelType::Depth,
                bit_depth: depth,
                ..Default::default()
            },
        );
        bg.insert(3, GrayImage::new(7, 19, 15));
        fg.insert(3, GrayImage::new(7, 19, 95));
    }
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 1u32.into(),
    };
    let mut top = JpegXlLayer {
        planes: &fg,
        blend: Over {
            alpha: u8::from(mixed),
            clamp: true,
        },
        info: 1u32.into(),
        ..base
    };
    top.references.source = slot;
    let mut source = fg.clone();
    source[0] = GrayImage::new(7, 19, 224);
    source[3 + usize::from(mixed)] = GrayImage::new(1, 3, 255);
    let mut reference = JpegXlLayer {
        planes: &source,
        info: u32::from(visible).into(),
        ..base
    };
    reference.references.save_as = 2;
    let container = timing
        .encode_layers((7, 19), &[reference, base, top], depth, &extras)
        .unwrap();
    let start = container.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    container[start..].to_vec()
}

fn patch(mode: u8, mixed: bool) -> Vec<u8> {
    let mut bits = Vec::new();
    let mut put = |n: usize, v: u8| bits.extend((0..n).map(|i| (v >> i) & 1));
    put(1, 0); // no LZ77
    put(3, 1); // one cluster
    put(1, 1); // prefix
    put(4, 0); // hybrid uint (0,0,0)
    put(1, 1);
    put(4, 1);
    put(1, 1); // alphabet size 4
    put(2, 1);
    put(2, 3); // simple prefix with four symbols
    for symbol in 0..4 {
        put(2, symbol);
    }
    put(1, 0); // equal code lengths

    // One patch from slot 2. Choose in-bounds coordinates so each
    // mode ends on a byte boundary before the Modular data.
    let (x, y, w, dst_y) = match mode {
        _ if mixed => (2, 2, 4, 2),
        2 => (1, 1, 3, 1),
        3 => (2, 2, 4, 2),
        _ => (1, 2, 4, 1),
    };
    let mut values = vec![1, 2, x, y, w, 6, 0, 1, dst_y];
    for channel in 0..if mixed { 3 } else { 2 } {
        if mixed && channel == 1 {
            values.push(1);
            continue;
        } // depth Replace
        values.push(mode);
        if mixed {
            values.push(1);
        } // select alpha after depth
        if mode >= 3 {
            values.push(1);
        } // clamp
    }
    for v in values {
        match v {
            0 => put(2, 0),
            1 => put(2, 2),
            2..=3 => {
                put(2, 1);
                put(1, v - 2);
            }
            4..=7 => {
                put(2, 3);
                put(2, v - 4);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(bits.len() % 8, 0);
    bits.chunks_exact(8)
        .map(|c| c.iter().rev().fold(0, |a, b| a * 2 + b))
        .collect()
}

#[test]
fn patch_precedes_alpha_over() {
    for mode in 0..=7 {
        check_patch(mode, false, false);
    }
}

#[test]
fn explicit_patch_alpha_after_depth() {
    check_patch(4, true, false);
}

#[test]
fn displayed_pretransform_source() {
    check_patch(1, false, true);
}

fn check_patch(mode: u8, mixed: bool, visible: bool) {
    let index = 1 + usize::from(visible);
    let bytes = animation(mixed, visible);
    let plain = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(index)
        .unwrap();
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let bytes = patched(bytes, &image, mode, mixed);
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_rgba(&bytes, index).unwrap();
    let actual = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(index)
        .unwrap();
    assert_eq!(
        mode != 0,
        plain
            .data()
            .iter()
            .zip(actual.data())
            .any(|(a, b)| (a[0] - b[0]).abs() > 0.01)
    );
    #[cfg(feature = "jpeg-xl-reference")]
    for (i, (p, q)) in actual.data().iter().zip(reference.data()).enumerate() {
        for (a, b) in p.iter().zip(q) {
            assert!((a - b).abs() < 1e-5, "mode {mode} pixel {i} {a} != {b}");
        }
    }
}

fn patched(mut bytes: Vec<u8>, image: &jxl_oxide::JxlImage, mode: u8, mixed: bool) -> Vec<u8> {
    // Save the source layer before color conversion.
    let first = image.frame_offset(0).unwrap();
    bytes[first + 3] |= if mixed { 32 } else { 2 };
    let start = image.frame_offset(2).unwrap();
    let header = u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
    // U64 flags=2 uses four additional bits of header padding.
    let input = if mixed { 7 } else { 6 };
    let shifted = ((header & ((1 << (8 * input)) - 64)) << 4) | 0x58;
    let payload = patch(mode, mixed);
    let size = if mixed { 8 } else { 6 };
    let len = bytes.len() - start - input - 2 + payload.len();
    assert!(len < 1024);
    bytes.splice(
        start..start + input + 2,
        shifted.to_le_bytes()[..size]
            .iter()
            .copied()
            .chain(((len as u16) << 2).to_le_bytes())
            .chain(payload),
    );
    bytes
}

#[test]
fn rejects_invalid_patch_references() {
    let original = animation(false, false);
    let image = jxl_oxide::JxlImage::builder()
        .read(original.as_slice())
        .unwrap();
    let first = image.frame_offset(0).unwrap();
    let data = patched(original, &image, 1, false);
    // Bits 23–24 select slot 2 and bit 25 selects pre-transform storage.
    for bit in [24, 25] {
        let mut broken = data.clone();
        broken[first + bit / 8] &= !(1 << (bit % 8));
        let parsed = jxl_oxide::JxlImage::builder()
            .read(broken.as_slice())
            .unwrap();
        let source = parsed.frame(0).unwrap().header();
        assert_eq!(source.save_as_reference, if bit == 24 { 0 } else { 2 });
        assert_eq!(source.save_before_ct, bit != 25);
        assert!(JpegXlDecoder::new_checked(&broken)
            .and_then(|decoder| decoder.rgba_frame(1))
            .is_err());
    }
}

#[test]
fn reference_only_dictionary_source() {
    let original = animation(false, false);
    let image = jxl_oxide::JxlImage::builder()
        .read(original.as_slice())
        .unwrap();
    let first = image.frame_offset(0).unwrap();
    let mut bytes = patched(original, &image, 1, false);
    let expected = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    // ReferenceOnly omits passes, blend fields, duration and last flag.
    // Keep group settings, then write no crop, slot 2 and save_before_ct.
    let header = u32::from_le_bytes(bytes[first..first + 4].try_into().unwrap());
    let reference = (header & 0x1fff) | 4 | (2 << 14) | (1 << 16);
    bytes.splice(first..first + 5, reference.to_le_bytes());
    let actual = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    assert_eq!(actual, expected);
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let peer = dicos::decode_jpeg_xl_rgba(&bytes, 1).unwrap();
        for (a, b) in actual
            .data()
            .as_flattened()
            .iter()
            .zip(peer.data().as_flattened())
        {
            assert!((a - b).abs() < 1e-5);
        }
    }
}

#[test]
fn blend_below_without_alpha_copies_patch_color() {
    let bytes = animation_with_selector(false, false, dicos::JpegXlExtraChannelType::Depth);
    // The unadapted jxl-oxide parser rejects Depth on the top layer.
    // Obtain the matching frame header offsets from the Alpha version.
    let alpha = animation(false, false);
    let image = jxl_oxide::JxlImage::builder()
        .read(alpha.as_slice())
        .unwrap();
    let bytes = patched(bytes, &image, 5, false);
    let actual = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_rgba(&bytes, 1).unwrap();
    for (i, pixel) in actual.data().iter().enumerate() {
        let (x, y) = (i % 7, i / 7);
        // Without Alpha, BlendBelow copies the source color. The dictionary
        // stores the rectangle dimensions minus one.
        let red = if (1..6).contains(&x) && (1..8).contains(&y) {
            224
        } else {
            80 + (i * 17 + i * i * 3) % 11
        };
        let expected = red as f32 / 255.;
        #[cfg(feature = "jpeg-xl-reference")]
        assert!(
            (reference.data()[i][0] - expected).abs() < 1e-5,
            "reference {i}: {:?} expected {expected}",
            reference.data()[i]
        );
        assert!(
            (pixel[0] - expected).abs() < 1e-5,
            "pixel {i}: {pixel:?} expected {expected}"
        );
    }
}

#[test]
fn post_transform_reference_only_background() {
    let mut bytes = animation_with_source(
        false,
        false,
        Alpha {
            alpha_associated: false,
        },
        2,
    );
    let expected = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    let other = JpegXlDecoder::new_checked(&animation(false, false))
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    assert_ne!(expected, other);
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let first = image.frame_offset(0).unwrap();
    // Keep the Modular group settings, omit passes, blend fields, duration
    // and last flag. Save slot 2 after color conversion with no crop.
    let header = u32::from_le_bytes(bytes[first..first + 4].try_into().unwrap());
    let reference = (header & 0x1fff) | 4 | (2 << 14);
    bytes.splice(first..first + 5, reference.to_le_bytes());
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let peer = dicos::decode_jpeg_xl_rgba(&bytes, 1).unwrap();
        for (a, b) in expected
            .data()
            .as_flattened()
            .iter()
            .zip(peer.data().as_flattened())
        {
            assert!((a - b).abs() < 1e-5);
        }
    }
    let actual = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    assert_eq!(actual, expected);

    // A post-transform reference may not leave a column uncovered.
    // Set have_crop and insert two U32 fields with 8-bit payloads.
    let cropped = u64::from(reference & 0x1fff) | (1 << 13) | (6 << 16) | (19 << 26) | (2 << 34);
    bytes.splice(first..first + 4, cropped.to_le_bytes()[..6].iter().copied());
    assert!(
        matches!(JpegXlDecoder::new_checked(&bytes), Err(dicos::CodecError::InvalidData(message)) if message.contains("does not cover"))
    );
}
