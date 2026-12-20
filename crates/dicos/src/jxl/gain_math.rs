//! Gain application in linear light. See libavif src/gainmap.c.
use super::{CodecError, JpegXlGainMapBundle};
use crate::img::Image;

// Map destination pixel centers to source centers, extending the edge samples.
fn axis(i: u32, src: u32, dst: u32) -> (u32, u32, f32) {
    let p = ((i as f64 + 0.5) * src as f64 / dst as f64 - 0.5).clamp(0., (src - 1) as f64);
    let lo = p as u32;
    (lo, (lo + 1).min(src - 1), p.fract() as f32)
}

pub(super) fn apply(
    base: &mut Image<[f32; 4]>,
    map: &Image<[f32; 4]>,
    metadata: &JpegXlGainMapBundle<'_>,
    stops: f32,
) -> Result<(), CodecError> {
    let m = metadata.iso_metadata()?.to_floats();
    let invalid =
        || CodecError::InvalidData("invalid JPEG XL gain map rendering parameters".into());
    if !stops.is_finite()
        || stops < 0.
        || map.width() == 0
        || map.height() == 0
        || (0..3).any(|c| m.gamma[c] <= 0. || m.min[c] > m.max[c])
    {
        return Err(invalid());
    }
    let span = m.alternate_hdr_headroom - m.base_hdr_headroom;
    if span == 0. {
        return Ok(());
    }
    let fraction = ((stops - m.base_hdr_headroom) / span).clamp(0., 1.);
    if fraction == 0. {
        return Ok(());
    }
    // ISO metadata carries the direction explicitly.
    let weight = if m.backward_direction {
        -fraction
    } else {
        fraction
    };
    let inv_gamma = m.gamma.map(f32::recip);
    let width = base.width();
    for y in 0..base.height() {
        let (top, bottom, fy) = axis(y, map.height(), base.height());
        for (x, pixel) in base.row_mut(y).iter_mut().enumerate() {
            let (left, right, fx) = axis(x as u32, map.width(), width);
            for (c, sample) in pixel[..3].iter_mut().enumerate() {
                let row = |j| {
                    let a = map.pixel(left, j)[c].clamp(0., 1.);
                    let b = map.pixel(right, j)[c].clamp(0., 1.);
                    (1. - fx) * a + fx * b
                };
                let value = (1. - fy) * row(top) + fy * row(bottom);
                let t = value.powf(inv_gamma[c]);
                let gain = (1. - t) * m.min[c] + t * m.max[c];
                *sample =
                    (*sample + m.base_offset[c]) * (gain * weight).exp2() - m.alternate_offset[c];
                if !sample.is_finite() {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{JpegXlGainMapFloats, JpegXlGainMapMetadata};

    fn render(
        m: JpegXlGainMapFloats,
        map: &Image<[f32; 4]>,
        stops: f32,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        let bytes = JpegXlGainMapMetadata::from_floats(&m)
            .unwrap()
            .to_metadata()
            .unwrap();
        let bundle = JpegXlGainMapBundle {
            metadata: &bytes,
            color_encoding: &[],
            compressed_icc: &[],
            codestream: &[],
        };
        let mut base = Image::new(3, 3, [0.75, 0.75, 0.75, 0.375]);
        apply(&mut base, map, &bundle, stops)?;
        Ok(base)
    }

    #[test]
    fn bilinear_before_gamma_and_channel_offsets() {
        let m = JpegXlGainMapFloats {
            alternate_hdr_headroom: 2.,
            max: [2., 4., 6.],
            gamma: [2.; 3],
            base_offset: [0.25; 3],
            alternate_offset: [0.125; 3],
            ..Default::default()
        };
        let mut map = Image::new(2, 2, [0.; 4]);
        map.set_pixel(1, 1, [1.; 4]);
        let out = render(m, &map, 3.).unwrap();
        assert_eq!(out.pixel(0, 0), [0.875, 0.875, 0.875, 0.375]);
        assert_eq!(out.pixel(1, 1), [1.875, 3.875, 7.875, 0.375]);
        assert_eq!(render(m, &map, 1.).unwrap().pixel(2, 2), out.pixel(1, 1));
        assert_eq!(render(m, &map, 0.).unwrap().pixel(1, 1)[0], 0.75);
        assert!(render(m, &map, f32::NAN).is_err());
    }

    #[test]
    fn backward_singleton() {
        let m = JpegXlGainMapFloats {
            base_hdr_headroom: 2.,
            backward_direction: true,
            max: [2.; 3],
            base_offset: [0.; 3],
            alternate_offset: [0.; 3],
            ..Default::default()
        };
        let map = Image::new(1, 1, [1.; 4]);
        assert_eq!(render(m, &map, 1.).unwrap().data(), &[[0.375; 4]; 9]);
    }
}
