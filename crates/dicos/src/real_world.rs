//! Real World Value Mapping Macro (PS3.3 C.7.6.16.2.11).
use std::ops::RangeInclusive;

use crate::{
    attributes::valid_text,
    dimensions::{sequence, take_items},
    modality::{invalid, signed_pixels, single},
    tag::{self, REAL_WORLD_VALUE_MAPPING_SEQUENCE as GROUP},
    CodedEntry, Dataset, DicosError, Element, GrayImage, ModalityTransform, Tag, Value, Vr,
};

const BOUNDS: [(Tag, Tag); 2] = [
    (
        tag::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
        tag::DOUBLE_FLOAT_REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
    ),
    (
        tag::REAL_WORLD_VALUE_LAST_VALUE_MAPPED,
        tag::DOUBLE_FLOAT_REAL_WORLD_VALUE_LAST_VALUE_MAPPED,
    ),
];

/// One conversion directly from stored pixels, independent of modality and VOI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RealWorldTransform<'a> {
    Linear {
        slope: f64,
        intercept: f64,
    },
    /// One output per integer, starting at the inclusive lower bound.
    Lut(&'a [f64]),
}

/// A labeled alternative in Real World Value Mapping Sequence. Alternatives may overlap.
#[derive(Clone, Debug, PartialEq)]
pub struct RealWorldMapping<'a> {
    pub label: &'a str,
    pub explanation: &'a str,
    pub units: CodedEntry<'a>,
    /// Optional content items, preserved without interpreting the quantity template.
    pub quantity_definition: &'a [Dataset],
    pub range: RangeInclusive<f64>,
    pub transform: RealWorldTransform<'a>,
}

fn floating(ds: &Dataset) -> bool {
    ds.contains(tag::FLOAT_PIXEL_DATA) || ds.contains(tag::DOUBLE_FLOAT_PIXEL_DATA)
}

// Float images omit Pixel Representation. Their integer bounds are always SS,
// but the pixel element follows the functional groups in the input stream.
pub(crate) fn resolve_implicit_bounds(ds: &mut Dataset) {
    if !floating(ds) {
        return;
    }
    fn fix(ds: &mut Dataset) {
        if let Some(Value::Sequence(items)) = ds.get_mut(GROUP).map(|e| &mut e.value) {
            for item in items {
                for (key, _) in BOUNDS {
                    if let Some(e) = item.get_mut(key) {
                        if let Value::U16(n) = e.value {
                            e.vr = Vr::SS;
                            e.value = Value::I16(n as i16);
                        }
                    }
                }
            }
        }
    }
    fix(ds);
    for key in [
        tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
    ] {
        if let Some(Value::Sequence(groups)) = ds.get_mut(key).map(|e| &mut e.value) {
            for group in groups {
                fix(group);
            }
        }
    }
}

fn doubles(ds: &Dataset, key: Tag) -> Result<&[f64], DicosError> {
    match ds.get(key).filter(|e| e.vr == Vr::FD).map(|e| &e.value) {
        Some(Value::F64(x)) => Ok(std::slice::from_ref(x)),
        Some(Value::F64s(xs)) => Ok(xs),
        _ => Err(invalid(key, "expected FD values")),
    }
}

fn number(ds: &Dataset, key: Tag) -> Result<f64, DicosError> {
    match doubles(ds, key)? {
        [x] if x.is_finite() => Ok(*x),
        _ => Err(invalid(key, "expected one finite FD value")),
    }
}

impl<'a> RealWorldMapping<'a> {
    /// Return None for an unmapped input, including NaN.
    pub fn apply(&self, sample: f64) -> Option<f64> {
        if !self.range.contains(&sample) {
            return None;
        }
        match self.transform {
            RealWorldTransform::Linear { slope, intercept } => Some(sample * slope + intercept),
            RealWorldTransform::Lut(values) => {
                let offset = sample - self.range.start();
                if offset.fract() != 0.0 {
                    return None;
                }
                values.get(offset as usize).copied()
            }
        }
    }

