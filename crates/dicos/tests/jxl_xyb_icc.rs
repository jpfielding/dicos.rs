#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    encode_jpeg_xl_planar_with_metadata, GrayImage, JpegXlBitDepth, JpegXlDecoder,
    JpegXlExtraChannel, JpegXlExtraChannelType,
};
use jxl_bitstream::Bitstream;
use jxl_color::{icc, EnumColourEncoding, RenderingIntent};
use jxl_oxide_common::Bundle;

fn codestream(bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(&[0xff, 0x0a]) {
        bytes
    } else {
        &bytes[bytes.windows(4).position(|b| b == b"jxlc").unwrap() + 4..]
    }
}

// Borrow only the entropy-coded ICC section from a lossless RGB encode.
// The section starts and ends at arbitrary bit offsets.
fn icc_bits(profile: &[u8]) -> Vec<bool> {
    let config = jixel::EncodeConfig::default()
        .with_lossless(true)
        .with_icc_profile(profile.to_vec());
    let donor = jixel::encode_image(&[0; 12], 2, 2, &config).unwrap();
    let bytes = codestream(&donor);
    let mut bits = Bitstream::new(bytes);
    jxl_oxide::ImageHeader::parse(&mut bits, ()).unwrap();
    let start = bits.num_read_bits();
    let encoded = icc::read_icc(&mut bits).unwrap();
    assert_eq!(icc::decode_icc(&encoded).unwrap(), profile);
    (start..bits.num_read_bits())
        .map(|i| bytes[i / 8] & (1 << (i % 8)) != 0)
        .collect()
}

fn pack_header(bits: impl Iterator<Item = bool>) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, bit) in bits.enumerate() {
        if i % 8 == 0 {
            out.push(0);
        }
        out[i / 8] |= u8::from(bit) << (i % 8);
    }
    out
}

fn fixture(width: u32, profile: &[bool]) -> Vec<u8> {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 2,
        ..Default::default()
    }];
    let aw = width.div_ceil(4);
    let planes = [
        GrayImage::from_data(width, 11, (0..width * 11).map(|i| 64 + i / width).collect()).unwrap(),
        GrayImage::new(width, 11, 1),
        GrayImage::new(width, 11, 2),
        GrayImage::from_data(aw, 3, (0..aw * 3).map(|i| 40 + 90 * (i / aw)).collect()).unwrap(),
    ];
    let encoded = encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
    let bytes = codestream(&encoded);
    let mut bits = Bitstream::new(bytes);
    jxl_oxide::ImageHeader::parse(&mut bits, ()).unwrap();
    // Replace the final five metadata bits (no XYB, sRGB, no extensions,
    // default transform) with XYB, explicit ICC RGB, and the same suffix.
    let prefix = (0..bits.num_read_bits() - 5).map(|i| bytes[i / 8] & (1 << (i % 8)) != 0);
    let tail = [true, false, true, false, false, false, false, true];
    let mut out = pack_header(prefix.chain(tail).chain(profile.iter().copied()));
    let frame = &bytes[bits.num_read_bits().div_ceil(8)..];
    // Remove do_ycbcr from the 32-bit still frame header. The ordered
    // TOC lengths and the entropy-coded samples stay byte-aligned.
    let header = u32::from_le_bytes(frame[..4].try_into().unwrap());
    assert_eq!(header & 127, 8);
    out.extend_from_slice(&((header & 63) | ((header >> 1) & !63)).to_le_bytes());
    out.extend_from_slice(&frame[4..]);
    out
}

#[test]
fn modular_xyb_with_embedded_icc_and_singleton_alpha() {
    let intent = RenderingIntent::Relative;
    let mut first = Vec::new();
    for target in [
        EnumColourEncoding::srgb_linear(intent),
        EnumColourEncoding::srgb(intent),
    ] {
        let profile = icc::colour_encoding_to_icc(&target);
        let bits = icc_bits(&profile);
        let bytes = fixture(3, &bits);
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        assert!(parsed.image_header().metadata.xyb_encoded);
        let narrow = JpegXlDecoder::new_checked(&bytes).unwrap();
        // The wide image has two alpha samples per row and goes through
        // the usual renderer. Every row is horizontally constant.
        let wide = JpegXlDecoder::new_checked(&fixture(8, &bits)).unwrap();
        assert_eq!(narrow.original_icc(), Some(profile.as_slice()));
        assert_eq!(narrow.rendered_icc(), wide.rendered_icc());
        let actual = narrow.rgba_frame(0).unwrap();
        let expected = wide.rgba_frame(0).unwrap();
        first.push(actual.data()[0]);
        for (i, pixel) in actual.data().iter().enumerate() {
            let reference = expected.data()[i / 3 * 8 + i % 3];
            for (c, (&value, target)) in pixel.iter().zip(reference).enumerate() {
                assert!(
                    (value - target).abs() < 1e-6,
                    "pixel {i}, channel {c}: {value} vs {target}"
                );
            }
        }
    }
    // The selected output transfer curve changes the color but never alpha.
    assert!(first[1][1] > first[0][1] + 0.01);
    assert_eq!(first[1][3], first[0][3]);
}

