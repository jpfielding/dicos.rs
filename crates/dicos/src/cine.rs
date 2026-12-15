//! Cine timing and display bounds (PS3.3 C.7.6.5–6).
use crate::{
    attributes::{decimal, positive_is, text_parts, valid_text},
    modality::{invalid, single},
    tag, Dataset, DicosError, Element, Tag, Value, Vr,
};

// PS3.3 C.8.6.4. A cine pointer can accompany other ordering vectors.
pub(crate) const SC_VECTORS: [crate::Tag; 6] = [
    tag::PAGE_NUMBER_VECTOR,
    tag::FRAME_LABEL_VECTOR,
    tag::FRAME_PRIMARY_ANGLE_VECTOR,
    tag::FRAME_SECONDARY_ANGLE_VECTOR,
    tag::SLICE_LOCATION_VECTOR,
    tag::DISPLAY_WINDOW_LABEL_VECTOR,
];

fn milliseconds(key: crate::Tag, text: &str) -> Result<f64, DicosError> {
    if !valid_text(Vr::DS, text) {
        return Err(invalid(key, "invalid decimal milliseconds"));
    }
    text.trim_matches(' ')
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| invalid(key, "expected finite milliseconds"))
}

pub(crate) enum CineTiming {
    Fixed { delay: f64, step: f64, start: usize },
    Vector { delay: f64, offsets: Vec<f64> },
}

impl CineTiming {
    pub(crate) fn time(&self, index: usize) -> f64 {
        match self {
            Self::Fixed { delay, step, start } => delay + step * (start + index) as f64,
            Self::Vector { delay, offsets } => delay + offsets[index],
        }
    }

    // Keep the common delay out of differences between nearby frames.
    pub(crate) fn elapsed(&self, from: usize, to: usize) -> f64 {
        match self {
            Self::Fixed { step, .. } => step * (to - from) as f64,
            Self::Vector { offsets, .. } => offsets[to] - offsets[from],
        }
    }

    pub(crate) fn read(source: &Dataset, pointer: Tag) -> Result<Self, DicosError> {
        Self::parse(source, source.frame_span()?, pointer)
    }

    fn parse(
        source: &Dataset,
        span: crate::concatenation::FrameSpan,
        pointer: Tag,
    ) -> Result<Self, DicosError> {
        let delay = if source.contains(tag::FRAME_DELAY) {
            milliseconds(tag::FRAME_DELAY, single(source, tag::FRAME_DELAY, Vr::DS)?)?
        } else {
            0.
        };
        match pointer {
            tag::FRAME_TIME => {
                let key = tag::FRAME_TIME;
                let step = milliseconds(key, single(source, key, Vr::DS)?)?;
                let count = span.total.unwrap_or(span.local.end);
                if step < 0.
                    || (step == 0. && count > 1)
                    || !(delay + step * (count - 1) as f64).is_finite()
                {
                    return Err(invalid(key, "invalid frame interval"));
                }
                Ok(Self::Fixed {
                    delay,
                    start: span.local.start,
                    step,
                })
            }
            tag::FRAME_TIME_VECTOR => {
                let key = tag::FRAME_TIME_VECTOR;
                let error = || invalid(key, "expected one increment per frame beginning with zero");
                let mut time = 0.;
                let mut offsets = Vec::new();
                let mut len = 0;
                for (i, text) in text_parts(source, key, Vr::DS)?.enumerate() {
                    let delta = milliseconds(key, text)?;
                    time += delta;
                    if (i == 0 && delta != 0.) || delta < 0. || !(delay + time).is_finite() {
                        return Err(error());
                    }
                    if span.local.contains(&i) {
                        offsets.push(time);
                    }
                    len += 1;
                }
                if !span.fits_vector(len) {
                    return Err(error());
                }
                Ok(Self::Vector { delay, offsets })
            }
            _ => Err(invalid(
                tag::FRAME_INCREMENT_POINTER,
                "expected a Frame Time or Frame Time Vector pointer",
            )),
        }
    }
}

