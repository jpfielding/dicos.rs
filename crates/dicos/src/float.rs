//! Floating Point Image Pixel modules (PS3.3 C.7.6.24 and C.7.6.25).
use crate::{tag, transfer, Dataset, DicosError, Element, GrayImage, Value, Vr};

fn invalid() -> DicosError {
    DicosError::Validation("inconsistent floating-point pixel data or image layout".into())
}

impl Dataset {
    /// Borrow one native Float Pixel Data frame in row-major order.
    pub fn float_frame(&self, index: usize) -> Result<&[f32], DicosError> {
        let values = self
            .get(tag::FLOAT_PIXEL_DATA)
            .and_then(|e| e.value.as_f32s())
            .ok_or_else(invalid)?;
        self.float_slice(values, index)
    }

    /// Borrow one native Double Float Pixel Data frame in row-major order.
    pub fn double_float_frame(&self, index: usize) -> Result<&[f64], DicosError> {
        let values = self
            .get(tag::DOUBLE_FLOAT_PIXEL_DATA)
            .and_then(|e| e.value.as_f64s())
            .ok_or_else(invalid)?;
        self.float_slice(values, index)
    }

    fn float_slice<'a, T>(&self, values: &'a [T], index: usize) -> Result<&'a [T], DicosError> {
        self.validate_pixel_storage()?;
        let size = usize::from(self.rows().unwrap_or(0)) * usize::from(self.columns().unwrap_or(0));
        if index >= self.number_of_frames() as usize {
            return Err(DicosError::Validation(
                "floating-point frame index out of range".into(),
            ));
        }
        Ok(&values[index * size..(index + 1) * size])
    }

    pub(crate) fn validate_pixel_storage(&self) -> Result<(), DicosError> {
        let single = self.get(tag::FLOAT_PIXEL_DATA);
        let double = self.get(tag::DOUBLE_FLOAT_PIXEL_DATA);
        if single.is_none() && double.is_none() {
            if self.contains(tag::PIXEL_DATA_PROVIDER_URL) && self.contains(tag::PIXEL_DATA) {
                return Err(DicosError::Validation("multiple pixel data sources".into()));
            }
            return Ok(());
        }
        let (elem, bits, vr) = match (single, double) {
            (Some(e), None) => (e, 32, Vr::OF),
            (None, Some(e)) => (e, 64, Vr::OD),
            _ => return Err(invalid()),
        };
        let bytes = match &elem.value {
            Value::F32s(v) if bits == 32 => std::mem::size_of_val(v.as_slice()),
            Value::F64s(v) if bits == 64 => std::mem::size_of_val(v.as_slice()),
            Value::Bytes(v) => v.len(),
            _ => return Err(invalid()),
        };
        let count = match self.get(tag::NUMBER_OF_FRAMES) {
            None => 1,
            Some(e) => e.value.as_u32().ok_or_else(invalid)? as usize,
        };
        let size = usize::from(self.rows().unwrap_or(0)) * usize::from(self.columns().unwrap_or(0));
        if bytes == 0
            || size
                .checked_mul(count)
                .and_then(|n| n.checked_mul(usize::from(bits / 8)))
                != Some(bytes)
            || elem.vr != vr
            || self.is_encapsulated()
            || self.bits_allocated() != Some(bits)
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(1)
            || self.get_string(tag::PHOTOMETRIC_INTERPRETATION) != Some("MONOCHROME2")
            || [
                tag::PIXEL_DATA,
                tag::PIXEL_DATA_PROVIDER_URL,
                tag::BITS_STORED,
                tag::HIGH_BIT,
                tag::PIXEL_REPRESENTATION,
                tag::PLANAR_CONFIGURATION,
            ]
            .iter()
            .any(|&key| self.contains(key))
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// Replace pixels with native 32-bit MONOCHROME2 frames in Explicit VR Little Endian.
    pub fn set_float_frames(&mut self, frames: &[GrayImage<f32>]) -> Result<(), DicosError> {
        self.set_float_pixels(frames, |v| {
            Element::new(tag::FLOAT_PIXEL_DATA, Vr::OF, Value::F32s(v))
        })
    }

    /// Replace pixels with native 64-bit MONOCHROME2 frames in Explicit VR Little Endian.
    pub fn set_double_float_frames(&mut self, frames: &[GrayImage<f64>]) -> Result<(), DicosError> {
        self.set_float_pixels(frames, |v| {
            Element::new(tag::DOUBLE_FLOAT_PIXEL_DATA, Vr::OD, Value::F64s(v))
        })
    }

    fn set_float_pixels<T: Copy>(
        &mut self,
        frames: &[GrayImage<T>],
        element: impl FnOnce(Vec<T>) -> Element,
    ) -> Result<(), DicosError> {
        let first = frames.first().ok_or_else(invalid)?;
        let (w, h) = (first.width(), first.height());
        if !(1..=65535).contains(&w)
            || !(1..=65535).contains(&h)
            || frames.iter().any(|f| (f.width(), f.height()) != (w, h))
        {
            return Err(invalid());
        }
        let width = std::mem::size_of::<T>();
        let count = first
            .data()
            .len()
            .checked_mul(frames.len())
            .ok_or_else(invalid)?;
        if count > (u32::MAX as usize).min(isize::MAX as usize) / width {
            return Err(invalid());
        }
        let mut data = Vec::with_capacity(count);
        for frame in frames {
            data.extend_from_slice(frame.data());
        }
        self.clear_pixel_storage();
        for key in [
            tag::BITS_STORED,
            tag::HIGH_BIT,
            tag::PIXEL_REPRESENTATION,
            tag::PLANAR_CONFIGURATION,
            tag::PIXEL_PADDING_VALUE,
            tag::PIXEL_PADDING_RANGE_LIMIT,
            tag::SMALLEST_IMAGE_PIXEL_VALUE,
            tag::LARGEST_IMAGE_PIXEL_VALUE,
        ] {
            self.remove(key);
        }
        self.put_u16(tag::ROWS, Vr::US, h as u16);
        self.put_u16(tag::COLUMNS, Vr::US, w as u16);
        self.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, 1);
        self.put_u16(tag::BITS_ALLOCATED, Vr::US, (width * 8) as u16);
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME2");
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, frames.len().to_string());
        self.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        self.insert(element(data));
        Ok(())
    }
}
