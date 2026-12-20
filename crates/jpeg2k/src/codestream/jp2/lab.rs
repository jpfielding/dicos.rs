//! CIELab, T.801 M.11.7.4.1.
use super::{d50_to_linear_rgb, malformed, srgb, CodecError};

pub(super) struct Lab {
    offsets: [f64; 3],
    scales: [f64; 3],
    columns: [[f64; 3]; 3],
}

impl Lab {
    pub(super) fn new(
        params: &[u8],
        precision: [u8; 3],
        signed: [bool; 3],
    ) -> Result<Self, CodecError> {
        Self::build(params, precision, signed, false)
    }

    pub(super) fn formatted(
        params: &[u8],
        precision: [u8; 3],
        signed: [bool; 3],
    ) -> Result<Self, CodecError> {
        Self::build(params, precision, signed, true)
    }

    fn build(
        params: &[u8],
        precision: [u8; 3],
        signed: [bool; 3],
        formatted: bool,
    ) -> Result<Self, CodecError> {
        if precision.iter().any(|b| !(1..=38).contains(b)) {
            return Err(malformed());
        }
        let mid = precision.map(|bits| 1u64 << (bits - 1));
        let (ranges, mut offsets, white) = match params.len() {
            0 => {
                let mut offsets = [0., mid[1] as f64, 0.75 * mid[2] as f64];
                for i in 0..3 {
                    if signed[i] {
                        offsets[i] = 0.;
                    }
                }
                ([100, 170, 200], offsets, D50)
            }
            28 => {
                let mut bytes = params;
                let mut read = || {
                    let (field, rest) = bytes.split_at(4);
                    bytes = rest;
                    u32::from_be_bytes(field.try_into().unwrap())
                };
                let [l, ol, a, oa, b, ob, il] = std::array::from_fn(|_| read());
                ([l, a, b], [ol, oa, ob].map(f64::from), illuminant(il)?)
            }
            _ => return Err(malformed()),
        };
        let mut scales = [0.; 3];
        for i in 0..3 {
            // Table M.24bis gives fixed and floating-point samples a
            // nominal maximum of one regardless of storage precision.
            let max = if formatted {
                1
            } else if signed[i] {
                mid[i] - 1
            } else {
                2 * mid[i] - 1
            };
            if max == 0 || ranges[i] == 0 {
                return Err(malformed());
            }
            // M-18 scales offsets by 2^ceil(log2(MAX)) / 2^precision.
            offsets[i] *= max.next_power_of_two() as f64 / (2 * mid[i]) as f64;
            // Only integer samples arrive biased by Channels::sample.
            if !formatted && signed[i] {
                offsets[i] += mid[i] as f64;
            }
            scales[i] = f64::from(ranges[i]) / max as f64;
        }
        // Fold the source white, Bradford adaptation, and sRGB matrix together.
        let columns = std::array::from_fn(|i| {
            let mut xyz = [0.; 3];
            xyz[i] = white[i];
            d50_to_linear_rgb(adapt(xyz, white))
        });
        Ok(Self {
            offsets,
            scales,
            columns,
        })
    }

    pub(super) fn render(&self, values: [i64; 3], max: i64) -> [i64; 3] {
        self.linear(values.map(|v| v as f64)).map(|v| srgb(v, max))
    }

    pub(super) fn render_f32(&self, values: [f32; 3]) -> [f32; 3] {
        self.linear(values.map(f64::from))
            .map(|v| super::srgb_unit(v) as f32)
    }

    fn linear(&self, values: [f64; 3]) -> [f64; 3] {
        let [l, a, b] = std::array::from_fn(|i| (values[i] - self.offsets[i]) * self.scales[i]);
        let fy = (l + 16.) / 116.;
        let [x, y, z] = [fy + a / 500., fy, fy - b / 200.].map(|v| {
            if v > 6. / 29. {
                v * v * v
            } else {
                (116. * v - 16.) * (27. / 24389.)
            }
        });
        let [cx, cy, cz] = self.columns;
        std::array::from_fn(|i| x * cx[i] + y * cy[i] + z * cz[i])
    }
}

const D50: [f64; 3] = [0.9642, 1., 0.8249];

fn illuminant(code: u32) -> Result<[f64; 3], CodecError> {
    // CIE 1931 two-degree observer chromaticities, Table M.29 identifiers.
    let (x, y) = match &code.to_be_bytes() {
        b"\0D50" => return Ok(D50),
        b"\0D65" => (0.31270, 0.32900),
        b"\0D75" => (0.29903, 0.31488),
        b"\0\0SA" => (0.44758, 0.40745),
        b"\0\0SC" => (0.31006, 0.31616),
        b"\0\0F2" => (0.37208, 0.37529),
        b"\0\0F7" => (0.31292, 0.32933),
        b"\0F11" => (0.38052, 0.37713),
        [b'C', b'T', hi, lo] => {
            // CIE daylight locus over its defined temperature range.
            let t = u16::from_be_bytes([*hi, *lo]);
            let k = 1000. / f64::from(t);
            let x = match t {
                4000..=7000 => 0.244063 + k * (0.09911 + k * (2.9678 - k * 4.607)),
                7001..=25000 => 0.237040 + k * (0.24748 + k * (1.9018 - k * 2.0064)),
                _ => {
                    return Err(CodecError::Unsupported(
                        "CIELab daylight temperature".into(),
                    ))
                }
            };
            (x, -3. * x * x + 2.87 * x - 0.275)
        }
        _ => return Err(CodecError::Unsupported("CIELab illuminant".into())),
    };
    Ok([x / y, 1., (1. - x - y) / y])
}

