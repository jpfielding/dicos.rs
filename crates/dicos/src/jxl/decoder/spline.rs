//! Draw Modular spline samples in the restored layer's coordinate system.
use super::{super::invalid, spline_path};
use crate::{CodecError, GrayImage};
use jxl_frame::data::Splines;

pub(super) fn apply(planes: &mut [GrayImage<f32>], splines: &Splines) -> Result<(), CodecError> {
    let [x, y, b] = planes else {
        return Err(invalid());
    };
    let w = x.width() as usize;
    let h = x.height() as usize;
    if [y.width(), b.width()] != [x.width(); 2] || [y.height(), b.height()] != [x.height(); 2] {
        return Err(invalid());
    }
    let mut channels = [x.data_mut(), y.data_mut(), b.data_mut()];
    // Bound both long paths with thin strokes and short paths with wide strokes.
    let mut samples_left = 1 << 22;
    let mut pixels_left: usize = 1 << 27;
    let q = splines.quant_adjust as f32 / 8.;
    let scale = if q < 0. { 1. - q } else { (1. + q).recip() };
    for curve in &splines.quant_splines {
        let path = spline_path::samples(&curve.quant_points, &mut samples_left)?;
        let length = path.len() as f32 - 2. + path.last().ok_or_else(invalid)?.2;
        if length <= 0. {
            continue;
        }
        let coeffs: [[f32; 4]; 32] = std::array::from_fn(|i| {
            let [x, y, b] = curve.xyb_dct.each_ref().map(|c| c[i] as f32);
            // Modular uses zero X correlation and unit B correlation with Y.
            [
                x * 0.0042,
                y * 0.075,
                b * 0.07 + y * 0.075,
                curve.sigma_dct[i] as f32 * 0.3333,
            ]
            .map(|v| v * scale)
        });
        for (i, (cx, cy, step)) in path.into_iter().enumerate() {
            let [x, y, b, sigma] = evaluate(&coeffs, (i as f32 / length).min(1.));
            if step <= 0. || !sigma.recip().is_finite() {
                continue;
            }
            let peak = x.abs().max(y.abs()).max(b.abs()).max(0.01) * step;
            let radius = sigma.abs()
                * (2. * (peak.ln() + 3. * std::f32::consts::LN_10))
                    .max(0.)
                    .sqrt();
            let bounds = |center: f32, size: usize| {
                let lo = (center - radius).round() as usize;
                let hi = ((center + radius).round() + 1.) as usize;
                lo.min(size)..hi.min(size)
            };
            let cols = bounds(cx, w);
            let rows = bounds(cy, h);
            pixels_left = pixels_left
                .checked_sub(cols.len() * rows.len())
                .ok_or_else(invalid)?;
            if cols.is_empty() {
                continue;
            }
            for row in rows {
                let dy = row as f32 - cy;
                for col in cols.clone() {
                    let dx = col as f32 - cx;
                    let d = (dx * dx + dy * dy).sqrt() * 0.5;
                    let half = std::f32::consts::FRAC_1_SQRT_2 * 0.5;
                    let delta = erf((d + half) / sigma) - erf((d - half) / sigma);
                    let weight = 0.25 * sigma * step * delta * delta;
                    for (dst, value) in channels.iter_mut().zip([x, y, b]) {
                        dst[row * w + col] += value * weight;
                    }
                }
            }
        }
    }
    Ok(())
}

// Four continuous inverse DCTs share the same basis at each arc position.
fn evaluate(coeffs: &[[f32; 4]; 32], position: f32) -> [f32; 4] {
    let mut result = coeffs[0];
    let angle = (31. * position + 0.5) * std::f32::consts::PI / 32.;
    for (k, values) in coeffs.iter().enumerate().skip(1) {
        let basis = std::f32::consts::SQRT_2 * (angle * k as f32).cos();
        for (v, c) in result.iter_mut().zip(values) {
            *v += c * basis;
        }
    }
    result
}

// Match the JPEG XL reference renderer's fourth-power erf approximation.
fn erf(x: f32) -> f32 {
    let a = x.abs();
    let p = (((0.077_739_44 * a + 0.000_205_260_02) * a + 0.232_120_22) * a + 0.277_820_8) * a + 1.;
    (1. - p.recip().powi(4)).copysign(x)
}