impl Dataset {
    pub(crate) fn frame_increment_pointers(&self) -> Result<&[Tag], DicosError> {
        let key = tag::FRAME_INCREMENT_POINTER;
        let Some(e) = self.get(key) else {
            return Ok(&[]);
        };
        e.value
            .as_tags()
            .filter(|v| e.vr == Vr::AT && !v.is_empty())
            .ok_or_else(|| invalid(key, "expected frame increment pointers"))
    }

    pub(crate) fn timing_pointer(&self) -> Result<Option<Tag>, DicosError> {
        let mut timing = None;
        for &key in self.frame_increment_pointers()? {
            if matches!(key, tag::FRAME_TIME | tag::FRAME_TIME_VECTOR)
                && timing.replace(key).is_some()
            {
                return Err(invalid(
                    tag::FRAME_INCREMENT_POINTER,
                    "ambiguous cine timing",
                ));
            }
        }
        Ok(timing)
    }

    /// Frame start times in milliseconds from Content Time, in storage order.
    /// Returns None when no Frame Increment Pointer selects cine timing.
    /// For a concatenation part, yields just its frames on the shared timeline.
    /// An absent Frame Delay defaults to zero. Fixed timing uses constant space.
    pub fn frame_times_ms(&self) -> Result<Option<impl ExactSizeIterator<Item = f64>>, DicosError> {
        let Some(pointer) = self.timing_pointer()? else {
            return Ok(None);
        };
        let count = self.frame_count_for_groups()?;
        let timing = CineTiming::read(self, pointer)?;
        Ok(Some((0..count).map(move |i| timing.time(i))))
    }

    /// Set Frame Delay and a constant Frame Time in milliseconds.
    /// A single frame permits a zero interval.
    pub fn set_frame_time_ms(&mut self, delay: f64, interval: f64) -> Result<(), DicosError> {
        let key = tag::FRAME_TIME;
        self.store_cine(delay, key, Value::Str(decimal(key, interval)?))
    }

    /// Set Frame Delay and one nonnegative increment in milliseconds per
    /// logical frame across the whole image. The first increment must be zero. These are not absolute times.
    pub fn set_frame_time_vector_ms(
        &mut self,
        delay: f64,
        increments: &[f64],
    ) -> Result<(), DicosError> {
        let key = tag::FRAME_TIME_VECTOR;
        if !self.frame_span()?.fits_vector(increments.len()) {
            return Err(invalid(key, "expected one increment per frame"));
        }
        self.store_cine(
            delay,
            key,
            crate::geometry::decimal_values(key, increments)?,
        )
    }

    fn store_cine(&mut self, delay: f64, key: Tag, value: Value) -> Result<(), DicosError> {
        let mut pointers = self.frame_increment_pointers()?.to_vec();
        if pointers.iter().any(|p| {
            matches!(
                *p,
                tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE | tag::GRID_FRAME_OFFSET_VECTOR
            )
        }) {
            return Err(invalid(
                tag::FRAME_INCREMENT_POINTER,
                "cannot combine cine and spatial or functional group pointers",
            ));
        }
        if let Some(old) = self.timing_pointer()? {
            for pointer in &mut pointers {
                if *pointer == old {
                    *pointer = key;
                }
            }
        } else {
            pointers.push(key);
        }
        // Validate the actual DS representation before changing any fields.
        let mut fields = Dataset::new();
        fields.put_string(tag::FRAME_DELAY, Vr::DS, decimal(tag::FRAME_DELAY, delay)?);
        fields.insert(Element::new(key, Vr::DS, value));
        CineTiming::parse(&fields, self.frame_span()?, key)?;
        self.remove(tag::FRAME_TIME);
        self.remove(tag::FRAME_TIME_VECTOR);
        self.insert(fields.remove(key).unwrap());
        self.insert(fields.remove(tag::FRAME_DELAY).unwrap());
        self.insert(Element::new(
            tag::FRAME_INCREMENT_POINTER,
            Vr::AT,
            Value::Tags(pointers),
        ));
        Ok(())
    }

