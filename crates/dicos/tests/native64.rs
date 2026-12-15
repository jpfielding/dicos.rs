use dicos::{
    parse_dataset, parse_dicos, tag, transfer::*, write_dataset, write_dicos, Dataset,
    DicosStorage, GrayImage, RgbImage64, Vr,
};

fn roundtrip(ds: &Dataset) -> Dataset {
    let mut bytes = Vec::new();
    write_dicos(&mut bytes, ds).unwrap();
    parse_dicos(bytes.as_slice()).unwrap()
}

#[test]
fn wide_integer_storage() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.123", "2.25.456")
        .unwrap();
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        ENCAPSULATED_UNCOMPRESSED,
        DEFLATED_IMAGE_FRAME,
    ] {
        for bits in 33..=64 {
            let max = u64::MAX >> (64 - bits);
            let mid = 1u64 << (bits - 1);
            let gray = [0, 1].map(|v| GrayImage::from_data(3, 1, vec![v, mid, max]).unwrap());
            ds.set_gray64_frames_with_precision(&gray, bits, uid)
                .unwrap();
            let parsed = roundtrip(&ds);
            assert_eq!(parsed.bits_allocated(), Some(bits.next_multiple_of(8)));
            assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(bits));
            for (i, f) in gray.iter().enumerate() {
                assert_eq!(&parsed.gray64_frame(i).unwrap(), f);
            }
            let signed = [-1, 0].map(|v| {
                GrayImage::from_data(3, 1, vec![-(mid as i128) as i64, v, (mid - 1) as i64])
                    .unwrap()
            });
            ds.set_signed_gray64_frames_with_precision(&signed, bits, uid)
                .unwrap();
            let parsed = roundtrip(&ds);
            for (i, f) in signed.iter().enumerate() {
                assert!(parsed
                    .gray64_frame(i)
                    .unwrap()
                    .data()
                    .iter()
                    .map(|&v| v as i64)
                    .eq(f.data().iter().copied()));
            }
            let rgb = [0, 1].map(|v| RgbImage64::new(1, 1, [v, mid, max]));
            ds.set_rgb64_frames_with_precision(&rgb, bits, uid).unwrap();
            let parsed = roundtrip(&ds);
            for (i, f) in rgb.iter().enumerate() {
                assert_eq!(&parsed.rgb64_frame(i).unwrap(), f);
            }
        }
    }
}

#[test]
fn native_words_cross_frames_and_pad_only_at_end() {
    for width in 5..=8 {
        let frames: Vec<_> = (1..=3 * width as u8)
            .collect::<Vec<_>>()
            .chunks_exact(width)
            .map(|chunk| {
                let mut cell = [0; 8];
                cell[..width].copy_from_slice(chunk);
                GrayImage::new(1, 1, u64::from_le_bytes(cell))
            })
            .collect();
        for count in 1..=3 {
            let mut ds = Dataset::new();
            ds.set_gray64_frames_with_precision(
                &frames[..count],
                width as u16 * 8,
                EXPLICIT_VR_LITTLE_ENDIAN,
            )
            .unwrap();
            for uid in [
                IMPLICIT_VR_LITTLE_ENDIAN,
                EXPLICIT_VR_LITTLE_ENDIAN,
                EXPLICIT_VR_BIG_ENDIAN,
            ] {
                let mut bytes = Vec::new();
                write_dataset(&mut bytes, &ds, uid).unwrap();
                let mut expected: Vec<u8> = (1..=(width * count) as u8).collect();
                if expected.len() % 2 != 0 {
                    expected.push(0);
                }
                if uid == EXPLICIT_VR_BIG_ENDIAN {
                    for pair in expected.chunks_exact_mut(2) {
                        pair.reverse();
                    }
                }
                assert!(bytes.ends_with(&expected), "{uid} {width} {count}");
                let decoded = parse_dataset(bytes.as_slice(), uid).unwrap();
                for (i, frame) in frames[..count].iter().enumerate() {
                    assert_eq!(&decoded.gray64_frame(i).unwrap(), frame);
                }
            }
        }
    }
}

