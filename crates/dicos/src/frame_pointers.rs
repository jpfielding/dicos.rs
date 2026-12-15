//! Frame Pointers Module (PS3.3 C.7.6.9).
use crate::{
    attributes::{text_parts, valid_text},
    modality::invalid,
    tag, Dataset, DicosError, Element, Tag, Value, Vr,
};

/// One annotation in source order. The same frame may appear more than once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameOfInterest<'a> {
    /// Zero-based logical index across the entire image, including concatenation parts.
    pub index: usize,
    /// Optional human-readable description.
    pub description: Option<&'a str>,
    /// Frame of Interest Type, for example `RWAVE` or `TRIGGER`.
    pub kind: Option<&'a str>,
}

fn numbers(ds: &Dataset, key: Tag) -> Result<&[u16], DicosError> {
    let Some(element) = ds.get(key) else {
        return Ok(&[]);
    };
    let values = match (&element.value, element.vr) {
        (Value::U16(n), Vr::US) => std::slice::from_ref(n),
        (Value::U16s(v), Vr::US) => v,
        (Value::Bytes(v), Vr::US) if v.is_empty() => return Ok(&[]),
        _ => return Err(invalid(key, "expected US frame numbers")),
    };
    let count = ds.frame_span()?.total.unwrap_or(usize::MAX);
    if values.iter().any(|&n| n == 0 || usize::from(n) > count) {
        return Err(invalid(key, "frame outside the image"));
    }
    Ok(values)
}

fn number(key: Tag, index: usize, count: usize) -> Result<u16, DicosError> {
    if index >= count || index >= usize::from(u16::MAX) {
        return Err(invalid(key, "frame outside the image or US range"));
    }
    Ok(index as u16 + 1)
}

fn column(
    ds: &Dataset,
    key: Tag,
    vr: Vr,
    count: usize,
) -> Result<impl Iterator<Item = Option<&str>>, DicosError> {
    let mut len = 0;
    for text in text_parts(ds, key, vr)? {
        if !valid_text(vr, text) {
            return Err(invalid(key, "invalid frame of interest text"));
        }
        len += 1;
    }
    if len != 0 && len != count {
        return Err(invalid(
            key,
            "expected one text value per frame of interest",
        ));
    }
    Ok(text_parts(ds, key, vr)?
        .map(|s| (!s.trim_matches(' ').is_empty()).then_some(s))
        .chain(std::iter::repeat(None)))
}

fn labels<'a>(
    key: Tag,
    vr: Vr,
    values: impl Iterator<Item = Option<&'a str>> + Clone,
) -> Result<Option<Element>, DicosError> {
    if !values.clone().any(|v| v.is_some()) {
        return Ok(None);
    }
    let mut column = Vec::new();
    for value in values {
        if value.is_some_and(|s| s.trim().is_empty() || s.contains('\\') || !valid_text(vr, s)) {
            return Err(invalid(key, "invalid frame of interest text"));
        }
        column.push(value.unwrap_or_default().to_owned());
    }
    Ok(Some(Element::new(key, vr, Value::Strings(column))))
}

impl Dataset {
    /// Zero-based logical representative frame index, independent of display trim.
    pub fn representative_frame_index(&self) -> Result<Option<usize>, DicosError> {
        let key = tag::REPRESENTATIVE_FRAME_NUMBER;
        match numbers(self, key)? {
            [] => Ok(None),
            &[n] => Ok(Some(usize::from(n) - 1)),
            _ => Err(invalid(key, "expected one representative frame")),
        }
    }

    /// Set a zero-based logical representative frame index or clear it with None.
    pub fn set_representative_frame_index(
        &mut self,
        index: Option<usize>,
    ) -> Result<(), DicosError> {
        let key = tag::REPRESENTATIVE_FRAME_NUMBER;
        if let Some(i) = index {
            self.put_u16(
                key,
                Vr::US,
                number(key, i, self.frame_span()?.total.unwrap_or(usize::MAX))?,
            );
        } else {
            self.remove(key);
        }
        Ok(())
    }

    /// Validate all frame references and text columns before returning an
    /// iterator. Descriptions and types are borrowed from the dataset.
    pub fn frames_of_interest(
        &self,
    ) -> Result<impl Iterator<Item = FrameOfInterest<'_>>, DicosError> {
        let frames = numbers(self, tag::FRAME_NUMBERS_OF_INTEREST)?;
        let descriptions = column(
            self,
            tag::FRAME_OF_INTEREST_DESCRIPTION,
            Vr::LO,
            frames.len(),
        )?;
        let kinds = column(self, tag::FRAME_OF_INTEREST_TYPE, Vr::CS, frames.len())?;
        Ok(frames
            .iter()
            .zip(descriptions)
            .zip(kinds)
            .map(|((&n, description), kind)| FrameOfInterest {
                index: usize::from(n) - 1,
                description,
                kind,
            }))
    }

    /// Replace annotations in the supplied order, preserving duplicates.
    /// Missing labels occupy empty positions in populated columns. An empty
    /// slice removes all three attributes. Failures leave the dataset unchanged.
    pub fn set_frames_of_interest(
        &mut self,
        annotations: &[FrameOfInterest<'_>],
    ) -> Result<(), DicosError> {
        let key = tag::FRAME_NUMBERS_OF_INTEREST;
        let count = self.frame_span()?.total.unwrap_or(usize::MAX);
        let frames = annotations
            .iter()
            .map(|a| number(key, a.index, count))
            .collect::<Result<Vec<_>, _>>()?;
        let description = tag::FRAME_OF_INTEREST_DESCRIPTION;
        let kind = tag::FRAME_OF_INTEREST_TYPE;
        let descriptions = labels(
            description,
            Vr::LO,
            annotations.iter().map(|a| a.description),
        )?;
        let kinds = labels(kind, Vr::CS, annotations.iter().map(|a| a.kind))?;
        for tag in [key, description, kind] {
            self.remove(tag);
        }
        if !frames.is_empty() {
            self.insert(Element::new(key, Vr::US, Value::U16s(frames)));
        }
        for element in [descriptions, kinds].into_iter().flatten() {
            self.insert(element);
        }
        Ok(())
    }
}
