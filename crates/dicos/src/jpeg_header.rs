//! Structural checks for PS3.5 A.4.1 and A.4.3, independent of pixel decoders.
use crate::transfer::*;

/// T.81 B.1.1.2 permits FF fill even before the first marker.
pub(crate) fn skip_fill(mut data: &[u8]) -> &[u8] {
    while data.starts_with(&[0xff, 0xff]) {
        data = &data[1..];
    }
    data
}

#[cfg(any(
    feature = "jpeg-extended-decode",
    feature = "color-jpeg-decode",
    feature = "jpegli-decode"
))]
// T.81 B.2.5 and B.3. Resolve each frame independently before allocating
// its planes. Keep the input borrowed unless a height needs resolving.
// Replacing DNL with a comment preserves all offsets and entropy bytes.
pub(crate) fn resolve_heights(
    data: &[u8],
) -> Result<std::borrow::Cow<'_, [u8]>, crate::CodecError> {
    let invalid =
        || crate::CodecError::InvalidData("invalid JPEG frame height or marker sequence".into());
    let data = skip_fill(data);
    let mut rest = data.strip_prefix(&[255, 216]).ok_or_else(invalid)?;
    let mut bytes = std::borrow::Cow::Borrowed(data);
    let mut dhp = None;
    let mut frame = None;
    let mut max_height = 0;
    let mut frame_height = 0;
    let mut first = false;
    let mut after_first = false;
    loop {
        let seg = next(&mut rest, false).ok_or_else(invalid)?;
        let body = data.len() - rest.len() - seg.body.len();
        let can_define = std::mem::take(&mut after_first);
        match seg.code {
            0xde | 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                if seg.body.len() < 3 {
                    return Err(invalid());
                }
                if seg.code == 0xde {
                    if seg.body[1..3] == [0, 0] {
                        dhp = Some(body + 1);
                    }
                } else {
                    frame = Some(body + 1);
                    // Only finalized heights contribute to an inferred DHP.
                    max_height = max_height.max(frame_height);
                    frame_height = u16::from_be_bytes([seg.body[1], seg.body[2]]);
                    first = true;
                }
            }
            0xda => after_first = std::mem::take(&mut first),
            0xdc => {
                if !can_define || seg.body.len() < 2 || seg.body[..2] == [0, 0] {
                    return Err(invalid());
                }
                let i = frame.ok_or_else(invalid)?;
                frame_height = u16::from_be_bytes([seg.body[0], seg.body[1]]);
                let buf = bytes.to_mut();
                buf[i..i + 2].copy_from_slice(&seg.body[..2]);
                buf[body - 3] = 0xfe;
            }
            0xd9 => {
                if let Some(i) = dhp {
                    // At least one full-height component must reach the DHP
                    // height. The last frame may contain only subsampled planes.
                    bytes.to_mut()[i..i + 2]
                        .copy_from_slice(&max_height.max(frame_height).to_be_bytes());
                }
                return Ok(bytes);
            }
            _ => (),
        }
    }
}

pub(crate) struct Segment<'a> {
    pub code: u8,
    pub body: &'a [u8],
    pub entropy: &'a [u8],
}

pub(crate) fn marker<'a>(rest: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    if rest.first() != Some(&0xff) {
        return None;
    }
    while rest.first() == Some(&0xff) {
        *rest = &rest[1..];
    }
    let (&code, bytes) = rest.split_first()?;
    if code == 0xd9 {
        *rest = bytes;
        return Some((code, &[]));
    }
    if bytes.len() < 2 {
        return None;
    }
    let len = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
    let body = bytes.get(2..len)?;
    *rest = &bytes[len..];
    Some((code, body))
}

// Include stuffed bytes and restart markers with SOS. Fill belongs to the
// marker it precedes, including when that marker terminates the scan.
pub(crate) fn next<'a>(rest: &mut &'a [u8], ls: bool) -> Option<Segment<'a>> {
    let (code, body) = marker(rest)?;
    let scan = *rest;
    if code == 0xda {
        loop {
            let i = rest.iter().position(|&x| x == 0xff)?;
            *rest = &rest[i..];
            let prefix = skip_fill(rest);
            let marker = *prefix.get(1)?;
            match marker {
                0xd0..=0xd7 => *rest = &prefix[2..],
                0..=0x7f if ls || marker == 0 => {
                    if prefix.len() != rest.len() {
                        return None;
                    }
                    *rest = &rest[2..];
                }
                _ => break,
            }
        }
    }
    Some(Segment {
        code,
        body,
        entropy: &scan[..scan.len() - rest.len()],
    })
}

