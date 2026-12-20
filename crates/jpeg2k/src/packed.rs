//! Packed packet headers (T.800 A.7.4 and A.7.5).
use crate::bitstream::ByteReader;
use crate::markers::MARKER_PPM;
#[cfg(any(feature = "encode", test))]
use crate::markers::MARKER_PPT;
use crate::CodecError;

/// Placement of JPEG 2000 packet headers. Packet bodies remain in tile data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PacketHeaders {
    /// Put each header immediately before its packet body.
    #[default]
    Inline,
    /// Collect all headers in PPM segments before the first tile-part.
    Main,
    /// Collect each tile-part's headers in PPT segments before its SOD.
    TilePart,
}

fn invalid(message: &str) -> CodecError {
    CodecError::InvalidData(message.into())
}

/// Indexed by Zppm or Zppt. Physical marker order need not be index order.
#[derive(Default)]
pub(crate) struct Segments<'a> {
    slices: Vec<&'a [u8]>,
}

impl<'a> Segments<'a> {
    pub fn read(&mut self, br: &mut ByteReader<'a>, marker: u16) -> Result<(), CodecError> {
        let len = usize::from(br.read_u16()?);
        if len < if marker == MARKER_PPM { 7 } else { 4 } {
            return Err(invalid("short packed packet header segment"));
        }
        let index = usize::from(br.read_u8()?);
        if index >= self.slices.len() {
            self.slices.resize(index + 1, &[]);
        }
        if !self.slices[index].is_empty() {
            return Err(invalid("duplicate packed packet header index"));
        }
        self.slices[index] = br.read_bytes(len - 3)?;
        Ok(())
    }

    pub fn ordered(self) -> Result<impl Iterator<Item = &'a [u8]>, CodecError> {
        if self.slices.iter().any(|s| s.is_empty()) {
            return Err(invalid("missing packed packet header index"));
        }
        Ok(self.slices.into_iter())
    }
}

/// PPM records follow codestream order, even when tiles are interleaved.
/// Keep slices separate so a packet header cannot straddle marker segments.
pub(crate) struct MainHeaders<'a, I> {
    segments: I,
    current: &'a [u8],
}

impl<'a, I: Iterator<Item = &'a [u8]>> MainHeaders<'a, I> {
    pub fn new(mut segments: I) -> Option<Self> {
        let current = segments.next()?;
        Some(Self { segments, current })
    }

    pub fn take_part(
        &mut self,
        headers: &mut Headers<'a>,
        body: std::ops::Range<usize>,
    ) -> Result<(), CodecError> {
        let part = headers.ppm_parts;
        headers.ppm_parts += 1;
        let mut reader = ByteReader::new(self.current);
        let mut left = reader.read_u32()? as usize;
        if left == 0 && !body.is_empty() {
            return Err(invalid("empty PPM record with packet data"));
        }
        self.current = &self.current[4..];
        while left != 0 {
            if self.current.is_empty() {
                self.current = self
                    .segments
                    .next()
                    .ok_or_else(|| invalid("truncated PPM record"))?;
            }
            let n = left.min(self.current.len());
            let (chunk, rest) = self.current.split_at(n);
            left -= n;
            headers.chunks.push(Chunk {
                part,
                bytes: chunk,
                start: body.start,
                end: (left == 0).then_some(body.end),
            });
            self.current = rest;
        }
        if self.current.is_empty() {
            self.current = self.segments.next().unwrap_or_default();
        }
        Ok(())
    }

    pub fn has_record(&self) -> bool {
        !self.current.is_empty()
    }

    pub fn finish(self) -> Result<(), CodecError> {
        if self.has_record() {
            return Err(invalid("extra PPM records"));
        }
        Ok(())
    }
}

struct Chunk<'a> {
    part: usize,
    bytes: &'a [u8],
    // PPT may precede the corresponding tile-part, never follow it.
    start: usize,
    // For PPM the end of an Nppm record must also end a tile-part.
    end: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Headers<'a> {
    chunks: Vec<Chunk<'a>>,
    ppm_parts: usize,
}

