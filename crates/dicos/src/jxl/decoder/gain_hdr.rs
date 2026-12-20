//! Recover display light without tone mapping or clipping highlights.
use super::{CodecError, Image};
use jxl_color::{AsIlluminant, AsPrimaries, ColourSpace, EnumColourEncoding, TransferFunction};

const WHITE: f32 = 203.;

// ST 2084 EOTF. Use double precision for the small denominator near white.
fn pq(v: f32) -> f32 {
    let p = f64::from(v.abs()).powf(32. / 2523.);
    let ratio = (p - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * p);
    (ratio.powf(16384. / 2610.) as f32 * (10000. / WHITE)).copysign(v)
}

fn hlg_scene(v: f32) -> f32 {
    let x = v.abs();
    let light = if x <= 0.5 {
        x * x / 3.
    } else {
        (((x - 0.5599107) / 0.17883277).exp() + 0.28466892) / 12.
    };
    light.copysign(v)
}

// Barycentric weights of the white point in xy, scaled to the Y row of RGB→XYZ.
fn luminance(source: &EnumColourEncoding) -> [f32; 3] {
    if source.colour_space == ColourSpace::Grey {
        return [1., 0., 0.];
    }
    let [r, g, b] = source.primaries.as_primaries();
    let w = source.white_point.as_illuminant();
    let area = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let scale = area(r, g, b) * w[1];
    [
        area(w, g, b) * r[1],
        area(r, w, b) * g[1],
        area(r, g, w) * b[1],
    ]
    .map(|v| v / scale)
}

pub(super) fn linearize(
    pixels: &mut Image<[f32; 4]>,
    source: &EnumColourEncoding,
    peak: f32,
) -> Result<(), CodecError> {
    let invalid = || CodecError::InvalidData("invalid JPEG XL HDR gain map base".into());
    match source.tf {
        TransferFunction::Pq => {
            for p in pixels.data_mut() {
                for c in &mut p[..3] {
                    *c = pq(*c);
                    if !c.is_finite() {
                        return Err(invalid());
                    }
                }
            }
        }
        TransferFunction::Hlg => {
            let [r, g, b] = luminance(source);
            if !peak.is_finite() || peak <= 0. || ![r, g, b].iter().all(|v| v.is_finite()) {
                return Err(invalid());
            }
            // Match jxl-color's HLG OOTF. Apply a common multiplier to retain chromaticity.
            let gamma = 1.2 * 1.111f32.powf((peak / 1000.).log2());
            for p in pixels.data_mut() {
                let [x, y, z] = [p[0], p[1], p[2]].map(hlg_scene);
                let luma = r * x + g * y + b * z;
                let factor = if luma == 0. {
                    0.
                } else {
                    luma.abs().powf(gamma - 1.) * (peak / WHITE)
                };
                for (dst, v) in p[..3].iter_mut().zip([x, y, z]) {
                    *dst = v * factor;
                    if !dst.is_finite() {
                        return Err(invalid());
                    }
                }
            }
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jxl_color::RenderingIntent;

    #[test]
    fn pq_absolute_nits_ignore_nominal_peak() {
        let source = EnumColourEncoding::bt2100_pq(RenderingIntent::Relative);
        let mut image = Image::new(1, 1, [0.5080784, 0.7518271, 1., 0.375]);
        linearize(&mut image, &source, 500.).unwrap();
        let p = image.data()[0];
        for (v, nits) in p.iter().zip([100., 1000., 10000.]) {
            assert!((v * WHITE - nits).abs() < 0.01);
        }
        assert_eq!(p[3], 0.375);
    }

    #[test]
    fn hlg_reference_white_red_and_black() {
        let mut source = EnumColourEncoding::bt2100_pq(RenderingIntent::Relative);
        source.tf = TransferFunction::Hlg;
        let mut image = Image::from_data(
            3,
            1,
            vec![[0.75, 0.75, 0.75, 1.], [1., 0., 0., 0.25], [0.; 4]],
        )
        .unwrap();
        linearize(&mut image, &source, 1000.).unwrap();
        assert!((image.data()[0][1] * WHITE - 203.15).abs() < 0.1);
        assert!((image.data()[1][0] * WHITE - 1000. * 0.2627f32.powf(0.2)).abs() < 0.1);
        assert_eq!(image.data()[1][3], 0.25);
        assert_eq!(image.data()[2], [0.; 4]);
        assert!(linearize(&mut image, &source, 0.).is_err());
    }
}
