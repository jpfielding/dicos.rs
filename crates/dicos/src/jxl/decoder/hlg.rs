//! Gray HLG for jxl-color 0.11, whose HLG operator requires three channels.
use super::*;
use jxl_color::{
    ColorTransform, EnumColourEncoding, OpsinInverseMatrix, RenderingIntent, ToneMapping,
    TransferFunction,
};
use jxl_oxide::image::ImageMetadata;
use jxl_oxide_common::BundleDefault;

pub(super) fn convert(
    planes: &mut [Image<f32>],
    metadata: &ImageMetadata,
    target: &EnumColourEncoding,
) -> Result<(), CodecError> {
    let [x, y, b, ..] = planes else {
        return Err(super::super::invalid());
    };
    let size = (x.width(), x.height());
    if (y.width(), y.height()) != size || (b.width(), b.height()) != size || x.data().is_empty() {
        return Err(super::super::invalid());
    }
    let peak = metadata.tone_mapping.intensity_target;
    if !peak.is_finite() || peak <= 0. {
        return Err(super::super::invalid());
    }

    // A linear target normally triggers HDR-to-SDR tone mapping above 255 nits.
    // Fold the XYB intensity scale into the inverse matrix instead, preserving
    // the input to gamut mapping and white-point adaptation at every peak.
    let mut linear = target.clone();
    linear.tf = TransferFunction::Linear;
    let mut opsin = OpsinInverseMatrix::default_with_context(());
    opsin.opsin_bias = metadata.opsin_inverse_matrix.opsin_bias;
    opsin.inv_mat = metadata
        .opsin_inverse_matrix
        .inv_mat
        .map(|row| row.map(|v| v * (255. / peak)));
    let transform = ColorTransform::xyb_to_enum(
        RenderingIntent::Perceptual,
        &linear,
        &opsin,
        &ToneMapping::default_with_context(()),
    )
    .map_err(|e| backend(Box::new(e)))?;
    let count = transform
        .run(&mut [x.data_mut(), y.data_mut(), b.data_mut()])
        .map_err(|e| backend(Box::new(e)))?;
    if count != 1 {
        return Err(super::super::invalid());
    }

    // For gray, inverse OOTF is a single power. Avoid 0 * infinity at black.
    let gamma = if (295.0..=305.0).contains(&peak) {
        1.
    } else {
        1.2f32 * 1.111f32.powf((peak / 1000.).log2())
    };
    for sample in x.data_mut() {
        let scene = sample.abs().powf(gamma.recip());
        *sample = if scene <= 1. / 12. {
            (3. * scene).sqrt()
        } else {
            0.17883277 * scene.mul_add(12., -0.28466892).ln() + 0.5599107
        }
        .copysign(*sample);
    }
    y.data_mut().copy_from_slice(x.data());
    b.data_mut().copy_from_slice(x.data());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_hlg_matches_neutral_rgb_at_multiple_peaks() {
        let mut metadata = ImageMetadata::default_with_context(());
        metadata.opsin_inverse_matrix.inv_mat = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        metadata.opsin_inverse_matrix.opsin_bias = [0.; 3];
        let mut gray = EnumColourEncoding::gray_srgb(RenderingIntent::Perceptual);
        gray.tf = TransferFunction::Hlg;
        let mut rgb = EnumColourEncoding::srgb_linear(RenderingIntent::Perceptual);
        rgb.tf = TransferFunction::Hlg;
        for peak in [255., 300., 1000.] {
            metadata.tone_mapping.intensity_target = peak;
            let reference = ColorTransform::xyb_to_enum(
                RenderingIntent::Perceptual,
                &rgb,
                &metadata.opsin_inverse_matrix,
                &metadata.tone_mapping,
            )
            .unwrap();
            for value in [0., 0.2, 0.9] {
                let mut planes = [0., value, value, 0.125].map(|v| Image::new(1, 1, v));
                convert(&mut planes, &metadata, &gray).unwrap();
                let mut expected = [0.];
                if value > 0. {
                    reference
                        .run(&mut [&mut expected, &mut [value], &mut [value]])
                        .unwrap();
                }
                assert!((planes[0].data()[0] - expected[0]).abs() < 1e-5);
                assert_eq!(planes[0], planes[1]);
                assert_eq!(planes[0], planes[2]);
                assert_eq!(planes[3].data(), &[0.125]);
            }
        }
    }
}
