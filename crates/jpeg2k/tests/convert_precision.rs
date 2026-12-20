use jpeg2k::{ComponentPlane, PlanarImage, Precision::*};

fn row<T>(precision: u8, signed: bool, samples: Vec<T>) -> PlanarImage<T> {
    let width = samples.len() as u32;
    PlanarImage {
        width,
        height: 1,
        origin: (2, 4),
        components: vec![ComponentPlane {
            width,
            height: 1,
            sampling: (1, 1),
            precision,
            signed,
            samples,
        }],
    }
}

#[test]
fn mixed_grids_and_repeated_last_mode() {
    let mut image = row(8, false, vec![0u16, 1, 127, 128, 254, 255]);
    for signed in [true, false] {
        image.components.push(ComponentPlane {
            width: 3,
            height: 1,
            sampling: (2, 1),
            precision: 8,
            signed,
            samples: if signed {
                vec![0xff80, 0xffff, 127]
            } else {
                vec![0, 15, 255]
            },
        });
    }
    let mut expected = image.clone();
    expected.components[0].precision = 12;
    expected.components[0].samples = vec![0, 16, 2039, 2055, 4078, 4095];
    expected.components[1].precision = 4;
    expected.components[1].samples = vec![0xfff8, 0xffff, 7];
    expected.components[2].precision = 4;
    expected.components[2].samples = vec![0, 15, 15];
    image.convert_precision(&[Scale(12), Clip(4)]).unwrap();
    assert_eq!(image, expected);
    image
        .convert_precision(&[Keep, Clip(0), Scale(0), Scale(255)])
        .unwrap();
    assert_eq!(image, expected);
}

#[test]
fn signed_shift_and_unsigned_clip_are_distinct() {
    let mut image = row(4, true, vec![(-8i32) as u32, u32::MAX, 0, 7]);
    image.convert_precision(&[Scale(32)]).unwrap();
    assert_eq!(
        image.components[0].samples,
        [0x80000000, 0xf0000000, 0, 0x70000000]
    );
    image.convert_precision(&[Scale(1)]).unwrap();
    assert_eq!(image.components[0].samples, [u32::MAX, u32::MAX, 0, 0]);
    let mut image = row(32, false, vec![0u32, 1, u32::MAX]);
    image.convert_precision(&[Clip(1)]).unwrap();
    image.convert_precision(&[Clip(32)]).unwrap();
    assert_eq!(image.components[0].samples, [0, 1, 1]);
}

#[test]
fn scaling_at_38_bits_uses_wide_intermediates() {
    let mut image = row(37, false, vec![0u64, (1 << 36) + 11, (1 << 37) - 1]);
    image.convert_precision(&[Scale(38)]).unwrap();
    assert_eq!(image.components[0].precision, 38);
    assert_eq!(
        image.components[0].samples,
        [0, 137438953494, (1 << 38) - 1]
    );
    image.convert_precision(&[Scale(1)]).unwrap();
    assert_eq!(image.components[0].samples, [0, 1, 1]);
    let mut signed = row(38, true, vec![(-3i64) as u64, 3]);
    signed.convert_precision(&[Scale(37)]).unwrap();
    assert_eq!(signed.components[0].samples, [(-2i64) as u64, 1]);
}

#[test]
fn invalid_inputs_leave_every_plane_unchanged() {
    let mut image = row(8, false, vec![100u16]);
    image.components.push(image.components[0].clone());
    for modes in [&[][..], &[Scale(12), Clip(17)], &[Clip(1), Scale(255)]] {
        let original = image.clone();
        assert!(image.convert_precision(modes).is_err());
        assert_eq!(image, original);
    }
    for (precision, signed, sample) in [
        (0, false, 0),
        (17, false, 0),
        (8, false, 256),
        (8, true, 128),
        (8, true, 0xff7f),
    ] {
        let p = &mut image.components[1];
        p.precision = precision;
        p.signed = signed;
        p.samples[0] = sample;
        let original = image.clone();
        assert!(image.convert_precision(&[Scale(16)]).is_err());
        assert_eq!(image, original);
    }
    let mut wide = row(38, false, vec![0u64]);
    assert!(wide.convert_precision(&[Scale(39)]).is_err());
}
