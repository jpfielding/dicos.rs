#![cfg(feature = "jpeg-xl-encode")]
use dicos::JpegXlDecoder;
use jxl_bitstream::Bitstream;
use jxl_frame::header::{Encoding, FrameFlags, Passes};
use jxl_oxide_common::Bundle;

fn unpack(bytes: &[u8], len: usize) -> Vec<u8> {
    (0..len).map(|i| bytes[i / 8] >> (i % 8) & 1).collect()
}

fn append(out: &mut Vec<u8>, bits: &[u8]) {
    out.extend(
        bits.chunks(8)
            .map(|chunk| chunk.iter().rev().fold(0u8, |v, bit| v * 2 + bit)),
    );
}

fn animation(add: bool) -> Vec<u8> {
    encode_animation(add, jixel::ColorEncoding::bt2020_hlg(), false)
}

// jixel emits stills. Add only the animation timing and reference fields,
// preserving both VarDCT payloads and their byte-aligned TOC sizes.
fn encode_animation(add: bool, encoding: jixel::ColorEncoding, rgb: bool) -> Vec<u8> {
    let config = jixel::EncodeConfig::default()
        .with_quality(98.)
        .with_color_encoding(encoding)
        .with_intensity_target(1000.);
    let mut out = Vec::new();
    for last in [false, true] {
        let values: Vec<u8> = (0..32 * 16)
            .map(|i| 48 + 5 * (i % 32) as u8 + if last { 32 } else { 0 })
            .collect();
        let data = if rgb {
            let colors: Vec<_> = values.iter().flat_map(|&v| [v, v + 3, v - 4]).collect();
            jixel::encode_image(&colors, 32, 16, &config).unwrap()
        } else {
            jixel::encode_image_gray(&values, 32, 16, &config).unwrap()
        };
        let mut bits = Bitstream::new(&data);
        let image = jxl_oxide::ImageHeader::parse(&mut bits, ()).unwrap();
        assert!(image.metadata.xyb_encoded);
        assert_eq!(image.metadata.grayscale(), !rgb);
        assert_eq!(image.metadata.tone_mapping.intensity_target, 1000.);
        if !last {
            let mut header = unpack(&data, bits.num_read_bits());
            // Signature (16), full size fields (26), metadata flags,
            // orientation, intrinsic size flag and preview flag (7).
            assert_eq!(header[49], 0);
            header[49] = 1;
            // 100 ticks per second, infinite looping, no timecodes.
            header.splice(50..50, [0; 7]);
            append(&mut out, &header);
        }
        let frame = &data[bits.num_read_bits().div_ceil(8)..];
        let mut bits = Bitstream::new(frame);
        let header = jxl_frame::FrameHeader::parse(&mut bits, &image).unwrap();
        assert_eq!(header.encoding, Encoding::VarDct);
        assert!(header.is_last && header.resets_canvas);
        assert!(!bits.read_bool().unwrap()); // no TOC permutation
        let mut fields = unpack(frame, bits.num_read_bits());
        let payload = &frame[fields.len().div_ceil(8)..];
        let mut bits = Bitstream::new(frame);
        assert_eq!(bits.read_bits(4).unwrap(), 0); // regular VarDCT
        assert!(!FrameFlags::parse(&mut bits, ()).unwrap().use_lf_frame());
        bits.skip_bits(8).unwrap(); // upsampling and XYB quantization scales
        Passes::parse(&mut bits, ()).unwrap();
        assert_eq!(bits.read_bits(3).unwrap(), 0); // full canvas Replace
        let pos = bits.num_read_bits();
        assert_eq!(fields[pos], 1);
        // One tick, then is_last.
        fields.splice(pos..=pos, [1, 0, u8::from(last)]);
        if add && last {
            // Add, with slot one as the source.
            fields.splice(pos - 2..pos, [1, 0, 1, 0]);
        } else if add {
            // Save in slot one after converting to the blending space.
            fields.splice(pos + 3..pos + 3, [1, 0, 0]);
        } else if !last {
            fields.splice(pos + 3..pos + 3, [0, 0]);
        }
        append(&mut out, &fields);
        out.extend_from_slice(payload);
    }
    out
}

