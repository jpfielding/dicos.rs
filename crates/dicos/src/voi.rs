//! Value of Interest transformations (PS3.3 C.11.2 and C.7.6.16.2.10).
use crate::{
    attributes::{decimal, valid_text},
    dimensions::sequence,
    modality::{encode_lut, invalid, label, label_element, read_lut, LutKind},
    tag, Dataset, DicosError, Element, GrayImage, ModalityTransform, Tag, Value, Vr,
};

const KEYS: [Tag; 5] = [
    tag::WINDOW_CENTER,
    tag::WINDOW_WIDTH,
    tag::WINDOW_CENTER_WIDTH_EXPLANATION,
    tag::VOI_LUT_FUNCTION,
    tag::VOI_LUT_SEQUENCE,
];

/// Interpretation of window center and width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowFunction {
    /// DICOM's default, including the half-sample offset and width-one threshold.
    #[default]
    Linear,
    /// Symmetric about the specified center.
    LinearExact,
    /// Smooth sigmoid with midpoint at the specified center.
    Sigmoid,
}

impl WindowFunction {
    fn name(self) -> &'static str {
        match self {
            Self::Linear => "LINEAR",
            Self::LinearExact => "LINEAR_EXACT",
            Self::Sigmoid => "SIGMOID",
        }
    }

    fn check(self, center: f64, width: f64) -> Result<(), DicosError> {
        if !center.is_finite() {
            return Err(invalid(tag::WINDOW_CENTER, "expected finite center"));
        }
        if !width.is_finite() || width <= 0. || (self == Self::Linear && width < 1.) {
            return Err(invalid(
                tag::WINDOW_WIDTH,
                "LINEAR requires width >= 1, other functions require width > 0",
            ));
        }
        Ok(())
    }

    fn map(self, x: f64, c: f64, w: f64) -> f64 {
        match self {
            Self::Linear if w == 1. => f64::from(x > c - 0.5),
            Self::Linear => ((x - (c - 0.5)) / (w - 1.) + 0.5).clamp(0., 1.),
            Self::LinearExact => ((x - c) / w + 0.5).clamp(0., 1.),
            Self::Sigmoid => 1. / (1. + (-4. * ((x - c) / w)).exp()),
        }
    }
}

/// One alternative for mapping modality values to normalized display values.
#[derive(Clone, Debug, PartialEq)]
pub enum VoiTransform {
    Window {
        center: f64,
        width: f64,
        function: WindowFunction,
        explanation: Option<String>,
    },
    Lut {
        first: i32,
        bits: u16,
        entries: Vec<u16>,
        explanation: Option<String>,
    },
}

impl VoiTransform {
    /// A default LINEAR window. Width must be at least one.
    pub fn window(center: f64, width: f64) -> Self {
        Self::Window {
            center,
            width,
            function: WindowFunction::Linear,
            explanation: None,
        }
    }

    /// Map a slice of modality values to 0..=1 in place. Integer tables use
    /// the lower entry for fractional indices and clamp outside their range.
    /// NaN stays NaN. No photometric or presentation inversion is applied.
    pub fn apply(&self, values: &mut [f64]) -> Result<(), DicosError> {
        match self {
            Self::Window {
                center,
                width,
                function,
                ..
            } => {
                function.check(*center, *width)?;
                for x in values.iter_mut().filter(|v| !v.is_nan()) {
                    *x = function.map(*x, *center, *width);
                }
            }
            Self::Lut {
                first,
                bits,
                entries,
                ..
            } => {
                if !matches!(bits, 8 | 16)
                    || !(1..=65536).contains(&entries.len())
                    || (*bits == 8 && entries.iter().any(|&x| x > 255))
                {
                    return Err(invalid(tag::LUT_DATA, "invalid image VOI table"));
                }
                let max = f64::from((1u32 << *bits) - 1);
                for x in values.iter_mut().filter(|v| !v.is_nan()) {
                    let i = (*x - f64::from(*first)) as usize;
                    *x = f64::from(entries[i.min(entries.len() - 1)]) / max;
                }
            }
        }
        Ok(())
    }
}

