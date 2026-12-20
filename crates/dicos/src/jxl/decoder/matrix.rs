//! Apply luminance or BT.2020 conversion before the transfer function.
use super::*;
use jxl_color::{
    ColorTransform, ColourSpace, EnumColourEncoding, OpsinInverseMatrix, Primaries,
    RenderingIntent, TransferFunction, WhitePoint,
};
use jxl_oxide::image::ImageMetadata;
use jxl_oxide_common::BundleDefault;

pub(super) fn supported(target: &EnumColourEncoding) -> bool {
    target.white_point == WhitePoint::D65
        && match target.colour_space {
            ColourSpace::Grey => {
                !matches!(target.tf, TransferFunction::Unknown | TransferFunction::Hlg)
            }
            ColourSpace::Rgb => {
                target.tf == TransferFunction::Pq && target.primaries == Primaries::Bt2100
            }
            _ => false,
        }
}

pub(super) fn convert(
    planes: &mut [Image<f32>],
    metadata: &ImageMetadata,
    target: &EnumColourEncoding,
) -> Result<(), CodecError> {
    let [x, y, b, ..] = planes else {
        return Err(super::super::invalid());
    };
    let size = (x.width(), x.height());
    let peak = metadata.tone_mapping.intensity_target;
    if !supported(target)
        || !peak.is_finite()
        || peak <= 0.
        || x.data().is_empty()
        || (y.width(), y.height()) != size
        || (b.width(), b.height()) != size
    {
        return Err(super::super::invalid());
    }

    // jxl-color would gamut-map in linear sRGB before changing primaries or
    // reducing to luma. Fold that change into the opsin matrix instead. This
    // leaves only the target transfer to apply, including above the display peak.
    let gray = target.colour_space == ColourSpace::Grey;
    let matrix: [[f64; 3]; 3] = if gray {
        [[0.2126, 0.7152, 0.0722]; 3]
    } else {
        // D65 linear sRGB to BT.2020, via XYZ.
        [
            [0.627403895934699, 0.329283038377883, 0.043313065687418],
            [0.069097289358232, 0.919540395075459, 0.011362315566309],
            [0.01639143887515, 0.088013307877226, 0.895595253247624],
        ]
    };
    let source = &metadata.opsin_inverse_matrix;
    let mut opsin = OpsinInverseMatrix::default_with_context(());
    opsin.opsin_bias = source.opsin_bias;
    opsin.inv_mat = matrix.map(|row| {
        std::array::from_fn(|col| {
            row.iter()
                .zip(&source.inv_mat)
                .map(|(weight, values)| weight * f64::from(values[col]))
                .sum::<f64>() as f32
        })
    });
    let mut encoding = EnumColourEncoding::srgb_linear(RenderingIntent::Perceptual);
    encoding.tf = target.tf;
    let transform = ColorTransform::xyb_to_enum(
        RenderingIntent::Perceptual,
        &encoding,
        &opsin,
        &metadata.tone_mapping,
    )
    .map_err(|e| backend(Box::new(e)))?;
    let count = transform
        .run(&mut [x.data_mut(), y.data_mut(), b.data_mut()])
        .map_err(|e| backend(Box::new(e)))?;
    if count != 3 {
        return Err(super::super::invalid());
    }
    if gray {
        y.data_mut().copy_from_slice(x.data());
        b.data_mut().copy_from_slice(x.data());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pq(nits: f64) -> f32 {
        let p = (nits / 10000.).powf(2610. / 16384.);
        ((3424. / 4096. + 2413. / 128. * p) / (1. + 2392. / 128. * p)).powf(2523. / 32.) as f32
    }

    #[test]
    fn pq_preserves_above_peak_light() {
        let mut metadata = ImageMetadata::default_with_context(());
        metadata.opsin_inverse_matrix.opsin_bias = [0.; 3];
        // X=0, Y=B=2 gives three 8s after cubing. Transform into
        // linear sRGB at 2040, 510 and 255 nits, independent of peak.
        metadata.opsin_inverse_matrix.inv_mat = [[1., 0., 0.], [0., 0.25, 0.], [0., 0., 0.125]];
        let rgb = EnumColourEncoding::bt2100_pq(RenderingIntent::Relative);
        let mut gray = EnumColourEncoding::gray_srgb(RenderingIntent::Relative);
        gray.tf = TransferFunction::Pq;
        for peak in [255., 1000., 4000.] {
            metadata.tone_mapping.intensity_target = peak;
            for (target, nits) in [
                (&gray, [0.2126 * 2040. + 0.7152 * 510. + 0.0722 * 255.; 3]),
                (
                    &rgb,
                    [
                        0.627404 * 1530. + 510. - 0.043313 * 255.,
                        0.069097 * 1530. + 510. - 0.011362 * 255.,
                        0.016391 * 1530. + 510. - 0.895595 * 255.,
                    ],
                ),
            ] {
                let mut planes = [0., 2., 2., 0.125].map(|v| Image::new(1, 1, v));
                convert(&mut planes, &metadata, target).unwrap();
                for (channel, expected) in planes.iter().zip(nits.map(pq)) {
                    assert!(
                        (channel.data()[0] - expected).abs() < 1e-5,
                        "{} vs {expected}",
                        channel.data()[0]
                    );
                }
                assert_eq!(planes[3].data(), &[0.125]);
            }
        }
    }

    #[test]
    fn gray_luminance_precedes_clipping_and_transfer() {
        let mut metadata = ImageMetadata::default_with_context(());
        metadata.opsin_inverse_matrix.opsin_bias = [0.; 3];
        metadata.opsin_inverse_matrix.inv_mat = [[2., 0., 0.], [0., -0.25, 0.], [0., 0., 1.]];
        let mut gray = EnumColourEncoding::gray_srgb(RenderingIntent::Relative);
        let y = 0.2126_f32 * 2. - 0.7152 * 0.25 + 0.0722;
        // Check the linear matrix separately from jxl-color's fast sRGB approximation.
        for (tf, expected, tolerance) in [
            (TransferFunction::Linear, y, 1e-6),
            (
                TransferFunction::Srgb,
                1.055 * y.powf(1. / 2.4) - 0.055,
                5e-5,
            ),
        ] {
            gray.tf = tf;
            let mut planes = [0., 1., 1.].map(|v| Image::new(1, 1, v));
            convert(&mut planes, &metadata, &gray).unwrap();
            for plane in planes {
                assert!(
                    (plane.data()[0] - expected).abs() < tolerance,
                    "{} vs {expected}",
                    plane.data()[0]
                );
            }
        }
    }

    #[test]
    fn matrix_targets_require_supported_primaries_white_points_and_transfers() {
        let intent = RenderingIntent::Perceptual;
        assert!(!supported(&EnumColourEncoding::display_p3_pq(intent)));
        let mut gray = EnumColourEncoding::gray_srgb(intent);
        assert!(supported(&gray));
        gray.tf = TransferFunction::Unknown;
        assert!(!supported(&gray));
        gray.tf = TransferFunction::Hlg;
        assert!(!supported(&gray));
        let mut rgb = EnumColourEncoding::bt2100_pq(intent);
        rgb.white_point = WhitePoint::E;
        assert!(!supported(&rgb));
    }
}