#[test]
fn scan_keeps_stuffing_and_restart_fill_only() {
    for (ls, stuffed) in [(false, 0), (true, 0x7f)] {
        let bytes = [
            0xff, 0xda, 0, 2, 0xff, stuffed, 0xff, 0xff, 0xd0, 42, 0xff, 0xff, 0xff, 0xd9,
        ];
        let mut rest = bytes.as_slice();
        let scan = next(&mut rest, ls).unwrap();
        assert_eq!(scan.entropy, &bytes[4..10]);
        assert_eq!(next(&mut rest, ls).unwrap().code, 0xd9);
        assert!(rest.is_empty());

        let invalid = [0xff, 0xda, 0, 2, 0xff, 0xff, stuffed, 0xff, 0xd9];
        assert!(next(&mut invalid.as_slice(), ls).is_none());
    }
}

// PS3.5 §8.2.1, ISO 15076-1 Annex B. Sequence numbers are one-based. At most
// 255 segments, each bounded by the JPEG marker's 16-bit length.
#[derive(Default)]
pub(crate) struct ProfileParts<'a>(Vec<&'a [u8]>);

impl<'a> ProfileParts<'a> {
    fn append(&mut self, body: &'a [u8]) -> Option<()> {
        let Some(part) = body.strip_prefix(b"ICC_PROFILE\0") else {
            return Some(());
        };
        let &[seq, count, ref bytes @ ..] = part else {
            return None;
        };
        if seq == 0 || seq > count || bytes.is_empty() {
            return None;
        }
        if self.0.is_empty() {
            self.0.resize(usize::from(count), &[]);
        }
        if self.0.len() != usize::from(count) {
            return None;
        }
        let slot = &mut self.0[usize::from(seq - 1)];
        if !slot.is_empty() {
            return None;
        }
        *slot = bytes;
        Some(())
    }

    fn complete(self) -> Option<Self> {
        self.0.iter().all(|part| !part.is_empty()).then_some(self)
    }

    // Compare in sequence order without copying the profile for each frame.
    fn matches(&self, data: &[u8]) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let mut data = crate::types::unpadded_icc(data);
        for &part in &self.0 {
            let Some(rest) = data.strip_prefix(part) else {
                return false;
            };
            data = rest;
        }
        data.is_empty()
    }
}

impl crate::Dataset {
    /// Read JPEG APP2 ICC bytes in sequence order without interpreting the
    /// profile. A single segment borrows its data directly from Pixel Data.
    /// Returns None for a JPEG frame without a profile.
    pub fn jpeg_icc_profile(
        &self,
        index: usize,
    ) -> Result<Option<std::borrow::Cow<'_, [u8]>>, crate::DicosError> {
        use crate::{modality::invalid, tag};
        let syntax = self.transfer_syntax();
        if !(syntax.is_jpeg_dct() || syntax.is_jpeg_lossless())
            || index >= self.number_of_frames() as usize
        {
            return Err(invalid(tag::PIXEL_DATA, "expected a JPEG frame in range"));
        }
        let frame = self
            .pixel_data()
            .and_then(|p| p.encapsulated_frame(index))
            .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing JPEG frame"))?;
        read_icc_profile(frame).map_err(|e| invalid(tag::PIXEL_DATA, &e.to_string()))
    }
}

/// Read an embedded ICC profile from a classic JPEG frame without decoding pixels.
/// A single APP2 chunk borrows its payload. Multiple chunks are joined in
/// sequence order. Missing or duplicate chunks are rejected.
pub fn read_icc_profile(
    frame: &[u8],
) -> Result<Option<std::borrow::Cow<'_, [u8]>>, crate::CodecError> {
    let malformed = |message: &str| crate::CodecError::InvalidData(message.into());
    let mut rest = skip_fill(frame)
        .strip_prefix(&[0xff, 0xd8])
        .ok_or_else(|| malformed("missing JPEG SOI"))?;
    let mut parts = ProfileParts::default();
    loop {
        let seg = next(&mut rest, false).ok_or_else(|| malformed("invalid JPEG marker"))?;
        match seg.code {
            0xe2 => parts
                .append(seg.body)
                .ok_or_else(|| malformed("invalid JPEG ICC segment"))?,
            0xd9 => break,
            _ => {}
        }
    }
    let parts = parts
        .complete()
        .ok_or_else(|| malformed("incomplete JPEG ICC profile"))?;
    Ok(match parts.0.as_slice() {
        [] => None,
        [bytes] => Some((*bytes).into()),
        chunks => Some(chunks.concat().into()),
    })
}

