//! Classic X-ray attributes and CT Exposure Macro (PS3.3 C.8.7.9 and C.8.15.3.8).
use crate::{
    attributes::{decimal, text_parts, valid_text},
    dimensions::{original, sequence},
    modality::invalid,
    tag::*,
    Dataset, DicosError, Element, MultiEnergyCt, Value, Vr,
};

/// Classic X-ray generation attributes. Each field is independent, including
/// when a producer supplies both rounded and higher-precision measurements.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct XRayExposure {
    pub time_ms: Option<u32>,
    pub current_ma: Option<u32>,
    pub exposure_mas: Option<u32>,
    pub time_us: Option<f64>,
    pub current_ua: Option<f64>,
    pub exposure_uas: Option<u32>,
}

/// Measurements and source references from one CT Exposure Sequence item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CtExposure {
    pub time_ms: Option<f64>,
    pub current_ma: Option<f64>,
    pub exposure_mas: Option<f64>,
    pub source_indices: Vec<u16>,
    pub modulation: Vec<String>,
    /// None denotes an unknown or missing CTDIvol.
    pub ctdi_vol_mgy: Option<f64>,
}

fn measurement(key: Tag, x: f64) -> Result<f64, DicosError> {
    if !x.is_finite() || x < 0. {
        return Err(invalid(key, "expected a finite nonnegative measurement"));
    }
    Ok(x)
}

fn classic<T: std::str::FromStr>(ds: &Dataset, key: Tag, vr: Vr) -> Result<Option<T>, DicosError> {
    let mut values = text_parts(ds, key, vr)?;
    let Some(s) = values.next() else {
        return Ok(None);
    };
    let bad = || invalid(key, "expected one nonnegative exposure measurement");
    if values.next().is_some() || !valid_text(vr, s) {
        return Err(bad());
    }
    s.trim_matches(' ').parse().map(Some).map_err(|_| bad())
}

fn fd(ds: &Dataset, key: Tag) -> Result<Option<f64>, DicosError> {
    let Some(e) = ds.get(key) else {
        return Ok(None);
    };
    if e.vr == Vr::FD {
        if matches!(&e.value, Value::Bytes(v) if v.is_empty()) {
            return Ok(None);
        }
        if let Some(&[n]) = e.value.as_f64s() {
            return measurement(key, n).map(Some);
        }
    }
    Err(invalid(key, "expected one FD measurement"))
}

impl Dataset {
    /// Read the six classic X-ray fields directly on this dataset.
    pub fn xray_exposure(&self) -> Result<XRayExposure, DicosError> {
        let ds = |key| {
            classic(self, key, Vr::DS)?
                .map(|n| measurement(key, n))
                .transpose()
        };
        Ok(XRayExposure {
            time_ms: classic(self, EXPOSURE_TIME, Vr::IS)?,
            current_ma: classic(self, XRAY_TUBE_CURRENT, Vr::IS)?,
            exposure_mas: classic(self, EXPOSURE, Vr::IS)?,
            time_us: ds(EXPOSURE_TIME_IN_US)?,
            current_ua: ds(XRAY_TUBE_CURRENT_IN_UA)?,
            exposure_uas: classic(self, EXPOSURE_IN_UAS, Vr::IS)?,
        })
    }

    /// Replace only the six classic fields. None removes the corresponding
    /// attribute. Decimal values are rounded as needed for the DS length limit.
    pub fn set_xray_exposure(&mut self, exposure: XRayExposure) -> Result<(), DicosError> {
        let mut fields = Vec::new();
        for (key, value) in [
            (EXPOSURE_TIME, exposure.time_ms),
            (XRAY_TUBE_CURRENT, exposure.current_ma),
            (EXPOSURE, exposure.exposure_mas),
            (EXPOSURE_IN_UAS, exposure.exposure_uas),
        ] {
            if value.is_some_and(|v| v > i32::MAX as u32) {
                return Err(invalid(key, "measurement exceeds IS range"));
            }
            fields.push((key, Vr::IS, value.map(|v| v.to_string())));
        }
        for (key, value) in [
            (EXPOSURE_TIME_IN_US, exposure.time_us),
            (XRAY_TUBE_CURRENT_IN_UA, exposure.current_ua),
        ] {
            fields.push((
                key,
                Vr::DS,
                value
                    .map(|n| decimal(key, measurement(key, n)?))
                    .transpose()?,
            ));
        }
        for (key, vr, value) in fields {
            if let Some(s) = value {
                self.put_string(key, vr, s);
            } else {
                self.remove(key);
            }
        }
        Ok(())
    }

