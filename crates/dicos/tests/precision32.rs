use dicos::{tag, transfer::*, Dataset, GrayImage, RgbImage32};

fn round_trip(ds: &Dataset, bits: u16) -> Dataset {
    let mut data = Vec::new();
    dicos::write(&mut data, ds).unwrap();
    let parsed = dicos::parse(data.as_slice()).unwrap();
    assert_eq!(parsed.get_u16(tag::BITS_STORED), Some(bits));
    assert_eq!(parsed.bits_allocated(), Some(bits.next_multiple_of(8)));
    assert_eq!(parsed.get_u16(tag::HIGH_BIT), Some(bits - 1));
    parsed
}

#[test]
fn wide_integer_precision() {
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        ENCAPSULATED_UNCOMPRESSED,
        DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "htj2k")]
        HTJ2K_LOSSLESS,
        #[cfg(feature = "htj2k")]
        HTJ2K_LOSSLESS_RPCL,
        #[cfg(feature = "htj2k")]
        HTJ2K,
        #[cfg(feature = "jpeg2k")]
        JPEG_2000_LOSSLESS,
        #[cfg(feature = "rle")]
        RLE_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        for bits in 17..=32 {
            if bits <= 24 && uid == RLE_LOSSLESS {
                continue;
            }
            let max = u32::MAX >> (32 - bits);
            let image = GrayImage::from_data(3, 1, vec![0, max / 2, max]).unwrap();
            ds.set_gray32_frames_with_precision(std::slice::from_ref(&image), bits, uid)
                .unwrap();
            assert_eq!(
                round_trip(&ds, bits).gray32_frame(0).unwrap(),
                image,
                "{uid} {bits}"
            );
            let signed =
                GrayImage::from_data(3, 1, vec![!((max >> 1) as i32), -1, (max >> 1) as i32])
                    .unwrap();
            ds.set_signed_gray32_frames_with_precision(std::slice::from_ref(&signed), bits, uid)
                .unwrap();
            assert!(
                round_trip(&ds, bits)
                    .gray32_frame(0)
                    .unwrap()
                    .data()
                    .iter()
                    .map(|&x| x as i32)
                    .eq(signed.data().iter().copied()),
                "{uid} {bits}"
            );
            let rgb = RgbImage32::new(3, 1, [max, 0, max / 2]);
            ds.set_rgb32_frames_with_precision(std::slice::from_ref(&rgb), bits, uid)
                .unwrap();
            assert_eq!(
                round_trip(&ds, bits).rgb32_frame(0).unwrap(),
                rgb,
                "{uid} {bits}"
            );
        }
    }
}

#[test]
fn reject_out_of_range() {
    let mut ds = Dataset::new();
    let uid = EXPLICIT_VR_LITTLE_ENDIAN;
    assert!(ds
        .set_gray32_frames_with_precision(&[GrayImage::new(2, 1, 1 << 27)], 27, uid)
        .is_err());
    assert!(ds
        .set_signed_gray32_frames_with_precision(&[GrayImage::new(2, 1, -(1 << 26) - 1)], 27, uid)
        .is_err());
    assert!(ds
        .set_rgb32_frames_with_precision(&[RgbImage32::new(2, 1, [0, 0, 1 << 27])], 27, uid)
        .is_err());
    for bits in [0, 16, 33, u16::MAX] {
        assert!(ds
            .set_rgb32_frames_with_precision(&[RgbImage32::new(1, 1, [0; 3])], bits, uid)
            .is_err());
    }
    assert_eq!(ds, Dataset::new());
}
