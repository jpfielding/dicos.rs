#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{transform_jpeg, DctOptions, DctTransform},
    jpeg_markers::{visit_markers, write_marker},
    transfer::JPEG_EXTENDED,
    GrayImage,
};

fn metadata(le: bool, w: u16, h: u16) -> Vec<u8> {
    let mut data = b"Exif\0\0".to_vec();
    data.extend(if le { b"II" } else { b"MM" });
    let s = |n: u16| if le { n.to_le_bytes() } else { n.to_be_bytes() };
    let l = |n: u32| if le { n.to_le_bytes() } else { n.to_be_bytes() };
    data.extend(s(42));
    data.extend(l(8));
    data.extend(s(2));
    for (tag, ty, value) in [
        (0x112, 3, [s(6), s(0)].concat()),
        (0x8769, 4, l(38).to_vec()),
        (0xa002, 3, [s(w), s(99)].concat()),
        (0xa003, 4, l(h.into()).to_vec()),
    ] {
        if tag == 0xa002 {
            data.extend(l(68));
            data.extend(s(2));
        }
        data.extend(s(tag));
        data.extend(s(ty));
        data.extend(l(1));
        data.extend(value);
    }
    data.extend(l(0));
    data.extend([0; 6]);
    data.extend(b"thumbnail");
    data
}

#[test]
fn resize_primary_exif_only() {
    let frame = DctOptions::new(8, 90)
        .encode_gray(&GrayImage::new(16, 8, 123u16), JPEG_EXTENDED)
        .unwrap();
    let transform = |body: &[u8], op| {
        let bytes = transform_jpeg(&write_marker(&frame, 0xe1, body).unwrap(), op).unwrap();
        let mut result = vec![];
        visit_markers(&bytes, |code, data| {
            if code == 0xe1 {
                result.extend_from_slice(data)
            }
        })
        .unwrap();
        result
    };
    for le in [true, false] {
        let original = metadata(le, 16, 8);
        assert_eq!(
            transform(&original, DctTransform::Rotate90),
            metadata(le, 8, 16)
        );
        let stale = metadata(le, 12, 13);
        assert_eq!(transform(&stale, DctTransform::Identity), stale);
        for n in 0..74 {
            assert_eq!(
                transform(&original[..n], DctTransform::Transpose),
                original[..n]
            );
        }
    }
}