    /// Read one CT Exposure Sequence item, including all referenced sources.
    pub fn ct_exposure(&self) -> Result<CtExposure, DicosError> {
        let key = REFERENCED_XRAY_SOURCE_INDEX;
        let source_indices = match self.get(key) {
            None => vec![],
            Some(e) => match (&e.vr, &e.value) {
                (Vr::US, Value::U16(v)) => vec![*v],
                (Vr::US, Value::U16s(v)) => v.clone(),
                _ => return Err(invalid(key, "expected US source indices")),
            },
        };
        let exposure = CtExposure {
            time_ms: fd(self, EXPOSURE_TIME_IN_MS)?,
            current_ma: fd(self, CT_XRAY_TUBE_CURRENT_IN_MA)?,
            exposure_mas: fd(self, CT_EXPOSURE_IN_MAS)?,
            ctdi_vol_mgy: fd(self, CTDI_VOL)?,
            source_indices,
            modulation: text_parts(self, EXPOSURE_MODULATION_TYPE, Vr::CS)?
                .map(|v| v.trim_matches(' ').to_owned())
                .collect(),
        };
        exposure.check_references_and_modulation()?;
        Ok(exposure)
    }

    /// Replace the measurements, source indices and modulation in one item.
    /// Writes an empty CTDIvol for an unknown value. Preserves other attributes.
    pub fn set_ct_exposure(&mut self, exposure: &CtExposure) -> Result<(), DicosError> {
        exposure.check_references_and_modulation()?;
        for (key, n) in exposure.measurements() {
            if let Some(n) = n {
                measurement(key, n)?;
            }
        }
        for (key, value) in exposure.measurements() {
            match value {
                Some(n) => self.insert(Element::new(key, Vr::FD, Value::F64(n))),
                None if key == CTDI_VOL => {
                    self.insert(Element::new(key, Vr::FD, Value::Bytes(vec![])))
                }
                None => {
                    self.remove(key);
                }
            }
        }
        self.remove(REFERENCED_XRAY_SOURCE_INDEX);
        if !exposure.source_indices.is_empty() {
            self.insert(Element::new(
                REFERENCED_XRAY_SOURCE_INDEX,
                Vr::US,
                Value::U16s(exposure.source_indices.clone()),
            ));
        }
        self.remove(EXPOSURE_MODULATION_TYPE);
        if !exposure.modulation.is_empty() {
            self.insert(Element::new(
                EXPOSURE_MODULATION_TYPE,
                Vr::CS,
                Value::Strings(exposure.modulation.clone()),
            ));
        }
        Ok(())
    }

    /// Resolve the shared or per-frame CT Exposure Macro, in item order.
    /// Returns an empty vector when absent. Top-level sequences are separate.
    pub fn frame_ct_exposures(&self, frame: usize) -> Result<Vec<CtExposure>, DicosError> {
        let Some(items) = self.functional_group(frame, CT_EXPOSURE_SEQUENCE)? else {
            return Ok(vec![]);
        };
        let kind = self.functional_group(frame, CT_IMAGE_FRAME_TYPE_SEQUENCE)?;
        self.read_ct_exposures(items, original_frame(kind), self.multi_energy_ct()?)
    }

