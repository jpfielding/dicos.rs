use super::{Bits, CodecError};
use jxl_color::{
    ColourSpace, Customxy, EnumColourEncoding, Primaries, TransferFunction, WhitePoint,
};

impl Bits {
    fn chromaticity(&mut self, xy: Customxy) -> Result<(), CodecError> {
        for coord in [xy.x, xy.y] {
            let packed = ((coord << 1) ^ (coord >> 31)) as u32;
            let (selector, base, width) = match packed {
                0..524288 => (0, 0, 19),
                524288..1048576 => (1, 524288, 19),
                1048576..2097152 => (2, 1048576, 20),
                2097152..4194304 => (3, 2097152, 21),
                _ => {
                    return Err(CodecError::InvalidData(
                        "JPEG XL chromaticity out of range".into(),
                    ))
                }
            };
            self.put(2, selector);
            self.put(width, packed - base);
        }
        Ok(())
    }

    pub(super) fn color_fields(&mut self, color: &EnumColourEncoding) -> Result<(), CodecError> {
        if !matches!(color.colour_space, ColourSpace::Rgb | ColourSpace::Grey) {
            return Err(CodecError::Unsupported(
                "expected RGB or gray JPEG XL color fields".into(),
            ));
        }
        self.put(2, 0); // explicit fields without an ICC profile
        self.small_enum(color.colour_space as u32);
        match color.white_point {
            WhitePoint::D65 => self.small_enum(1),
            WhitePoint::Custom(xy) => {
                self.small_enum(2);
                self.chromaticity(xy)?;
            }
            WhitePoint::E => self.small_enum(10),
            WhitePoint::Dci => self.small_enum(11),
        }
        if color.colour_space == ColourSpace::Rgb {
            match color.primaries {
                Primaries::Srgb => self.small_enum(1),
                Primaries::Custom { red, green, blue } => {
                    self.small_enum(2);
                    for xy in [red, green, blue] {
                        self.chromaticity(xy)?;
                    }
                }
                Primaries::Bt2100 => self.small_enum(9),
                Primaries::P3 => self.small_enum(11),
            }
        }
        if let TransferFunction::Gamma { g, inverted } = color.tf {
            // JPEG XL stores reciprocal gamma scaled by 10^7, in [1/8192, 1].
            let gamma = match (inverted, g) {
                (true, 1221..=10_000_000) => g,
                (false, 10_000_000..) => {
                    let divisor = u64::from(g);
                    ((100_000_000_000_000 + divisor / 2) / divisor) as u32
                }
                _ => return Err(CodecError::InvalidData("invalid JPEG XL gamma".into())),
            };
            self.put(1, 1);
            self.put(24, gamma);
        } else {
            self.put(1, 0);
            match color.tf {
                TransferFunction::Hlg => self.put(8, 3), // selector 3, 18 + u(6)
                TransferFunction::Unknown => self.small_enum(2),
                _ => self.small_enum(u32::from(color.tf.cicp().ok_or_else(super::invalid)?)),
            }
        }
        self.small_enum(color.rendering_intent as u32);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jxl_bitstream::Bitstream;
    use jxl_color::{ColourEncoding, RenderingIntent};
    use jxl_oxide_common::Bundle;

    fn round_trip(color: &EnumColourEncoding) -> EnumColourEncoding {
        let mut bits = Bits::default();
        bits.color_fields(color).unwrap();
        bits.align();
        let mut input = Bitstream::new(&bits.bytes);
        let ColourEncoding::Enum(parsed) = ColourEncoding::parse(&mut input, ()).unwrap() else {
            panic!()
        };
        input.zero_pad_to_byte().unwrap();
        assert_eq!(input.num_read_bits(), bits.bytes.len() * 8);
        parsed
    }

    #[test]
    fn custom_coordinates_and_transfer_codes() {
        let mut color = EnumColourEncoding::srgb(RenderingIntent::Absolute);
        color.white_point = WhitePoint::Custom(Customxy {
            x: 312700,
            y: 329000,
        });
        color.primaries = Primaries::Custom {
            red: Customxy {
                x: 640000,
                y: 330000,
            },
            green: Customxy {
                x: -2097152,
                y: 2097151,
            },
            blue: Customxy {
                x: 150000,
                y: 60000,
            },
        };
        for tf in [
            TransferFunction::Bt709,
            TransferFunction::Unknown,
            TransferFunction::Linear,
            TransferFunction::Srgb,
            TransferFunction::Pq,
            TransferFunction::Dci,
            TransferFunction::Hlg,
        ] {
            color.tf = tf;
            let parsed = round_trip(&color);
            assert_eq!(parsed.white_point, color.white_point);
            assert_eq!(parsed.primaries, color.primaries);
            assert_eq!(parsed.rendering_intent, color.rendering_intent);
            assert_eq!(parsed.tf, tf);
        }
        color.white_point = WhitePoint::Custom(Customxy { x: 2097152, y: 0 });
        assert!(Bits::default().color_fields(&color).is_err());
    }

    #[test]
    fn gray_gamma() {
        let mut color = EnumColourEncoding::gray_srgb(RenderingIntent::Saturation);
        for (g, inverted, expected) in [
            (22_000_000, false, 4_545_455),
            (1221, true, 1221),
            (10_000_000, true, 10_000_000),
        ] {
            color.tf = TransferFunction::Gamma { g, inverted };
            let parsed = round_trip(&color);
            assert_eq!(parsed.colour_space, ColourSpace::Grey);
            assert_eq!(
                parsed.tf,
                TransferFunction::Gamma {
                    g: expected,
                    inverted: true
                }
            );
        }
        for (g, inverted) in [
            (0, false),
            (9_999_999, false),
            (1220, true),
            (10_000_001, true),
        ] {
            color.tf = TransferFunction::Gamma { g, inverted };
            assert!(Bits::default().color_fields(&color).is_err());
        }
    }
}
