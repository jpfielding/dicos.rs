//! Frame Content stack positions (PS3.3 C.7.6.16.2.2.4).
use crate::{
    attributes::valid_text,
    geometry::numbers,
    modality::{invalid, single},
    tag, Dataset, DicosError, Element, Tag, Value, Vr,
};
use std::collections::BTreeMap;

/// Stack membership from the Frame Content functional group.
/// The position is one-based and independent of storage order and dimension indices.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct StackPosition<'a> {
    pub id: &'a str,
    pub position: u32,
}

impl<'a> StackPosition<'a> {
    fn check(self) -> Result<(), DicosError> {
        if self.id.trim_matches(' ').is_empty()
            || self.id.contains('\\')
            || !valid_text(Vr::SH, self.id)
        {
            return Err(invalid(tag::STACK_ID, "expected one nonempty Stack ID"));
        }
        if self.position == 0 {
            return Err(invalid(
                tag::IN_STACK_POSITION_NUMBER,
                "expected a positive stack position",
            ));
        }
        Ok(())
    }

    pub(crate) fn read(item: &'a Dataset) -> Result<Option<Self>, DicosError> {
        let key = tag::IN_STACK_POSITION_NUMBER;
        if !item.contains(tag::STACK_ID) && !item.contains(key) {
            return Ok(None);
        }
        let position = match item
            .get(key)
            .filter(|e| e.vr == Vr::UL)
            .and_then(|e| e.value.as_u32s())
        {
            Some(&[n]) if n != 0 => n,
            _ => return Err(invalid(key, "expected one positive stack position")),
        };
        if !item.contains(tag::STACK_ID) {
            return Ok(None);
        }
        let value = Self {
            id: single(item, tag::STACK_ID, Vr::SH)?,
            position,
        };
        value.check()?;
        Ok(Some(value))
    }
}

// A single image or concatenation has common dimension organizations, Rows
// and Columns. Thus equal physical fields of view require equal spacing.
// Keep only the last frame reference, and read geometry only on collisions.
#[derive(Default)]
pub(crate) struct StackPositions<'a>(BTreeMap<StackPosition<'a>, (&'a Dataset, usize)>);

impl<'a> StackPositions<'a> {
    pub(crate) fn record(
        &mut self,
        ds: &'a Dataset,
        i: usize,
        position: StackPosition<'a>,
    ) -> Result<(), DicosError> {
        use tag::*;
        let current = (ds, i);
        let Some(previous) = self.0.insert(position, current) else {
            return Ok(());
        };
        compare::<3>(
            previous,
            current,
            PLANE_POSITION_SEQUENCE,
            IMAGE_POSITION_PATIENT,
        )?;
        compare::<6>(
            previous,
            current,
            PLANE_ORIENTATION_SEQUENCE,
            IMAGE_ORIENTATION_PATIENT,
        )?;
        compare::<2>(previous, current, PIXEL_MEASURES_SEQUENCE, PIXEL_SPACING)?;
        compare::<1>(previous, current, PIXEL_MEASURES_SEQUENCE, SLICE_THICKNESS)
    }
}

fn compare<const N: usize>(
    a: (&Dataset, usize),
    b: (&Dataset, usize),
    group: Tag,
    key: Tag,
) -> Result<(), DicosError> {
    let read = |(ds, i): (&Dataset, usize)| match ds.functional_group(i, group)? {
        Some([item]) if item.contains(key) => numbers::<N>(item, key).map(Some),
        Some([_]) | None => Ok(None),
        _ => Err(invalid(group, "expected one geometry item")),
    };
    let values = read(a)?;
    if values != read(b)? || values.is_some_and(|v| v.iter().any(|x| !x.is_finite())) {
        return Err(invalid(
            key,
            "conflicting geometry at the same stack position",
        ));
    }
    Ok(())
}

impl Dataset {
    /// Read the named stack and its one-based position for a zero-based local frame.
    /// Returns None when the frame has no Stack ID.
    pub fn frame_stack_position(
        &self,
        frame: usize,
    ) -> Result<Option<StackPosition<'_>>, DicosError> {
        match self.functional_group(frame, tag::FRAME_CONTENT_SEQUENCE)? {
            Some([item]) => StackPosition::read(item),
            None => Ok(None),
            _ => Err(invalid(
                tag::FRAME_CONTENT_SEQUENCE,
                "expected one Frame Content item",
            )),
        }
    }

    /// Set one named stack position per frame in storage order. Preserves
    /// other Frame Content attributes, including the caller's dimension indices.
    pub fn set_frame_stack_positions(
        &mut self,
        positions: &[StackPosition<'_>],
    ) -> Result<(), DicosError> {
        let group = tag::FRAME_CONTENT_SEQUENCE;
        if positions.len() != self.frame_count_for_groups()? {
            return Err(invalid(group, "expected one stack position per frame"));
        }
        let mut seen = StackPositions::default();
        let mut rows = Vec::with_capacity(positions.len());
        for (i, &value) in positions.iter().enumerate() {
            value.check()?;
            let id = value.id.trim_matches(' ');
            seen.record(self, i, StackPosition { id, ..value })?;
            rows.push([[
                Element::new(tag::STACK_ID, Vr::SH, Value::Str(id.to_owned())),
                Element::new(
                    tag::IN_STACK_POSITION_NUMBER,
                    Vr::UL,
                    Value::U32(value.position),
                ),
            ]]);
        }
        self.set_frame_groups([group], rows, &[])
    }
}