#[test]
fn varying_color_and_width() {
    let mut c = [[0.; 4]; 32];
    c[0] = [1., 2., 3., 4.];
    c[1] = [1., -1., 0., 2.];
    let first = evaluate(&c, 0.);
    let last = evaluate(&c, 1.);
    for i in 0..4 {
        assert!((first[i] + last[i] - 2. * c[0][i]).abs() < 1e-5);
    }
    assert!(first[0] > last[0] && first[3] > last[3]);
    assert!((erf(1.) - 0.8427).abs() < 0.001);
}

#[test]
fn stroke_clips_and_correlates_blue() {
    let mut curve = jxl_frame::data::QuantSpline::default();
    curve.quant_points.extend([(-2, 0), (3, 0)]);
    curve.xyb_dct[1][0] = 12;
    curve.sigma_dct[0] = 3;
    let splines = Splines {
        quant_adjust: 0,
        quant_splines: vec![curve],
    };
    let mut planes = vec![GrayImage::new(7, 7, 0.); 3];
    apply(&mut planes, &splines).unwrap();
    assert_eq!(planes[1], planes[2]);
    assert!(planes[1].data()[0] > 0.);
    assert_eq!(planes[1].data()[48], 0.);
    assert!(planes[0].data().iter().all(|v| *v == 0.));
}

#[cfg(all(feature = "jpeg-xl-reference-decode", feature = "jpeg-xl"))]
#[test]
#[ignore = "requires PYDICOM_FIXTURES/jxl/animation_spline.jxl"]
fn public_curves_in_modular_layers() {
    use jxl_oxide_common::Bundle;
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let source = std::fs::read(root.join("jxl/animation_spline.jxl")).unwrap();
    let animation = jxl_oxide::JxlImage::builder().read(&source[..]).unwrap();
    // The public animation is VarDCT. Transfer complete byte-aligned
    // spline payloads to an unfiltered Modular frame without re-encoding.
    let base =
        crate::encode_jpeg_xl_planar(&vec![GrayImage::new(256, 256, 32u16); 3], 8, &[]).unwrap();
    let image = jxl_oxide::JxlImage::builder().read(&base[..]).unwrap();
    let start = image.frame_offset(0).unwrap();
    let header = u32::from_le_bytes(base[start..start + 4].try_into().unwrap());
    assert_eq!(header & 63, 8);
    let mut checked = 0;
    for index in [24, 33, 43] {
        let frame = animation.frame(index).unwrap();
        let global = frame.data(jxl_frame::data::TocGroupKind::LfGlobal).unwrap();
        let mut reader = jxl_bitstream::Bitstream::new(global);
        Splines::parse(&mut reader, frame.header()).unwrap();
        assert_eq!(reader.num_read_bits() % 8, 0);
        let payload = &global[..reader.num_read_bits() / 8];
        let mut data = base.clone();
        let len = data.len() - start - 6 + payload.len();
        assert!(len < 1024);
        data[start..start + 4].copy_from_slice(&((header & !63) << 4 | 0x3d8).to_le_bytes());
        data[start + 4..start + 6].copy_from_slice(&((len as u16) << 2).to_le_bytes());
        data.splice(start + 6..start + 6, payload.iter().copied());
        let decoder = super::JpegXlDecoder::new_checked(&data).unwrap();
        let mut planes = vec![GrayImage::new(256, 256, 0.); 3];
        decoder.raw_layer(0, &mut planes).unwrap();
        let reference = crate::decode_jpeg_xl_rgba(&data, 0).unwrap();
        for (i, pixel) in reference.data().iter().enumerate() {
            for (plane, expected) in planes.iter().zip(pixel) {
                let actual = plane.data()[i];
                if (*expected - 32. / 255.).abs() > 0.01 {
                    checked += 1;
                }
                assert!(
                    (actual - expected).abs() < 1e-4,
                    "frame {index} pixel {i}: {actual} vs {expected}"
                );
            }
        }
    }
    assert!(checked > 100);
}
