use dicos::{parse_dataset, transfer::*, write_dataset, Dataset, GrayImage, RgbImage64};

fn roundtrip(ds: &Dataset, uid: &str) -> Dataset {
    assert_eq!(ds.transfer_syntax().uid(), uid);
    let mut bytes = Vec::new();
    write_dataset(&mut bytes, ds, uid).unwrap();
    parse_dataset(bytes.as_slice(), uid).unwrap()
}

#[test]
fn wide_setters_select_native_syntax() {
    for uid in [IMPLICIT_VR_LITTLE_ENDIAN, EXPLICIT_VR_BIG_ENDIAN] {
        let mut ds = Dataset::new();
        for bits in [40, 48, 56, 64] {
            let max = u64::MAX >> (64 - bits);
            let gray = [0x0102030405, max].map(|v| GrayImage::new(1, 1, v));
            ds.set_gray64_frames_with_precision(&gray, bits, uid)
                .unwrap();
            let parsed = roundtrip(&ds, uid);
            for (i, frame) in gray.iter().enumerate() {
                assert_eq!(&parsed.gray64_frame(i).unwrap(), frame);
            }

            let signed = [GrayImage::new(1, 1, -0x0102030405i64)];
            ds.set_signed_gray64_frames_with_precision(&signed, bits, uid)
                .unwrap();
            assert_eq!(
                roundtrip(&ds, uid).gray64_frame(0).unwrap().data()[0] as i64,
                signed[0].data()[0]
            );

            let rgb = [RgbImage64::new(1, 1, [max, 0x0102030405, 0])];
            ds.set_rgb64_frames_with_precision(&rgb, bits, uid).unwrap();
            assert_eq!(roundtrip(&ds, uid).rgb64_frame(0).unwrap(), rgb[0]);
        }
    }
}
