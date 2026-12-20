//! Normalized 9/7 quantization. Spatial gains adapted from OpenJPH 0.33.0
//! src/core/codestream/ojph_params.cpp, see LICENSE-OpenJPH.
use crate::{visual, CodecError, Quantization, QuantizationStep, VisualComponent};

const LOW: [f32; 34] = [
    1.0000e+00, 1.4021e+00, 2.0304e+00, 2.9012e+00, 4.1153e+00, 5.8245e+00, 8.2388e+00, 1.1652e+01,
    1.6479e+01, 2.3304e+01, 3.2957e+01, 4.6609e+01, 6.5915e+01, 9.3217e+01, 1.3183e+02, 1.8643e+02,
    2.6366e+02, 3.7287e+02, 5.2732e+02, 7.4574e+02, 1.0546e+03, 1.4915e+03, 2.1093e+03, 2.9830e+03,
    4.2185e+03, 5.9659e+03, 8.4371e+03, 1.1932e+04, 1.6874e+04, 2.3864e+04, 3.3748e+04, 4.7727e+04,
    6.7496e+04, 9.5454e+04,
];
const HIGH: [f32; 34] = [
    1.4425e+00, 1.9669e+00, 2.8839e+00, 4.1475e+00, 5.8946e+00, 8.3472e+00, 1.1809e+01, 1.6701e+01,
    2.3620e+01, 3.3403e+01, 4.7240e+01, 6.6807e+01, 9.4479e+01, 1.3361e+02, 1.8896e+02, 2.6723e+02,
    3.7792e+02, 5.3446e+02, 7.5583e+02, 1.0689e+03, 1.5117e+03, 2.1378e+03, 3.0233e+03, 4.2756e+03,
    6.0467e+03, 8.5513e+03, 1.2093e+04, 1.7103e+04, 2.4187e+04, 3.4205e+04, 4.8373e+04, 6.8410e+04,
    9.6747e+04, 1.3682e+05,
];

impl Quantization {
    /// Build a 9/7 scalar table from a normalized OpenJPH-style base step.
    /// Smaller steps preserve more detail. Levels must match the decomposition.
    pub fn from_step_size(step: f32, levels: u8) -> Result<Self, CodecError> {
        if !(0.00001..=0.5).contains(&step) || levels > 32 {
            return Err(CodecError::InvalidData(
                "expected step 0.00001..=0.5 and at most 32 levels".into(),
            ));
        }
        table(step, levels, 1.0, &[]).map(Self::ScalarExpounded)
    }

    /// Build a perceptually weighted 9/7 table for one component at quality
    /// 1–100. Even quality 100 uses irreversible compression. Sampling gives
    /// the horizontal and vertical sample spacing in reference-grid pixels.
    pub fn from_quality_factor(
        quality: f32,
        bits: u8,
        component: VisualComponent,
        sampling: (u8, u8),
        levels: u8,
    ) -> Result<Self, CodecError> {
        visual_table(quality, bits, component, sampling, levels).map(Self::ScalarExpounded)
    }
}

fn visual_table(
    quality: f32,
    bits: u8,
    component: VisualComponent,
    sampling: (u8, u8),
    levels: u8,
) -> Result<Vec<QuantizationStep>, CodecError> {
    let (step, gain, weights) = visual::parameters(quality, bits, component, sampling, levels)?;
    table(step, levels, gain, &weights)
}

fn table(
    step: f32,
    levels: u8,
    component_gain: f32,
    weights: &[f32],
) -> Result<Vec<QuantizationStep>, CodecError> {
    let levels = usize::from(levels);
    let mut steps = Vec::with_capacity(1 + 3 * levels);
    let mut push = |gain: f32| -> Result<(), CodecError> {
        let mut delta =
            step / (gain * component_gain * weights.get(steps.len()).copied().unwrap_or(1.0));
        let mut exponent = 0;
        while delta < 1.0 && exponent < 31 {
            delta *= 2.0;
            exponent += 1;
        }
        if !delta.is_finite() || delta < 1.0 {
            return Err(CodecError::InvalidData(
                "quantization step outside five-bit exponent range".into(),
            ));
        }
        let mantissa = ((delta * 2048.0).round() - 2048.0).min(2047.0) as u16;
        steps.push(QuantizationStep { exponent, mantissa });
        Ok(())
    };
    push(LOW[levels] * LOW[levels])?;
    for d in (1..=levels).rev() {
        let (low, high) = (LOW[d], HIGH[d - 1]);
        push(low * high)?;
        push(low * high)?;
        push(high * high)?;
    }
    Ok(steps)
}

