//! Stored integer samples to modality values (PS3.3 C.11.1 and C.7.6.16.2.9).
use crate::{
    attributes::{decimal, valid_text},
    dimensions::sequence,
    tag, Dataset, DicosError, Element, GrayImage, Tag, Value, Vr,
};

/// Linear mapping from stored sample values to modality units.
#[derive(Clone, Debug, PartialEq)]
pub struct Rescale {
    pub slope: f64,
    pub intercept: f64,
    /// Rescale Type, e.g. "HU". Some classic images omit it.
    pub units: Option<String>,
}

/// Direct mapping indexed by stored pixel values. The first and last entries
/// also apply to samples below and above the table's range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModalityLut {
    /// First mapped input, signed according to Pixel Representation.
    pub first: i32,
    /// Output precision, either 8 or 16 bits.
    pub bits: u16,
    /// One to 65,536 unsigned values.
    pub entries: Vec<u16>,
    /// Modality LUT Type.
    pub units: String,
    pub explanation: Option<String>,
}

/// First stage of the monochrome display pipeline, before windowing.
#[derive(Clone, Debug, PartialEq)]
pub enum ModalityTransform {
    Identity,
    Rescale(Rescale),
    Lut(ModalityLut),
}

pub(crate) fn invalid(key: Tag, reason: &str) -> DicosError {
    DicosError::InvalidValue {
        group: key.group,
        element: key.element,
        reason: reason.into(),
    }
}

pub(crate) fn single(ds: &Dataset, key: Tag, vr: Vr) -> Result<&str, DicosError> {
    let error = || invalid(key, "expected one text value");
    let elem = ds.get(key).filter(|e| e.vr == vr).ok_or_else(error)?;
    let s = match &elem.value {
        Value::Str(s) => s,
        Value::Strings(v) if v.len() == 1 => &v[0],
        _ => return Err(error()),
    };
    if s.contains('\\') {
        return Err(error());
    }
    Ok(s.trim_matches(' '))
}

pub(crate) fn label(ds: &Dataset, key: Tag) -> Result<Option<String>, DicosError> {
    if !ds.contains(key) {
        return Ok(None);
    }
    let s = single(ds, key, Vr::LO)?;
    Ok((!s.is_empty()).then(|| s.to_owned()))
}

fn has_rescale(ds: &Dataset) -> bool {
    [
        tag::RESCALE_INTERCEPT,
        tag::RESCALE_SLOPE,
        tag::RESCALE_TYPE,
    ]
    .iter()
    .any(|&t| ds.contains(t))
}

impl Rescale {
    fn read(ds: &Dataset) -> Result<Self, DicosError> {
        let number = |key| {
            single(ds, key, Vr::DS)?
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| invalid(key, "expected a finite decimal"))
        };
        Ok(Self {
            slope: number(tag::RESCALE_SLOPE)?,
            intercept: number(tag::RESCALE_INTERCEPT)?,
            units: label(ds, tag::RESCALE_TYPE)?,
        })
    }
}

pub(crate) fn signed_pixels(ds: &Dataset) -> Result<bool, DicosError> {
    match ds.pixel_representation() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(invalid(tag::PIXEL_REPRESENTATION, "expected 0 or 1")),
    }
}

// Image modality/VOI tables and softcopy presentation tables share storage
// but have different descriptor constraints.
#[derive(Clone, Copy)]
pub(crate) enum LutKind {
    Image { signed: bool },
    Presentation,
}

impl LutKind {
    fn signed(self) -> bool {
        matches!(self, Self::Image { signed: true })
    }

    pub(crate) fn validate(self, first: i32, bits: u16, count: usize) -> Result<(), DicosError> {
        let valid = match self {
            Self::Image { .. } => matches!(bits, 8 | 16),
            Self::Presentation => first == 0 && (8..=16).contains(&bits),
        };
        if !valid || !(1..=65536).contains(&count) {
            return Err(invalid(
                tag::LUT_DESCRIPTOR,
                "invalid LUT origin, depth or entry count",
            ));
        }
        Ok(())
    }
}

