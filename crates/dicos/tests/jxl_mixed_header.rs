#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

// Begin with two ordinary layers so neither the zero-slot nor the replay
// workaround runs. Write the final frame's actual blend fields directly.
fn mixed_header(replace_gray: bool) -> (Vec<u8>, usize, usize, usize) {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    }];
    let gray = |base: u32| GrayImage::from_data(3, 2, (base..base + 6).collect()).unwrap();
    let background = [gray(44), gray(76)];
    let top = [gray(21), gray(107)];
    let base = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let foreground = JpegXlLayer {
        planes: &top,
        blend: Add,
        info: 1u32.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let mut data = timing
        .encode_layers((3, 2), &[base, foreground], depth, &extras)
        .unwrap();
    let unmodified = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap();
    assert_eq!(unmodified.num_loaded_frames(), 2);
    // The regular Modular frame has a 16-bit prefix through the crop flag.
    // Each Add uses mode 01 followed by source 01. Replace is only 00.
    // Shift duration=1 and is_last=1 down two bits. Name, restoration,
    // extensions, TOC permutation and padding are zero in both versions.
    let codestream = data.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    let start = codestream + unmodified.frame_offset(1).unwrap() + 2;
    assert_eq!(&data[start..start + 3], &[0x55, 0x05, 0]);
    let modes = if replace_gray { 0b01_01_00 } else { 0b00_01_01 };
    data[start..start + 3].copy_from_slice(&[modes | 0x40, 0x01, 0]);
    (
        data,
        codestream,
        start + 1,
        codestream + unmodified.frame_offset(0).unwrap(),
    )
}

#[test]
fn full_canvas_replacement_omits_only_its_own_source() {
    for replace_gray in [false, true] {
        let (container, start, cut, _) = mixed_header(replace_gray);
        let fragmented = split(&container, start, cut);
        let expected: Vec<_> = (0..6)
            .map(|i| {
                let gray = if replace_gray { 21 + i } else { 65 + 2 * i };
                let alpha = if replace_gray { 183 + 2 * i } else { 107 + i };
                [gray, gray, gray, alpha]
            })
            .collect();
        let check = |pixels: &[[f32; 4]]| {
            assert_eq!(pixels.len(), expected.len());
            for (p, &values) in pixels.iter().zip(&expected) {
                assert_eq!(p.map(|v| (v * 255.).round() as u32), values);
            }
        };
        for (data, metadata) in [
            (container.as_slice(), false),
            (&container[start..], false),
            (fragmented.as_slice(), true),
        ] {
            #[cfg(feature = "jpeg-xl-reference")]
            check(dicos::decode_jpeg_xl_frame(data, 0).unwrap().rgba.data());
            let decoder = JpegXlDecoder::new_checked(data).unwrap();
            if metadata {
                assert_eq!(decoder.xml(), Some(XML));
                assert_eq!(decoder.exif().unwrap(), Some(EXIF));
            }
            assert_eq!(decoder.frame_count(), 1);
            assert_eq!(decoder.duration_ticks(0), Some(1));
            check(decoder.rgba_frame(0).unwrap().data());
            let planes = decoder.planar_frame(0).unwrap();
            assert_eq!(planes.len(), 2);
            for (i, p) in expected.iter().enumerate() {
                assert_eq!((planes[0].data()[i] * 255.).round() as u32, p[0]);
                assert_eq!((planes[1].data()[i] * 255.).round() as u32, p[3]);
            }
        }
    }
}

const XML: &[u8] = b"<xmp/>";
const EXIF: &[u8] = b"II*\0\x08\0\0\0\0\0\0\0\0\0";

// Separate the two bytes containing the mixed blend modes and is_last.
fn split(container: &[u8], start: usize, cut: usize) -> Vec<u8> {
    let mut out = container[..start - 8].to_vec();
    let mut append = |kind: &[u8; 4], prefix: &[u8], bytes: &[u8]| {
        out.extend(((8 + prefix.len() + bytes.len()) as u32).to_be_bytes());
        out.extend(kind);
        out.extend(prefix);
        out.extend(bytes);
    };
    append(b"xml ", &[], XML);
    append(b"jxlp", &[0; 4], &container[start..cut]);
    append(b"Exif", &[0; 4], EXIF);
    append(b"jxlp", &[128, 0, 0, 1], &container[cut..]);
    out
}

#[test]
fn incomplete_mixed_headers_and_payloads_are_rejected() {
    for direction in [true, false] {
        let (container, start, cut, _) = mixed_header(direction);
        let fragments = split(&container, start, cut);
        for data in [
            container.as_slice(),
            &container[start..],
            fragments.as_slice(),
        ] {
            assert!(JpegXlDecoder::new_checked(&data[..data.len() - 1]).is_err());
        }
        for end in cut..=cut + 4 {
            assert!(JpegXlDecoder::new_checked(&container[start..end]).is_err());
        }
        let last = fragments.windows(4).rposition(|w| w == b"jxlp").unwrap();
        assert!(JpegXlDecoder::new_checked(&fragments[..last - 4]).is_err());
    }
}

#[test]
fn mixed_layer_skips_unused_pre_transform_reference() {
    for replace_gray in [false, true] {
        let (mut data, _, _, first) = mixed_header(replace_gray);
        // 16 prefix bits, two Replace modes, zero duration, is_last and slot.
        data[first + 3] |= 2;
        assert!(JpegXlDecoder::new_checked(&data).is_err());
        // Save into slot two instead. The mixed layer reads only slot one.
        data[first + 2] &= 0x7f;
        data[first + 3] |= 1;
        let actual = JpegXlDecoder::new_checked(&data)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        for (i, pixel) in actual.data().iter().enumerate() {
            let gray = 21 + i;
            assert_eq!(
                pixel.map(|v| (v * 255.).round() as usize),
                [gray, gray, gray, 107 + i]
            );
        }
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let peer = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
            for (a, b) in actual.data().iter().zip(peer.rgba.data()) {
                assert_eq!(a.map(|v| (v * 255.).round()), b.map(|v| (v * 255.).round()));
            }
        }
    }
}
