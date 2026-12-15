//! Acquisition timing in the Frame Content macro (PS3.3 C.7.6.16.2.2).
use crate::{
    modality::invalid, tag::*, Dataset, DicomDateTime, DicosError, Element, Tag, Value, Vr,
};

/// Acquisition metadata for one stored frame. This is independent of cine playback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTiming<'a> {
    /// Identifier of the continuous acquisition that produced this frame.
    pub acquisition_number: Option<u16>,
    /// Start of acquisition, preserving DT precision and explicit UTC offset.
    pub acquisition_start: Option<DicomDateTime<'a>>,
    /// Representative time, which may differ from the acquisition start.
    pub reference_time: Option<DicomDateTime<'a>>,
    /// Actual acquisition duration in milliseconds.
    pub duration_ms: Option<f64>,
    /// One-based temporal ordinal, independent of storage order.
    pub temporal_position: Option<u32>,
}

const FIELDS: [Tag; 5] = [
    FRAME_ACQUISITION_NUMBER,
    FRAME_ACQUISITION_DATE_TIME,
    FRAME_REFERENCE_DATE_TIME,
    FRAME_ACQUISITION_DURATION,
    TEMPORAL_POSITION_INDEX,
];

fn original(groups: &Dataset) -> bool {
    groups.iter().any(|e| {
        let Value::Sequence(items) = &e.value else {
            return false;
        };
        !e.tag.is_private()
            && items
                .iter()
                .any(|item| crate::dimensions::original(item, FRAME_TYPE))
    })
}

impl<'a> FrameTiming<'a> {
    fn check(&self) -> Result<(), DicosError> {
        if self.temporal_position == Some(0) {
            return Err(invalid(
                TEMPORAL_POSITION_INDEX,
                "expected a one-based temporal position",
            ));
        }
        if self.duration_ms.is_some_and(|d| !d.is_finite() || d < 0.) {
            return Err(invalid(
                FRAME_ACQUISITION_DURATION,
                "expected a finite nonnegative duration",
            ));
        }
        Ok(())
    }

    pub(crate) fn read(item: &'a Dataset) -> Result<Self, DicosError> {
        let mut timing = Self {
            acquisition_start: item.date_time(FRAME_ACQUISITION_DATE_TIME)?,
            reference_time: item.date_time(FRAME_REFERENCE_DATE_TIME)?,
            ..Default::default()
        };
        if let Some(e) = item.get(FRAME_ACQUISITION_NUMBER) {
            timing.acquisition_number = match (&e.vr, &e.value) {
                (Vr::US, Value::U16(n)) => Some(*n),
                (Vr::US, Value::U16s(v)) if v.len() == 1 => Some(v[0]),
                (Vr::US, Value::Bytes(v)) if v.is_empty() => None,
                _ => return Err(invalid(e.tag, "expected a single US acquisition number")),
            };
        }
        if let Some(e) = item.get(FRAME_ACQUISITION_DURATION) {
            let (Vr::FD, Some(&[n])) = (e.vr, e.value.as_f64s()) else {
                return Err(invalid(e.tag, "expected a single FD acquisition duration"));
            };
            timing.duration_ms = Some(n);
        }
        if let Some(e) = item.get(TEMPORAL_POSITION_INDEX) {
            let (Vr::UL, Some(&[n])) = (e.vr, e.value.as_u32s()) else {
                return Err(invalid(e.tag, "expected a single UL temporal position"));
            };
            timing.temporal_position = Some(n);
        }
        timing.check()?;
        Ok(timing)
    }