#[cfg(feature = "jpeg-xl-reference")]
fn animation(profile: &[bool], multiply: bool, high: bool, gray: bool) -> Vec<u8> {
    use dicos::{JpegXlAnimation, JpegXlBlend::*, JpegXlLayer};
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 2,
        ..Default::default()
    }];
    let planes = |[y, x, b]: [u32; 3]| {
        [
            GrayImage::new(3, 11, y),
            GrayImage::new(3, 11, x),
            GrayImage::new(3, 11, b),
            GrayImage::new(1, 3, 255),
        ]
    };
    let bg = planes([17, 1, 0]);
    let fg = planes(if high { [255, 150, 255] } else { [17, 1, 0] });
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let top = JpegXlLayer {
        planes: &fg,
        blend: if multiply {
            Multiply { clamp: true }
        } else {
            Over {
                alpha: 0,
                clamp: true,
            }
        },
        info: 1.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((3, 11), &[base, top], depth, &extras)
        .unwrap();
    let mut raw = codestream(&bytes).to_vec();
    let image = jxl_oxide::JxlImage::builder().read(raw.as_slice()).unwrap();
    let end = image.frame_offset(0).unwrap();
    let last = (0..end * 8)
        .rev()
        .find(|i| raw[i / 8] & (1 << (i % 8)) != 0)
        .unwrap();
    // XYB, explicit RGB or gray ICC, default tone mapping and transform.
    let prefix = (0..last - 5).map(|i| raw[i / 8] & (1 << (i % 8)) != 0);
    let mut out = pack_header(
        prefix
            .chain([true, false, true, gray, false, true, false, false, true])
            .chain(profile.iter().copied()),
    );
    // XYB omits do_ycbcr from each frame.
    for (i, len) in [(0, 5), (1, 6)] {
        let at = image.frame_offset(i).unwrap();
        let bits = u64::from_le_bytes(raw[at..at + 8].try_into().unwrap());
        assert_eq!(bits & 127, 8);
        let updated = (bits & 63) | ((bits >> 1) & !63);
        raw[at..at + len].copy_from_slice(&updated.to_le_bytes()[..len]);
    }
    out.extend_from_slice(&raw[end..]);
    out
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn xyb_icc_multiply() {
    let intent = RenderingIntent::Relative;
    let linear = EnumColourEncoding::srgb_linear(intent);
    let linear_bits = icc_bits(&icc::colour_encoding_to_icc(&linear));
    let source = |high| {
        JpegXlDecoder::new_checked(&animation(&linear_bits, false, high, false))
            .unwrap()
            .rgba_frame(0)
            .unwrap()
    };
    // The reference backend falls back to linear sRGB for both ICC profiles.
    let bg = source(false);
    let fg = source(true);
    assert!(fg.data()[0][0] < 0. && fg.data()[0][2] > 1.);
    for target in [
        linear,
        EnumColourEncoding::srgb(intent),
        EnumColourEncoding::gray_srgb(intent),
    ] {
        let profile = icc::colour_encoding_to_icc(&target);
        let bits = icc_bits(&profile);
        for (mul, high) in [(false, false), (false, true), (true, true)] {
            let bytes = animation(
                &bits,
                mul,
                high,
                target.colour_space == jxl_color::ColourSpace::Grey,
            );
            let primary = JpegXlDecoder::new_checked(&bytes).unwrap();
            assert_eq!(primary.original_icc(), Some(profile.as_slice()));
            let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
            assert_eq!(reference.data().len(), bg.data().len());
            for (i, pixel) in reference.data().iter().enumerate() {
                for (c, &sample) in pixel.iter().enumerate() {
                    let b = bg.data()[i][c];
                    let f = fg.data()[i][c];
                    let expected = if mul {
                        b * f.clamp(0., 1.)
                    } else if high {
                        f
                    } else {
                        b
                    };
                    assert!(
                        (sample - expected).abs() < 5e-5,
                        "{:?} multiply={mul} pixel {i} channel {c}: {sample} vs {expected}",
                        target.tf
                    );
                }
            }
        }
    }
}