    pub(crate) fn validate_ct_exposures(
        &self,
        common: &Dataset,
        frames: &[Dataset],
        acquisition: Option<MultiEnergyCt<'_>>,
    ) -> Result<(), DicosError> {
        // A shared exposure must satisfy the strictest frame that uses it.
        let shared_original = original_frame(common.get_sequence(CT_IMAGE_FRAME_TYPE_SEQUENCE));
        if let Some(items) = sequence(common, CT_EXPOSURE_SEQUENCE)? {
            let any_original = shared_original
                || frames
                    .iter()
                    .any(|f| original_frame(f.get_sequence(CT_IMAGE_FRAME_TYPE_SEQUENCE)));
            self.read_ct_exposures(items, any_original, acquisition)?;
        } else {
            for frame in frames {
                if let Some(items) = sequence(frame, CT_EXPOSURE_SEQUENCE)? {
                    self.read_ct_exposures(
                        items,
                        shared_original
                            || original_frame(frame.get_sequence(CT_IMAGE_FRAME_TYPE_SEQUENCE)),
                        acquisition,
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn read_ct_exposures(
        &self,
        items: &[Dataset],
        frame_original: bool,
        acquisition: Option<MultiEnergyCt<'_>>,
    ) -> Result<Vec<CtExposure>, DicosError> {
        let multi = acquisition.is_some();
        if items.is_empty() || (!multi && items.len() != 1) {
            return Err(invalid(
                CT_EXPOSURE_SEQUENCE,
                "expected one CT exposure unless multi-energy",
            ));
        }
        let image_original = original(self, IMAGE_TYPE);
        items
            .iter()
            .map(|item| {
                let v = item.ct_exposure()?;
                let method = WATER_EQUIVALENT_DIAMETER_CALCULATION_METHOD_CODE_SEQUENCE;
                fd(item, WATER_EQUIVALENT_DIAMETER)?;
                for key in [method, CTDI_PHANTOM_TYPE_CODE_SEQUENCE] {
                    match sequence(item, key)? {
                        Some([code]) => code.validate_code_item()?,
                        None if key != method || !item.contains(WATER_EQUIVALENT_DIAMETER) => {}
                        _ => return Err(invalid(key, "expected one CT exposure code item")),
                    }
                }
                if multi && v.source_indices.is_empty() {
                    return Err(invalid(
                        REFERENCED_XRAY_SOURCE_INDEX,
                        "missing multi-energy source index",
                    ));
                }
                for &index in &v.source_indices {
                    if acquisition
                        .as_ref()
                        .and_then(|ct| ct.source(index))
                        .is_none()
                    {
                        return Err(invalid(
                            REFERENCED_XRAY_SOURCE_INDEX,
                            "unknown CT exposure source",
                        ));
                    }
                }
                if (frame_original || (image_original && multi)) && v.time_ms.is_none() {
                    return Err(invalid(EXPOSURE_TIME_IN_MS, "missing CT exposure time"));
                }
                if frame_original || image_original {
                    for (key, present) in [
                        (CT_XRAY_TUBE_CURRENT_IN_MA, v.current_ma.is_some()),
                        (CT_EXPOSURE_IN_MAS, v.exposure_mas.is_some()),
                        (EXPOSURE_MODULATION_TYPE, !v.modulation.is_empty()),
                        (CTDI_VOL, item.contains(CTDI_VOL)),
                    ] {
                        if !present {
                            return Err(invalid(key, "missing original CT exposure attribute"));
                        }
                    }
                }
                Ok(v)
            })
            .collect()
    }
}

fn original_frame(kind: Option<&[Dataset]>) -> bool {
    kind.is_some_and(|v| v.iter().any(|d| original(d, FRAME_TYPE)))
}

impl CtExposure {
    fn measurements(&self) -> [(Tag, Option<f64>); 4] {
        [
            (EXPOSURE_TIME_IN_MS, self.time_ms),
            (CT_XRAY_TUBE_CURRENT_IN_MA, self.current_ma),
            (CT_EXPOSURE_IN_MAS, self.exposure_mas),
            (CTDI_VOL, self.ctdi_vol_mgy),
        ]
    }

    fn check_references_and_modulation(&self) -> Result<(), DicosError> {
        if self.source_indices.contains(&0) {
            return Err(invalid(
                REFERENCED_XRAY_SOURCE_INDEX,
                "expected one-based source indices",
            ));
        }
        for term in &self.modulation {
            if !valid_text(Vr::CS, term)
                || term.trim().is_empty()
                || (term.trim() == "NONE" && self.modulation.len() != 1)
            {
                return Err(invalid(
                    EXPOSURE_MODULATION_TYPE,
                    "invalid modulation term or NONE combined with other values",
                ));
            }
        }
        Ok(())
    }
}
