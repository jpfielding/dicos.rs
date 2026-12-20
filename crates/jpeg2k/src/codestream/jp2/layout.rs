//! JP2 palette, component mapping and channel definitions.
use super::*;
use crate::codestream::ByteWriter;

/// Samples in one palette column, in index order. Signed entries use their
/// mathematical values. All columns must have the same length (1..=1024).
#[derive(Clone, Copy, Debug)]
pub struct Jp2PaletteColumn<'a> {
    pub precision: u8,
    pub signed: bool,
    pub entries: &'a [i64],
}

/// Presentation role. Premultiplied inputs must already include opacity.
#[derive(Clone, Copy, Debug)]
pub enum Jp2Association {
    /// One-based position in the selected color space.
    Color(u16),
    Opacity,
    PremultipliedOpacity,
}

/// One output channel. Component and optional palette column are zero-based.
#[derive(Clone, Copy, Debug)]
pub struct Jp2Channel {
    pub component: u16,
    pub column: Option<u8>,
    pub association: Jp2Association,
}

/// Presentation metadata. Native planes are encoded unchanged.
#[derive(Clone, Copy, Debug)]
pub struct Jp2Layout<'a> {
    pub color: Jp2ColorSpace<'a>,
    pub palette: &'a [Jp2PaletteColumn<'a>],
    /// Without a palette, list components in storage order and use associations
    /// to reorder them. With a palette, direct and indexed channels may mix.
    pub channels: &'a [Jp2Channel],
}

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JP2 palette or channel layout".into())
}

impl<'a> Jp2Layout<'a> {
    /// Default component order with optional final straight opacity.
    pub fn new(color: Jp2ColorSpace<'a>) -> Self {
        Self {
            color,
            palette: &[],
            channels: &[],
        }
    }

    pub(super) fn boxes(self, components: usize, jph: bool) -> Result<Vec<u8>, CodecError> {
        let colors = self.color.channels(jph, components)?;
        let indexed = !self.palette.is_empty();
        let explicit = !self.channels.is_empty();
        if self.color == Jp2ColorSpace::Unspecified {
            return if indexed || explicit {
                Err(invalid())
            } else {
                Ok(Vec::new())
            };
        }
        let count = if explicit {
            self.channels.len()
        } else {
            components
        };
        if !(colors..=colors + 1).contains(&count) || (!indexed && components != count) {
            return Err(invalid());
        }
        let mut out = ByteWriter::new();
        if indexed {
            if !self.channels.iter().any(|c| c.column.is_some()) {
                return Err(invalid());
            }
            self.write_palette(&mut out)?;
            out.write_u32(8 + 4 * count as u32);
            out.write_bytes(b"cmap");
            for c in self.channels {
                if usize::from(c.component) >= components
                    || c.column
                        .is_some_and(|i| usize::from(i) >= self.palette.len())
                {
                    return Err(invalid());
                }
                out.write_u16(c.component);
                out.write_u8(u8::from(c.column.is_some()));
                out.write_u8(c.column.unwrap_or(0));
            }
        }
        if explicit || count > colors {
            let mut defs = ByteWriter::new();
            defs.write_u16(count as u16);
            for i in 0..count {
                let role = if let Some(c) = self.channels.get(i) {
                    if !indexed && (usize::from(c.component) != i || c.column.is_some()) {
                        return Err(invalid());
                    }
                    c.association
                } else if i < colors {
                    Jp2Association::Color(i as u16 + 1)
                } else {
                    Jp2Association::Opacity
                };
                let (kind, association) = match role {
                    Jp2Association::Color(0) => return Err(invalid()),
                    Jp2Association::Color(n) => (0, n),
                    Jp2Association::Opacity => (1, 0),
                    Jp2Association::PremultipliedOpacity => (2, 0),
                };
                defs.write_u16(i as u16);
                defs.write_u16(kind);
                defs.write_u16(association);
            }
            let bytes = defs.into_bytes();
            Header {
                definitions: Some(&bytes),
                ..Default::default()
            }
            .order(colors, count)
            .map_err(|_| invalid())?;
            out.write_u32(8 + bytes.len() as u32);
            out.write_bytes(b"cdef");
            out.write_bytes(&bytes);
        }
        Ok(out.into_bytes())
    }

    fn write_palette(self, out: &mut ByteWriter) -> Result<(), CodecError> {
        let rows = self.palette[0].entries.len();
        if !(1..=1024).contains(&rows) || self.palette.len() > 255 {
            return Err(invalid());
        }
        let mut stride = 0;
        for c in self.palette {
            if !(1..=38).contains(&c.precision) || c.entries.len() != rows {
                return Err(invalid());
            }
            stride += usize::from(c.precision.div_ceil(8));
        }
        out.write_u32((11 + self.palette.len() + rows * stride) as u32);
        out.write_bytes(b"pclr");
        out.write_u16(rows as u16);
        out.write_u8(self.palette.len() as u8);
        for c in self.palette {
            out.write_u8((c.precision - 1) | (u8::from(c.signed) << 7));
        }
        for row in 0..rows {
            for c in self.palette {
                let range = 1i64 << c.precision;
                let min = if c.signed { -range / 2 } else { 0 };
                let value = c.entries[row];
                if !(min..min + range).contains(&value) {
                    return Err(invalid());
                }
                let bytes = (value & (range - 1)).to_be_bytes();
                out.write_bytes(&bytes[8 - usize::from(c.precision.div_ceil(8))..]);
            }
        }
        Ok(())
    }
}

/// Write JP2 or JPH with explicit channel associations and optional palette using 16-bit words.
#[cfg(any(feature = "encode", test))]
pub fn encode_jp2_with_layout(
    image: &PlanarImage<u16>,
    layout: Jp2Layout<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_image(image, layout, options, w)
}