#[cfg(not(feature = "jpeg-xl-reference"))]
#[test]
fn gray_animation_requires_reference_backend() {
    assert!(matches!(
        JpegXlDecoder::new_checked(&animation(false)),
        Err(dicos::CodecError::Unsupported(_))
    ));
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn gray_hlg_vardct_animation() {
    let data = animation(false);
    let reference = [0, 1].map(|i| dicos::decode_jpeg_xl_rgba(&data, i).unwrap());
    assert!(reference[1].data()[0][0] > reference[0].data()[0][0] + 0.1);
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.frame_count(), 2);
    for (i, expected) in reference.iter().enumerate() {
        assert_eq!(decoder.duration_ticks(i), Some(1));
        let planes = decoder.planar_frame(i).unwrap();
        assert_eq!(planes.len(), 1);
        let rgba = decoder.rgba_frame(i).unwrap();
        assert_eq!(rgba.data().len(), 32 * 16);
        assert_eq!(planes[0].data().len(), 32 * 16);
        for (index, ((&gray, pixel), sample)) in planes[0]
            .data()
            .iter()
            .zip(rgba.data())
            .zip(expected.data())
            .enumerate()
        {
            assert_eq!(*pixel, [gray, gray, gray, 1.]);
            assert!((gray - sample[0]).abs() < 0.001);
            let source = (48 + 5 * (index % 32) + i * 32) as f32 / 255.;
            assert!((gray - source).abs() < 0.03);
        }
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn additive_gray_hlg_preserves_highlights() {
    let independent = JpegXlDecoder::new_checked(&animation(false)).unwrap();
    let first = independent.planar_frame(0).unwrap();
    let second = independent.planar_frame(1).unwrap();
    let blended = JpegXlDecoder::new_checked(&animation(true)).unwrap();
    let result = blended.planar_frame(1).unwrap();
    assert!(result[0].data().iter().any(|&v| v > 1.));
    for ((a, b), v) in first[0]
        .data()
        .iter()
        .zip(second[0].data())
        .zip(result[0].data())
    {
        assert!((a + b - v).abs() < 1e-5, "{a} + {b} vs {v}");
    }
    assert!(blended.planar_frame(2).is_err());
}

#[cfg(feature = "jpeg-xl-reference")]
fn check_pq_highlights(rgb: bool, add: bool) {
    let data = encode_animation(add, jixel::ColorEncoding::bt2020_pq(), rgb);
    let reference = dicos::decode_jpeg_xl_frames(&data, 0..2).unwrap();
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.frame_count(), 2);
    for (frame, expected) in reference.iter().enumerate() {
        let planes = decoder.planar_frame(frame).unwrap();
        assert_eq!(planes.len(), if rgb { 3 } else { 1 });
        let rgba = decoder.rgba_frame(frame).unwrap();
        assert_eq!(rgba.data().len(), 32 * 16);
        // A 1000-nit white maps to PQ code ~0.752. The rightmost
        // column is brighter even before addition of the two layers.
        let threshold = if frame == 1 && add { 1.5 } else { 0.77 };
        assert!(
            expected.rgba.data()[31][0] > threshold,
            "{:?}",
            expected.rgba.data()[31]
        );
        for (index, pixel) in expected.rgba.data().iter().enumerate() {
            for c in 0..3 {
                let v = planes[c % planes.len()].data()[index];
                assert!(
                    (v - pixel[c]).abs() < 0.001,
                    "rgb={rgb} add={add} frame={frame} sample={index}/{c}: {v} vs {}",
                    pixel[c]
                );
                assert_eq!(rgba.data()[index][c], v);
            }
            assert_eq!(rgba.data()[index][3], 1.);
        }
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn gray_pq_replacement_preserves_highlights() {
    check_pq_highlights(false, false);
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn gray_pq_addition_preserves_highlights() {
    check_pq_highlights(false, true);
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn rgb_pq_replacement_preserves_highlights() {
    check_pq_highlights(true, false);
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn rgb_pq_addition_preserves_highlights() {
    check_pq_highlights(true, true);
}