    pub(crate) fn check_required(
        &self,
        ds: &Dataset,
        common: Option<&Dataset>,
        frame: Option<&Dataset>,
    ) -> Result<(), DicosError> {
        let sop = ds.get_string(SOP_CLASS_UID);
        if self.temporal_position.is_none() && ds.requires_temporal_stack(common, frame) {
            return Err(invalid(
                TEMPORAL_POSITION_INDEX,
                "missing temporal position for Enhanced PET or functional MR",
            ));
        }
        if self.acquisition_start.is_some()
            && self.reference_time.is_some()
            && self.duration_ms.is_some()
        {
            return Ok(());
        }
        // Legacy converted CT, MR, PET and whole-slide microscopy are exempt.
        let required = ds.get_string(DIMENSION_ORGANIZATION_TYPE) != Some("TILED_FULL")
            && !matches!(
                sop,
                Some(
                    "1.2.840.10008.5.1.4.1.1.2.2"
                        | "1.2.840.10008.5.1.4.1.1.4.4"
                        | "1.2.840.10008.5.1.4.1.1.128.1"
                        | "1.2.840.10008.5.1.4.1.1.77.1.6"
                )
            )
            && (common.is_some_and(original) || frame.is_some_and(original));
        if self.acquisition_start.is_none()
            && (required || sop == Some("1.2.840.10008.5.1.4.1.1.6.3"))
        {
            return Err(invalid(
                FRAME_ACQUISITION_DATE_TIME,
                "missing acquisition start",
            ));
        }
        if required && self.reference_time.is_none() {
            return Err(invalid(
                FRAME_REFERENCE_DATE_TIME,
                "missing frame reference time",
            ));
        }
        if required && self.duration_ms.is_none() {
            return Err(invalid(
                FRAME_ACQUISITION_DURATION,
                "missing frame acquisition duration",
            ));
        }
        Ok(())
    }

    fn elements(self) -> Result<Vec<Element>, DicosError> {
        self.check()?;
        let mut fields = Vec::new();
        if let Some(n) = self.acquisition_number {
            fields.push(Element::new(
                FRAME_ACQUISITION_NUMBER,
                Vr::US,
                Value::U16(n),
            ));
        }
        for (key, value) in [
            (FRAME_ACQUISITION_DATE_TIME, self.acquisition_start),
            (FRAME_REFERENCE_DATE_TIME, self.reference_time),
        ] {
            if let Some(dt) = value {
                fields.push(Element::new(key, Vr::DT, Value::Str(dt.encode(key)?)));
            }
        }
        if let Some(n) = self.duration_ms {
            fields.push(Element::new(
                FRAME_ACQUISITION_DURATION,
                Vr::FD,
                Value::F64(n),
            ));
        }
        if let Some(n) = self.temporal_position {
            fields.push(Element::new(TEMPORAL_POSITION_INDEX, Vr::UL, Value::U32(n)));
        }
        Ok(fields)
    }
}

impl Dataset {
    pub(crate) fn requires_temporal_stack(
        &self,
        common: Option<&Dataset>,
        frame: Option<&Dataset>,
    ) -> bool {
        self.get_string(SOP_CLASS_UID) == Some("1.2.840.10008.5.1.4.1.1.130")
            || common.is_some_and(|g| g.contains(FUNCTIONAL_MR_SEQUENCE))
            || frame.is_some_and(|g| g.contains(FUNCTIONAL_MR_SEQUENCE))
    }

    /// Read timing for one zero-based frame. Missing attributes are None.
    /// Use [Self::validate_functional_groups] to check conditional requirements.
    pub fn frame_timing(&self, frame: usize) -> Result<FrameTiming<'_>, DicosError> {
        match self.functional_group(frame, FRAME_CONTENT_SEQUENCE)? {
            Some([item]) => FrameTiming::read(item),
            None => Ok(FrameTiming::default()),
            _ => Err(invalid(
                FRAME_CONTENT_SEQUENCE,
                "expected one Frame Content item",
            )),
        }
    }

    /// Replace timing in storage order, clearing omitted timing fields.
    /// Preserves stack membership, dimension indices and unrelated attributes.
    pub fn set_frame_timings(&mut self, timings: &[FrameTiming<'_>]) -> Result<(), DicosError> {
        let common = self
            .get_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
            .and_then(|s| s.first());
        let local = self
            .get_sequence(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
            .unwrap_or_default();
        let mut rows = Vec::with_capacity(timings.len());
        for (i, timing) in timings.iter().enumerate() {
            timing.check_required(self, common, local.get(i))?;
            rows.push([timing.elements()?]);
        }
        self.set_frame_groups([FRAME_CONTENT_SEQUENCE], rows, &FIELDS)
    }
}
