//! Frame Extraction Module (PS3.3 C.12.3) and frame keys (PS3.4 Y.3.2).
use crate::attributes::positive_is;
use crate::cine::{CineTiming, SC_VECTORS};
use crate::dimensions::sequence;
use crate::modality::{invalid, single};
use crate::uid::required_uid;
use crate::{tag, Dataset, DicosError, Element, Value, Vr};

/// One step of a derived instance's extraction history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameExtraction<'a> {
    pub source_uid: &'a str,
    pub selection: FrameSelection<'a>,
}

/// Frame numbers on the wire start at one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameSelection<'a> {
    /// Strictly increasing frame numbers.
    Simple(&'a [u32]),
    /// Ordered, disjoint [first, inclusive upper limit, increment] triples.
    /// The final upper limit may be [`u32::MAX`] to select through the end.
    Calculated(&'a [[u32; 3]]),
    /// Inclusive seconds relative to the source's Content Time.
    TimeRange { start: f64, end: f64 },
}

impl<'a> FrameSelection<'a> {
    fn check(self, count: u32) -> Result<(), DicosError> {
        match self {
            Self::Simple(numbers) => {
                if numbers.is_empty()
                    || numbers[0] == 0
                    || numbers.windows(2).any(|w| w[0] >= w[1])
                    || numbers.last().is_some_and(|&n| n > count)
                {
                    return Err(invalid(
                        tag::SIMPLE_FRAME_LIST,
                        "expected increasing frame numbers within the source",
                    ));
                }
            }
            Self::Calculated(ranges) => {
                if ranges.is_empty() {
                    return Err(invalid(tag::CALCULATED_FRAME_LIST, "missing frame range"));
                }
                let mut previous = 0;
                for &[first, last, step] in ranges {
                    if first <= previous || last < first || step == 0 || previous > count {
                        return Err(invalid(
                            tag::CALCULATED_FRAME_LIST,
                            "invalid or overlapping frame range",
                        ));
                    }
                    previous = last;
                }
            }
            Self::TimeRange { start, end } => {
                if !start.is_finite() || !end.is_finite() || start > end {
                    return Err(invalid(
                        tag::TIME_RANGE,
                        "expected two finite times in order",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Lazily resolve zero-based pixel indices. For a time range supply one
    /// timestamp per frame in seconds relative to Content Time, in storage
    /// order. No expansion for interdependent compressed frames is performed.
    pub fn indices(
        self,
        count: u32,
        times: Option<&'a [f64]>,
    ) -> Result<Box<dyn Iterator<Item = usize> + 'a>, DicosError> {
        if count == 0 {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "expected a positive frame count",
            ));
        }
        self.check(count)?;
        Ok(match self {
            Self::Simple(numbers) => Box::new(numbers.iter().map(|&n| (n - 1) as usize)),
            Self::Calculated(ranges) => {
                Box::new(ranges.iter().flat_map(move |&[first, last, step]| {
                    ((first - 1) as usize..last.min(count) as usize).step_by(step as usize)
                }))
            }
            Self::TimeRange { start, end } => {
                let times = times
                    .filter(|v| v.len() == count as usize && v.iter().all(|t| t.is_finite()))
                    .ok_or_else(|| {
                        invalid(
                            tag::TIME_RANGE,
                            "expected a finite timestamp for each source frame",
                        )
                    })?;
                Box::new(
                    times
                        .iter()
                        .enumerate()
                        .filter_map(move |(i, t)| (start..=end).contains(t).then_some(i)),
                )
            }
        })
    }
}

fn source_count(source: &Dataset) -> Result<u32, DicosError> {
    positive_is(
        tag::NUMBER_OF_FRAMES,
        single(source, tag::NUMBER_OF_FRAMES, Vr::IS)?,
    )
}

impl<'a> FrameExtraction<'a> {
    /// Check the referenced source UID and resolve zero-based pixel indices.
    /// Time ranges use a Cine Module Frame Increment Pointer (absent Frame
    /// Delay defaults to zero), or Frame Reference DateTime in each Frame
    /// Content item when the pointer is absent or points to per-frame groups.
    /// The latter requires Content Date and Time and second precision.
    pub fn source_indices(
        self,
        source: &Dataset,
    ) -> Result<Box<dyn Iterator<Item = usize> + 'a>, DicosError> {
        if required_uid(source, tag::SOP_INSTANCE_UID)? != self.source_uid {
            return Err(invalid(
                tag::MULTI_FRAME_SOURCE_SOP_INSTANCE_UID,
                "source instance differs",
            ));
        }
        let count = source_count(source)?;
        let FrameSelection::TimeRange { start, end } = self.selection else {
            return self.selection.indices(count, None);
        };
        self.selection.check(count)?;
        if !source.contains(tag::FRAME_INCREMENT_POINTER) || per_frame_pointer(source) {
            let indices = reference_indices(source, count, start..=end)?;
            return Ok(Box::new(indices.into_iter()));
        }
        let pointer = cine_pointer(source)?.ok_or_else(|| {
            invalid(
                tag::FRAME_INCREMENT_POINTER,
                "expected a cine timing pointer",
            )
        })?;
        let timing = CineTiming::read(source, pointer)?;
        Ok(Box::new((0..count as usize).filter(move |&i| {
            (start..=end).contains(&(timing.time(i) / 1000.))
        })))
    }

    fn read(item: &'a Dataset) -> Result<Self, DicosError> {
        let source_uid = required_uid(item, tag::MULTI_FRAME_SOURCE_SOP_INSTANCE_UID)?;
        let list = |elem: &'a Element| {
            elem.value
                .as_u32s()
                .filter(|_| elem.vr == Vr::UL)
                .ok_or_else(|| invalid(elem.tag, "expected unsigned long values"))
        };
        let selection = match (
            item.get(tag::SIMPLE_FRAME_LIST),
            item.get(tag::CALCULATED_FRAME_LIST),
            item.get(tag::TIME_RANGE),
        ) {
            (Some(e), None, None) => FrameSelection::Simple(list(e)?),
            (None, Some(e), None) => FrameSelection::Calculated(
                bytemuck::try_cast_slice(list(e)?)
                    .map_err(|_| invalid(e.tag, "expected frame triples"))?,
            ),
            (None, None, Some(e)) => {
                let Some(&[start, end]) = e.value.as_f64s().filter(|_| e.vr == Vr::FD) else {
                    return Err(invalid(e.tag, "expected two doubles"));
                };
                FrameSelection::TimeRange { start, end }
            }
            _ => {
                return Err(invalid(
                    tag::FRAME_EXTRACTION_SEQUENCE,
                    "expected exactly one frame selector",
                ))
            }
        };
        selection.check(u32::MAX)?;
        Ok(Self {
            source_uid,
            selection,
        })
    }
}

impl Dataset {
    /// Return extraction history in source order, or an empty list if absent.
    pub fn frame_extractions(&self) -> Result<Vec<FrameExtraction<'_>>, DicosError> {
        match sequence(self, tag::FRAME_EXTRACTION_SEQUENCE)? {
            None => Ok(Vec::new()),
            Some([]) => Err(invalid(
                tag::FRAME_EXTRACTION_SEQUENCE,
                "empty extraction history",
            )),
            Some(items) => items.iter().map(FrameExtraction::read).collect(),
        }
    }

    /// Replace extraction metadata with the source's history plus this step.
    /// The caller supplies the derived instance and handles its pixels, timing,
    /// functional groups and equipment provenance separately.
    pub fn set_frame_extraction(
        &mut self,
        source: &Dataset,
        selection: FrameSelection<'_>,
    ) -> Result<(), DicosError> {
        self.copy_extraction(source, selection, Dataset::clone)
    }

    fn copy_extraction(
        &mut self,
        source: &Dataset,
        selection: FrameSelection<'_>,
        copy: fn(&Dataset) -> Dataset,
    ) -> Result<(), DicosError> {
        let uid = required_uid(source, tag::SOP_INSTANCE_UID)?;
        let new_uid = required_uid(self, tag::SOP_INSTANCE_UID)?;
        if new_uid == uid
            || source
                .frame_extractions()?
                .iter()
                .any(|step| step.source_uid == new_uid)
        {
            return Err(invalid(
                tag::SOP_INSTANCE_UID,
                "extraction requires a new instance UID",
            ));
        }
        selection.check(source_count(source)?)?;
        let mut items = source
            .get_sequence(tag::FRAME_EXTRACTION_SEQUENCE)
            .unwrap_or_default()
            .iter()
            .map(copy)
            .collect::<Vec<_>>();
        let mut item = Dataset::new();
        item.put_string(tag::MULTI_FRAME_SOURCE_SOP_INSTANCE_UID, Vr::UI, uid);
        item.insert(match selection {
            FrameSelection::Simple(v) => {
                Element::new(tag::SIMPLE_FRAME_LIST, Vr::UL, Value::U32s(v.to_vec()))
            }
            FrameSelection::Calculated(v) => Element::new(
                tag::CALCULATED_FRAME_LIST,
                Vr::UL,
                Value::U32s(v.as_flattened().to_vec()),
            ),
            FrameSelection::TimeRange { start, end } => {
                Element::new(tag::TIME_RANGE, Vr::FD, Value::F64s(vec![start, end]))
            }
        });
        items.push(item);
        self.put_sequence(tag::FRAME_EXTRACTION_SEQUENCE, items);
        Ok(())
    }
}

mod derive;
mod tiled;

fn per_frame_pointer(source: &Dataset) -> bool {
    source.get(tag::FRAME_INCREMENT_POINTER).is_some_and(|e| {
        e.vr == Vr::AT && e.value.as_tags() == Some(&[tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE])
    })
}

fn reference_indices(
    source: &Dataset,
    count: u32,
    range: std::ops::RangeInclusive<f64>,
) -> Result<Vec<usize>, DicosError> {
    let date = source
        .date(tag::CONTENT_DATE)?
        .ok_or_else(|| invalid(tag::CONTENT_DATE, "missing Content Date"))?;
    let time = source
        .time(tag::CONTENT_TIME)?
        .ok_or_else(|| invalid(tag::CONTENT_TIME, "missing Content Time"))?;
    let offset = source.timezone_offset_minutes()?;
    let origin = date.at(time).microseconds(offset).ok_or_else(|| {
        invalid(
            tag::CONTENT_TIME,
            "expected Content Time through seconds without a leap second",
        )
    })?;
    if sequence(source, tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)?.is_some_and(|items| {
        items
            .iter()
            .any(|item| item.contains(tag::FRAME_CONTENT_SEQUENCE))
    }) {
        return Err(invalid(
            tag::FRAME_CONTENT_SEQUENCE,
            "expected per-frame Frame Content",
        ));
    }
    let key = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
    let groups = sequence(source, key)?
        .filter(|items| items.len() == count as usize)
        .ok_or_else(|| invalid(key, "expected one item per frame"))?;
    let mut selected = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        let Some([content]) = sequence(group, tag::FRAME_CONTENT_SEQUENCE)? else {
            return Err(invalid(
                tag::FRAME_CONTENT_SEQUENCE,
                "expected one Frame Content item per frame",
            ));
        };
        let key = tag::FRAME_REFERENCE_DATE_TIME;
        let stamp = content
            .date_time(key)?
            .and_then(|dt| dt.microseconds(offset))
            .ok_or_else(|| {
                invalid(
                    key,
                    "expected a complete timestamp comparable to Content Time",
                )
            })?;
        let seconds = (stamp - origin) as f64 / 1_000_000.;
        if range.contains(&seconds) {
            selected.push(index);
        }
    }
    Ok(selected)
}

fn cine_pointer(source: &Dataset) -> Result<Option<crate::Tag>, DicosError> {
    let key = tag::FRAME_INCREMENT_POINTER;
    for &pointer in source.frame_increment_pointers()? {
        if !matches!(pointer, tag::FRAME_TIME | tag::FRAME_TIME_VECTOR)
            && (!SC_VECTORS.contains(&pointer) || !source.contains(pointer))
        {
            return Err(invalid(
                key,
                "missing or unsupported frame increment target",
            ));
        }
    }
    source.timing_pointer()
}