    fn read(ds: &'a Dataset, float: bool, signed: bool) -> Result<Self, DicosError> {
        let text = |key, vr| {
            let s = single(ds, key, vr)?;
            if s.is_empty() || !valid_text(vr, s) {
                return Err(invalid(key, "invalid mapping text"));
            }
            Ok(s)
        };
        let bound = |(key, double)| {
            if ds.contains(double) {
                if !float || ds.contains(key) {
                    return Err(invalid(double, "conflicting or non-floating range"));
                }
                return number(ds, double);
            }
            match ds.get(key).map(|e| (e.vr, &e.value)) {
                Some((Vr::SS, Value::I16(v))) if signed => Ok(f64::from(*v)),
                // Some float maps use US for nonnegative bounds that fit in SS.
                Some((Vr::US, Value::U16(v))) if !signed || (float && *v <= i16::MAX as u16) => {
                    Ok(f64::from(*v))
                }
                _ => Err(invalid(key, "missing range or incorrect signedness")),
            }
        };
        let first = bound(BOUNDS[0])?;
        let last = bound(BOUNDS[1])?;
        if first > last {
            return Err(invalid(GROUP, "reversed range"));
        }
        let transform = if ds.contains(tag::REAL_WORLD_VALUE_LUT_DATA) {
            let values = doubles(ds, tag::REAL_WORLD_VALUE_LUT_DATA)?;
            if float
                || ds.contains(tag::REAL_WORLD_VALUE_SLOPE)
                || ds.contains(tag::REAL_WORLD_VALUE_INTERCEPT)
                || values.len() != (last - first) as usize + 1
            {
                return Err(invalid(
                    tag::REAL_WORLD_VALUE_LUT_DATA,
                    "expected one output per integer and no linear mapping",
                ));
            }
            RealWorldTransform::Lut(values)
        } else {
            RealWorldTransform::Linear {
                slope: number(ds, tag::REAL_WORLD_VALUE_SLOPE)?,
                intercept: number(ds, tag::REAL_WORLD_VALUE_INTERCEPT)?,
            }
        };
        let Some([units]) = sequence(ds, tag::MEASUREMENT_UNITS_CODE_SEQUENCE)? else {
            return Err(invalid(
                tag::MEASUREMENT_UNITS_CODE_SEQUENCE,
                "expected one unit code",
            ));
        };
        let quantity_definition = match sequence(ds, tag::QUANTITY_DEFINITION_SEQUENCE)? {
            Some([]) => {
                return Err(invalid(
                    tag::QUANTITY_DEFINITION_SEQUENCE,
                    "empty quantity definition",
                ))
            }
            items => items.unwrap_or_default(),
        };
        Ok(Self {
            label: text(tag::LUT_LABEL, Vr::SH)?,
            explanation: text(tag::LUT_EXPLANATION, Vr::LO)?,
            units: units.coded_entry()?,
            quantity_definition,
            range: first..=last,
            transform,
        })
    }

    fn encode(&self, float: bool, signed: bool) -> Result<Dataset, DicosError> {
        let mut item = Dataset::new();
        item.put_string(tag::LUT_LABEL, Vr::SH, self.label);
        item.put_string(tag::LUT_EXPLANATION, Vr::LO, self.explanation);
        let mut units = Dataset::new();
        units.set_coded_entry(&self.units)?;
        item.put_sequence(tag::MEASUREMENT_UNITS_CODE_SEQUENCE, vec![units]);
        if !self.quantity_definition.is_empty() {
            item.put_sequence(
                tag::QUANTITY_DEFINITION_SEQUENCE,
                self.quantity_definition.to_vec(),
            );
        }
        for ((key, double), &v) in BOUNDS
            .into_iter()
            .zip([self.range.start(), self.range.end()])
        {
            let elem = if float {
                Element::new(double, Vr::FD, Value::F64(v))
            } else if signed && f64::from(v as i16) == v {
                Element::new(key, Vr::SS, Value::I16(v as i16))
            } else if !signed && f64::from(v as u16) == v {
                Element::new(key, Vr::US, Value::U16(v as u16))
            } else {
                return Err(invalid(key, "bound does not fit pixel representation"));
            };
            item.insert(elem);
        }
        match self.transform {
            RealWorldTransform::Linear { slope, intercept } => {
                item.insert(Element::new(
                    tag::REAL_WORLD_VALUE_SLOPE,
                    Vr::FD,
                    Value::F64(slope),
                ));
                item.insert(Element::new(
                    tag::REAL_WORLD_VALUE_INTERCEPT,
                    Vr::FD,
                    Value::F64(intercept),
                ));
            }
            RealWorldTransform::Lut(values) => {
                if values.len() > 65536 {
                    return Err(invalid(tag::REAL_WORLD_VALUE_LUT_DATA, "too many entries"));
                }
                item.insert(Element::new(
                    tag::REAL_WORLD_VALUE_LUT_DATA,
                    Vr::FD,
                    Value::F64s(values.to_vec()),
                ));
            }
        }
        RealWorldMapping::read(&item, float, signed)?;
        Ok(item)
    }
}