impl crate::Jpeg2kOptions {
    pub(crate) fn component_levels(&self, c: usize) -> u8 {
        self.component_style(c)
            .map_or(self.num_decomp_levels, |style| style.num_decomp_levels)
    }

    /// Enable irreversible RGB color conversion and weighted Y, Cb and Cr
    /// quantization. Set precision and decomposition depths first. Replaces
    /// all existing quantization tables only after successfully computing them.
    pub fn set_rgb_quality_factor(&mut self, quality: f32) -> Result<(), CodecError> {
        self.set_color_quality(quality, [self.precision; 3], (1, 1), true)
    }

    /// Set visual quantization for already separated Y, Cb and Cr planes.
    /// Uses each plane's precision and sampling and disables color conversion.
    /// The luma grid must be full resolution. Both chroma grids must have
    /// matching 4:4:4, 4:2:2 or 4:2:0 sampling. Only metadata is read here.
    pub fn set_ycbcr_quality_factor<S>(
        &mut self,
        quality: f32,
        image: &crate::PlanarImage<S>,
    ) -> Result<(), CodecError> {
        let [y, cb, cr] = image.components.as_slice() else {
            return Err(CodecError::InvalidData(
                "expected three YCbCr planes".into(),
            ));
        };
        if y.sampling != (1, 1) || cb.sampling != cr.sampling {
            return Err(CodecError::InvalidData("invalid YCbCr sampling".into()));
        }
        self.set_color_quality(
            quality,
            [y.precision, cb.precision, cr.precision],
            cb.sampling,
            false,
        )
    }

    fn set_color_quality(
        &mut self,
        quality: f32,
        bits: [u8; 3],
        chroma: (u8, u8),
        transform: bool,
    ) -> Result<(), CodecError> {
        use VisualComponent::*;
        let make = |c: usize, levels| {
            let sampling = if c == 0 { (1, 1) } else { chroma };
            visual_table(quality, bits[c], [Luma, Cb, Cr][c], sampling, levels)
        };
        let levels = self
            .component_styles()
            .flatten()
            .fold(self.num_decomp_levels, |max, style| {
                max.max(style.num_decomp_levels)
            });
        let default = Quantization::ScalarExpounded(make(0, levels)?);
        let mut tables = Vec::with_capacity(3);
        for c in 0..3 {
            let depth = self.component_levels(c);
            if c == 0 && depth == levels {
                tables.push(None);
                continue;
            }
            tables.push(Some(make(c, depth)?));
        }
        self.multi_component_transform = transform;
        self.quantization = default;
        self.component_quantization = tables;
        Ok(())
    }
}

#[test]
fn default_quantization_covers_later_component_depths() {
    let mut opts = crate::Jpeg2kOptions {
        precision: 8,
        num_decomp_levels: 1,
        ..Default::default()
    };
    let mut style = opts.default_coding();
    style.num_decomp_levels = 3;
    opts.set_component_coding(256, Some(style)).unwrap();
    assert_eq!(opts.component_levels(255), 1);
    assert_eq!(opts.component_levels(256), 3);
    opts.set_rgb_quality_factor(80.).unwrap();
    let Quantization::ScalarExpounded(default) = &opts.quantization else {
        panic!("expected a scalar table");
    };
    assert_eq!(default.len(), 10);
    assert_eq!(opts.component_quantization[0].as_ref().unwrap().len(), 4);
}