fn parts(ds: &Dataset, key: Tag, vr: Vr) -> Result<Vec<&str>, DicosError> {
    let Some(e) = ds.get(key) else {
        return Ok(Vec::new());
    };
    let error = || invalid(key, "expected text with matching VR");
    if e.vr != vr {
        return Err(error());
    }
    let values = match &e.value {
        Value::Str(s) => std::slice::from_ref(s),
        Value::Strings(v) => v.as_slice(),
        _ => return Err(error()),
    };
    Ok(values
        .iter()
        .flat_map(|s| s.split('\\'))
        .map(|s| s.trim_matches(' '))
        .collect())
}

fn has_voi(ds: &Dataset) -> bool {
    KEYS.iter().any(|&k| ds.contains(k))
}

impl Dataset {
    // PS3.3 C.11.2.1.1 uses the domain after modality transformation.
    pub(crate) fn voi_signed(&self, frame: usize) -> Result<bool, DicosError> {
        if self.contains(tag::MODALITY_LUT_SEQUENCE) {
            return Ok(false);
        }
        match self.modality_transform(frame)? {
            ModalityTransform::Identity => Ok(self.pixel_representation() == Some(1)),
            ModalityTransform::Lut(_) => Ok(false),
            ModalityTransform::Rescale(r) => {
                let (min, max) = self.stored_range()?;
                Ok(r.units.as_deref() == Some("HU")
                    || r.slope * min + r.intercept < 0.
                    || r.slope * max + r.intercept < 0.)
            }
        }
    }

    /// Read all alternatives for a zero-based frame, windows first and tables
    /// second. An empty list indicates that no VOI transform is supplied.
    pub fn voi_transforms(&self, frame: usize) -> Result<Vec<VoiTransform>, DicosError> {
        let group = tag::FRAME_VOI_LUT_SEQUENCE;
        let source = match self.functional_group(frame, group)? {
            Some([item]) if !has_voi(self) && has_voi(item) => item,
            Some(_) => {
                return Err(invalid(
                    group,
                    "expected one nonempty VOI item without top-level alternatives",
                ))
            }
            None => self,
        };
        let centers = parts(source, tag::WINDOW_CENTER, Vr::DS)?;
        let widths = parts(source, tag::WINDOW_WIDTH, Vr::DS)?;
        let names = parts(source, tag::WINDOW_CENTER_WIDTH_EXPLANATION, Vr::LO)?;
        let functions = parts(source, tag::VOI_LUT_FUNCTION, Vr::CS)?;
        if centers.len() != widths.len() || (!names.is_empty() && names.len() != centers.len()) {
            return Err(invalid(
                tag::WINDOW_CENTER,
                "mismatched window centers, widths or explanations",
            ));
        }
        if centers.is_empty() && !functions.is_empty() {
            return Err(invalid(tag::VOI_LUT_FUNCTION, "function requires a window"));
        }
        let function = match functions.as_slice() {
            [] | ["LINEAR"] => WindowFunction::Linear,
            ["LINEAR_EXACT"] => WindowFunction::LinearExact,
            ["SIGMOID"] => WindowFunction::Sigmoid,
            _ => {
                return Err(invalid(
                    tag::VOI_LUT_FUNCTION,
                    "unknown or multiple VOI functions",
                ))
            }
        };
        let mut out = Vec::new();
        for (i, (c, w)) in centers.into_iter().zip(widths).enumerate() {
            let center = c
                .parse()
                .map_err(|_| invalid(tag::WINDOW_CENTER, "invalid decimal"))?;
            let width = w
                .parse()
                .map_err(|_| invalid(tag::WINDOW_WIDTH, "invalid decimal"))?;
            function.check(center, width)?;
            let explanation = names
                .get(i)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            out.push(VoiTransform::Window {
                center,
                width,
                function,
                explanation,
            });
        }
        if let Some(items) = sequence(source, tag::VOI_LUT_SEQUENCE)? {
            if items.is_empty() {
                return Err(invalid(
                    tag::VOI_LUT_SEQUENCE,
                    "expected at least one table",
                ));
            }
            let signed = self.voi_signed(frame)?;
            for item in items {
                let (first, bits, entries) = read_lut(item, LutKind::Image { signed })?;
                out.push(VoiTransform::Lut {
                    first,
                    bits,
                    entries,
                    explanation: label(item, tag::LUT_EXPLANATION)?,
                });
            }
        }
        Ok(out)
    }

