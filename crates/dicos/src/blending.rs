//! Enhanced palette blending, PS3.3 C.7.6.23.
use crate::{
    attributes::valid_text,
    color::MAX_RGB_PIXELS,
    dimensions::sequence,
    modality::{invalid, single},
    tag, AlphaLut, Dataset, DicosError, Element, PaletteTransform, RgbImage, RgbLut, Tag, Value,
    VoiTransform, Vr,
};

/// Weight applied to the primary or secondary RGB input.
#[derive(Clone, Debug, PartialEq)]
pub enum BlendingLut {
    Constant(f64),
    Alpha1,
    Alpha2,
    /// Complement of the first weight. Only valid for the secondary input.
    OneMinus,
    /// Alpha 1 forms the high bits of the index and alpha 2 the low bits.
    Table {
        bits: u16,
        entries: Vec<u16>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlendingWeights {
    pub primary: BlendingLut,
    pub secondary: BlendingLut,
}

impl BlendingLut {
    fn validate(&self, function: Tag) -> Result<(), DicosError> {
        match self {
            Self::Constant(x) if !(0.0..=1.0).contains(x) => Err(invalid(
                tag::BLENDING_WEIGHT_CONSTANT,
                "weight outside [0, 1]",
            )),
            Self::OneMinus if function != tag::BLENDING_LUT_2_TRANSFER_FUNCTION => {
                Err(invalid(function, "ONE_MINUS requires weight 2"))
            }
            Self::Table { bits, entries } => {
                if !(8..=16).contains(bits)
                    || !entries.len().is_power_of_two()
                    || entries.len() > 65536
                {
                    return Err(invalid(
                        tag::BLENDING_LUT_DESCRIPTOR,
                        "invalid blending table size or precision",
                    ));
                }
                if entries.iter().any(|&v| u32::from(v) >= 1u32 << bits) {
                    return Err(invalid(
                        tag::BLENDING_LUT_DATA,
                        "weight exceeds table precision",
                    ));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn read(item: &Dataset, function: Tag) -> Result<Self, DicosError> {
        let lut = match single(item, function, Vr::CS)? {
            "CONSTANT" => {
                let key = tag::BLENDING_WEIGHT_CONSTANT;
                let Some(Element {
                    vr: Vr::FD,
                    value: Value::F64(v),
                    ..
                }) = item.get(key)
                else {
                    return Err(invalid(key, "expected one FD weight"));
                };
                Self::Constant(*v)
            }
            "ALPHA_1" => Self::Alpha1,
            "ALPHA_2" => Self::Alpha2,
            "ONE_MINUS" => Self::OneMinus,
            "TABLE" => {
                let key = tag::BLENDING_LUT_DESCRIPTOR;
                let Some(&[size, 0, bits]) = item
                    .get(key)
                    .filter(|e| e.vr == Vr::US)
                    .and_then(|e| e.value.as_u16s())
                else {
                    return Err(invalid(key, "expected zero-based blending table"));
                };
                let n = if size == 0 { 65536 } else { usize::from(size) };
                // Even an 8-bit blending table occupies one OW word per entry.
                let key = tag::BLENDING_LUT_DATA;
                let bytes = item
                    .get(key)
                    .filter(|e| e.vr == Vr::OW)
                    .and_then(|e| e.value.as_bytes())
                    .filter(|b| b.len() == n * 2)
                    .ok_or_else(|| invalid(key, "expected one word per weight"))?;
                Self::Table {
                    bits,
                    entries: crate::native_frame::unpack_words(bytes),
                }
            }
            _ => return Err(invalid(function, "unknown blending transfer function")),
        };
        lut.validate(function)?;
        Ok(lut)
    }

    fn encode(&self, function: Tag) -> Result<Dataset, DicosError> {
        self.validate(function)?;
        let mut item = Dataset::new();
        let name = match self {
            Self::Constant(x) => {
                item.insert(Element::new(
                    tag::BLENDING_WEIGHT_CONSTANT,
                    Vr::FD,
                    Value::F64(*x),
                ));
                "CONSTANT"
            }
            Self::Alpha1 => "ALPHA_1",
            Self::Alpha2 => "ALPHA_2",
            Self::OneMinus => "ONE_MINUS",
            Self::Table { bits, entries } => {
                item.insert(Element::new(
                    tag::BLENDING_LUT_DESCRIPTOR,
                    Vr::US,
                    Value::U16s(vec![entries.len() as u16, 0, *bits]),
                ));
                let bytes = entries.iter().flat_map(|v| v.to_le_bytes()).collect();
                item.insert(Element::new(
                    tag::BLENDING_LUT_DATA,
                    Vr::OW,
                    Value::Bytes(bytes),
                ));
                "TABLE"
            }
        };
        item.put_string(function, Vr::CS, name);
        Ok(item)
    }
}

impl Dataset {
    /// Read the two blending weights. Neither sequence is needed for grayscale P-Values.
    pub fn blending_weights(&self) -> Result<Option<BlendingWeights>, DicosError> {
        let a = sequence(self, tag::BLENDING_LUT_1_SEQUENCE)?;
        let b = sequence(self, tag::BLENDING_LUT_2_SEQUENCE)?;
        match (a, b) {
            (None, None) => Ok(None),
            (Some([a]), Some([b])) => Ok(Some(BlendingWeights {
                primary: BlendingLut::read(a, tag::BLENDING_LUT_1_TRANSFER_FUNCTION)?,
                secondary: BlendingLut::read(b, tag::BLENDING_LUT_2_TRANSFER_FUNCTION)?,
            })),
            _ => Err(invalid(
                tag::BLENDING_LUT_1_SEQUENCE,
                "expected one item in each blending sequence",
            )),
        }
    }

    /// Replace both weights after validating both transfer functions.
    pub fn set_blending_weights(&mut self, weights: &BlendingWeights) -> Result<(), DicosError> {
        let a = weights
            .primary
            .encode(tag::BLENDING_LUT_1_TRANSFER_FUNCTION)?;
        let b = weights
            .secondary
            .encode(tag::BLENDING_LUT_2_TRANSFER_FUNCTION)?;
        self.put_sequence(tag::BLENDING_LUT_1_SEQUENCE, vec![a]);
        self.put_sequence(tag::BLENDING_LUT_2_SEQUENCE, vec![b]);
        Ok(())
    }
}

/// Role of one data type in an enhanced palette assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataPath {
    PrimaryPValues,
    PrimarySingle,
    SecondarySingle,
    SecondaryHigh,
    SecondaryLow,
}

const PATHS: [(DataPath, &str); 5] = [
    (DataPath::PrimaryPValues, "PRIMARY_PVALUES"),
    (DataPath::PrimarySingle, "PRIMARY_SINGLE"),
    (DataPath::SecondarySingle, "SECONDARY_SINGLE"),
    (DataPath::SecondaryHigh, "SECONDARY_HIGH"),
    (DataPath::SecondaryLow, "SECONDARY_LOW"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct FrameAssignment {
    pub data_type: String,
    pub path: DataPath,
    /// Number of most significant bits to use. Defaults to Bits Stored.
    pub bits_mapped: Option<u16>,
    /// VOI alternatives in the assignment item, windows first.
    pub voi: Vec<VoiTransform>,
}

fn check_assignments(items: &[FrameAssignment]) -> Result<(), DicosError> {
    let err = || {
        invalid(
            tag::DATA_FRAME_ASSIGNMENT_SEQUENCE,
            "invalid or conflicting frame assignments",
        )
    };
    if !(1..=3).contains(&items.len()) {
        return Err(err());
    }
    for (i, a) in items.iter().enumerate() {
        if a.data_type.is_empty()
            || a.data_type.trim() != a.data_type
            || !valid_text(Vr::CS, &a.data_type)
            || a.bits_mapped == Some(0)
            || items[..i]
                .iter()
                .any(|b| b.data_type == a.data_type || b.path == a.path)
        {
            return Err(err());
        }
    }
    let has = |path| items.iter().any(|a| a.path == path);
    if (has(DataPath::PrimaryPValues) && items.len() != 1)
        || has(DataPath::SecondaryLow) != has(DataPath::SecondaryHigh)
        || (has(DataPath::SecondaryLow) && has(DataPath::SecondarySingle))
    {
        return Err(err());
    }
    Ok(())
}

impl Dataset {
    /// Read the Data Frame Assignment Sequence in wire order.
    pub fn frame_assignments(&self) -> Result<Vec<FrameAssignment>, DicosError> {
        let Some(items) = sequence(self, tag::DATA_FRAME_ASSIGNMENT_SEQUENCE)? else {
            return Ok(Vec::new());
        };
        if !(1..=3).contains(&items.len()) {
            return Err(invalid(
                tag::DATA_FRAME_ASSIGNMENT_SEQUENCE,
                "expected one to three assignments",
            ));
        }
        let mut assignments = Vec::new();
        for item in items {
            let name = single(item, tag::DATA_PATH_ASSIGNMENT, Vr::CS)?;
            let path = PATHS
                .iter()
                .find(|(_, s)| *s == name)
                .ok_or_else(|| invalid(tag::DATA_PATH_ASSIGNMENT, "unknown data path"))?
                .0;
            let key = tag::BITS_MAPPED_TO_COLOR_LUT;
            let bits_mapped = match item.get(key) {
                Some(Element {
                    vr: Vr::US,
                    value: Value::U16(bits),
                    ..
                }) => Some(*bits),
                None => None,
                _ => return Err(invalid(key, "expected one US bit count")),
            };
            assignments.push(FrameAssignment {
                data_type: single(item, tag::DATA_TYPE, Vr::CS)?.into(),
                path,
                bits_mapped,
                voi: item.voi_transforms(0)?,
            });
        }
        check_assignments(&assignments)?;
        Ok(assignments)
    }

    /// Replace the Data Frame Assignment Sequence. An empty slice clears it.
    pub fn set_frame_assignments(
        &mut self,
        assignments: &[FrameAssignment],
    ) -> Result<(), DicosError> {
        let key = tag::DATA_FRAME_ASSIGNMENT_SEQUENCE;
        if assignments.is_empty() {
            self.remove(key);
            return Ok(());
        }
        check_assignments(assignments)?;
        let mut items = Vec::new();
        for a in assignments {
            let mut item = Dataset::new();
            item.put_string(tag::DATA_TYPE, Vr::CS, &a.data_type);
            item.put_string(
                tag::DATA_PATH_ASSIGNMENT,
                Vr::CS,
                PATHS
                    .iter()
                    .find(|(path, _)| *path == a.path)
                    .ok_or_else(|| invalid(key, "unknown assignment"))?
                    .1,
            );
            if let Some(bits) = a.bits_mapped {
                item.put_u16(tag::BITS_MAPPED_TO_COLOR_LUT, Vr::US, bits);
            }
            item.set_voi_transforms(&a.voi)?;
            items.push(item);
        }
        self.put_sequence(key, items);
        Ok(())
    }
}

// The integer alpha and its precision must survive until the two alpha
// values have been concatenated. Only the weighted sum uses normalized values.
#[derive(Clone, Copy, Default)]
struct Sample {
    rgb: [f64; 3],
    alpha: u128,
    bits: u16,
}

fn max_value(bits: u16) -> u128 {
    (1u128 << bits) - 1
}

impl Sample {
    fn map(palette: &PaletteTransform, index: u128, bits: u16) -> Self {
        let rgb = match &palette.rgb {
            RgbLut::EqualRgb => [index as f64 / max_value(bits) as f64; 3],
            RgbLut::Table(p) => p.entries[index.min((p.entries.len() - 1) as u128) as usize]
                .map(|v| f64::from(v) / max_value(p.bits) as f64),
        };
        let (alpha, bits) = match &palette.alpha {
            Some(AlphaLut::Identity) => (index, bits),
            Some(AlphaLut::Table(v)) => {
                (u128::from(v[index.min((v.len() - 1) as u128) as usize]), 8)
            }
            _ => (1, 1),
        };
        Self { rgb, alpha, bits }
    }
}

impl BlendingLut {
    fn weight(&self, a: Sample, b: Sample, first: f64) -> Result<f64, DicosError> {
        let err = || {
            invalid(
                tag::BLENDING_LUT_DESCRIPTOR,
                "missing or oversized blending alpha input",
            )
        };
        Ok(match self {
            Self::Constant(v) => *v,
            Self::OneMinus => 1.0 - first,
            Self::Alpha1 if a.bits != 0 => a.alpha as f64 / max_value(a.bits) as f64,
            Self::Alpha2 if b.bits != 0 => b.alpha as f64 / max_value(b.bits) as f64,
            Self::Table { bits, entries }
                if a.bits != 0 && b.bits != 0 && a.bits + b.bits <= 16 =>
            {
                let index = ((a.alpha << b.bits) | b.alpha) as usize;
                f64::from(entries[index.min(entries.len() - 1)]) / max_value(*bits) as f64
            }
            _ => return Err(err()),
        })
    }
}

struct Plane {
    bits: u16,
    // Reuse the modality image allocation. Each mapped value has at most
    // 40 significant bits and is exactly representable in f64.
    indices: Vec<f64>,
}

impl Dataset {
    fn blending_plane(
        &self,
        frame: usize,
        assignment: &FrameAssignment,
        stored: u16,
        size: usize,
    ) -> Result<Plane, DicosError> {
        let bits = assignment.bits_mapped.unwrap_or(stored);
        if bits > stored {
            return Err(invalid(
                tag::BITS_MAPPED_TO_COLOR_LUT,
                "mapped precision exceeds Bits Stored",
            ));
        }
        let mut image = self.modality_frame(frame)?;
        if image.num_pixels() != size {
            return Err(invalid(tag::PIXEL_DATA, "inconsistent blending dimensions"));
        }
        let max = max_value(stored);
        let scale = if let Some(voi) = assignment.voi.first() {
            voi.apply(image.data_mut())?;
            max as f64
        } else {
            1.0
        };
        for value in image.data_mut() {
            let sample = (*value * scale).round();
            if !sample.is_finite() {
                return Err(invalid(tag::PIXEL_DATA, "nonfinite palette input"));
            }
            *value = ((sample as u128).min(max) >> (stored - bits)) as f64;
        }
        Ok(Plane {
            bits,
            indices: image.into_data(),
        })
    }

    /// Borrow the Data Type from the shared or per-frame Image Data Type macro.
    pub fn frame_data_type(&self, frame: usize) -> Result<Option<&str>, DicosError> {
        let key = tag::IMAGE_DATA_TYPE_SEQUENCE;
        match self.functional_group(frame, key)? {
            None => Ok(None),
            Some([item]) => {
                let name = single(item, tag::DATA_TYPE, Vr::CS)?;
                if name.is_empty() || !valid_text(Vr::CS, name) {
                    return Err(invalid(tag::DATA_TYPE, "invalid frame data type"));
                }
                Ok(Some(name))
            }
            _ => Err(invalid(key, "expected one Image Data Type item")),
        }
    }

    /// Blend one to three co-located frames in any order using their Image Data
    /// Type functional groups. See [`Self::blend_named_frames`] for the mapping.
    pub fn blend_frames(&self, frames: &[usize]) -> Result<RgbImage, DicosError> {
        self.blend_named_frames(&self.blend_names(frames)?)
    }

    pub(crate) fn blend_names(&self, frames: &[usize]) -> Result<Vec<(&str, usize)>, DicosError> {
        if !(1..=3).contains(&frames.len()) {
            return Err(invalid(
                tag::DATA_FRAME_ASSIGNMENT_SEQUENCE,
                "expected one to three frames",
            ));
        }
        let mut names = Vec::with_capacity(frames.len());
        for &i in frames {
            let name = self
                .frame_data_type(i)?
                .ok_or_else(|| invalid(tag::DATA_TYPE, "missing frame data type"))?;
            names.push((name, i));
        }
        Ok(names)
    }

    /// Blend co-located frames selected by Data Type and zero-based frame index.
    /// Applies modality processing and the first VOI alternative of each assignment,
    /// then maps the most significant stored bits. Returns full-range 16-bit RGB
    /// before ICC color management. The caller selects matching positions and orientations.
    /// For PRIMARY_PVALUES use [`Self::presentation_frame`] instead.
    pub fn blend_named_frames(&self, frames: &[(&str, usize)]) -> Result<RgbImage, DicosError> {
        let pixels = self.blended_pixels(frames)?;
        let mut out = Vec::new();
        out.try_reserve_exact(pixels.len())
            .map_err(|_| invalid(tag::PIXEL_DATA, "blended image too large"))?;
        for pixel in pixels {
            out.push(pixel?.map(|v| (v * 65535.).round() as u16));
        }
        RgbImage::from_data(
            self.columns().unwrap_or_default().into(),
            self.rows().unwrap_or_default().into(),
            out,
        )
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "invalid blended dimensions"))
    }

    pub(crate) fn blended_pixels(
        &self,
        frames: &[(&str, usize)],
    ) -> Result<impl ExactSizeIterator<Item = Result<[f64; 3], DicosError>>, DicosError> {
        let assignments = self.frame_assignments()?;
        let err = || {
            invalid(
                tag::DATA_FRAME_ASSIGNMENT_SEQUENCE,
                "expected one co-located frame per assigned color data type",
            )
        };
        if frames.is_empty() || frames.len() != assignments.len() {
            return Err(err());
        }
        for (i, &(name, frame)) in frames.iter().enumerate() {
            if frames[..i].iter().any(|&(_, other)| other == frame)
                || self
                    .frame_data_type(frame)?
                    .is_some_and(|declared| declared != name)
            {
                return Err(invalid(tag::DATA_TYPE, "duplicate or mislabeled frame"));
            }
        }
        let paths = self.enhanced_palettes()?.ok_or_else(err)?;
        let weights = self.blending_weights()?.ok_or_else(err)?;
        let stored = self
            .get_u16(tag::BITS_STORED)
            .filter(|v| (1..=40).contains(v))
            .ok_or_else(err)?;
        let w = self.columns().ok_or_else(err)?;
        let h = self.rows().ok_or_else(err)?;
        let size = usize::from(w) * usize::from(h);
        if size == 0 || size > MAX_RGB_PIXELS {
            return Err(err());
        }
        let (mut primary, mut secondary, mut low) = (None, None, None);
        for assignment in &assignments {
            let &(_, frame) = frames
                .iter()
                .find(|(name, _)| *name == assignment.data_type)
                .ok_or_else(err)?;
            let target = match assignment.path {
                DataPath::PrimaryPValues => return Err(err()),
                DataPath::PrimarySingle => &mut primary,
                DataPath::SecondarySingle | DataPath::SecondaryHigh => &mut secondary,
                DataPath::SecondaryLow => &mut low,
            };
            *target = Some(self.blending_plane(frame, assignment, stored, size)?);
        }
        if primary.is_some() != paths.primary.is_some()
            || secondary.is_some() != paths.secondary.is_some()
        {
            return Err(err());
        }
        let primary = primary.zip(paths.primary);
        let secondary = secondary.zip(paths.secondary);
        Ok((0..size).map(move |i| {
            let sample = |(plane, p): &(Plane, PaletteTransform), low: Option<&Plane>| {
                let mut index = plane.indices[i] as u128;
                let mut bits = plane.bits;
                if let Some(lo) = low {
                    index = (index << lo.bits) | lo.indices[i] as u128;
                    bits += lo.bits;
                }
                Sample::map(p, index, bits)
            };
            let a = primary
                .as_ref()
                .map(|p| sample(p, None))
                .unwrap_or_default();
            let b = secondary
                .as_ref()
                .map(|p| sample(p, low.as_ref()))
                .unwrap_or_default();
            let x = weights.primary.weight(a, b, 0.)?;
            let y = weights.secondary.weight(a, b, x)?;
            Ok(std::array::from_fn(|c| {
                (x * a.rgb[c] + y * b.rgb[c]).min(1.)
            }))
        }))
    }
}