#[test]
fn wide_layout_and_range_checks() {
    let mut ds = Dataset::new();
    let uid = EXPLICIT_VR_LITTLE_ENDIAN;
    ds.set_rgb64_frames(
        &[RgbImage64::from_data(2, 1, vec![[1, 4, 2], [5, 3, 6]]).unwrap()],
        uid,
    )
    .unwrap();
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    assert_eq!(ds.rgb64_frame(0).unwrap().data(), &[[1, 2, 3], [4, 5, 6]]);
    assert!(ds.gray64_frame(0).is_err());
    assert!(ds.rgb64_frame(1).is_err());
    assert!(ds.rgb64_frame_reduced(0, 1).is_err());
    for bits in [32, 33, 63, 65] {
        assert!(ds
            .set_gray64_frames_with_precision(&[GrayImage::new(1, 1, u64::MAX)], bits, uid)
            .is_err());
        assert!(ds
            .set_signed_gray64_frames_with_precision(&[GrayImage::new(1, 1, i64::MIN)], bits, uid)
            .is_err());
        assert!(ds
            .set_rgb64_frames_with_precision(&[RgbImage64::new(1, 1, [0, 0, u64::MAX])], bits, uid)
            .is_err());
    }
    assert_eq!(ds.rgb64_frame(0).unwrap().data(), &[[1, 2, 3], [4, 5, 6]]);
    ds.set_gray64_frames_with_precision(&[GrayImage::new(1, 1, (1 << 39) | 127)], 40, uid)
        .unwrap();
    ds.put_u16(tag::BITS_STORED, Vr::US, 33);
    ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
    assert_eq!(ds.gray64_frame(0).unwrap().data()[0] as i64, -(1 << 32));
    ds.put_u16(tag::HIGH_BIT, Vr::US, 40);
    assert!(ds.gray64_frame(0).is_err());
}

#[test]
fn modality_preserves_sign_at_extremes() {
    let mut ds = Dataset::new();
    let uid = EXPLICIT_VR_LITTLE_ENDIAN;
    ds.set_gray64_frames(&[GrayImage::new(1, 1, u64::MAX)], uid)
        .unwrap();
    assert_eq!(ds.modality_frame(0).unwrap().data(), &[u64::MAX as f64]);
    ds.set_signed_gray64_frames(&[GrayImage::new(1, 1, i64::MIN)], uid)
        .unwrap();
    assert_eq!(ds.modality_frame(0).unwrap().data(), &[i64::MIN as f64]);
}

#[cfg(feature = "icc")]
#[test]
fn full_width_srgb_scaling() {
    let mut ds = Dataset::new();
    ds.set_rgb64_frames(
        &[RgbImage64::new(1, 1, [0, 1 << 63, u64::MAX])],
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.put_string(tag::COLOR_SPACE, Vr::CS, "SRGB");
    assert_eq!(ds.srgb_frame(0).unwrap().data(), &[[0, 32768, 65535]]);
}

#[test]
fn checked_writer_rejects_lost_bits_before_output() {
    use dicos::{Element, PixelData, Value};
    for bits in [24, 40, 56] {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.123", "2.25.456")
            .unwrap();
        if bits == 24 {
            ds.set_gray24_frames(&[GrayImage::new(1, 1, 0)], bits, EXPLICIT_VR_LITTLE_ENDIAN)
                .unwrap();
        } else {
            ds.set_gray64_frames_with_precision(
                &[GrayImage::new(1, 1, 0)],
                bits,
                EXPLICIT_VR_LITTLE_ENDIAN,
            )
            .unwrap();
        }
        ds.validate_dicos_file().unwrap();
        let mut words = vec![0; usize::from(bits / 16)];
        words.push(256);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::PixelData(PixelData::native_single(words)),
        ));
        let mut bytes = Vec::new();
        assert!(write_dicos(&mut bytes, &ds).is_err());
        assert!(bytes.is_empty());
    }
}