impl<'a> Headers<'a> {
    pub fn index_chunks(&self) -> impl Iterator<Item = (&'a [u8], usize)> + '_ {
        self.chunks.iter().map(|chunk| (chunk.bytes, chunk.part))
    }
    pub fn push_ppt(&mut self, chunk: &'a [u8], start: usize, part: usize) {
        self.chunks.push(Chunk {
            part,
            bytes: chunk,
            start,
            end: None,
        });
    }
    pub fn cursor(&self) -> Cursor<'_> {
        Cursor {
            chunks: &self.chunks,
            current: &[],
            end: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Cursor<'a> {
    chunks: &'a [Chunk<'a>],
    current: &'a [u8],
    end: Option<usize>,
}

impl<'a> Cursor<'a> {
    pub fn len(&self) -> u64 {
        self.chunks
            .iter()
            .map(|chunk| chunk.bytes.len() as u64)
            .sum()
    }

    /// Preflight the entire tile before using EPH as a recovery boundary.
    /// Header bit stuffing prevents an uncorrupted header from containing FF92.
    pub(crate) fn bounded_headers(&self, lengths: &[u32]) -> Option<Vec<&'a [u8]>> {
        let mut cursor = self.clone();
        let mut consumed = 0usize;
        let mut headers = Vec::with_capacity(lengths.len());
        for &length in lengths {
            let bytes = cursor.next(consumed).ok()?;
            let end = bytes.windows(2).position(|m| m == [0xff, 0x92])?;
            if end == 0 {
                return None;
            }
            let (header, tail) = bytes.split_at(end + 2);
            headers.push(header);
            *bytes = tail;
            consumed = consumed.checked_add(length as usize)?;
        }
        (cursor.next(consumed).ok()?.is_empty() && cursor.chunks.is_empty()).then_some(headers)
    }

    pub fn next(&mut self, consumed: usize) -> Result<&mut &'a [u8], CodecError> {
        // Advance only after the previous body was consumed.
        if self.current.is_empty() {
            if self.end.is_some_and(|end| end != consumed) {
                return Err(invalid("PPM record disagrees with tile-part length"));
            }
            if let Some((chunk, rest)) = self.chunks.split_first() {
                if consumed < chunk.start {
                    return Err(invalid("packed header follows its packet body"));
                }
                self.current = chunk.bytes;
                self.end = chunk.end;
                self.chunks = rest;
            }
        }
        Ok(&mut self.current)
    }
}

/// Buffer complete packet headers so marker boundaries never split a header.
/// In PPM the first header of each tile-part includes its four-byte Nppm.
#[cfg(any(feature = "encode", test))]
pub(crate) struct Writer {
    marker: u16,
    bytes: Vec<u8>,
    lengths: Vec<u16>,
    part: usize,
}

#[cfg(any(feature = "encode", test))]
impl Writer {
    const LIMIT: usize = u16::MAX as usize - 3;

    pub fn new(marker: u16) -> Self {
        debug_assert!(matches!(marker, MARKER_PPM | MARKER_PPT));
        Self {
            marker,
            bytes: Vec::new(),
            lengths: Vec::new(),
            part: 0,
        }
    }

    pub fn push(&mut self, header: &[u8], eph: bool) -> Result<(), CodecError> {
        let start = self.bytes.len();
        if self.marker == MARKER_PPM && self.part == start {
            self.bytes.extend([0; 4]);
        }
        self.bytes.extend(header);
        if eph {
            self.bytes.extend([0xff, 0x92]);
        }
        let len = self.bytes.len() - start;
        if len > Self::LIMIT || self.bytes.len() > 256 * Self::LIMIT {
            return Err(CodecError::Unsupported(
                "packed packet headers exceed marker capacity".into(),
            ));
        }
        self.lengths.push(len as u16);
        Ok(())
    }

