//! Multi-energy CT acquisition references (PS3.3 C.8.2.2 and C.8.15.4).
use crate::{
    attributes::valid_text,
    dimensions::sequence,
    modality::{invalid, single},
    tag::*,
    Dataset, DicosError, Value, Vr,
};
use std::collections::BTreeSet;

/// Borrowed acquisition tables. Index arguments are one-based DICOM indices.
/// Multiple entries may describe different uses of the same physical device.
#[derive(Clone, Copy, Debug)]
pub struct MultiEnergyCt<'a> {
    sources: &'a [Dataset],
    detectors: &'a [Dataset],
    paths: &'a [Dataset],
}

/// One path together with its resolved source and detector items.
#[derive(Clone, Copy, Debug)]
pub struct CtPath<'a> {
    pub item: &'a Dataset,
    pub source: &'a Dataset,
    pub detector: &'a Dataset,
}

fn indices(ds: &Dataset, key: Tag) -> Result<&[u16], DicosError> {
    match ds.get(key).filter(|e| e.vr == Vr::US).map(|e| &e.value) {
        Some(Value::U16(n)) => Ok(std::slice::from_ref(n)),
        Some(Value::U16s(v)) if !v.is_empty() => Ok(v),
        _ => Err(invalid(key, "expected populated US indices")),
    }
}

fn one(ds: &Dataset, key: Tag) -> Result<u16, DicosError> {
    match indices(ds, key)? {
        &[v] => Ok(v),
        _ => Err(invalid(key, "expected a single US value")),
    }
}

fn table(ds: &Dataset, key: Tag, index: Tag, min: usize) -> Result<&[Dataset], DicosError> {
    let rows = sequence(ds, key)?
        .filter(|v| v.len() >= min)
        .ok_or_else(|| invalid(key, "missing or incomplete multi-energy CT sequence"))?;
    for (i, row) in rows.iter().enumerate() {
        if usize::from(one(row, index)?) != i + 1 {
            return Err(invalid(
                index,
                "index must equal the one-based item position",
            ));
        }
    }
    Ok(rows)
}

fn required(ds: &Dataset, key: Tag, vr: Vr) -> Result<&str, DicosError> {
    let text = single(ds, key, vr)?;
    if text.is_empty() || !valid_text(vr, text) {
        return Err(invalid(key, "missing or invalid multi-energy CT value"));
    }
    Ok(text)
}

fn lookup(items: &[Dataset], index: u16) -> Option<&Dataset> {
    items.get(usize::from(index.checked_sub(1)?))
}