pub(crate) fn read_lut(item: &Dataset, kind: LutKind) -> Result<(i32, u16, Vec<u16>), DicosError> {
    let signed = kind.signed();
    let desc = item
        .get(tag::LUT_DESCRIPTOR)
        .filter(|e| e.vr == if signed { Vr::SS } else { Vr::US })
        .and_then(|e| e.value.as_u16s());
    let Some(&[size, first, bits]) = desc else {
        return Err(invalid(
            tag::LUT_DESCRIPTOR,
            "expected three words with matching signedness",
        ));
    };
    let first = if signed {
        i32::from(first as i16)
    } else {
        i32::from(first)
    };
    let count = if size == 0 { 65536 } else { usize::from(size) };
    kind.validate(first, bits, count)?;
    let err = || invalid(tag::LUT_DATA, "values disagree with LUT descriptor");
    let data = item.get(tag::LUT_DATA).ok_or_else(err)?;
    let entries = match (data.vr, &data.value) {
        (Vr::US, Value::U16(n)) if count == 1 => vec![*n],
        (Vr::US, Value::U16s(v)) if v.len() == count => v.clone(),
        // Packed 8-bit entries can also arrive as US words.
        (Vr::US, Value::U16(n)) if bits == 8 && count == 2 => {
            n.to_le_bytes().into_iter().map(u16::from).collect()
        }
        (Vr::US, Value::U16s(v)) if bits == 8 && v.len() == count.div_ceil(2) => v
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .take(count)
            .map(u16::from)
            .collect(),
        // OW words are normalized to little endian by the reader.
        (Vr::OW, Value::Bytes(b)) if bits == 8 && b.len() == count.next_multiple_of(2) => {
            b[..count].iter().copied().map(u16::from).collect()
        }
        // Also accept historical 8-bit LUTs allocated one word per entry.
        (Vr::OW, Value::Bytes(b)) if b.len() == 2 * count => b
            .chunks_exact(2)
            .map(|w| u16::from_le_bytes([w[0], w[1]]))
            .collect(),
        _ => return Err(err()),
    };
    if entries.iter().any(|&n| u32::from(n) >= (1u32 << bits)) {
        return Err(err());
    }
    Ok((first, bits, entries))
}

pub(crate) fn encode_lut(
    first: i32,
    bits: u16,
    entries: &[u16],
    kind: LutKind,
) -> Result<Dataset, DicosError> {
    let n = entries.len();
    kind.validate(first, bits, n)?;
    let signed = kind.signed();
    let first = if signed {
        i16::try_from(first).map(|x| x as u16)
    } else {
        u16::try_from(first)
    }
    .map_err(|_| {
        invalid(
            tag::LUT_DESCRIPTOR,
            "first mapped value outside pixel representation",
        )
    })?;
    if entries.iter().any(|&x| u32::from(x) >= (1u32 << bits)) {
        return Err(invalid(tag::LUT_DATA, "entry exceeds LUT precision"));
    }
    let bytes = if bits == 8 {
        let mut b: Vec<_> = entries.iter().map(|&v| v as u8).collect();
        b.resize(n.next_multiple_of(2), 0);
        b
    } else {
        entries.iter().flat_map(|n| n.to_le_bytes()).collect()
    };
    let mut item = Dataset::new();
    item.insert(Element::new(
        tag::LUT_DESCRIPTOR,
        if signed { Vr::SS } else { Vr::US },
        Value::U16s(vec![n as u16, first, bits]),
    ));
    item.insert(Element::new(tag::LUT_DATA, Vr::OW, Value::Bytes(bytes)));
    Ok(item)
}

impl ModalityLut {
    fn read(item: &Dataset, signed: bool) -> Result<Self, DicosError> {
        let (first, bits, entries) = read_lut(item, LutKind::Image { signed })?;
        let units = label(item, tag::MODALITY_LUT_TYPE)?
            .ok_or_else(|| invalid(tag::MODALITY_LUT_TYPE, "missing output units"))?;
        Ok(Self {
            first,
            bits,
            entries,
            units,
            explanation: label(item, tag::LUT_EXPLANATION)?,
        })
    }
}