pub(crate) fn validate(
    ds: &crate::Dataset,
    uid: &str,
    stored: u16,
) -> Result<(), crate::DicosError> {
    use crate::{modality::invalid, tag, PixelData};
    let frames = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_frames)
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing JPEG frames"))?;
    validate_frames(ds, uid, stored, frames)
}

pub(crate) fn validate_frames(
    ds: &crate::Dataset,
    uid: &str,
    stored: u16,
    frames: &[Vec<u8>],
) -> Result<(), crate::DicosError> {
    use crate::{modality::invalid, tag};
    let width = ds.columns().unwrap_or_default();
    let height = ds.rows().unwrap_or_default();
    let channels = ds.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default();
    let profile = ds.icc_profile()?;
    for (index, data) in frames.iter().enumerate() {
        let parts = check(data, uid, width, height, channels, stored, false).ok_or_else(|| {
            invalid(
                tag::PIXEL_DATA,
                &format!("invalid JPEG header or mismatch with {uid} in frame {index}"),
            )
        })?;
        if profile.is_some_and(|bytes| !parts.matches(bytes)) {
            return Err(invalid(
                tag::ICC_PROFILE,
                &format!("JPEG ICC profile mismatch in frame {index}"),
            ));
        }
    }
    Ok(())
}

// JPEG-LS DNL and extended dimensions can contain up to four bytes,
// but DICOM Rows and Columns are US.
fn dimension(bytes: &[u8]) -> Option<u16> {
    let [leading @ .., hi, lo] = bytes else {
        return None;
    };
    (leading.len() <= 2 && leading.iter().all(|&b| b == 0)).then(|| u16::from_be_bytes([*hi, *lo]))
}

// T.87 C.2.4.1.2–3. Consume consecutive continuations without copying
// the table. CharLS may split an entry at the maximum segment length.
fn mapping_table(body: &[u8], rest: &mut &[u8]) -> Option<(usize, u32)> {
    let &[2, id, width, ref data @ ..] = body else {
        return None;
    };
    if id == 0 || width == 0 {
        return None;
    }
    let size = usize::from(width);
    let mut bytes = 0;
    let mut chunk = data;
    loop {
        bytes += chunk.len();
        if chunk.is_empty() || bytes > 65536 * size || (chunk.len() != 65530 && bytes % size != 0) {
            return None;
        }
        if rest.iter().find(|&&byte| byte != 0xff) != Some(&0xf8) {
            break;
        }
        let mut tail = *rest;
        let next = next(&mut tail, true)?;
        let &[3, next_id, next_width, ref data @ ..] = next.body else {
            break;
        };
        if (next_id, next_width) != (id, width) {
            return None;
        }
        chunk = data;
        *rest = tail;
    }
    (bytes % size == 0).then_some((usize::from(id), (bytes / size) as u32))
}

// Table destinations are local to a frame. Definitions between scans
// replace earlier ones and cannot satisfy an earlier scan's selectors.
#[derive(Default)]
struct Tables {
    dc: [bool; 4],
    ac: [bool; 4],
    quant: [bool; 4],
}

impl Tables {
    fn huffman(&mut self, mut body: &[u8]) -> Option<()> {
        loop {
            let (&selector, rest) = body.split_first()?;
            let (counts, rest) = rest.split_at_checked(16)?;
            let n = counts.iter().map(|&n| usize::from(n)).sum::<usize>();
            if !(1..=256).contains(&n) {
                return None;
            }
            let table = match selector >> 4 {
                0 => &mut self.dc,
                1 => &mut self.ac,
                _ => return None,
            };
            *table.get_mut(usize::from(selector & 15))? = true;
            body = rest.get(n..)?;
            if body.is_empty() {
                return Some(());
            }
        }
    }

