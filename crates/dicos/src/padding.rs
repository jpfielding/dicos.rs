//! Stored pixel padding (PS3.3 C.7.5.1.1.2, C.7.6.24 and C.7.6.25).
use crate::{
    modality::{invalid, signed_pixels},
    tag, Dataset, DicosError, Element, Tag, Value, Vr,
};

/// Inclusive padding endpoints before modality or display transformations.
/// Integer values are US or SS according to Pixel Representation. Floating
/// point ranges require both endpoints, even for a single value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PixelPadding {
    Integer { value: i32, limit: Option<i32> },
    Float { value: f32, limit: f32 },
    DoubleFloat { value: f64, limit: f64 },
}

const INTEGER: [Tag; 2] = [tag::PIXEL_PADDING_VALUE, tag::PIXEL_PADDING_RANGE_LIMIT];
const FLOAT: [Tag; 2] = [
    tag::FLOAT_PIXEL_PADDING_VALUE,
    tag::FLOAT_PIXEL_PADDING_RANGE_LIMIT,
];
const DOUBLE: [Tag; 2] = [
    tag::DOUBLE_FLOAT_PIXEL_PADDING_VALUE,
    tag::DOUBLE_FLOAT_PIXEL_PADDING_RANGE_LIMIT,
];

impl Dataset {
    // Validate and convert both endpoints before replacing any fields.
    fn padding_elements(
        &self,
        padding: PixelPadding,
    ) -> Result<(Element, Option<Element>), DicosError> {
        let float = self.contains(tag::FLOAT_PIXEL_DATA);
        let double = self.contains(tag::DOUBLE_FLOAT_PIXEL_DATA);
        match padding {
            PixelPadding::Integer { value, limit } if !float && !double => {
                let signed = signed_pixels(self)?;
                let (min, max) = self.stored_range()?;
                let encode = |key, n: i32| {
                    let bad = || invalid(key, "padding outside stored or VR range");
                    if !(min..=max).contains(&f64::from(n)) {
                        return Err(bad());
                    }
                    if signed {
                        Ok(Element::new(
                            key,
                            Vr::SS,
                            Value::I16(i16::try_from(n).map_err(|_| bad())?),
                        ))
                    } else {
                        Ok(Element::new(
                            key,
                            Vr::US,
                            Value::U16(u16::try_from(n).map_err(|_| bad())?),
                        ))
                    }
                };
                if let Some(end) = limit {
                    let reversed = match self.get_string(tag::PHOTOMETRIC_INTERPRETATION) {
                        Some("MONOCHROME1") => value < end,
                        Some("MONOCHROME2" | "PALETTE COLOR") => value > end,
                        _ => false,
                    };
                    if reversed {
                        return Err(invalid(
                            INTEGER[1],
                            "padding range contradicts photometric interpretation",
                        ));
                    }
                }
                Ok((
                    encode(INTEGER[0], value)?,
                    limit.map(|v| encode(INTEGER[1], v)).transpose()?,
                ))
            }
            PixelPadding::Float { value, limit } if float && !double => Ok((
                Element::new(FLOAT[0], Vr::FL, Value::F32(value)),
                Some(Element::new(FLOAT[1], Vr::FL, Value::F32(limit))),
            )),
            PixelPadding::DoubleFloat { value, limit } if double && !float => Ok((
                Element::new(DOUBLE[0], Vr::FD, Value::F64(value)),
                Some(Element::new(DOUBLE[1], Vr::FD, Value::F64(limit))),
            )),
            _ => Err(invalid(
                tag::PIXEL_PADDING_VALUE,
                "padding type disagrees with pixel storage",
            )),
        }
    }

    /// Inspect stored padding. Absence leaves every sample available for display.
    pub fn pixel_padding(&self) -> Result<Option<PixelPadding>, DicosError> {
        let field = |key| self.get(key).map(|e| (e.vr, &e.value));
        let mut result = None;
        for keys in [INTEGER, FLOAT, DOUBLE] {
            let (a, b) = (field(keys[0]), field(keys[1]));
            if a.is_none() && b.is_none() {
                continue;
            }
            if result.is_some() {
                return Err(invalid(keys[0], "multiple pixel padding types"));
            }
            let padding = if keys == INTEGER {
                let signed = signed_pixels(self)?;
                let read = |key| match field(key) {
                    Some((Vr::US, Value::U16(n))) if !signed => Ok(i32::from(*n)),
                    Some((Vr::SS, Value::I16(n))) if signed => Ok(i32::from(*n)),
                    _ => Err(invalid(
                        key,
                        "expected one padding value matching Pixel Representation",
                    )),
                };
                PixelPadding::Integer {
                    value: read(keys[0])?,
                    limit: b.map(|_| read(keys[1])).transpose()?,
                }
            } else {
                match (keys, a, b) {
                    (
                        FLOAT,
                        Some((Vr::FL, Value::F32(value))),
                        Some((Vr::FL, Value::F32(limit))),
                    ) => PixelPadding::Float {
                        value: *value,
                        limit: *limit,
                    },
                    (
                        DOUBLE,
                        Some((Vr::FD, Value::F64(value))),
                        Some((Vr::FD, Value::F64(limit))),
                    ) => PixelPadding::DoubleFloat {
                        value: *value,
                        limit: *limit,
                    },
                    _ => {
                        return Err(invalid(
                            keys[0],
                            "expected two matching floating-point padding endpoints",
                        ))
                    }
                }
            };
            self.padding_elements(padding)?;
            result = Some(padding);
        }
        Ok(result)
    }

    /// Set stored padding after installing the pixels. Pass None to clear all
    /// padding fields. Does not modify samples or apply any display transform.
    pub fn set_pixel_padding(&mut self, padding: Option<PixelPadding>) -> Result<(), DicosError> {
        let elements = padding.map(|p| self.padding_elements(p)).transpose()?;
        for key in [INTEGER, FLOAT, DOUBLE].into_iter().flatten() {
            self.remove(key);
        }
        if let Some((value, limit)) = elements {
            self.insert(value);
            if let Some(limit) = limit {
                self.insert(limit);
            }
        }
        Ok(())
    }
}