impl Dataset {
    /// Resolve the shared, per-frame or classic modality transformation for a
    /// zero-based frame. Missing transforms are identity. Ambiguities are errors.
    pub fn modality_transform(&self, frame: usize) -> Result<ModalityTransform, DicosError> {
        let group = tag::PIXEL_VALUE_TRANSFORMATION_SEQUENCE;
        let local = self.functional_group(frame, group)?;
        let lut = sequence(self, tag::MODALITY_LUT_SEQUENCE)?;
        if let Some(items) = local {
            if lut.is_some() || has_rescale(self) {
                return Err(invalid(group, "conflicting top-level transformation"));
            }
            let [item] = items else {
                return Err(invalid(group, "expected one item"));
            };
            return Rescale::read(item).map(ModalityTransform::Rescale);
        }
        if let Some(items) = lut {
            let [item] = items else {
                return Err(invalid(tag::MODALITY_LUT_SEQUENCE, "expected one item"));
            };
            if has_rescale(self) {
                return Err(invalid(
                    tag::MODALITY_LUT_SEQUENCE,
                    "conflicting rescale attributes",
                ));
            }
            return ModalityLut::read(item, signed_pixels(self)?).map(ModalityTransform::Lut);
        }
        if has_rescale(self) {
            return Rescale::read(self).map(ModalityTransform::Rescale);
        }
        Ok(ModalityTransform::Identity)
    }

    pub(crate) fn stored_range(&self) -> Result<(f64, f64), DicosError> {
        let bits = self
            .get_u16(tag::BITS_STORED)
            .filter(|b| (1..=64).contains(b))
            .ok_or_else(|| invalid(tag::BITS_STORED, "expected integer precision"))?;
        let signed = signed_pixels(self)?;
        let limit = (1u128 << (bits - u16::from(signed))) as f64;
        Ok((if signed { -limit } else { 0. }, limit - 1.))
    }

    /// Decode integer monochrome samples in modality units. Includes padding
    /// samples. Does not apply windowing, MONOCHROME1 inversion or real-world mapping.
    /// Integer magnitudes above 2^53 may round during conversion to f64.
    pub fn modality_frame(&self, frame: usize) -> Result<GrayImage<f64>, DicosError> {
        self.map_modality_frame(frame, &self.modality_transform(frame)?)
    }

    pub(crate) fn map_modality_frame(
        &self,
        frame: usize,
        transform: &ModalityTransform,
    ) -> Result<GrayImage<f64>, DicosError> {
        let signed = signed_pixels(self)?;
        match self.bits_allocated() {
            Some(1 | 8 | 16) => transform.map(self.gray_frame(frame)?, |x| {
                if signed {
                    i64::from(x as i16)
                } else {
                    i64::from(x)
                }
            }),
            Some(24 | 32) => transform.map(self.gray32_frame(frame)?, |x| {
                if signed {
                    i64::from(x as i32)
                } else {
                    i64::from(x)
                }
            }),
            Some(40 | 48 | 56 | 64) => transform.map(self.gray64_frame(frame)?, |x| {
                if signed {
                    i128::from(x as i64)
                } else {
                    i128::from(x)
                }
            }),
            _ => Err(invalid(
                tag::BITS_ALLOCATED,
                "unsupported integer precision",
            )),
        }
    }
}

impl ModalityTransform {
    pub(crate) fn map_sample(&self, x: impl Into<i128>) -> Result<f64, DicosError> {
        let x = x.into();
        let y = match self {
            Self::Identity => x as f64,
            Self::Rescale(r) => x as f64 * r.slope + r.intercept,
            Self::Lut(lut) => {
                let index = (x - i128::from(lut.first)).clamp(0, lut.entries.len() as i128 - 1);
                f64::from(lut.entries[index as usize])
            }
        };
        if !y.is_finite() {
            return Err(invalid(tag::RESCALE_SLOPE, "non-finite modality value"));
        }
        Ok(y)
    }