    fn quantization(&mut self, mut body: &[u8]) -> Option<()> {
        loop {
            let (&selector, rest) = body.split_first()?;
            let bytes = match selector >> 4 {
                0 => 64,
                1 => 128,
                _ => return None,
            };
            *self.quant.get_mut(usize::from(selector & 15))? = true;
            body = rest.get(bytes..)?;
            if body.is_empty() {
                return Some(());
            }
        }
    }
}

// T.81 B.2.3. Lossless scans have no AC table, spectral end or
// successive approximation high bit. Al specifies the point transform.
pub(crate) fn lossless_scan(
    selectors: &[u8],
    predictor: u8,
    end: u8,
    shift: u8,
    bits: u16,
) -> bool {
    selectors.len() <= 8
        && selectors
            .chunks_exact(2)
            .all(|c| matches!(c[1], 0 | 0x10 | 0x20 | 0x30))
        && (1..=7).contains(&predictor)
        && end == 0
        && shift < 16
        && u16::from(shift) < bits
}

pub(crate) fn check<'a>(
    data: &'a [u8],
    uid: &str,
    width: u16,
    height: u16,
    channels: u16,
    stored: u16,
    external_dc: bool,
) -> Option<ProfileParts<'a>> {
    let mut profile = ProfileParts::default();
    let marker = match uid {
        JPEG_BASELINE => 0xc0,
        JPEG_EXTENDED => 0xc1,
        JPEG_LOSSLESS | JPEG_LOSSLESS_FIRST_ORDER => 0xc3,
        JPEG_LS_LOSSLESS | JPEG_LS_NEAR_LOSSLESS => 0xf7,
        _ => return None,
    };
    let ls = marker == 0xf7;
    let mut rest = skip_fill(data).strip_prefix(&[0xff, 0xd8])?;
    let mut ids = [false; 256];
    let mut quantizers = [0u8; 256];
    let mut tables = Tables::default();
    let mut table_sizes = [0u32; 256];
    let mut max_value = 0u16;
    let mut size = None;
    let mut extended = None;
    let mut scans = 0;
    let mut after_first = false;
    loop {
        let seg = next(&mut rest, ls)?;
        let body = seg.body;
        let can_define = std::mem::take(&mut after_first);
        match seg.code {
            0xe2 if !ls => profile.append(body)?,
            0xc4 if !ls => tables.huffman(body)?,
            0xdb if !ls => tables.quantization(body)?,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xde | 0xf7 => {
                let &[bits, yh, yl, xh, xl, n, ref components @ ..] = body else {
                    return None;
                };
                if size.is_some()
                    || seg.code != marker
                    || u16::from(bits) != stored
                    || !(2..=16).contains(&bits)
                    || u16::from(n) != channels
                    || components.len() != 3 * usize::from(n)
                {
                    return None;
                }
                for c in components.chunks_exact(3) {
                    quantizers[usize::from(c[0])] = c[2];
                    if std::mem::replace(&mut ids[usize::from(c[0])], true)
                        || !(1..=4).contains(&(c[1] >> 4))
                        || !(1..=4).contains(&(c[1] & 15))
                        || ((ls || marker == 0xc3) && c[2] != 0)
                    {
                        return None;
                    }
                }
                size = Some((u16::from_be_bytes([xh, xl]), u16::from_be_bytes([yh, yl])));
            }
            0xf8 if ls && body.first() == Some(&4) => {
                let &[_, len, ref dims @ ..] = body else {
                    return None;
                };
                if !(2..=4).contains(&len) || dims.len() != 2 * usize::from(len) {
                    return None;
                }
                let (y, x) = dims.split_at(usize::from(len));
                let dims = (dimension(x)?, dimension(y)?);
                // T.87 C.2.2 and Table C.5 permit a later LSE to supply
                // the missing height through the end of the first scan.
                if can_define {
                    if size != Some((width, 0)) || dims != (width, height) {
                        return None;
                    }
                    size = Some(dims);
                } else if scans == 0 {
                    if let Some(previous) = extended {
                        if previous != (width, 0) || dims != (width, height) {
                            return None;
                        }
                    }
                    extended = Some(dims);
                } else {
                    return None;
                }
            }
            0xf8 if ls => match body {
                [1, hi, lo, ..] if body.len() == 11 => {
                    max_value = u16::from_be_bytes([*hi, *lo]);
                    if u32::from(max_value) >= 1u32.checked_shl(stored.into())? {
                        return None;
                    }
                }
                [2, ..] => {
                    let (id, entries) = mapping_table(body, &mut rest)?;
                    table_sizes[id] = entries;
                }
                _ => return None,
            },
            0xda => {
                let (x, y) = size.as_mut()?;
                if let Some((w, h)) = extended.take() {
                    if w == 0
                        || (*x != 0 && *x != w)
                        || (*y != 0 && *y != h)
                        || (*x != 0 && *y != 0)
                    {
                        return None;
                    }
                    (*x, *y) = (w, h);
                }
                if *x != width
                    // T.81 B.2.5 allows DNL to replace a nonzero height.
                    // The next scan and EOI must see the final dimensions.
                    || (*y != height && (scans > 0 || (ls && *y != 0)))
                    || seg.entropy.is_empty()
                {
                    return None;
                }
                let &[n, ref components @ .., start, end, shift] = body else {
                    return None;
                };
                if n == 0 || components.len() != 2 * usize::from(n) {
                    return None;
                }
                for c in components.chunks_exact(2) {
                    let id = usize::from(c[0]);
                    if !std::mem::take(&mut ids[id]) {
                        return None;
                    }
                    if !ls {
                        let dc = *tables.dc.get(usize::from(c[1] >> 4))?;
                        if !(dc || (marker == 0xc3 && external_dc)) {
                            return None;
                        }
                        if marker != 0xc3
                            && (!*tables.ac.get(usize::from(c[1] & 15))?
                                || !*tables.quant.get(usize::from(quantizers[id]))?)
                        {
                            return None;
                        }
                    }
                }
                let valid = match marker {
                    0xc3 => {
                        lossless_scan(components, start, end, shift, stored)
                            && (uid != JPEG_LOSSLESS_FIRST_ORDER || start == 1)
                    }
                    0xf7 => {
                        let max = if max_value == 0 {
                            (1u32 << stored) - 1
                        } else {
                            u32::from(max_value)
                        };
                        matches!((n, end), (1, 0) | (2..=4, 1 | 2))
                            && u32::from(start) <= max / 2
                            && components.chunks_exact(2).all(|c| {
                                c[1] == 0
                                    || (shift == 0 && table_sizes[usize::from(c[1])] == max + 1)
                            })
                            && u16::from(shift) < stored
                            && (uid != JPEG_LS_LOSSLESS || (start == 0 && shift == 0))
                    }
                    _ => (start, end, shift) == (0, 63, 0),
                };
                if !valid {
                    return None;
                }
                scans += 1;
                after_first = scans == 1;
            }
            0xdc => {
                let lines = if ls { body } else { body.get(..2)? };
                if !can_define || dimension(lines)? != height {
                    return None;
                }
                size.as_mut()?.1 = height;
            }
            0xd9 => {
                (scans > 0
                    && size == Some((width, height))
                    && !ids.contains(&true)
                    && (rest.is_empty() || (data.len() % 2 == 0 && matches!(rest, [0 | 0xff]))))
                .then_some(())?;
                return profile.complete();
            }
            0xd8 | 0 | 0xd0..=0xd7 => return None,
            _ if can_define && size?.1 == 0 => return None,
            _ => {}
        }
    }
}

