#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

fn animation(w: u32, gabor: bool, gray: bool) -> Vec<u8> {
    layers(w, gabor, gray, Fixture::Overlay)
}
enum Fixture {
    Overlay,
    Background,
    Foreground,
    Multiply,
}
fn layers(w: u32, gabor: bool, gray: bool, fixture: Fixture) -> Vec<u8> {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 2,
        ..Default::default()
    }];
    let aw = w.div_ceil(4);
    // Modular XYB stores Y, X and the blue residual. Repeat each row
    // horizontally to make a wider image an independent upsampling oracle.
    let plane = |base, step| {
        GrayImage::from_data(
            w,
            11,
            (0..w * 11).map(|i| base + ((i / w) * step) % 11).collect(),
        )
        .unwrap()
    };
    let bg = [
        plane(17u32, 0u32),
        plane(1, 0),
        plane(0, 0),
        GrayImage::new(aw, 3, 255),
    ];
    let fg = [
        plane(57, 7),
        plane(2, 3),
        plane(3, 5),
        GrayImage::from_data(
            aw,
            3,
            (0..aw * 3)
                .map(|i| [64, 212, 135][(i / aw) as usize])
                .collect(),
        )
        .unwrap(),
    ];
    let fg = match fixture {
        Fixture::Overlay => fg,
        Fixture::Background => bg.clone(),
        Fixture::Foreground | Fixture::Multiply => [
            plane(255, 0),
            plane(150, 0),
            plane(255, 0),
            GrayImage::new(aw, 3, 255),
        ],
    };
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let top = JpegXlLayer {
        planes: &fg,
        blend: if matches!(fixture, Fixture::Multiply) {
            dicos::JpegXlBlend::Multiply { clamp: true }
        } else {
            Over {
                alpha: 0,
                clamp: true,
            }
        },
        info: 1u32.into(),
        ..base
    };
    let container = timing
        .encode_layers((w, 11), &[base, top], depth, &extras)
        .unwrap();
    let start = container.windows(4).position(|b| b == b"jxlc").unwrap() + 4;
    let mut bytes = container[start..].to_vec();
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    // Last set metadata bit is the default transform flag. Immediately
    // before it are two extension bits, tone mapping, sRGB and xyb_encoded.
    let end = image.frame_offset(0).unwrap();
    let last = (0..end * 8)
        .rev()
        .find(|i| bytes[i / 8] & (1 << (i % 8)) != 0)
        .unwrap();
    let xyb = last - 5;
    assert_eq!(bytes[xyb / 8] & (1 << (xyb % 8)), 0);
    bytes[xyb / 8] |= 1 << (xyb % 8);
    // XYB omits do_ycbcr. Remove bit 6 in both regular Modular frame
    // headers without moving the following byte-aligned TOCs.
    for (index, len) in [(0, 5), (1, 6)] {
        let at = image.frame_offset(index).unwrap();
        let mut bits =
            u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) & ((1u64 << (len * 8)) - 1);
        assert_eq!(bits & 127, 8);
        if index == 1 && gabor {
            bits |= 1 << 36;
        }
        let updated = (bits & 63) | ((bits >> 1) & !63);
        bytes[at..at + len].copy_from_slice(&updated.to_le_bytes()[..len]);
    }
    if gray {
        // Use the encoder's grayscale metadata, retaining all three XYB planes.
        let gray_planes = [bg[0].clone(), bg[3].clone()];
        let layer = JpegXlLayer {
            planes: &gray_planes,
            ..base
        };
        let container = timing
            .encode_layers(
                (w, 11),
                &[
                    layer,
                    JpegXlLayer {
                        planes: &gray_planes,
                        ..top
                    },
                ],
                depth,
                &extras,
            )
            .unwrap();
        let start = container.windows(4).position(|b| b == b"jxlc").unwrap() + 4;
        let data = &container[start..];
        let parsed = jxl_oxide::JxlImage::builder().read(data).unwrap();
        bytes.splice(
            ..end,
            data[..parsed.frame_offset(0).unwrap()].iter().copied(),
        );
        bytes[xyb / 8] |= 1 << (xyb % 8);
    }
    bytes
}