    /// Apply a selected VOI transform after the frame's modality transform.
    /// Floating-point frames supply the input values directly.
    pub fn voi_frame(
        &self,
        frame: usize,
        transform: &VoiTransform,
    ) -> Result<GrayImage<f64>, DicosError> {
        let mut image = if self.contains(tag::FLOAT_PIXEL_DATA)
            || self.contains(tag::DOUBLE_FLOAT_PIXEL_DATA)
        {
            let pixels = if self.contains(tag::FLOAT_PIXEL_DATA) {
                self.float_frame(frame)?
                    .iter()
                    .copied()
                    .map(f64::from)
                    .collect()
            } else {
                self.double_float_frame(frame)?.to_vec()
            };
            GrayImage::from_data(
                self.columns().unwrap_or(0).into(),
                self.rows().unwrap_or(0).into(),
                pixels,
            )
            .ok_or_else(|| invalid(tag::ROWS, "invalid floating-point frame dimensions"))?
        } else {
            self.modality_frame(frame)?
        };
        transform.apply(image.data_mut())?;
        Ok(image)
    }
}

const GROUPS: [Tag; 2] = [
    tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
    tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
];

impl Dataset {
    fn encode_voi(
        &self,
        frame: usize,
        choices: &[VoiTransform],
    ) -> Result<Vec<Element>, DicosError> {
        let mut centers = vec![];
        let mut widths = vec![];
        let mut names = vec![];
        let mut tables = vec![];
        let mut function = None;
        for choice in choices {
            match choice {
                VoiTransform::Window {
                    center,
                    width,
                    function: f,
                    explanation,
                } => {
                    f.check(*center, *width)?;
                    if function.replace(*f).is_some_and(|old| old != *f) {
                        return Err(invalid(
                            tag::VOI_LUT_FUNCTION,
                            "all windows must share one function",
                        ));
                    }
                    centers.push(decimal(tag::WINDOW_CENTER, *center)?);
                    widths.push(decimal(tag::WINDOW_WIDTH, *width)?);
                    if let Some(s) = explanation {
                        if !valid_text(Vr::LO, s) || s.contains('\\') || s.trim().is_empty() {
                            return Err(invalid(
                                tag::WINDOW_CENTER_WIDTH_EXPLANATION,
                                "invalid window explanation",
                            ));
                        }
                    }
                    names.push(explanation.clone().unwrap_or_default());
                }
                VoiTransform::Lut {
                    first,
                    bits,
                    entries,
                    explanation,
                } => {
                    let mut item = encode_lut(
                        *first,
                        *bits,
                        entries,
                        LutKind::Image {
                            signed: self.voi_signed(frame)?,
                        },
                    )?;
                    if let Some(s) = explanation {
                        item.insert(label_element(tag::LUT_EXPLANATION, s)?);
                    }
                    tables.push(item);
                }
            }
        }
        let mut fields = Vec::new();
        if let Some(f) = function {
            for (key, vr, v) in [
                (tag::WINDOW_CENTER, Vr::DS, centers),
                (tag::WINDOW_WIDTH, Vr::DS, widths),
                (tag::WINDOW_CENTER_WIDTH_EXPLANATION, Vr::LO, names),
            ] {
                if v.iter().all(String::is_empty) {
                    continue;
                }
                if v.iter().map(String::len).sum::<usize>() + v.len() > 65535 {
                    return Err(invalid(key, "too many window values"));
                }
                fields.push(Element::new(key, vr, Value::Strings(v)));
            }
            fields.push(Element::new(
                tag::VOI_LUT_FUNCTION,
                Vr::CS,
                Value::Str(f.name().into()),
            ));
        }
        if !tables.is_empty() {
            fields.push(Element::new(
                tag::VOI_LUT_SEQUENCE,
                Vr::SQ,
                Value::Sequence(tables),
            ));
        }
        Ok(fields)
    }