// T.81 B.5 table-specification stream. Only copy the coding tables.
// APP and COM segments belong to the source stream, not to the image.
fn table_segments(data: &[u8]) -> Option<Vec<u8>> {
    let mut rest = skip_fill(data).strip_prefix(&[0xff, 0xd8])?;
    let mut tables = Tables::default();
    let mut out = Vec::new();
    loop {
        let before = rest;
        let segment = next(&mut rest, false)?;
        match segment.code {
            0xc4 => tables.huffman(segment.body)?,
            0xdb => tables.quantization(segment.body)?,
            0xe0..=0xef | 0xfe => continue,
            0xd9 if rest.is_empty() && !out.is_empty() => return Some(out),
            _ => return None,
        }
        out.extend_from_slice(&before[..before.len() - rest.len()]);
    }
}

// T.87 C.4. Resolve the final definition of each external ID, retaining
// complete LSE continuation chains without copying unrelated tables.
fn mapping_segments(data: &[u8], frame: &[u8]) -> Option<Vec<u8>> {
    let mut rest = skip_fill(data).strip_prefix(&[0xff, 0xd8])?;
    let mut available = [None; 256];
    loop {
        let before = rest;
        let segment = next(&mut rest, true)?;
        match segment.code {
            0xf8 => {
                let (id, _) = mapping_table(segment.body, &mut rest)?;
                available[id] = Some(&before[..before.len() - rest.len()]);
            }
            0xe0..=0xef | 0xfe => continue,
            0xd9 if rest.is_empty() && available.iter().any(Option::is_some) => break,
            _ => return None,
        }
    }

    let mut rest = skip_fill(frame).strip_prefix(&[0xff, 0xd8])?;
    let mut out = Vec::new();
    loop {
        let segment = next(&mut rest, true)?;
        match (segment.code, segment.body) {
            // Once a frame defines an ID, later scans use that definition.
            (0xf8, [2, id, ..]) => available[usize::from(*id)] = None,
            (0xda, [_, components @ .., _, _, _]) => {
                for pair in components.chunks_exact(2) {
                    if let Some(bytes) = available[usize::from(pair[1])].take() {
                        out.extend_from_slice(bytes);
                    }
                }
            }
            (0xd9, _) => return Some(out),
            _ => {}
        }
    }
}

