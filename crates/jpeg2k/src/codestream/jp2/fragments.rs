//! T.808 packet and packet-header fragment arrays, relative to SOC.
use super::{box_header, malformed, next_box, CodecError, Jp2Index};
use std::ops::Range;

impl<'a> Jp2Index<'a> {
    /// Verify every packet and optional packet-header offset and length by
    /// walking the codestream with [crate::packet_index]. This checks empty
    /// bodies and missing or surplus entries without decoding pixel data.
    /// It does not verify the contents of the packet bodies.
    pub fn verify_packets(&self, opts: crate::DecodeOptions) -> Result<(), CodecError> {
        let stream = self.codestream();
        let mut expected = crate::packet_index(stream, opts)?;
        expected.sort_unstable_by_key(|p| (p.component, p.tile, p.resolution, p.precinct, p.layer));
        let mut expected = expected.into_iter();
        let mut packets = Arrays::new(self.packet_index(), b"ppix")?;
        let mut headers = self
            .packet_header_index()
            .map(|b| Arrays::new(b, b"phix"))
            .transpose()?;
        let mismatch =
            || CodecError::InvalidData("JPIP packet index disagrees with codestream".into());
        let mut component = 0;
        while let Some(array) = packets.take()? {
            let header = headers
                .as_mut()
                .map(|h| h.take()?.ok_or_else(malformed))
                .transpose()?;
            for tile in 0..array.rows {
                for col in 0..array.columns {
                    let Some(range) = array.entry(tile, col, stream.len())? else {
                        // Opening the index checked matching trailing padding
                        // in both tables. A missing packet shifts the next
                        // component/tile pair or leaves unmatched packets.
                        break;
                    };
                    let p = expected.next().ok_or_else(mismatch)?;
                    let (body, head) = match p.packed_header {
                        Some(head) => (p.header_end..p.range.end, head),
                        None => (p.range.clone(), p.range.start..p.header_end),
                    };
                    if component != usize::from(p.component)
                        || tile != usize::from(p.tile)
                        || range != body
                    {
                        return Err(mismatch());
                    }
                    if let Some(h) = &header {
                        if h.entry(tile, col, stream.len())? != Some(head) {
                            return Err(mismatch());
                        }
                    }
                }
            }
            component += 1;
        }
        if expected.next().is_some() {
            return Err(mismatch());
        }
        Ok(())
    }

    /// Borrow a complete tile-part starting at SOT, indexed by raster tile
    /// and zero-based tile-part number. Missing entries return None.
    pub fn tile_part(&self, tile: usize, part: usize) -> Result<Option<&'a [u8]>, CodecError> {
        let mut bytes = self.tile_index();
        let (_, body) = next_box(&mut bytes)?;
        let array = Array::tile_parts(body)?;
        let stream = self.codestream();
        Ok(array.entry(tile, part, stream.len())?.map(|r| &stream[r]))
    }

    /// Borrow a packet by zero-based component, raster tile and packet ordinal.
    /// Within a tile and component, ordinals follow resolution, raster precinct,
    /// then quality layer (fastest). Inline packets include their header. Packed
    /// packets return only the body, which may be empty. Missing entries return
    /// None. Index offsets are bounds checked but packet contents are not decoded.
    pub fn packet(
        &self,
        component: usize,
        tile: usize,
        ordinal: usize,
    ) -> Result<Option<&'a [u8]>, CodecError> {
        lookup(
            self.codestream(),
            self.packet_index(),
            b"ppix",
            component,
            tile,
            ordinal,
        )
    }

    /// Borrow the packet header using the same coordinates as [Self::packet].
    /// Returns None if the file lacks a header index or the entry is absent.
    pub fn packet_header(
        &self,
        component: usize,
        tile: usize,
        ordinal: usize,
    ) -> Result<Option<&'a [u8]>, CodecError> {
        let Some(index) = self.packet_header_index() else {
            return Ok(None);
        };
        lookup(self.codestream(), index, b"phix", component, tile, ordinal)
    }
}

// Validate every row once when opening the index. Later requests skip over
// whole component boxes and seek directly to the chosen cell.
pub(super) fn validate(
    index: &Jp2Index<'_>,
    components: usize,
    tiles: usize,
) -> Result<(), CodecError> {
    let mut packets = Arrays::new(index.packet_index(), b"ppix")?;
    let mut headers = index
        .packet_header_index()
        .map(|b| Arrays::new(b, b"phix"))
        .transpose()?;
    let len = index.codestream().len();
    for _ in 0..components {
        let packet = packets.take()?.ok_or_else(malformed)?;
        if packet.rows != tiles {
            return Err(malformed());
        }
        let header = headers
            .as_mut()
            .map(|h| h.take()?.ok_or_else(malformed))
            .transpose()?;
        if let Some(h) = &header {
            if h.rows != tiles || h.columns != packet.columns {
                return Err(malformed());
            }
        }
        for row in 0..tiles {
            let mut padding = false;
            for col in 0..packet.columns {
                let entry = packet.entry(row, col, len)?;
                if padding && entry.is_some() {
                    return Err(malformed());
                }
                padding = entry.is_none();
                if let Some(h) = &header {
                    if h.entry(row, col, len)?.is_none() != padding {
                        return Err(malformed());
                    }
                }
            }
        }
    }
    if !packets.done() || headers.as_ref().is_some_and(|h| !h.done()) {
        return Err(malformed());
    }
    Ok(())
}

fn lookup<'a>(
    stream: &'a [u8],
    index: &[u8],
    kind: &[u8; 4],
    component: usize,
    tile: usize,
    ordinal: usize,
) -> Result<Option<&'a [u8]>, CodecError> {
    let mut arrays = Arrays::new(index, kind)?;
    for _ in 0..component {
        if arrays.take()?.is_none() {
            return Ok(None);
        }
    }
    let Some(array) = arrays.take()? else {
        return Ok(None);
    };
    Ok(array
        .entry(tile, ordinal, stream.len())?
        .map(|r| &stream[r]))
}