impl<'a> MultiEnergyCt<'a> {
    /// Look up a source by X-Ray Source Index.
    pub fn source(&self, index: u16) -> Option<&'a Dataset> {
        lookup(self.sources, index)
    }

    /// Look up a detector by X-Ray Detector Index.
    pub fn detector(&self, index: u16) -> Option<&'a Dataset> {
        lookup(self.detectors, index)
    }

    /// Look up one path and its endpoints by Multi-energy CT Path Index.
    pub fn path(&self, index: u16) -> Option<CtPath<'a>> {
        let item = lookup(self.paths, index)?;
        Some(CtPath {
            item,
            source: self.source(item.get_u16(REFERENCED_XRAY_SOURCE_INDEX)?)?,
            detector: self.detector(item.get_u16(REFERENCED_XRAY_DETECTOR_INDEX)?)?,
        })
    }

    /// All path items in acquisition order.
    pub fn paths(&self) -> &'a [Dataset] {
        self.paths
    }

    fn read(ds: &'a Dataset) -> Result<Self, DicosError> {
        let sources = table(
            ds,
            MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE,
            XRAY_SOURCE_INDEX,
            1,
        )?;
        let detectors = table(
            ds,
            MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE,
            XRAY_DETECTOR_INDEX,
            1,
        )?;
        let paths = table(
            ds,
            MULTIENERGY_CT_PATH_SEQUENCE,
            MULTIENERGY_CT_PATH_INDEX,
            2,
        )?;
        let mut phases = BTreeSet::new();
        for row in sources {
            required(row, XRAY_SOURCE_ID, Vr::UC)?;
            let technique = required(row, MULTIENERGY_SOURCE_TECHNIQUE, Vr::CS)?;
            for key in [SOURCE_START_DATE_TIME, SOURCE_END_DATE_TIME] {
                row.date_time(key)?
                    .ok_or_else(|| invalid(key, "missing source date and time"))?;
            }
            if technique == "SWITCHING_SOURCE" || row.contains(SWITCHING_PHASE_NUMBER) {
                let phase = one(row, SWITCHING_PHASE_NUMBER)?;
                if !phases.insert(phase) {
                    return Err(invalid(SWITCHING_PHASE_NUMBER, "duplicate switching phase"));
                }
            }
        }
        for row in detectors {
            required(row, XRAY_DETECTOR_ID, Vr::UC)?;
            let kind = required(row, MULTIENERGY_DETECTOR_TYPE, Vr::CS)?;
            if kind == "PHOTON_COUNTING" {
                for key in [NOMINAL_MIN_ENERGY, NOMINAL_MAX_ENERGY] {
                    let value = required(row, key, Vr::DS)?;
                    if !value.parse::<f64>().is_ok_and(|n| n.is_finite()) {
                        return Err(invalid(key, "expected finite bin energy"));
                    }
                }
            }
        }
        let view = Self {
            sources,
            detectors,
            paths,
        };
        for path in paths {
            if view
                .source(one(path, REFERENCED_XRAY_SOURCE_INDEX)?)
                .is_none()
            {
                return Err(invalid(REFERENCED_XRAY_SOURCE_INDEX, "unknown path source"));
            }
            if view
                .detector(one(path, REFERENCED_XRAY_DETECTOR_INDEX)?)
                .is_none()
            {
                return Err(invalid(
                    REFERENCED_XRAY_DETECTOR_INDEX,
                    "unknown path detector",
                ));
            }
        }
        Ok(view)
    }

    pub(crate) fn check_paths(
        acquisition: Option<Self>,
        group: &Dataset,
        required: bool,
    ) -> Result<(), DicosError> {
        for key in [
            CT_XRAY_DETAILS_SEQUENCE,
            CT_ACQUISITION_DETAILS_SEQUENCE,
            CT_GEOMETRY_SEQUENCE,
        ] {
            let items = match sequence(group, key)? {
                None if !required => continue,
                Some(rows) if !rows.is_empty() && (acquisition.is_some() || rows.len() == 1) => {
                    rows
                }
                _ => return Err(invalid(key, "invalid CT detail sequence item count")),
            };
            for item in items {
                let Some(ct) = acquisition else {
                    if item.contains(REFERENCED_PATH_INDEX) {
                        return Err(invalid(REFERENCED_PATH_INDEX, "missing CT path table"));
                    }
                    continue;
                };
                for &index in indices(item, REFERENCED_PATH_INDEX)? {
                    if lookup(ct.paths, index).is_none() {
                        return Err(invalid(REFERENCED_PATH_INDEX, "unknown CT path"));
                    }
                }
            }
        }
        Ok(())
    }
}

impl Dataset {
    /// Read the acquisition tables at the top level (enhanced CT) or inside
    /// the single Multi-energy CT Acquisition item (classic CT). The returned
    /// view validates the tables and their internal references. Use
    /// [Self::validate_functional_groups] to also check frame references.
    pub fn multi_energy_ct(&self) -> Result<Option<MultiEnergyCt<'_>>, DicosError> {
        let key = MULTIENERGY_CT_ACQUISITION;
        let nested = sequence(self, MULTIENERGY_CT_ACQUISITION_SEQUENCE)?;
        let direct = [
            MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE,
            MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE,
            MULTIENERGY_CT_PATH_SEQUENCE,
        ]
        .iter()
        .any(|&k| self.contains(k));
        let enabled = self.contains(key)
            && match single(self, key, Vr::CS)? {
                "YES" => true,
                "NO" => false,
                _ => return Err(invalid(key, "expected YES or NO")),
            };
        if !enabled {
            if direct || nested.is_some() {
                return Err(invalid(key, "multi-energy CT acquisition requires YES"));
            }
            return Ok(None);
        }
        let owner = match nested {
            None => self,
            Some([item]) if !direct => item,
            _ => {
                return Err(invalid(
                    MULTIENERGY_CT_ACQUISITION_SEQUENCE,
                    "expected one unambiguous acquisition item",
                ))
            }
        };
        let view = MultiEnergyCt::read(owner)?;
        if nested.is_some() {
            MultiEnergyCt::check_paths(Some(view), owner, true)?;
            let exposures = sequence(owner, CT_EXPOSURE_SEQUENCE)?
                .ok_or_else(|| invalid(CT_EXPOSURE_SEQUENCE, "missing CT exposures"))?;
            self.read_ct_exposures(exposures, false, Some(view))?;
        }
        Ok(Some(view))
    }
}