    /// Replace the classic VOI alternatives, or clear them with an empty slice.
    /// Windows share one function and are read back before the tables.
    pub fn set_voi_transforms(&mut self, choices: &[VoiTransform]) -> Result<(), DicosError> {
        for key in GROUPS {
            if sequence(self, key)?.is_some_and(|items| {
                items
                    .iter()
                    .any(|d| d.contains(tag::FRAME_VOI_LUT_SEQUENCE))
            }) {
                return Err(invalid(key, "frame VOI already present"));
            }
        }
        let fields = self.encode_voi(0, choices)?;
        for key in KEYS {
            self.remove(key);
        }
        for e in fields {
            self.insert(e);
        }
        Ok(())
    }

    /// Set one nonempty list of alternatives per frame, sharing identical
    /// lists when there is no existing per-frame VOI group.
    pub fn set_frame_voi_transforms(
        &mut self,
        choices: &[Vec<VoiTransform>],
    ) -> Result<(), DicosError> {
        if has_voi(self) {
            return Err(invalid(
                tag::FRAME_VOI_LUT_SEQUENCE,
                "classic VOI already present",
            ));
        }
        let rows = choices
            .iter()
            .enumerate()
            .map(|(i, row)| {
                if row.is_empty() {
                    return Err(invalid(
                        tag::FRAME_VOI_LUT_SEQUENCE,
                        "expected at least one alternative per frame",
                    ));
                }
                self.encode_voi(i, row).map(|v| [v])
            })
            .collect::<Result<_, _>>()?;
        self.set_frame_groups([tag::FRAME_VOI_LUT_SEQUENCE], rows, &KEYS)
    }
}

// Implicit VR descriptors initially inherit stored pixel signedness. Once
// the modality metadata is complete, correct only VOI descriptors in place.
pub(crate) fn resolve_implicit_descriptors(ds: &mut Dataset) {
    fn items(ds: &mut Dataset, key: Tag) -> &mut [Dataset] {
        match ds.get_mut(key) {
            Some(Element {
                value: Value::Sequence(v),
                ..
            }) => v,
            _ => &mut [],
        }
    }
    fn fix(source: &mut Dataset, signed: bool) {
        for table in items(source, tag::VOI_LUT_SEQUENCE) {
            if let Some(desc) = table.get_mut(tag::LUT_DESCRIPTOR) {
                if matches!(desc.vr, Vr::US | Vr::SS) {
                    desc.vr = if signed { Vr::SS } else { Vr::US };
                }
            }
        }
    }
    if ds.contains(tag::VOI_LUT_SEQUENCE) {
        if let Ok(signed) = ds.voi_signed(0) {
            fix(ds, signed);
        }
    }
    for key in GROUPS {
        let Some(groups) = ds.get_sequence(key) else {
            continue;
        };
        let signs: Vec<_> = groups
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let [source] = g.get_sequence(tag::FRAME_VOI_LUT_SEQUENCE)? else {
                    return None;
                };
                if !source.contains(tag::VOI_LUT_SEQUENCE) {
                    return None;
                }
                Some((i, ds.voi_signed(i).ok()?))
            })
            .collect();
        let groups = items(ds, key);
        for (i, signed) in signs {
            for source in items(&mut groups[i], tag::FRAME_VOI_LUT_SEQUENCE) {
                fix(source, signed);
            }
        }
    }
}
