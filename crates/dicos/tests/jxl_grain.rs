#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    img::Image, JpegXlDecoder, JpegXlGrain as Grain, JpegXlLossyModular, JpegXlPerceptual,
};

fn writer() -> JpegXlPerceptual {
    JpegXlPerceptual::new(85).unwrap()
}

#[test]
fn grain_flag_and_rendered_variation() {
    let image = Image::new(64, 48, [128u16; 3]);
    let encode = |mode| {
        let mut encoder = writer();
        if mode == Grain::Auto {
            encoder = encoder.with_progressive_passes(1).unwrap();
        }
        let data = encoder.with_grain(mode).unwrap().encode(&image, 8).unwrap();
        let parsed = jxl_oxide::JxlImage::builder()
            .read(data.as_slice())
            .unwrap();
        let noise = parsed.frame_header(0).unwrap().flags.noise();
        let decoded = JpegXlDecoder::new_checked(&data)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 48));
        assert!(decoded
            .data()
            .iter()
            .all(|p| p[3] == 1. && p.iter().all(|x| x.is_finite())));
        (noise, decoded)
    };
    let (noise, clean) = encode(Grain::Off);
    assert!(!noise);
    let (noise, grainy) = encode(Grain::Lut([0.1; 8]));
    assert!(noise);
    assert!(grainy.data().windows(2).any(|p| p[0] != p[1]));
    assert!(grainy
        .data()
        .iter()
        .zip(clean.data())
        .any(|(a, b)| (a[0] - b[0]).abs() > 0.001));
    assert!(encode(Grain::PhotonIso(6400.)).0);
    assert!(!encode(Grain::Auto).0);
    assert!(!encode(Grain::Measured(1.)).0);
}

#[test]
fn rejects_invalid_parameters_and_incompatible_coding_in_both_orders() {
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.1, 0.] {
        assert!(writer().with_grain(Grain::PhotonIso(value)).is_err());
        assert!(writer().with_grain(Grain::Measured(value)).is_err());
    }
    for value in [f32::NAN, f32::INFINITY, -0.1, 1.] {
        let mut lut = [0.; 8];
        lut[7] = value;
        assert!(writer().with_grain(Grain::Lut(lut)).is_err());
    }
    // Quality 100 still selects lossy VarDCT at distance 0.05.
    assert!(JpegXlPerceptual::new(100)
        .unwrap()
        .with_grain(Grain::Auto)
        .is_ok());
    let image = Image::new(16, 16, [100u16; 3]);
    let auto = writer().with_grain(Grain::Auto).unwrap();
    assert!(auto.encode(&image, 8).is_err());
    let dc = auto
        .with_progressive_passes(1)
        .unwrap()
        .with_progressive_dc(None)
        .unwrap();
    assert!(dc.encode(&image, 8).is_err());
    for mode in [JpegXlLossyModular::Auto, JpegXlLossyModular::Force] {
        assert!(writer()
            .with_lossy_modular(mode)
            .with_grain(Grain::Measured(1.))
            .is_err());
        let enc = writer()
            .with_grain(Grain::Measured(1.))
            .unwrap()
            .with_lossy_modular(mode);
        assert!(enc.encode(&image, 8).is_err());
        assert!(enc.with_grain(Grain::Off).is_ok());
    }
}

#[test]
fn measured_modes_emit_grain_on_noisy_flat_areas() {
    let mut state = 17u32;
    let pixels = (0..128 * 128)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let y = 124u16 + (state >> 29) as u16;
            [y, y + 1, y + 2]
        })
        .collect();
    let image = Image::from_data(128, 128, pixels).unwrap();
    for mode in [Grain::Measured(1.), Grain::Auto] {
        let data = JpegXlPerceptual::new(50)
            .unwrap()
            .with_progressive_passes(1)
            .unwrap()
            .with_grain(mode)
            .unwrap()
            .encode(&image, 8)
            .unwrap();
        let parsed = jxl_oxide::JxlImage::builder()
            .read(data.as_slice())
            .unwrap();
        assert!(parsed.frame_header(0).unwrap().flags.noise(), "{mode:?}");
        JpegXlDecoder::new_checked(&data)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
    }
}
