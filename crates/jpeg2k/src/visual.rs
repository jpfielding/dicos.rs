//! Visual weights and quality mapping adapted from OpenJPH 0.33.0,
//! src/core/codestream/ojph_params.cpp. See LICENSE-OpenJPH.

use crate::CodecError;

/// Component role used to select visual quantization weights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualComponent {
    /// Grayscale or luminance.
    Luma,
    /// Blue-difference chroma.
    Cb,
    /// Red-difference chroma.
    Cr,
}

// Rows are HL, LH, HH from finest to coarsest. At level six and
// beyond all three weights equal the LL weight.
const Y: [[f32; 3]; 6] = [
    [0.2758, 0.2758, 0.0901],
    [0.8378, 0.8378, 0.7018],
    [1.0, 1.0, 1.0],
    [1.0, 1.0, 1.0],
    [1.0, 1.0, 1.0],
    [1.0, 1.0, 1.0],
];
const CB444: [[f32; 3]; 6] = [
    [0.0863, 0.0863, 0.0263],
    [0.2564, 0.2564, 0.1362],
    [0.4691, 0.4691, 0.3346],
    [0.6523, 0.6523, 0.5444],
    [0.7797, 0.7797, 0.7078],
    [1.0, 1.0, 1.0],
];
const CR444: [[f32; 3]; 6] = [
    [0.1835, 0.1835, 0.0773],
    [0.4130, 0.4130, 0.2598],
    [0.6464, 0.6464, 0.5040],
    [0.8254, 0.8254, 0.7220],
    [0.9424, 0.9424, 0.8769],
    [1.0, 1.0, 1.0],
];
#[allow(clippy::approx_constant)] // Published decimal weights.
const CB422: [[f32; 3]; 6] = [
    [0.3626, 0.1220, 0.1220],
    [0.6634, 0.3626, 0.3626],
    [0.9225, 0.6634, 0.6634],
    [1.1027, 0.9225, 0.9225],
    [1.4142, 1.1027, 1.1027],
    [1.4142, 1.4142, 1.4142],
];
#[allow(clippy::approx_constant)]
const CR422: [[f32; 3]; 6] = [
    [0.5841, 0.2595, 0.2595],
    [0.9141, 0.5841, 0.5841],
    [1.1673, 0.9141, 0.9141],
    [1.3328, 1.1673, 1.1673],
    [1.4142, 1.3328, 1.3328],
    [1.4142, 1.4142, 1.4142],
];
const CB420: [[f32; 3]; 6] = [
    [0.5128, 0.5128, 0.2724],
    [0.9382, 0.9382, 0.6692],
    [1.3046, 1.3046, 1.0888],
    [1.5594, 1.5594, 1.4156],
    [2.0, 2.0, 2.0],
    [2.0, 2.0, 2.0],
];
const CR420: [[f32; 3]; 6] = [
    [0.8260, 0.8260, 0.5196],
    [1.2928, 1.2928, 1.0080],
    [1.6508, 1.6508, 1.4440],
    [1.8848, 1.8848, 1.7538],
    [2.0, 2.0, 2.0],
    [2.0, 2.0, 2.0],
];

pub(crate) fn parameters(
    quality: f32,
    bits: u8,
    component: VisualComponent,
    sampling: (u8, u8),
    levels: u8,
) -> Result<(f32, f32, Vec<f32>), CodecError> {
    use VisualComponent::*;
    if !(1.0..=100.0).contains(&quality) || !(1..=38).contains(&bits) || levels > 32 {
        return Err(CodecError::InvalidData(
            "invalid JPEG 2000 quality, precision or decomposition count".into(),
        ));
    }
    let table = match (component, sampling) {
        (Luma, (1, 1)) => &Y,
        (Cb, (1, 1)) => &CB444,
        (Cr, (1, 1)) => &CR444,
        (Cb, (2, 1)) => &CB422,
        (Cr, (2, 1)) => &CR422,
        (Cb, (2, 2)) => &CB420,
        (Cr, (2, 2)) => &CR420,
        _ => {
            return Err(CodecError::InvalidData(
                "expected full-resolution luma or 4:4:4, 4:2:2 or 4:2:0 chroma".into(),
            ))
        }
    };
    let gain = match component {
        Luma => 1.0,
        Cb => 1.8051 / 1.7321,
        Cr => 1.5734 / 1.7321,
    };
    let scale = |q: f32| 2.0 * (1.0 - q / 100.0);
    let m = if quality < 50.0 {
        50.0 / quality
    } else {
        scale(quality)
    };
    let (power, alpha) = if quality <= 65.0 {
        (1.0, 0.04)
    } else if quality < 97.0 {
        let low = scale(97.0).ln();
        let power = (m.ln() - low) / (scale(65.0).ln() - low);
        (power, 0.10 * (0.04_f32 / 0.10).powf(power))
    } else {
        (0.0, 0.10)
    };
    let delta = alpha * m + std::f32::consts::FRAC_1_SQRT_2 * 2.0_f32.powi(-i32::from(bits));
    let weight = |w: f32| w.powf(power);
    let mut weights = Vec::with_capacity(1 + 3 * usize::from(levels));
    weights.push(weight(table[5][0]));
    for level in (0..usize::from(levels)).rev() {
        weights.extend(table[level.min(5)].map(weight));
    }
    Ok((delta, gain, weights))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chroma_orientation_and_quality_limits() {
        let params = |quality| parameters(quality, 8, VisualComponent::Cb, (2, 1), 7);
        let (delta, _, weights) = params(65.0).unwrap();
        assert_eq!(weights.len(), 22);
        assert!(weights[..7].iter().all(|&v| v == weights[0]));
        assert!(weights[19] > weights[20]);
        assert_eq!(weights[20], weights[21]);
        let (fine, _, flat) = params(100.0).unwrap();
        assert!(fine < delta);
        assert!(flat.iter().all(|&v| v == flat[0]));
        assert!(params(f32::NAN).is_err());
    }
}