fn insert_tables(frame: &[u8], tables: &[u8]) -> Option<Vec<u8>> {
    // Drop a DICOM item pad before changing the frame's parity.
    let frame = match frame {
        [bytes @ .., 0xff, 0xd9, 0 | 0xff] if frame.len() % 2 == 0 => &frame[..bytes.len() + 2],
        _ => frame,
    };
    let mut rest = skip_fill(frame).strip_prefix(&[0xff, 0xd8])?;
    // Keep JFIF and other leading metadata in place. Subsequent in-frame
    // definitions take precedence over the initial external tables.
    while matches!(skip_fill(rest), [0xff, 0xe0..=0xef | 0xfe, ..]) {
        next(&mut rest, false)?;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(frame.len().checked_add(tables.len())?)
        .ok()?;
    out.extend_from_slice(&frame[..frame.len() - rest.len()]);
    out.extend_from_slice(tables);
    out.extend_from_slice(rest);
    Some(out)
}

impl crate::Dataset {
    /// Make one abbreviated Baseline, Extended, Process 14 or JPEG-LS frame
    /// self-contained using a matching SOI ... EOI table-specification stream.
    /// For JPEG-LS, only referenced external mapping tables are inserted.
    /// Existing frame definitions take precedence. A complete frame is unchanged.
    ///
    /// Validates headers without decoding pixels. The caller must identify the
    /// correct tables for this frame. Wrong values can silently change pixels.
    pub fn embed_jpeg_tables(
        &mut self,
        index: usize,
        stream: &[u8],
    ) -> Result<(), crate::DicosError> {
        use crate::{modality::invalid, tag, PixelData, Value};
        let error = || invalid(tag::PIXEL_DATA, "invalid JPEG frame or table specification");
        let syntax = self.transfer_syntax();
        if index >= self.number_of_frames() as usize {
            return Err(error());
        }
        let data = self
            .pixel_data()
            .and_then(|p| p.encapsulated_frame(index))
            .ok_or_else(error)?;
        let tables = match syntax.uid() {
            JPEG_BASELINE | JPEG_EXTENDED | JPEG_LOSSLESS | JPEG_LOSSLESS_FIRST_ORDER => {
                table_segments(stream)
            }
            JPEG_LS_LOSSLESS | JPEG_LS_NEAR_LOSSLESS => mapping_segments(stream, data),
            _ => None,
        }
        .ok_or_else(error)?;
        let valid = |frame: &[u8]| {
            check(
                frame,
                syntax.uid(),
                self.columns().unwrap_or_default(),
                self.rows().unwrap_or_default(),
                self.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default(),
                self.get_u16(tag::BITS_STORED).unwrap_or_default(),
                false,
            )
            .is_some()
        };
        if valid(data) {
            return Ok(());
        }
        let repaired = insert_tables(data, &tables)
            .filter(|frame| valid(frame))
            .ok_or_else(error)?;
        let Value::PixelData(PixelData::Encapsulated { frames, offsets }) =
            &mut self.get_mut(tag::PIXEL_DATA).ok_or_else(error)?.value
        else {
            return Err(error());
        };
        frames[index] = repaired;
        offsets.clear();
        self.remove(tag::EXTENDED_OFFSET_TABLE);
        self.remove(tag::EXTENDED_OFFSET_TABLE_LENGTHS);
        self.remove(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH);
        Ok(())
    }
}