impl Dataset {
    /// Return the alternatives in sequence order for a zero-based frame.
    /// No mapping yields an empty vector. Ambiguous sources are errors.
    pub fn real_world_mappings(
        &self,
        frame: usize,
    ) -> Result<Vec<RealWorldMapping<'_>>, DicosError> {
        let items = match (sequence(self, GROUP)?, self.functional_group(frame, GROUP)?) {
            (None, None) => return Ok(Vec::new()),
            (Some(_), Some(_)) => {
                return Err(invalid(GROUP, "conflicting top-level and frame mappings"))
            }
            (Some(items), None) | (None, Some(items)) => items,
        };
        if items.is_empty() {
            return Err(invalid(GROUP, "empty mapping sequence"));
        }
        let float = floating(self);
        let signed = float || signed_pixels(self)?;
        items
            .iter()
            .map(|item| RealWorldMapping::read(item, float, signed))
            .collect()
    }

    /// Convert a monochrome frame using one zero-based mapping index.
    /// NaN denotes samples outside the mapping range. No modality transform,
    /// VOI or photometric inversion is applied.
    pub fn real_world_frame(
        &self,
        frame: usize,
        index: usize,
    ) -> Result<GrayImage<f64>, DicosError> {
        let mappings = self.real_world_mappings(frame)?;
        let mapping = mappings
            .get(index)
            .ok_or_else(|| invalid(GROUP, "mapping index out of range"))?;
        let apply = |x| mapping.apply(x).unwrap_or(f64::NAN);
        if floating(self) {
            let values = if self.contains(tag::FLOAT_PIXEL_DATA) {
                self.float_frame(frame)?
                    .iter()
                    .map(|&v| apply(f64::from(v)))
                    .collect()
            } else {
                self.double_float_frame(frame)?
                    .iter()
                    .copied()
                    .map(apply)
                    .collect()
            };
            return GrayImage::from_data(
                u32::from(self.columns().unwrap_or(0)),
                u32::from(self.rows().unwrap_or(0)),
                values,
            )
            .ok_or_else(|| invalid(GROUP, "invalid frame dimensions"));
        }
        let mut image = self.map_modality_frame(frame, &ModalityTransform::Identity)?;
        for v in image.data_mut() {
            *v = apply(*v);
        }
        Ok(image)
    }

    fn encode_mappings(
        &self,
        mappings: &[RealWorldMapping<'_>],
    ) -> Result<Vec<Dataset>, DicosError> {
        if mappings.is_empty() {
            return Err(invalid(GROUP, "empty mapping sequence"));
        }
        let float = floating(self);
        let signed = float || signed_pixels(self)?;
        mappings.iter().map(|m| m.encode(float, signed)).collect()
    }

    /// Replace the top-level sequence, including all of its items.
    /// Use only where the image IOD permits a top-level mapping.
    pub fn set_real_world_mappings(
        &mut self,
        mappings: &[RealWorldMapping<'_>],
    ) -> Result<(), DicosError> {
        for key in [
            tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        ] {
            if sequence(self, key)?.is_some_and(|items| items.iter().any(|g| g.contains(GROUP))) {
                return Err(invalid(GROUP, "frame mappings already present"));
            }
        }
        let items = self.encode_mappings(mappings)?;
        self.put_sequence(GROUP, items);
        Ok(())
    }

    /// Replace all mapping items for each frame. Equal sets are stored once
    /// in the shared group. Unrelated functional groups are preserved.
    pub fn set_frame_real_world_mappings(
        &mut self,
        rows: &[&[RealWorldMapping<'_>]],
    ) -> Result<(), DicosError> {
        let count = self.frame_count_for_groups()?;
        if self.contains(GROUP)
            || count != rows.len()
            || count > i32::MAX as usize
            || !self.pixel_count_matches(count)
        {
            return Err(invalid(
                GROUP,
                "expected one mapping set per frame and no top-level mappings",
            ));
        }
        self.validate_pixel_storage()?;
        for i in 0..count {
            self.functional_group(i, GROUP)?;
        }
        let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let local = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let same = rows.iter().skip(1).all(|row| *row == rows[0]);
        let mut encoded = rows[..if same { 1 } else { count }]
            .iter()
            .map(|row| self.encode_mappings(row))
            .collect::<Result<Vec<_>, _>>()?;
        let mut common = take_items(self, shared).pop().unwrap_or_default();
        let mut frames = take_items(self, local);
        if same {
            common.put_sequence(GROUP, encoded.pop().unwrap());
            for frame in &mut frames {
                frame.remove(GROUP);
            }
        } else {
            common.remove(GROUP);
            frames.resize_with(count, Dataset::new);
            for (frame, items) in frames.iter_mut().zip(encoded) {
                frame.put_sequence(GROUP, items);
            }
        }
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, count.to_string());
        self.put_sequence(shared, vec![common]);
        if !frames.is_empty() {
            self.put_sequence(local, frames);
        }
        Ok(())
    }
}
