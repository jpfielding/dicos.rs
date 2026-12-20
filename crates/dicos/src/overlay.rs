//! Overlay planes (PS3.3 C.9.2 and C.9.3).
use crate::{
    modality::invalid, native_frame, tag::*, transfer, Dataset, DicosError, Element, GrayImage,
    Value, Vr,
};
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    Graphics,
    RegionOfInterest,
}

/// A packed one-bit overlay. Separate masks borrow their bytes. Legacy
/// masks are extracted from the unused bits of stored samples.
#[derive(Debug, Clone)]
pub struct OverlayPlane<'a> {
    pub kind: OverlayKind,
    /// One-based [row, column] in image coordinates. May be zero or negative.
    pub origin: [i16; 2],
    rows: u16,
    columns: u16,
    first: Option<usize>,
    count: usize,
    image_frames: usize,
    data: Cow<'a, [u8]>,
}

impl OverlayPlane<'_> {
    /// Overlay width and height in pixels.
    pub fn dimensions(&self) -> (u16, u16) {
        (self.columns, self.rows)
    }

    /// First zero-based image index, or None for one plane shared by all frames.
    pub fn first_frame(&self) -> Option<usize> {
        self.first
    }

    /// Number of stored masks.
    pub fn frame_count(&self) -> usize {
        self.count
    }

    /// Iterate over a mask in row-major order, without expanding other frames.
    /// Returns None if the overlay does not apply to this zero-based image index.
    pub fn frame(&self, index: usize) -> Option<impl ExactSizeIterator<Item = bool> + '_> {
        if index >= self.image_frames {
            return None;
        }
        let local = match self.first {
            Some(first) => index.checked_sub(first)?,
            None => 0,
        };
        if local >= self.count {
            return None;
        }
        let area = usize::from(self.rows) * usize::from(self.columns);
        let start = area * local;
        Some((start..start + area).map(|i| self.data[i / 8] & (1 << (i % 8)) != 0))
    }
}

fn layout(
    group: u16,
    first: Option<usize>,
    count: usize,
    image_frames: usize,
    area: usize,
) -> Result<usize, DicosError> {
    let bad = || {
        invalid(
            Tag::new(group, OVERLAY_DATA.element),
            "invalid overlay dimensions or frame range",
        )
    };
    if count == 0
        || count > i32::MAX as usize
        || area == 0
        || match first {
            None => count != 1,
            Some(i) => i >= u16::MAX as usize || i >= image_frames || count > image_frames - i,
        }
    {
        return Err(bad());
    }
    let bytes = area.checked_mul(count).ok_or_else(bad)?.div_ceil(16) * 2;
    if bytes >= u32::MAX as usize {
        return Err(bad());
    }
    Ok(bytes)
}

fn keys(group: u16) -> Result<impl Fn(Tag) -> Tag, DicosError> {
    let key = move |t: Tag| Tag::new(group, t.element);
    if !key(OVERLAY_DATA).is_overlay_group() {
        return Err(invalid(
            key(OVERLAY_DATA),
            "expected an even group in 6000..=601E",
        ));
    }
    Ok(key)
}