    /// PPM accumulates one record per part. PPT segment numbering is local
    /// to a tile-part, so emit its markers and restart from index zero.
    pub fn end_tile_part(&mut self) -> Result<Vec<u8>, CodecError> {
        if self.marker == MARKER_PPT {
            return std::mem::replace(self, Self::new(MARKER_PPT)).finish();
        }
        self.finish_part();
        Ok(Vec::new())
    }

    pub fn finish_part(&mut self) {
        if self.marker == MARKER_PPM {
            if self.part == self.bytes.len() {
                self.bytes.extend([0; 4]);
                self.lengths.push(4);
            }
            let len = (self.bytes.len() - self.part - 4) as u32;
            self.bytes[self.part..self.part + 4].copy_from_slice(&len.to_be_bytes());
            self.part = self.bytes.len();
        }
    }

    /// Join complete PPM records before choosing marker boundaries globally.
    pub fn append_tile(&mut self, tile: Self) -> Result<(), CodecError> {
        debug_assert_eq!(self.marker, MARKER_PPM);
        debug_assert_eq!(tile.marker, MARKER_PPM);
        debug_assert_eq!(tile.part, tile.bytes.len());
        if self.bytes.len() + tile.bytes.len() > 256 * Self::LIMIT {
            return Err(CodecError::Unsupported(
                "packed packet headers exceed marker capacity".into(),
            ));
        }
        self.bytes.extend(tile.bytes);
        self.lengths.extend(tile.lengths);
        self.part = self.bytes.len();
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<u8>, CodecError> {
        let mut result = Vec::new();
        let mut rest = self.bytes.as_slice();
        let mut lengths = self.lengths.as_slice();
        let invalid_size = || {
            CodecError::Unsupported(
                "cannot fit complete packet headers into marker segments".into(),
            )
        };
        // T.800 A.7.4 requires at least four payload bytes even in a
        // continuation. A greedy split can strand 1–3 bytes before a large
        // header. Work backwards, keeping the farthest reachable end of
        // each segment. Both window edges move only left, so this is linear.
        let mut spans = Vec::new();
        if self.marker == MARKER_PPM && rest.len() > Self::LIMIT {
            spans.resize(lengths.len(), 0u16);
            let mut end = lengths.len();
            let mut size = 0;
            for start in (0..lengths.len()).rev() {
                size += usize::from(lengths[start]);
                while size > Self::LIMIT || (end < lengths.len() && spans[end] == 0) {
                    end -= 1;
                    if end == start {
                        return Err(invalid_size());
                    }
                    size -= usize::from(lengths[end]);
                }
                if size >= 4 {
                    spans[start] = (end - start) as u16;
                }
            }
        }
        let mut index = 0u16;
        while !rest.is_empty() {
            let mut size = 0;
            let count = spans
                .get(self.lengths.len() - lengths.len())
                .map_or(lengths.len(), |&n| usize::from(n));
            for &length in &lengths[..count] {
                if size + usize::from(length) > Self::LIMIT {
                    break;
                }
                size += usize::from(length);
                lengths = &lengths[1..];
            }
            if size == 0 || index > 255 || (self.marker == MARKER_PPM && size < 4) {
                return Err(invalid_size());
            }
            result.extend(self.marker.to_be_bytes());
            result.extend((size as u16 + 3).to_be_bytes());
            result.push(index as u8);
            result.extend(&rest[..size]);
            rest = &rest[size..];
            index += 1;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppt_restarts_index_after_split_part() {
        let mut writer = Writer::new(MARKER_PPT);
        writer.push(&vec![1; Writer::LIMIT], false).unwrap();
        writer.push(&[2], true).unwrap();
        let first = writer.end_tile_part().unwrap();
        assert_eq!(&first[..5], &[0xff, 0x61, 255, 255, 0]);
        assert_eq!(
            &first[5 + Writer::LIMIT..],
            &[0xff, 0x61, 0, 6, 1, 2, 0xff, 0x92]
        );
        writer.push(&[3], false).unwrap();
        assert_eq!(writer.end_tile_part().unwrap(), [0xff, 0x61, 0, 4, 0, 3]);
        assert!(writer.finish().unwrap().is_empty());
    }

    #[test]
    fn tile_local_ppm_preserves_global_marker_boundaries() {
        let mut serial = Writer::new(MARKER_PPM);
        let mut joined = Writer::new(MARKER_PPM);
        for size in [10, Writer::LIMIT - 17, 3, 120] {
            let mut tile = Writer::new(MARKER_PPM);
            for writer in [&mut serial, &mut tile] {
                writer.push(&vec![1; size], true).unwrap();
                writer.end_tile_part().unwrap();
                writer.end_tile_part().unwrap();
            }
            joined.append_tile(tile).unwrap();
        }
        assert_eq!(joined.finish().unwrap(), serial.finish().unwrap());
    }

    #[test]
    fn ppm_preserves_empty_records_between_parts() {
        let mut writer = Writer::new(MARKER_PPM);
        writer.push(&vec![1; Writer::LIMIT - 4], false).unwrap();
        assert!(writer.end_tile_part().unwrap().is_empty());
        assert!(writer.end_tile_part().unwrap().is_empty());
        writer.push(&[2], true).unwrap();
        assert!(writer.end_tile_part().unwrap().is_empty());
        let bytes = writer.finish().unwrap();
        let mut reader = ByteReader::new(&bytes);
        let mut segments = Segments::default();
        for _ in 0..2 {
            assert_eq!(reader.read_u16().unwrap(), MARKER_PPM);
            segments.read(&mut reader, MARKER_PPM).unwrap();
        }
        assert_eq!(reader.remaining(), 0);
        let mut main = MainHeaders::new(segments.ordered().unwrap()).unwrap();
        let mut headers = Headers::default();
        main.take_part(&mut headers, 0..3).unwrap();
        main.take_part(&mut headers, 3..3).unwrap();
        main.take_part(&mut headers, 3..7).unwrap();
        main.finish().unwrap();
        assert_eq!(headers.chunks.len(), 2);
        assert_eq!(headers.chunks[1].bytes, [2, 0xff, 0x92]);
    }

    #[test]
    fn ppm_rejects_an_unavoidable_short_continuation() {
        for short in 1..4 {
            let mut writer = Writer::new(MARKER_PPM);
            writer.push(&vec![0; Writer::LIMIT - 4], false).unwrap();
            writer.push(&vec![0; short], false).unwrap();
            writer.finish_part();
            assert!(matches!(writer.finish(), Err(CodecError::Unsupported(_))));
        }
    }

    #[test]
    fn ppm_moves_boundary_before_a_short_continuation() {
        let mut writer = Writer::new(MARKER_PPM);
        // The first two headers and Nppm fill a segment. Keeping the second
        // with the third instead gives the continuation its required 4 bytes.
        for size in [Writer::LIMIT - 8, 4, 1, Writer::LIMIT] {
            writer.push(&vec![0; size], false).unwrap();
        }
        writer.finish_part();
        let bytes = writer.finish().unwrap();
        let mut reader = ByteReader::new(&bytes);
        let mut segments = Segments::default();
        while reader.remaining() != 0 {
            assert_eq!(reader.read_u16().unwrap(), MARKER_PPM);
            segments.read(&mut reader, MARKER_PPM).unwrap();
        }
        let mut main = MainHeaders::new(segments.ordered().unwrap()).unwrap();
        let mut headers = Headers::default();
        main.take_part(&mut headers, 0..0).unwrap();
        main.finish().unwrap();
        let sizes: Vec<_> = headers.chunks.iter().map(|c| c.bytes.len()).collect();
        assert_eq!(sizes, [Writer::LIMIT - 8, 5, Writer::LIMIT]);
    }
}