#[test]
fn modular_xyb_with_singleton_alpha() {
    for (gabor, gray) in [(false, false), (true, false), (false, true), (true, true)] {
        let bytes = animation(3, gabor, gray);
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        assert!(parsed.image_header().metadata.xyb_encoded);
        assert_eq!(parsed.image_header().metadata.grayscale(), gray);
        assert_eq!(
            parsed
                .frame(1)
                .unwrap()
                .header()
                .restoration_filter
                .gab
                .enabled(),
            gabor
        );
        let expanded = JpegXlDecoder::new_checked(&animation(8, gabor, gray))
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        #[cfg(feature = "jpeg-xl-reference")]
        let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        let rgba = decoder.rgba_frame(0).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!((rgba.width(), rgba.height()), (3, 11));
        for (i, p) in rgba.data().iter().enumerate() {
            for (c, &value) in p.iter().enumerate() {
                let idx = if gray { usize::from(c == 3) } else { c };
                assert_eq!(value, planes[idx].data()[i]);
                let wide = expanded.data()[i / 3 * 8 + i % 3][c];
                assert!(
                    (value - wide).abs() < 1e-6,
                    "expanded axis, gabor {gabor}, pixel {i}, channel {c}"
                );
                // Independent XYB-to-sRGB implementations differ slightly in
                // floating-point output. Peak observed error is 3.26e-5.
                #[cfg(feature = "jpeg-xl-reference")]
                for actual in [value, wide] {
                    assert!(
                        (actual - reference.data()[i][c]).abs() < 5e-5,
                        "reference, gray {gray}, gabor {gabor}, pixel {i}, channel {c}"
                    );
                }
            }
        }
    }
}

fn gray_hlg(width: u32, gabor: bool, hdr: bool) -> Vec<u8> {
    let mut bytes = animation(width, gabor, true);
    let parsed = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let end = parsed.frame_offset(0).unwrap();
    // The sRGB enum (13) takes six bits and HLG (18) takes eight.
    // Retain the intent, tone mapping, extensions and transform flags.
    let last = (0..end * 8)
        .rev()
        .find(|i| bytes[i / 8] & (1 << (i % 8)) != 0)
        .unwrap();
    let transfer = last - 11;
    let start = transfer / 8;
    let shift = transfer % 8;
    let mut word = 0u32;
    for (i, &byte) in bytes[start..end].iter().enumerate() {
        word |= u32::from(byte) << (8 * i);
    }
    assert_eq!((word >> shift) & 63, 2 | (11 << 2));
    let prefix = word & ((1 << shift) - 1);
    let suffix = word >> (shift + 6);
    let updated = prefix | (3 << shift) | (suffix << (shift + 8));
    let mut updated = u128::from(updated);
    if hdr {
        // Explicit 1000-nit peak in binary16. The remaining tone mapping
        // fields are zero. Shift the two extension bits and transform flag.
        let tone = shift + 10;
        let tail = updated >> (tone + 1);
        updated &= (1 << tone) - 1;
        updated |= 0x63d0 << (tone + 1);
        updated |= tail << (tone + 50);
    }
    let count = (last + 3 + if hdr { 49 } else { 0 }).div_ceil(8) - start;
    bytes.splice(start..end, updated.to_le_bytes()[..count].iter().copied());
    bytes
}

#[test]
fn grayscale_hlg_xyb_replays_without_rgb_transfer_assumptions() {
    for gabor in [false, true] {
        for hdr in [false, true] {
            let mut rows = [0f32; 33];
            for width in [3, 8] {
                let bytes = gray_hlg(width, gabor, hdr);
                let parsed = jxl_oxide::JxlImage::builder()
                    .read(bytes.as_slice())
                    .unwrap();
                let meta = &parsed.image_header().metadata;
                assert!(meta.xyb_encoded && meta.grayscale());
                assert!(
                    matches!(&meta.colour_encoding,jxl_color::ColourEncoding::Enum(enc) if enc.tf==jxl_color::TransferFunction::Hlg)
                );
                #[cfg(feature = "jpeg-xl-reference")]
                let reference = hdr.then(|| dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap());
                assert_eq!(
                    meta.tone_mapping.intensity_target,
                    if hdr { 1000. } else { 255. }
                );
                let checked = JpegXlDecoder::new_checked(&bytes).unwrap();
                let rgba = checked.rgba_frame(0).unwrap();
                let planes = checked.planar_frame(0).unwrap();
                assert_eq!(planes.len(), 2);
                for (i, &pixel) in rgba.data().iter().enumerate() {
                    let value = planes[0].data()[i];
                    assert!(value.is_finite());
                    assert_eq!(pixel, [value, value, value, 1.]);
                    let row = i / width as usize;
                    if width == 3 {
                        rows[i] = value;
                    }
                    if width == 8 && i % 8 < 3 {
                        assert!((value - rows[3 * row + i % 8]).abs() < 1e-6);
                    }
                    // At 255 nits jxl-rs 0.8 skips the inverse OOTF when
                    // the exponent is near zero. Compare at 1000 nits.
                    #[cfg(feature = "jpeg-xl-reference")]
                    if let Some(reference) = &reference {
                        assert!((reference.data()[i][0] - value).abs() < 1e-5);
                    }
                }
            }
        }
    }
}

