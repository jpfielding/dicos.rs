//! Transform reconstructed XYB samples to the declared blending space.
use super::*;
use jxl_color::{
    ColorTransform, ColourSpace, EnumColourEncoding, RenderingIntent, TransferFunction,
};
use jxl_oxide::image::ImageMetadata;

pub(super) fn supported(target: &EnumColourEncoding) -> bool {
    matches!(target.colour_space, ColourSpace::Grey | ColourSpace::Rgb)
        && target.tf != TransferFunction::Unknown
}

// Modular stores Y, X and B−Y. As in libjxl's MultiplySum, add the
// integer residual before converting and applying the blue scale.
pub(super) fn dequantize(
    [y, x, delta]: [&[i32]; 3],
    width: u32,
    height: u32,
    scale: &jxl_vardct::LfChannelDequantization,
) -> Result<Vec<Image<f32>>, CodecError> {
    let plane = |data| Image::from_data(width, height, data).ok_or_else(super::super::invalid);
    let scaled = |samples: &[i32], multiplier| {
        plane(samples.iter().map(|&v| v as f32 * multiplier).collect())
    };
    let blue = delta
        .iter()
        .zip(y)
        .map(|(&b, &v)| b.wrapping_add(v) as f32 * scale.m_b_lf_unscaled());
    Ok(vec![
        scaled(x, scale.m_x_lf_unscaled())?,
        scaled(y, scale.m_y_lf_unscaled())?,
        plane(blue.collect())?,
    ])
}

pub(super) fn convert(
    planes: &mut [Image<f32>],
    metadata: &ImageMetadata,
    target: &EnumColourEncoding,
) -> Result<(), CodecError> {
    if gray_hlg(target) {
        return hlg::convert(planes, metadata, target);
    }
    if matrix::supported(target) {
        return matrix::convert(planes, metadata, target);
    }
    if !supported(target) {
        return Err(CodecError::Unsupported(
            "unsupported JPEG XL XYB target encoding".into(),
        ));
    }
    let [x, y, b, ..] = planes else {
        return Err(super::super::invalid());
    };
    let size = (x.width(), x.height());
    if (y.width(), y.height()) != size || (b.width(), b.height()) != size || x.data().is_empty() {
        return Err(super::super::invalid());
    }
    let transform = ColorTransform::xyb_to_enum(
        RenderingIntent::Perceptual,
        target,
        &metadata.opsin_inverse_matrix,
        &metadata.tone_mapping,
    )
    .map_err(|e| backend(Box::new(e)))?;
    let count = transform
        .run(&mut [x.data_mut(), y.data_mut(), b.data_mut()])
        .map_err(|e| backend(Box::new(e)))?;
    match (target.colour_space, count) {
        (ColourSpace::Grey, 1) => {
            y.data_mut().copy_from_slice(x.data());
            b.data_mut().copy_from_slice(x.data());
        }
        (ColourSpace::Rgb, 3) => (),
        _ => return Err(super::super::invalid()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use jxl_oxide_common::BundleDefault;

    #[test]
    fn residual_precedes_float_conversion() {
        let scale = jxl_vardct::LfChannelDequantization::default_with_context(());
        let planes = dequantize([&[16_777_217], &[-1], &[-16_777_216]], 1, 1, &scale).unwrap();
        assert_eq!(planes[0].data(), &[-1. / 4096.]);
        assert_eq!(planes[2].data(), &[1. / 256.]);
    }

    #[test]
    fn custom_opsin_and_intensity_preserve_extra_planes() {
        let mut metadata = ImageMetadata::default_with_context(());
        let target = EnumColourEncoding::srgb_linear(RenderingIntent::Relative);
        metadata.opsin_inverse_matrix.inv_mat = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        metadata.opsin_inverse_matrix.opsin_bias = [0.; 3];
        metadata.tone_mapping.intensity_target = 127.5;
        let mut planes = [0.25, 0.5, 1., 0.125].map(|v| Image::new(1, 1, v));
        convert(&mut planes, &metadata, &target).unwrap();
        for (plane, expected) in
            planes
                .iter()
                .zip([0.75f32.powi(3) * 2., 0.25f32.powi(3) * 2., 2., 0.125])
        {
            assert!(
                (plane.data()[0] - expected).abs() < 1e-6,
                "actual {:?} expected {expected}",
                plane.data()
            );
        }
    }

    #[test]
    fn gray_output_and_unsupported_encodings() {
        let metadata = ImageMetadata::default_with_context(());
        let mut target = EnumColourEncoding::gray_srgb(RenderingIntent::Perceptual);
        let mut planes = [0., 0.5, 0.5].map(|v| Image::new(1, 1, v));
        convert(&mut planes, &metadata, &target).unwrap();
        assert_eq!(planes[0], planes[1]);
        assert_eq!(planes[0], planes[2]);
        assert!(planes[0].data()[0] > 0.);
        target.tf = TransferFunction::Unknown;
        assert!(!supported(&target));
        assert!(convert(&mut planes, &metadata, &target).is_err());
    }
}