    fn map<T: Copy, S: Into<i128>>(
        &self,
        image: GrayImage<T>,
        sample: impl Fn(T) -> S,
    ) -> Result<GrayImage<f64>, DicosError> {
        let (w, h) = (image.width(), image.height());
        let mut out = Vec::new();
        out.try_reserve_exact(image.num_pixels()).map_err(|_| {
            DicosError::Validation("modality image exceeds allocation limit".into())
        })?;
        for &pixel in image.data() {
            let x = sample(pixel);
            let y = self.map_sample(x)?;
            out.push(y);
        }
        GrayImage::from_data(w, h, out)
            .ok_or_else(|| invalid(tag::PIXEL_DATA, "invalid modality image dimensions"))
    }
}

pub(crate) fn label_element(key: Tag, value: &str) -> Result<Element, DicosError> {
    if !valid_text(Vr::LO, value) || value.contains('\\') || value.trim().is_empty() {
        return Err(invalid(key, "expected a nonempty single LO value"));
    }
    Ok(Element::new(key, Vr::LO, Value::Str(value.to_owned())))
}

impl Rescale {
    fn encode(&self) -> Result<[Element; 3], DicosError> {
        let units = self
            .units
            .as_deref()
            .ok_or_else(|| invalid(tag::RESCALE_TYPE, "specify output units"))?;
        let number = |key, n| decimal(key, n).map(|s| Element::new(key, Vr::DS, Value::Str(s)));
        Ok([
            number(tag::RESCALE_SLOPE, self.slope)?,
            number(tag::RESCALE_INTERCEPT, self.intercept)?,
            label_element(tag::RESCALE_TYPE, units)?,
        ])
    }
}

impl ModalityLut {
    fn encode(&self, signed: bool) -> Result<Dataset, DicosError> {
        let mut item = encode_lut(
            self.first,
            self.bits,
            &self.entries,
            LutKind::Image { signed },
        )?;
        item.insert(label_element(tag::MODALITY_LUT_TYPE, &self.units)?);
        if let Some(s) = &self.explanation {
            item.insert(label_element(tag::LUT_EXPLANATION, s)?);
        }
        Ok(item)
    }
}

impl Dataset {
    /// Replace the classic modality LUT or rescale pair. Identity removes both.
    /// Set pixel representation before writing a LUT. Specify units when writing.
    pub fn set_modality_transform(
        &mut self,
        transform: &ModalityTransform,
    ) -> Result<(), DicosError> {
        for key in [
            tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        ] {
            if sequence(self, key)?.is_some_and(|items| {
                items
                    .iter()
                    .any(|ds| ds.contains(tag::PIXEL_VALUE_TRANSFORMATION_SEQUENCE))
            }) {
                return Err(invalid(
                    key,
                    "existing frame transforms conflict with classic modality data",
                ));
            }
        }
        let elements = match transform {
            ModalityTransform::Identity => Vec::new(),
            ModalityTransform::Rescale(r) => r.encode()?.into(),
            ModalityTransform::Lut(lut) => vec![Element::new(
                tag::MODALITY_LUT_SEQUENCE,
                Vr::SQ,
                Value::Sequence(vec![lut.encode(signed_pixels(self)?)?]),
            )],
        };
        for key in [
            tag::MODALITY_LUT_SEQUENCE,
            tag::RESCALE_INTERCEPT,
            tag::RESCALE_SLOPE,
            tag::RESCALE_TYPE,
        ] {
            self.remove(key);
        }
        for element in elements {
            self.insert(element);
        }
        Ok(())
    }

    /// Write one linear mapping per stored frame. Identical mappings can share
    /// one functional group. Existing per-frame items retain their other fields.
    pub fn set_frame_rescales(&mut self, rescales: &[Rescale]) -> Result<(), DicosError> {
        let group = tag::PIXEL_VALUE_TRANSFORMATION_SEQUENCE;
        if has_rescale(self) || self.contains(tag::MODALITY_LUT_SEQUENCE) {
            return Err(invalid(
                group,
                "remove classic modality data before adding frame transforms",
            ));
        }
        let values = rescales
            .iter()
            .map(|r| r.encode().map(|fields| [fields]))
            .collect::<Result<_, _>>()?;
        self.set_frame_groups([group], values, &[])
    }
}