impl Dataset {
    /// Groups with separate data or an embedded overlay bit position, in ascending order.
    pub fn overlay_groups(&self) -> impl Iterator<Item = u16> + '_ {
        self.tags()
            .filter(|k| {
                k.is_overlay_group()
                    && (k.element == OVERLAY_DATA.element
                        || (k.element == OVERLAY_BIT_POSITION.element
                            && !self.contains(Tag::new(k.group, OVERLAY_DATA.element))))
            })
            .map(|k| k.group)
    }

    /// Read a separate graphics or ROI plane, or extract a legacy embedded plane.
    pub fn overlay(&self, group: u16) -> Result<OverlayPlane<'_>, DicosError> {
        let key = keys(group)?;
        let bad = |t| invalid(key(t), "missing or invalid overlay attribute");
        let us = |t| match self.get(key(t)) {
            Some(Element {
                vr: Vr::US,
                value: Value::U16(v),
                ..
            }) => Ok(*v),
            _ => Err(bad(t)),
        };
        let rows = us(OVERLAY_ROWS)?;
        let columns = us(OVERLAY_COLUMNS)?;
        let allocated = us(OVERLAY_BITS_ALLOCATED)?;
        let bit = us(OVERLAY_BIT_POSITION)?;
        let acr = self.get_string(RECOGNITION_CODE) == Some("ACR-NEMA 1.0");
        let kind = match self.get(key(OVERLAY_TYPE)) {
            Some(Element {
                vr: Vr::CS,
                value: Value::Str(s),
                ..
            }) => match s.trim_matches(' ') {
                "G" => OverlayKind::Graphics,
                "R" => OverlayKind::RegionOfInterest,
                _ => return Err(bad(OVERLAY_TYPE)),
            },
            _ => return Err(bad(OVERLAY_TYPE)),
        };
        let origin = match self.get(key(OVERLAY_ORIGIN)) {
            Some(Element {
                vr: Vr::SS,
                value: Value::I16s(v),
                ..
            }) => {
                let pair: [i16; 2] = v.as_slice().try_into().map_err(|_| bad(OVERLAY_ORIGIN))?;
                // Siemens GBS III wrote ASCII "1\1 " despite the SS header.
                if acr && pair == [i16::from_le_bytes(*b"1\\"), i16::from_le_bytes(*b"1 ")] {
                    [1, 1]
                } else {
                    pair
                }
            }
            _ => return Err(bad(OVERLAY_ORIGIN)),
        };
        let (first, count) = match self.get(key(NUMBER_OF_FRAMES_IN_OVERLAY)) {
            None if !self.contains(key(IMAGE_FRAME_ORIGIN)) => (None, 1),
            Some(Element {
                vr: Vr::IS,
                value: Value::Str(s),
                ..
            }) if s.len() <= 12 => {
                let n = s
                    .trim_matches(' ')
                    .parse()
                    .map_err(|_| bad(NUMBER_OF_FRAMES_IN_OVERLAY))?;
                let first = if self.contains(key(IMAGE_FRAME_ORIGIN)) {
                    us(IMAGE_FRAME_ORIGIN)?
                        .checked_sub(1)
                        .ok_or_else(|| bad(IMAGE_FRAME_ORIGIN))?
                } else {
                    0
                };
                (Some(usize::from(first)), n)
            }
            _ => return Err(bad(NUMBER_OF_FRAMES_IN_OVERLAY)),
        };
        let image_frames = self.frame_count_for_groups()?;
        let size = layout(
            group,
            first,
            count,
            image_frames,
            usize::from(rows) * usize::from(columns),
        )?;
        let data = match self.get(key(OVERLAY_DATA)) {
            Some(Element {
                vr: Vr::OB | Vr::OW,
                value: Value::Bytes(v),
                ..
            }) if allocated == 1
                && bit == 0
                && v.len() >= size
                && v.len() % 2 == 0
                && v[size..].iter().all(|&b| b == 0) =>
            {
                Cow::Borrowed(&v[..size])
            }
            None if count == image_frames
                && first.unwrap_or(0) == 0
                && origin == [1, 1]
                && self.rows() == Some(rows)
                && self.columns() == Some(columns)
                && self.bits_allocated() == Some(allocated) =>
            {
                Cow::Owned(self.embedded_bits(
                    key(OVERLAY_BIT_POSITION),
                    bit,
                    allocated,
                    size,
                    acr,
                )?)
            }
            _ => return Err(bad(OVERLAY_DATA)),
        };
        Ok(OverlayPlane {
            kind,
            origin,
            rows,
            columns,
            first,
            count,
            image_frames,
            data,
        })
    }

    // PS3.3 C.7.6.16.2.2.4 requires identical overlay attributes in
    // each part. An indexed plane can survive a split only when the same
    // masks apply at the same local indices. Repack bits without carrying
    // the final word's padding into the next part.
    pub(crate) fn resize_concatenation_overlays(
        &self,
        output: &mut Dataset,
        target: usize,
        equal_parts: bool,
    ) -> Result<(), DicosError> {
        let source = self.frame_count_for_groups()?;
        if source == target {
            return Ok(());
        }
        for group in self.overlay_groups() {
            let key = keys(group)?;
            let frames = key(NUMBER_OF_FRAMES_IN_OVERLAY);
            let origin = key(IMAGE_FRAME_ORIGIN);
            let data = key(OVERLAY_DATA);
            let bad = || {
                invalid(
                    data,
                    "overlay cannot retain its frame mapping across concatenation parts",
                )
            };
            if !self.contains(data) {
                // Embedded masks travel with the stored pixels themselves.
                if !equal_parts {
                    return Err(bad());
                }
                output.put_string(frames, Vr::IS, target.to_string());
                continue;
            }
            if !self.contains(frames) {
                continue; // One shared mask already applies to every frame.
            }
            let plane = self.overlay(group)?;
            if plane.count != source {
                return Err(bad());
            }
            let area = usize::from(plane.rows) * usize::from(plane.columns);
            // Unequal parts can only share a single invariant mask. A
            // repeated partial range on reassembly would leave gaps.
            if !equal_parts && target > source {
                return Err(bad());
            }
            let count = if equal_parts { target } else { 1 };
            let size = layout(group, Some(0), count, count, area)?;
            let source_bits = source * area;
            let target_bits = count * area;
            let bit = |i: usize| (plane.data[i / 8] >> (i % 8)) & 1;
            if (target_bits..source_bits).any(|i| bit(i) != bit(i % target_bits)) {
                return Err(bad());
            }
            let mut bytes = vec![0; size];
            for i in 0..target_bits {
                bytes[i / 8] |= bit(i % source_bits) << (i % 8);
            }
            output.insert(Element::new(data, Vr::OW, Value::Bytes(bytes)));
            if !equal_parts {
                output.remove(frames);
                output.remove(origin);
            } else {
                output.put_string(frames, Vr::IS, count.to_string());
            }
        }
        Ok(())
    }

    /// Copy an embedded mask to separate OW storage before transcoding.
    /// Leaves the original pixel words (including unused bits) untouched.
    /// Already separate planes are validated and left unchanged.
    pub fn separate_overlay(&mut self, group: u16) -> Result<(), DicosError> {
        let key = keys(group)?;
        let plane = self.overlay(group)?;
        let Cow::Owned(data) = plane.data else {
            return Ok(());
        };
        self.insert(Element::new(
            key(OVERLAY_ORIGIN),
            Vr::SS,
            Value::I16s(plane.origin.to_vec()),
        ));
        self.put_u16(key(OVERLAY_BITS_ALLOCATED), Vr::US, 1);
        self.put_u16(key(OVERLAY_BIT_POSITION), Vr::US, 0);
        self.insert(Element::new(key(OVERLAY_DATA), Vr::OW, Value::Bytes(data)));
        self.remove(Tag::new(group, 0)); // obsolete group length
        Ok(())
    }

    // PS3.3-2004 C.9.2/C.9.3. Read allocated cells before masking or
    // sign extension. A codec returning only stored values loses these bits.
    fn embedded_bits(
        &self,
        key: Tag,
        bit: u16,
        allocated: u16,
        size: usize,
        acr: bool,
    ) -> Result<Vec<u8>, DicosError> {
        let bad = || invalid(key, "expected an unused bit in single-channel pixel data");
        let high = self.get_u16(HIGH_BIT).ok_or_else(bad)?;
        let stored = self.get_u16(BITS_STORED).ok_or_else(bad)?;
        let pd = self.pixel_data().ok_or_else(bad)?;
        let count = self.frame_count_for_groups()?;
        if !matches!(allocated, 8 | 16 | 24 | 32)
            || high >= allocated
            || stored == 0
            || stored > high + 1
            || bit >= allocated
            || (high + 1 - stored..=high).contains(&bit)
            || !(self.get_u16(SAMPLES_PER_PIXEL) == Some(1)
                || acr && !self.contains(SAMPLES_PER_PIXEL))
            || pd.num_frames() != count
            || pd.is_compressed() != self.is_encapsulated()
        {
            return Err(bad());
        }
        let width = self.columns().ok_or_else(bad)?;
        let height = self.rows().ok_or_else(bad)?;
        let area = usize::from(width) * usize::from(height);
        let stride = usize::from(allocated.div_ceil(16));
        let n = area
            .checked_mul(stride)
            .filter(|&n| n <= 1 << 28)
            .ok_or_else(bad)?;
        let syntax = self.transfer_syntax();
        let mut packed = Vec::new();
        for index in 0..count {
            let mut push = |i: usize, set: bool| {
                let pos = index * area + i;
                if pos % 8 == 0 {
                    packed.push(0);
                }
                packed[pos / 8] |= u8::from(set) << (pos % 8);
            };
            if let Some(words) = pd.native_frame(index) {
                // ACR-NEMA files may append a trailer after the image matrix.
                if words.len() != n && !(acr && count == 1 && words.len() > n) {
                    return Err(bad());
                }
                for (i, cell) in words[..n].chunks_exact(stride).enumerate() {
                    push(i, cell[usize::from(bit / 16)] & (1 << (bit % 16)) != 0);
                }
                continue;
            }
            let frame = pd.encapsulated_frame(index).ok_or_else(bad)?;
            match syntax.uid() {
                uid @ (transfer::ENCAPSULATED_UNCOMPRESSED | transfer::DEFLATED_IMAGE_FRAME) => {
                    let bytes = usize::from(allocated / 8);
                    let raw =
                        native_frame::decode(uid, frame, area.checked_mul(bytes).ok_or_else(bad)?)?;
                    for (i, cell) in raw.chunks_exact(bytes).enumerate() {
                        push(i, cell[usize::from(bit / 8)] & (1 << (bit % 8)) != 0);
                    }
                }
                #[cfg(feature = "rle-decode")]
                transfer::RLE_LOSSLESS if allocated == 32 => {
                    let cells = jpegrle::decode_gray32(frame, width.into(), height.into())
                        .map_err(crate::color::backend("RLE"))?;
                    for (i, cell) in cells.into_iter().enumerate() {
                        push(i, cell & (1 << bit) != 0);
                    }
                }
                #[cfg(feature = "rle-decode")]
                transfer::RLE_LOSSLESS if allocated <= 16 => {
                    let cells = jpegrle::decode_gray(frame, width.into(), height.into(), allocated)
                        .map_err(crate::color::backend("RLE"))?;
                    for (i, cell) in cells.into_iter().enumerate() {
                        push(i, cell & (1 << bit) != 0);
                    }
                }
                uid => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
            }
        }
        packed.resize(size, 0);
        Ok(packed)
    }

    /// Replace a separate overlay in an even group 0x6000..=0x601e.
    /// Origin is one-based [row, column]. Pass None for a single shared mask,
    /// or Some(index) for consecutive masks starting at a zero-based image frame.
    /// Clears stale ROI statistics, retaining labels and descriptions.
    pub fn set_overlay(
        &mut self,
        group: u16,
        kind: OverlayKind,
        origin: [i16; 2],
        first: Option<usize>,
        frames: &[GrayImage<bool>],
    ) -> Result<(), DicosError> {
        let key = keys(group)?;
        let bad = || invalid(key(OVERLAY_DATA), "expected equally sized overlay frames");
        let frame = frames.first().ok_or_else(bad)?;
        let rows = u16::try_from(frame.height()).map_err(|_| bad())?;
        let columns = u16::try_from(frame.width()).map_err(|_| bad())?;
        if frames
            .iter()
            .any(|f| f.width() != frame.width() || f.height() != frame.height())
        {
            return Err(bad());
        }
        let size = layout(
            group,
            first,
            frames.len(),
            self.frame_count_for_groups()?,
            frame.data().len(),
        )?;
        let mut data = vec![0; size];
        for (i, &bit) in frames.iter().flat_map(|f| f.data()).enumerate() {
            data[i / 8] |= u8::from(bit) << (i % 8);
        }
        for t in [
            ROI_AREA,
            ROI_MEAN,
            ROI_STANDARD_DEVIATION,
            NUMBER_OF_FRAMES_IN_OVERLAY,
            IMAGE_FRAME_ORIGIN,
        ] {
            self.remove(key(t));
        }
        if let Some(index) = first {
            self.put_string(
                key(NUMBER_OF_FRAMES_IN_OVERLAY),
                Vr::IS,
                frames.len().to_string(),
            );
            self.put_u16(key(IMAGE_FRAME_ORIGIN), Vr::US, (index + 1) as u16);
        }
        self.put_string(
            key(OVERLAY_TYPE),
            Vr::CS,
            match kind {
                OverlayKind::Graphics => "G",
                OverlayKind::RegionOfInterest => "R",
            },
        );
        self.put_u16(key(OVERLAY_ROWS), Vr::US, rows);
        self.put_u16(key(OVERLAY_COLUMNS), Vr::US, columns);
        self.put_u16(key(OVERLAY_BITS_ALLOCATED), Vr::US, 1);
        self.put_u16(key(OVERLAY_BIT_POSITION), Vr::US, 0);
        self.insert(Element::new(
            key(OVERLAY_ORIGIN),
            Vr::SS,
            Value::I16s(origin.to_vec()),
        ));
        self.insert(Element::new(key(OVERLAY_DATA), Vr::OW, Value::Bytes(data)));
        Ok(())
    }
}