    /// Zero-based, half-open display range after applying Start and Stop Trim.
    /// Absent bounds default to the first and last frames. A concatenation
    /// part returns its local intersection, which may be empty.
    pub fn display_frame_range(&self) -> Result<std::ops::Range<usize>, DicosError> {
        let span = self.frame_span()?;
        let count = span.total.unwrap_or(usize::MAX);
        let trim = |key, default| {
            if !self.contains(key) {
                return Ok(default);
            }
            let n = positive_is(key, single(self, key, Vr::IS)?)? as usize;
            if n > count {
                return Err(invalid(key, "trim outside the image"));
            }
            Ok(n)
        };
        let start = trim(tag::START_TRIM, 1)?;
        let stop = trim(tag::STOP_TRIM, count)?;
        if stop < start {
            return Err(invalid(tag::STOP_TRIM, "stop trim precedes start trim"));
        }
        let local = |i: usize| i.clamp(span.local.start, span.local.end) - span.local.start;
        Ok(local(start - 1)..local(stop))
    }

    /// Set Start and Stop Trim from a nonempty, zero-based display range.
    /// Uses local indices and stores logical bounds for a concatenation part.
    /// Does not remove frames or change their timestamps.
    pub fn set_display_frame_range(
        &mut self,
        range: std::ops::Range<usize>,
    ) -> Result<(), DicosError> {
        let local = self.logical_frame_range()?;
        if range.is_empty()
            || range.end > local.len()
            || local.start + range.end > i32::MAX as usize
        {
            return Err(invalid(
                tag::STOP_TRIM,
                "expected a nonempty range within the image",
            ));
        }
        self.put_string(
            tag::START_TRIM,
            Vr::IS,
            (local.start + range.start + 1).to_string(),
        );
        self.put_string(
            tag::STOP_TRIM,
            Vr::IS,
            (local.start + range.end).to_string(),
        );
        Ok(())
    }

    // Validate the shared vector before exposing this instance's portion.
    pub(crate) fn sc_vector(&self, key: Tag) -> Result<impl Iterator<Item = &str>, DicosError> {
        let span = self.frame_span()?;
        let error = || invalid(key, "expected one valid vector value per logical frame");
        let vr = key.implicit_vr(false).ok_or_else(error)?;
        let mut len = 0;
        for value in text_parts(self, key, vr)? {
            if !valid_text(vr, value)
                || value.trim().is_empty()
                || (vr == Vr::DS
                    && !value
                        .trim_matches(' ')
                        .parse::<f64>()
                        .is_ok_and(f64::is_finite))
            {
                return Err(error());
            }
            len += 1;
        }
        if !span.fits_vector(len) {
            return Err(error());
        }
        Ok(text_parts(self, key, vr)?
            .skip(span.local.start)
            .take(span.local.len()))
    }

    pub(crate) fn validate_frame_metadata(&self) -> Result<(), DicosError> {
        self.representative_frame_index()?;
        let _ = self.frames_of_interest()?;
        if self.contains(tag::START_TRIM) || self.contains(tag::STOP_TRIM) {
            self.display_frame_range()?;
        }
        for key in SC_VECTORS {
            if self.contains(key) {
                let _ = self.sc_vector(key)?;
            }
        }
        let mut checked = std::collections::BTreeSet::new();
        for &target in self.frame_increment_pointers()? {
            if !checked.insert(target) {
                continue;
            }
            let populated = self.get(target).is_some_and(|e| match &e.value {
                Value::Sequence(v) => !v.is_empty(),
                Value::Bytes(v) => !v.is_empty(),
                _ => crate::attributes::value_count(e).is_ok_and(|n| n > 0),
            });
            if !populated {
                return Err(invalid(
                    tag::FRAME_INCREMENT_POINTER,
                    "missing or empty frame increment target",
                ));
            }
        }
        self.frame_times_ms()?;
        Ok(())
    }
}