struct Arrays<'a> {
    manifest: &'a [u8],
    boxes: &'a [u8],
}

impl<'a> Arrays<'a> {
    fn new(mut data: &'a [u8], expected: &[u8; 4]) -> Result<Self, CodecError> {
        let (kind, mut boxes) = next_box(&mut data)?;
        if &kind != expected || !data.is_empty() {
            return Err(malformed());
        }
        let (tag, manifest) = next_box(&mut boxes)?;
        if tag != *b"manf" {
            return Err(malformed());
        }
        Ok(Self { manifest, boxes })
    }

    fn done(&self) -> bool {
        self.boxes.is_empty() && self.manifest.is_empty()
    }

    fn take(&mut self) -> Result<Option<Array<'a>>, CodecError> {
        if self.done() {
            return Ok(None);
        }
        let (kind, range) = box_header(self.boxes)?;
        if kind != *b"faix" {
            return Err(malformed());
        }
        self.manifest = self
            .manifest
            .strip_prefix(&self.boxes[..range.start])
            .ok_or_else(malformed)?;
        let body = self.boxes.get(range.clone()).ok_or_else(malformed)?;
        self.boxes = &self.boxes[range.end..];
        Array::parse(body).map(Some)
    }
}

pub(super) struct Array<'a> {
    pub(super) rows: usize,
    pub(super) columns: usize,
    width: usize,
    stride: usize,
    cells: &'a [u8],
}

fn number(bytes: &[u8]) -> Result<usize, CodecError> {
    let mut value = [0; 8];
    value[8 - bytes.len()..].copy_from_slice(bytes);
    usize::try_from(u64::from_be_bytes(value)).map_err(|_| malformed())
}

impl<'a> Array<'a> {
    pub(super) fn tile_parts(mut body: &'a [u8]) -> Result<Self, CodecError> {
        let (kind, data) = next_box(&mut body)?;
        if kind != *b"faix" || !body.is_empty() {
            return Err(malformed());
        }
        let array = Self::parse(data)?;
        if array.columns > 256 {
            return Err(malformed());
        }
        Ok(array)
    }

    fn parse(data: &'a [u8]) -> Result<Self, CodecError> {
        let (&version, data) = data.split_first().ok_or_else(malformed)?;
        if version > 3 {
            return Err(malformed());
        }
        let width = if version & 1 == 0 { 4 } else { 8 };
        let stride = 2 * width + if version & 2 == 0 { 0 } else { 4 };
        let (dimensions, cells) = data.split_at_checked(2 * width).ok_or_else(malformed)?;
        let columns = number(&dimensions[..width])?;
        let rows = number(&dimensions[width..])?;
        if columns == 0
            || !(1..=65535).contains(&rows)
            || columns
                .checked_mul(rows)
                .and_then(|n| n.checked_mul(stride))
                != Some(cells.len())
        {
            return Err(malformed());
        }
        Ok(Self {
            rows,
            columns,
            width,
            stride,
            cells,
        })
    }

    pub(super) fn entry(
        &self,
        tile: usize,
        ordinal: usize,
        len: usize,
    ) -> Result<Option<Range<usize>>, CodecError> {
        if tile >= self.rows || ordinal >= self.columns {
            return Ok(None);
        }
        let i = (tile * self.columns + ordinal) * self.stride;
        let cell = &self.cells[i..i + self.stride];
        let offset = number(&cell[..self.width])?;
        let size = number(&cell[self.width..2 * self.width])?;
        if offset == 0 && cell.iter().all(|&b| b == 0) {
            return Ok(None);
        }
        let end = offset.checked_add(size).ok_or_else(malformed)?;
        if offset < 2 || end > len {
            return Err(malformed());
        }
        Ok(Some(offset..end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_array_widths_and_auxiliary_fields() {
        for version in 0..=3 {
            let mut data = vec![version];
            let width = if version & 1 == 0 { 4 } else { 8 };
            for (i, pair) in [[2u64, 2], [3, 4], [0, 0], [13, 1], [14, 0]]
                .iter()
                .enumerate()
            {
                for field in pair {
                    data.extend_from_slice(&field.to_be_bytes()[8 - width..]);
                }
                if i > 0 && version >= 2 {
                    data.extend_from_slice(&[0, 0, 0, u8::from(i != 2)]);
                }
            }
            let a = Array::parse(&data).unwrap();
            assert_eq!(a.entry(0, 0, 14).unwrap(), Some(3..7));
            assert_eq!(a.entry(0, 1, 14).unwrap(), None);
            assert_eq!(a.entry(1, 0, 14).unwrap(), Some(13..14));
            assert_eq!(a.entry(1, 1, 14).unwrap(), Some(14..14));
            assert_eq!(a.entry(usize::MAX, usize::MAX, 14).unwrap(), None);
            assert!(a.entry(1, 0, 13).is_err());
            data.pop();
            assert!(Array::parse(&data).is_err());
        }
    }

    #[test]
    fn reject_overflow_and_unknown_versions() {
        let mut data = vec![1];
        for v in [1u64, 1, u64::MAX, 2] {
            data.extend(v.to_be_bytes());
        }
        assert!(Array::parse(&data)
            .and_then(|a| a.entry(0, 0, usize::MAX))
            .is_err());
        data[1..9].fill(255);
        assert!(Array::parse(&data).is_err());
        data[1..9].copy_from_slice(&1u64.to_be_bytes());
        data[0] = 5;
        assert!(Array::parse(&data).is_err());
    }
}