fn gray_hlg_still(hdr: bool) -> Vec<u8> {
    let image = dicos::RgbImage::from_data(
        7,
        5,
        (0..35u16).map(|i| [17 + i * 2, i % 5, i % 9]).collect(),
    )
    .unwrap();
    let mut data = dicos::encode_jpeg_xl_rgb(&image, 8).unwrap();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap();
    let offset = parsed.frame_offset(0).unwrap();
    // XYB omits the do_ycbcr bit in the Modular frame header.
    let bits = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    let shifted = (bits & 63) | ((bits >> 1) & !63);
    data[offset..offset + 4].copy_from_slice(&shifted.to_le_bytes());
    let mut bytes = vec![];
    let mut pos = 0usize;
    let mut put = |count: usize, value: u32| {
        for i in 0..count {
            if pos % 8 == 0 {
                bytes.push(0u8);
            }
            *bytes.last_mut().unwrap() |= (((value >> i) & 1) as u8) << (pos % 8);
            pos += 1;
        }
    };
    // Explicit 7x5 size and metadata with tone mapping, no animation.
    put(16, 0x0aff);
    put(1, 0);
    put(2, 0);
    put(9, 4);
    put(3, 0);
    put(2, 0);
    put(9, 6);
    put(1, 0);
    put(1, 1);
    put(6, 0);
    // 8-bit integer, 16-bit buffers, zero extra channels, XYB.
    put(3, 0);
    put(1, 1);
    put(2, 0);
    put(1, 1);
    // Grayscale, D65, HLG, relative intent.
    put(2, 0);
    put(2, 1);
    put(2, 1);
    put(1, 0);
    put(8, 3);
    put(2, 1);
    if hdr {
        put(1, 0);
        put(16, 0x63d0);
        put(16, 0);
        put(1, 0);
        put(16, 0);
    } else {
        put(1, 1);
    }
    put(2, 0);
    put(1, 1);
    bytes.extend(&data[offset..]);
    bytes
}

#[test]
fn grayscale_hlg_xyb_still_matches_dataset_and_registry() {
    use dicos::transfer::{JPEG_XL, JPEG_XL_LOSSLESS};
    let mut previous = None;
    for hdr in [false, true] {
        let bytes = gray_hlg_still(hdr);
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let meta = &parsed.image_header().metadata;
        assert!(meta.xyb_encoded && meta.grayscale() && meta.ec_info.is_empty());
        assert!(
            matches!(&meta.colour_encoding,jxl_color::ColourEncoding::Enum(enc) if enc.tf==jxl_color::TransferFunction::Hlg)
        );
        assert_eq!(
            meta.tone_mapping.intensity_target,
            if hdr { 1000. } else { 255. }
        );
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(planes.len(), 1);
        let expected: Vec<u16> = planes[0]
            .data()
            .iter()
            .map(|v| (f64::from(v.clamp(0., 1.)) * 255.).round() as u16)
            .collect();
        assert_ne!(previous.as_ref(), Some(&expected));
        assert_eq!(
            dicos::codec_registry::decode_frame(&bytes, 7, 5, JPEG_XL).unwrap(),
            expected
        );
        assert!(dicos::codec_registry::decode_frame(&bytes, 7, 5, JPEG_XL_LOSSLESS).is_err());
        #[cfg(feature = "jpeg-xl-reference")]
        if hdr {
            let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
            for (pixel, &v) in reference.data().iter().zip(planes[0].data()) {
                assert!((pixel[0] - v).abs() < 1e-5);
            }
        }
        let mut ds = dicos::Dataset::new();
        ds.set_gray_frames(&[GrayImage::new(7, 5, 0u16)], 8, JPEG_XL)
            .unwrap();
        let dicos::Value::PixelData(dicos::PixelData::Encapsulated { frames, .. }) =
            &mut ds.get_mut(dicos::tag::PIXEL_DATA).unwrap().value
        else {
            panic!()
        };
        frames[0] = bytes;
        assert_eq!(ds.gray_frame(0).unwrap().data(), expected);
        previous = Some(expected);
    }
}