fn adapt(xyz: [f64; 3], white: [f64; 3]) -> [f64; 3] {
    if white == D50 {
        return xyz;
    }
    let cone = |[x, y, z]: [f64; 3]| {
        [
            0.8951 * x + 0.2664 * y - 0.1614 * z,
            -0.7502 * x + 1.7135 * y + 0.0367 * z,
            0.0389 * x - 0.0685 * y + 1.0296 * z,
        ]
    };
    let (src, dst, value) = (cone(white), cone(D50), cone(xyz));
    let [l, m, s] = std::array::from_fn(|i| value[i] * dst[i] / src[i]);
    [
        0.9869929055 * l - 0.1470542564 * m + 0.1599626517 * s,
        0.4323052697 * l + 0.5183602715 * m + 0.0492912282 * s,
        -0.0085286646 * l + 0.0400428217 * m + 0.9684866958 * s,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(il: [u8; 4]) -> Vec<u8> {
        [100u32, 0, 170, 128, 200, 96, u32::from_be_bytes(il)]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect()
    }

    #[test]
    fn defaults_match_explicit_and_signed_chroma() {
        let default = Lab::new(&[], [8; 3], [false; 3]).unwrap();
        let explicit = Lab::new(&params(*b"\0D50"), [8; 3], [false; 3]).unwrap();
        let signed = Lab::new(&[], [8, 9, 9], [false, true, true]).unwrap();
        for v in [[0, 128, 96], [255, 128, 96], [100, 115, 104]] {
            let rgb = default.render(v, 255);
            assert_eq!(explicit.render(v, 255), rgb);
            assert_eq!(signed.render([v[0], v[1] + 128, v[2] + 160], 255), rgb);
        }
        assert_eq!(default.render([0, 128, 96], 255), [0; 3]);
        assert_eq!(default.render([255, 128, 96], 255), [255; 3]);
    }

    #[test]
    fn normalized_offsets_follow_storage_depth_and_signedness() {
        let unsigned = Lab::formatted(&[], [16, 32, 8], [false; 3]).unwrap();
        let signed = Lab::formatted(&[], [8; 3], [true; 3]).unwrap();
        let custom = Lab::formatted(&params(*b"\0D50"), [8, 9, 10], [true; 3]).unwrap();
        let gray = unsigned.render_f32([0.5, 0.5, 0.375]);
        assert_eq!(gray, signed.render_f32([0.5, 0., 0.]));
        assert_eq!(gray, custom.render_f32([0.5, 0.25, 0.09375]));
        assert!(gray.iter().all(|v| (v - 0.46633).abs() < 0.0001));
        assert_eq!(
            signed.render_f32([0.5, -0.125, 0.25]),
            unsigned.render_f32([0.5, 0.375, 0.625])
        );
    }

    #[test]
    fn integer_offset_scale_includes_fractional_code_values() {
        let custom = Lab::new(&params(*b"\0D50"), [8; 3], [true; 3]).unwrap();
        assert_eq!(custom.offsets, [128., 192., 176.]);
        let low = Lab::new(&[], [8, 1, 2], [false; 3]).unwrap();
        assert_eq!(low.offsets, [0., 0.5, 1.5]);
        let signed = Lab::new(&params(*b"\0D50"), [8, 2, 2], [true; 3]).unwrap();
        assert_eq!(signed.offsets, [128., 34., 26.]);
    }

    #[test]
    fn adaptation_preserves_neutral() {
        for il in [
            *b"\0D50",
            *b"\0D65",
            *b"\0D75",
            *b"\0\0SA",
            *b"\0\0SC",
            *b"\0\0F2",
            *b"\0\0F7",
            *b"\0F11",
            *b"CT\x1dL",
            *b"CT\x19d",
        ] {
            let lab = Lab::new(&params(il), [8; 3], [false; 3]).unwrap();
            assert_eq!(lab.render([128, 128, 96], 255), [119; 3]);
        }
        for p in [
            &params(*b"CT\0\0")[..],
            &params(*b"xxxx"),
            &[0; 27],
            &[0; 29],
        ] {
            assert!(Lab::new(p, [8; 3], [false; 3]).is_err());
        }
    }
}