/// Write JP2 or JPH with explicit channel associations and optional palette using 32-bit words.
#[cfg(any(feature = "encode", test))]
pub fn encode_jp2_with_layout32(
    image: &PlanarImage<u32>,
    layout: Jp2Layout<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_image(image, layout, options, w)
}

/// Write JP2 or JPH with explicit channel associations and optional palette using 64-bit words.
#[cfg(any(feature = "encode", test))]
pub fn encode_jp2_with_layout64(
    image: &PlanarImage<u64>,
    layout: Jp2Layout<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_image(image, layout, options, w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Jp2Association::*;

    fn image(samples: Vec<u16>, signed: bool) -> PlanarImage {
        PlanarImage {
            width: 3,
            height: 1,
            origin: (0, 0),
            components: vec![crate::ComponentPlane {
                width: 3,
                height: 1,
                sampling: (1, 1),
                precision: 8,
                signed,
                samples,
            }],
        }
    }
    fn options() -> Jpeg2kOptions {
        Jpeg2kOptions {
            num_decomp_levels: 0,
            ..Default::default()
        }
    }

    #[test]
    fn signed_gray_preserves_native_words_and_biases_display() {
        let input = image(vec![(-128i16) as u16, 0, 127], true);
        let mut file = Vec::new();
        encode_jp2_planar(&input, Jp2ColorSpace::Gray, &options(), &mut file).unwrap();
        assert_eq!(
            crate::decode_planar(&file, Default::default()).unwrap(),
            input
        );
        assert_eq!(
            crate::decode_rgb(&file, 3, 1, Default::default()).unwrap(),
            [[0; 3], [128; 3], [255; 3]]
        );
    }

    fn channel(column: Option<u8>, association: Jp2Association) -> Jp2Channel {
        Jp2Channel {
            component: 0,
            column,
            association,
        }
    }

    #[test]
    fn signed_palette_reorders_and_unpremultiplies_mixed_channels() {
        let input = image(vec![0, 1, 255], false);
        let layout = Jp2Layout {
            color: Jp2ColorSpace::Srgb,
            palette: &[
                Jp2PaletteColumn {
                    precision: 5,
                    signed: true,
                    entries: &[-16, -8],
                },
                Jp2PaletteColumn {
                    precision: 8,
                    signed: false,
                    entries: &[0, 128],
                },
                Jp2PaletteColumn {
                    precision: 8,
                    signed: true,
                    entries: &[-128, 0],
                },
            ],
            channels: &[
                channel(Some(1), PremultipliedOpacity),
                channel(Some(0), Color(3)),
                channel(None, Color(2)),
                channel(Some(2), Color(1)),
            ],
        };
        let mut file = Vec::new();
        encode_jp2_with_layout(&input, layout, &options(), &mut file).unwrap();
        let header = Header::parse(split(&file).unwrap().header.unwrap()).unwrap();
        assert_eq!(
            header.palette.unwrap(),
            [0, 2, 3, 132, 7, 135, 16, 0, 128, 24, 128, 0]
        );
        assert_eq!(
            crate::decode_planar(&file, Default::default()).unwrap(),
            input
        );
        assert_eq!(
            crate::decode_rgba(&file, 3, 1, Default::default()).unwrap(),
            [[0; 4], [255, 2, 131, 128], [255, 255, 131, 128]]
        );
    }

    #[test]
    fn direct_signed_opacity_can_precede_premultiplied_gray() {
        let mut input = image(vec![(-128i16) as u16, 0, 127], true);
        input
            .components
            .push(image(vec![0, 64, 255], false).components.remove(0));
        let layout = Jp2Layout {
            channels: &[
                channel(None, PremultipliedOpacity),
                Jp2Channel {
                    component: 1,
                    ..channel(None, Color(1))
                },
            ],
            ..Jp2Layout::new(Jp2ColorSpace::Gray)
        };
        let mut file = Vec::new();
        encode_jp2_with_layout(&input, layout, &options(), &mut file).unwrap();
        assert_eq!(
            crate::decode_planar(&file, Default::default()).unwrap(),
            input
        );
        assert_eq!(
            crate::decode_rgba(&file, 3, 1, Default::default()).unwrap(),
            [[0; 4], [128; 4], [255; 4]]
        );
    }

    #[test]
    fn invalid_layout_writes_nothing() {
        let input = image(vec![0, 1, 2], false);
        let palette = Jp2PaletteColumn {
            precision: 5,
            signed: true,
            entries: &[-16, 15],
        };
        for bad in [
            Jp2PaletteColumn {
                entries: &[-17],
                ..palette
            },
            Jp2PaletteColumn {
                entries: &[16],
                ..palette
            },
            Jp2PaletteColumn {
                entries: &[],
                ..palette
            },
            Jp2PaletteColumn {
                precision: 39,
                ..palette
            },
        ] {
            let mut file = Vec::new();
            let layout = Jp2Layout {
                color: Jp2ColorSpace::Gray,
                palette: &[bad],
                channels: &[channel(Some(0), Color(1))],
            };
            assert!(encode_jp2_with_layout(&input, layout, &options(), &mut file).is_err());
            assert!(file.is_empty());
        }
        for bad in [
            channel(Some(1), Opacity),
            channel(Some(0), Color(1)),
            Jp2Channel {
                component: 1,
                ..channel(None, Opacity)
            },
        ] {
            let mut file = Vec::new();
            let layout = Jp2Layout {
                color: Jp2ColorSpace::Gray,
                palette: &[palette],
                channels: &[channel(Some(0), Color(1)), bad],
            };
            assert!(encode_jp2_with_layout(&input, layout, &options(), &mut file).is_err());
            assert!(file.is_empty());
        }
    }
}