#[test]
fn modular_gray_pq_blends_in_declared_space() {
    for width in [3, 8] {
        let mut bytes = animation(width, false, true);
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let end = parsed.frame_offset(0).unwrap();
        let last = (0..end * 8)
            .rev()
            .find(|i| bytes[i / 8] & (1 << (i % 8)) != 0)
            .unwrap();
        // sRGB (13) and PQ (16) both use six bits in the enum.
        for bit in 0..6 {
            let i = last - 11 + bit;
            assert_eq!(bytes[i / 8] >> (i % 8) & 1, (2 | (11 << 2)) >> bit & 1);
            bytes[i / 8] ^= ((11 ^ 14) << 2 >> bit & 1) << (i % 8);
        }
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        let rgba = decoder.rgba_frame(0).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(planes.len(), 2);
        #[cfg(feature = "jpeg-xl-reference")]
        let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
        for (i, pixel) in rgba.data().iter().enumerate() {
            let gray = planes[0].data()[i];
            assert!(gray.is_finite() && gray > 0.);
            assert_eq!(*pixel, [gray, gray, gray, planes[1].data()[i]]);
            #[cfg(feature = "jpeg-xl-reference")]
            assert!(
                (gray - reference.data()[i][0]).abs() < 1e-4,
                "{gray} vs {:?}",
                reference.data()[i]
            );
        }
    }
}

#[test]
fn xyb_multiply() {
    // Decode each opaque source separately. Clamping happens after conversion
    // to sRGB, where unsigned XYB produces both negative and >1 samples.
    let decode = |fixture| {
        let bytes = layers(3, false, false, fixture);
        JpegXlDecoder::new_checked(&bytes)
            .unwrap()
            .rgba_frame(0)
            .unwrap()
    };
    let bg = decode(Fixture::Background);
    let fg = decode(Fixture::Foreground);
    assert!(fg.data()[0][0] < 0. && fg.data()[0][2] > 1.);
    let primary = decode(Fixture::Multiply);
    #[cfg(feature = "jpeg-xl-reference")]
    let reference =
        dicos::decode_jpeg_xl_rgba(&layers(3, false, false, Fixture::Multiply), 0).unwrap();
    for i in 0..bg.data().len() {
        for c in 0..4 {
            let expected = bg.data()[i][c] * fg.data()[i][c].clamp(0., 1.);
            assert!((primary.data()[i][c] - expected).abs() < 5e-5);
            #[cfg(feature = "jpeg-xl-reference")]
            assert!(
                (reference.data()[i][c] - expected).abs() < 5e-5,
                "reference pixel {i}, channel {c}"
            );
        }
    }
}
#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn gray_xyb_multiply_uses_linear_luminance() {
    // Extreme chroma puts both negative and >1 samples into linear RGB.
    // Reducing them to gray must happen before any gamut mapping.
    let rgb = layers(3, false, false, Fixture::Foreground);
    let pixel = JpegXlDecoder::new_checked(&rgb)
        .unwrap()
        .rgba_frame(0)
        .unwrap()
        .data()[0];
    let linear = |v: f32| ((v.abs() + 0.055) / 1.055).powf(2.4).copysign(v);
    assert!(pixel[..3].iter().all(|v| v.abs() > 0.04045));
    let y = 0.212639 * linear(pixel[0]) + 0.715169 * linear(pixel[1]) + 0.072192 * linear(pixel[2]);
    assert!(y > 0.0031308);
    let gray = 1.055 * y.powf(1. / 2.4) - 0.055;
    let reference = |f| dicos::decode_jpeg_xl_rgba(&layers(3, false, true, f), 0).unwrap();
    let bg = reference(Fixture::Background);
    let fg = reference(Fixture::Foreground);
    // Allow the approximation error of the out-of-range RGB transfer
    // functions above, amplified by cancellation in the luminance sum.
    assert!((gray - fg.data()[0][0]).abs() < 0.001);
    let bytes = layers(3, false, true, Fixture::Multiply);
    let primary = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(0)
        .unwrap();
    let decoded = reference(Fixture::Multiply);
    for (i, (a, b)) in bg.data().iter().zip(fg.data()).enumerate() {
        let expected = a[0] * b[0].clamp(0., 1.);
        for actual in [&primary, &decoded] {
            for &v in &actual.data()[i][..3] {
                assert!((v - expected).abs() < 5e-5, "{v} vs {expected}");
            }
        }
    }
}
