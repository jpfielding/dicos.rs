//! JPIP data-bins (ITU-T T.808 Annex A, D.3 and K.3.2).
use super::{read_siz, skip_segment, tile_grid, ByteReader, CodecError};
use crate::geometry::Rect;
use crate::markers::*;
use crate::packed::{MainHeaders, Segments};
use std::ops::Range;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid or incomplete JPIP response".into())
}

fn byte(input: &mut &[u8]) -> Result<u8, CodecError> {
    let (&b, rest) = input.split_first().ok_or_else(invalid)?;
    *input = rest;
    Ok(b)
}

// Bin-ID has only four payload bits in the first byte. Subsequent
// bytes follow the same big-endian base-128 format as the other fields.
fn integer(input: &mut &[u8], mut b: u8) -> Result<u64, CodecError> {
    let mut n = u64::from(b & 127);
    while b & 128 != 0 {
        b = byte(input)?;
        n = n.checked_mul(128).ok_or_else(invalid)? | u64::from(b & 127);
    }
    Ok(n)
}

fn vbas(input: &mut &[u8]) -> Result<u64, CodecError> {
    let b = byte(input)?;
    integer(input, b)
}

fn body<'a>(input: &mut &'a [u8], length: u64) -> Result<&'a [u8], CodecError> {
    let len = usize::try_from(length).map_err(|_| invalid())?;
    let (bytes, rest) = input.split_at_checked(len).ok_or_else(invalid)?;
    *input = rest;
    Ok(bytes)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Bin {
    Main,
    Tile(u16),
    TileHeader(u16),
    Precinct(u64),
}

struct Piece<'a> {
    bin: Bin,
    offset: usize,
    last: bool,
    bytes: &'a [u8],
}

/// JPIP data-bin response type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JpipStream {
    /// Precinct data-bins.
    Jpp,
    /// Tile data-bins.
    Jpt,
}

/// End-of-response reason from ITU-T T.808 Table D.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum JpipEnd {
    ImageDone,
    WindowDone,
    WindowChange,
    ByteLimit,
    QualityLimit,
    SessionLimit,
    ResponseLimit,
    Unspecified,
}

impl JpipStream {
    /// Decode multi-tile PPM without TLM using a trusted tile-part index.
    /// See [reassemble_jpt_with_order] for the index format. Supply the full
    /// order even when only a region is requested. Window coordinates follow
    /// [decode_jpp_window64]. Use `None` for the entire reduced image.
    pub fn decode_with_order(
        self,
        csn: u64,
        responses: &[&[u8]],
        opts: super::DecodeOptions,
        window: Option<(Range<u32>, Range<u32>)>,
        order: &[u16],
    ) -> Result<super::PlanarImage<u64>, CodecError> {
        match self {
            Self::Jpt => decode_jpt(csn, responses, opts, window, Some(order), None),
            Self::Jpp => decode_jpp(csn, responses, opts, window, Some(order), None),
        }
    }

    /// Select coded components using the trusted order of [Self::decode_with_order].
    /// As in [super::decode_components64], output follows the requested order
    /// and skips inverse component transforms.
    pub fn decode_components_with_order(
        self,
        csn: u64,
        responses: &[&[u8]],
        opts: super::DecodeOptions,
        components: &[usize],
        window: Option<(Range<u32>, Range<u32>)>,
        order: &[u16],
    ) -> Result<super::PlanarImage<u64>, CodecError> {
        match self {
            Self::Jpt => decode_jpt(csn, responses, opts, window, Some(order), Some(components)),
            Self::Jpp => decode_jpp(csn, responses, opts, window, Some(order), Some(components)),
        }
    }

    /// Expected HTTP Content-Type, without parameters.
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Jpp => "image/jpp-stream",
            Self::Jpt => "image/jpt-stream",
        }
    }

    /// Check message framing and classes, including the terminating EOR.
    /// Byte ranges and packet contents are checked when decoding the cache.
    pub fn validate_response(self, body: &[u8]) -> Result<JpipEnd, CodecError> {
        parse(body, |_, piece| match (self, piece.bin) {
            (Self::Jpp, Bin::Tile(_)) | (Self::Jpt, Bin::TileHeader(_) | Bin::Precinct(_)) => {
                Err(invalid())
            }
            _ => Ok(()),
        })
    }
}

fn parse<'a>(
    mut input: &'a [u8],
    mut visit: impl FnMut(u64, Piece<'a>) -> Result<(), CodecError>,
) -> Result<JpipEnd, CodecError> {
    let (mut class, mut stream) = (0, 0);
    loop {
        let first = byte(&mut input)?;
        if first == 0 {
            let reason = match byte(&mut input)? {
                1 => JpipEnd::ImageDone,
                2 => JpipEnd::WindowDone,
                3 => JpipEnd::WindowChange,
                4 => JpipEnd::ByteLimit,
                5 => JpipEnd::QualityLimit,
                6 => JpipEnd::SessionLimit,
                7 => JpipEnd::ResponseLimit,
                255 => JpipEnd::Unspecified,
                _ => return Err(invalid()),
            };
            let length = vbas(&mut input)?;
            body(&mut input, length)?;
            return if input.is_empty() {
                Ok(reason)
            } else {
                Err(invalid())
            };
        }
        let id = integer(&mut input, first & 0x8f)?;
        let flags = (first >> 5) & 3;
        if flags == 0 {
            return Err(invalid());
        }
        if flags >= 2 {
            class = vbas(&mut input)?;
        }
        if flags == 3 {
            stream = vbas(&mut input)?;
        }
        let offset = vbas(&mut input)?;
        let length = vbas(&mut input)?;
        if class & 1 != 0 {
            vbas(&mut input)?;
        }
        let bytes = body(&mut input, length)?;
        let bin = match class {
            0 | 1 => Bin::Precinct(id),
            2 => Bin::TileHeader(u16::try_from(id).map_err(|_| invalid())?),
            4 | 5 => Bin::Tile(u16::try_from(id).map_err(|_| invalid())?),
            6 if id == 0 => Bin::Main,
            8 => continue,
            _ => return Err(invalid()),
        };
        visit(
            stream,
            Piece {
                bin,
                offset: usize::try_from(offset).map_err(|_| invalid())?,
                last: first & 16 != 0,
                bytes,
            },
        )?;
    }
}

fn messages<'a>(csn: u64, responses: &[&'a [u8]]) -> Result<Vec<Piece<'a>>, CodecError> {
    let mut pieces = Vec::new();
    for response in responses {
        parse(response, |stream, piece| {
            if stream == csn {
                if pieces.len() >= 1 << 20 {
                    return Err(CodecError::Unsupported("too many JPIP messages".into()));
                }
                pieces.push(piece);
            }
            Ok(())
        })?;
    }
    pieces.sort_unstable_by_key(|p| (p.bin, p.offset));
    Ok(pieces)
}

// Never size the output from a declared offset or final length. The sorted
// ranges must extend an existing prefix or retransmit identical bytes.
fn append(out: &mut Vec<u8>, pieces: &[Piece<'_>]) -> Result<(), CodecError> {
    if append_prefix(out, pieces)? {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn append_prefix(out: &mut Vec<u8>, pieces: &[Piece<'_>]) -> Result<bool, CodecError> {
    let start = out.len();
    let mut complete = false;
    for piece in pieces {
        let bin = &out[start..];
        let tail = bin.get(piece.offset..).ok_or_else(invalid)?;
        let overlap = tail.len().min(piece.bytes.len());
        if tail[..overlap] != piece.bytes[..overlap]
            || (complete && piece.bytes.len() > tail.len())
            || (piece.last && piece.bytes.len() < tail.len())
        {
            return Err(invalid());
        }
        complete |= piece.last;
        out.extend_from_slice(&piece.bytes[overlap..]);
    }
    Ok(complete)
}

struct Main<'a> {
    bytes: Vec<u8>,
    grid: Vec<Rect>,
    order: Vec<(usize, usize, u8)>,
    repeated_parts: Option<usize>,
    ppm: Vec<&'a [u8]>,
}

// Identical records can be assigned in any order. The tile bins must
// independently account for every record, including empty tile-parts.
fn interchangeable_ppm(ppm: &[&[u8]]) -> Option<usize> {
    let bytes = ppm.concat();
    let length = u32::from_be_bytes(*bytes.first_chunk()?);
    let size = (length as usize).checked_add(4)?;
    let first = bytes.get(..size)?;
    (bytes.len() % size == 0 && bytes.chunks_exact(size).all(|record| record == first))
        .then_some(bytes.len() / size)
}

// Each absent tile already has one placeholder. Only identical records
// may be distributed this way, and only outside the decoded window.
fn extra_parts(
    total: usize,
    accounted: usize,
    omitted: &[u16],
    mut add: impl FnMut(u16, u8) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    let extra = total.checked_sub(accounted).ok_or_else(invalid)?;
    if extra > omitted.len() * 254 {
        return Err(invalid());
    }
    for i in 0..extra {
        add(omitted[i / 254], (i % 254 + 1) as u8)?;
    }
    Ok(())
}

fn main_header<'a>(
    data: &'a [u8],
    jpp: bool,
    external: Option<&[u16]>,
) -> Result<Main<'a>, CodecError> {
    let mut reader = ByteReader::new(data);
    if reader.read_u16()? != MARKER_SOC || reader.read_u16()? != MARKER_SIZ {
        return Err(invalid());
    }
    let (siz, _, _) = read_siz(&mut reader, 0)?;
    let grid = tile_grid(&siz)?;
    let count = grid.len();
    let mut bytes = data[..reader.position()].to_vec();
    let mut table = super::TileLengths::default();
    let mut ppm = Segments::default();
    while reader.remaining() != 0 {
        let start = reader.position();
        let marker = reader.read_u16()?;
        match marker {
            MARKER_SOC | MARKER_SOT | MARKER_SOD | MARKER_EOC | MARKER_SIZ | MARKER_PPT => {
                return Err(invalid())
            }
            MARKER_PPM => ppm.read(&mut reader, marker)?,
            MARKER_TLM => table.read(&mut reader)?,
            0xff30..=0xff3f => (),
            _ => skip_segment(&mut reader)?,
        }
        // Ordering by tile index invalidates optional length tables. JPP
        // packet bodies have their own cursors, independent of tile-parts.
        if (count > 1 || jpp) && matches!(marker, MARKER_PLM | MARKER_TLM)
            || jpp && marker == MARKER_PPM
        {
            continue;
        }
        bytes.extend_from_slice(&data[start..reader.position()]);
    }
    let mut order = Vec::new();
    let ppm: Vec<_> = ppm.ordered()?.collect();
    let missing_table = table.segments.is_empty() && !table.malformed;
    if external.is_some() && (!missing_table || count < 2 || ppm.is_empty()) {
        return Err(invalid());
    }
    if let Some(indices) = external.filter(|_| !jpp) {
        // JPT reassembly returns bytes without decoding packets. Check the
        // record count before expanding the caller's order into ranges.
        let mut main = MainHeaders::new(ppm.iter().copied()).ok_or_else(invalid)?;
        for _ in indices {
            main.take_part(&mut Default::default(), 0..0)?;
        }
        if main.has_record() {
            return Err(invalid());
        }
    }
    let repeated_parts = if external.is_none() && count > 1 && missing_table {
        interchangeable_ppm(&ppm)
    } else {
        None
    };
    if !ppm.is_empty() && count > 1 && repeated_parts.is_none() {
        // PPM records belong to tile-parts in original codestream order.
        // JPIP message arrival order conveys no such information.
        if external.is_none() && !table.valid() {
            return Err(CodecError::Unsupported(
                "multi-tile JPIP PPM requires a tile-part length table".into(),
            ));
        }
        let mut parts = vec![0u8; count];
        // External indices carry no lengths. JPT obtains these from SOT,
        // and JPP consumes packet bodies directly from precinct bins.
        let indices = external
            .unwrap_or_default()
            .iter()
            .map(|&i| (usize::from(i), 0));
        for (tile, size) in table.entries().chain(indices) {
            let n = parts.get_mut(tile).ok_or_else(invalid)?;
            *n = n.checked_add(1).ok_or_else(invalid)?;
            if external.is_none() && size < 14 {
                return Err(invalid());
            }
            order.push((tile, size, *n - 1));
        }
        if parts.contains(&0) {
            return Err(invalid());
        }
    }
    Ok(Main {
        bytes,
        grid,
        order,
        repeated_parts,
        ppm,
    })
}

// A JPP tile header omits SOT. Preserve optional SOD boundaries so
// each part's PPT indices can restart at zero. No bodies go in these
// synthetic parts, since the decoder consumes them from precinct bins.
fn tile_header(out: &mut Vec<u8>, tile: u16, data: &[u8]) -> Result<u8, CodecError> {
    let mut reader = ByteReader::new(data);
    let mut part = 0u8;
    loop {
        let start = out.len();
        out.extend(MARKER_SOT.to_be_bytes());
        out.extend(10u16.to_be_bytes());
        out.extend(tile.to_be_bytes());
        out.extend([0, 0, 0, 0, part, 0]);
        while reader.remaining() != 0 {
            let pos = reader.position();
            let marker = reader.read_u16()?;
            match marker {
                MARKER_SOD => break,
                MARKER_SOC | MARKER_SOT | MARKER_EOC | MARKER_SIZ | MARKER_PPM => {
                    return Err(invalid())
                }
                0xff30..=0xff3f => (),
                _ => skip_segment(&mut reader)?,
            }
            if !matches!(marker, MARKER_PLT | MARKER_POC) {
                out.extend_from_slice(&data[pos..reader.position()]);
            }
        }
        out.extend(MARKER_SOD.to_be_bytes());
        let len = u32::try_from(out.len() - start).map_err(|_| invalid())?;
        out[start + 6..start + 10].copy_from_slice(&len.to_be_bytes());
        part = part.checked_add(1).ok_or_else(invalid)?;
        if reader.remaining() == 0 {
            return Ok(part);
        }
    }
}

// Return the number of usable parts and bytes of an unfinished tile header.
fn tile_parts(mut data: &mut [u8], tile: u16, prefix: bool) -> Result<(usize, usize), CodecError> {
    let mut part = 0usize;
    let mut declared = None;
    while !data.is_empty() {
        if declared.is_some_and(|n| part >= n) {
            return Err(invalid());
        }
        // Validate each SOT field as soon as enough bytes have arrived.
        // The tile bin fixes Isot even when only its high byte is present.
        let [hi, lo] = tile.to_be_bytes();
        let start = [0xff, 0x90, 0, 10, hi, lo];
        let n = data.len().min(start.len());
        if data[..n] != start[..n]
            || data
                .get(10)
                .is_some_and(|&index| usize::from(index) != part)
            || (!prefix && data.len() < 12)
        {
            return Err(invalid());
        }
        let Some(length) = data.get(6..10) else { break };
        let mut size = u32::from_be_bytes(length.try_into().unwrap()) as usize;
        if (1..14).contains(&size) {
            return Err(invalid());
        }
        let Some(&total) = data.get(11) else { break };
        let total = usize::from(total);
        if total != 0 && (total <= part || declared.replace(total).is_some_and(|n| n != total)) {
            return Err(invalid());
        }
        if prefix && super::partial::incomplete_header(data, size) {
            break;
        }
        // A final Psot of zero runs to EOC in the original stream. After
        // sorting by tile index it may no longer be the final tile-part.
        if size == 0 || (prefix && size > data.len()) {
            size = data.len();
            let length = u32::try_from(size).map_err(|_| invalid())?;
            data[6..10].copy_from_slice(&length.to_be_bytes());
        }
        if size < 14 || size > data.len() {
            return Err(invalid());
        }
        if prefix {
            data[11] = 0;
        }
        data = &mut data[size..];
        part += 1;
    }
    if part == 0 || declared.is_some_and(|n| n < part || (!prefix && n != part)) {
        return Err(invalid());
    }
    Ok((part, data.len()))
}

// Each omitted part must still consume its own packed-header record. Without
// a TLM, a single tile's PPM records are already in tile-part order.
fn omitted_part(out: &mut Vec<u8>, tile: u16, index: u8) -> Result<(), CodecError> {
    let start = out.len();
    tile_header(out, tile, &[])?;
    out[start + 10] = index;
    Ok(())
}

/// Reassemble a raw JPEG 2000 codestream from complete `image/jpt-stream`
/// response bodies for the same target. Select the wire CSn explicitly.
/// Each response must include its end-of-response message. Data-bins may
/// span responses, arrive out of order or repeat. Metadata is skipped.
///
/// Requires a complete main header and every tile. Limits the selected
/// stream to 2^20 messages. Multi-tile PPM streams require TLM for the
/// original tile-part order unless all PPM records are identical and
/// the tile-parts account for every record.
/// Decode the result to validate packets.
pub fn reassemble_jpt(csn: u64, responses: &[&[u8]]) -> Result<Vec<u8>, CodecError> {
    jpt_data(csn, responses, Default::default(), None, None, false).map(|data| data.bytes)
}

/// Like [reassemble_jpt], using the original zero-based tile index of each
/// tile-part in codestream order. Repeat an index for each part of that tile.
/// Only for multi-tile PPM without TLM. Obtain the order from a trusted
/// index of the same target. A plausible but incorrect order can corrupt pixels.
pub fn reassemble_jpt_with_order(
    csn: u64,
    responses: &[&[u8]],
    order: &[u16],
) -> Result<Vec<u8>, CodecError> {
    jpt_data(csn, responses, Default::default(), None, Some(order), false).map(|data| data.bytes)
}

/// Decode JPT responses, allowing contiguous prefixes through all packets
/// needed for the selected resolution and quality. Full frames require
/// complete tile bins, including their final message flags.
pub fn decode_jpt_planar64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpt(csn, responses, opts, None, None, None)
}

/// Decode a JPT region in the same reduced coordinates as [decode_jpp_window64].
/// Supply the main header and a contiguous prefix of each intersecting tile
/// through the last required packet. Fully requested tiles require complete
/// bins. PPM ordering follows [reassemble_jpt].
pub fn decode_jpt_window64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    x: Range<u32>,
    y: Range<u32>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpt(csn, responses, opts, Some((x, y)), None, None)
}

/// Decode distinct coded JPT components in caller order without inverse
/// component transforms. Supply contiguous tile prefixes through the last required packet.
/// A full-quality request for every component still requires complete tiles.
pub fn decode_jpt_components64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    components: &[usize],
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpt(csn, responses, opts, None, None, Some(components))
}

/// Combine [decode_jpt_components64] with the reduced, half-open coordinates
/// of [decode_jpt_window64].
pub fn decode_jpt_window_components64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    components: &[usize],
    x: Range<u32>,
    y: Range<u32>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpt(csn, responses, opts, Some((x, y)), None, Some(components))
}

fn decode_jpt(
    csn: u64,
    responses: &[&[u8]],
    mut opts: super::DecodeOptions,
    window: Option<(Range<u32>, Range<u32>)>,
    external: Option<&[u16]>,
    components: Option<&[usize]>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    // A short response must not masquerade as a complete preview.
    opts.conceal_packet_errors = false;
    if opts.legacy == super::LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy JPT".into()));
    }
    let data = jpt_data(csn, responses, opts, window, external, components.is_some())?;
    let mut parsed = super::validated_header::<u64>(&data.bytes, 0, 0, opts, 0)?;
    let subset = components.is_some_and(|ids| ids.len() < parsed.coded().len());
    for i in data.prefixes {
        let tile = &mut parsed.tiles[i];
        let layers = tile.cod.as_ref().unwrap_or(&parsed.cod).num_layers;
        if !subset
            && opts.read_skip() == 0
            && tile.bounds.intersect(data.bounds) == tile.bounds
            && opts.max_layers.is_none_or(|n| n.get() >= layers)
        {
            return Err(invalid());
        }
        tile.jpt_prefix = true;
    }
    decode_planes(&parsed, opts, data.bounds, components)
}

/// Decode a half-open window of a standard JPEG 2000 codestream. Coordinates
/// are relative to the reduced image and the output retains the grid origin.
/// The full-resolution layout and sample limits are checked before decoding.
pub fn decode_window64(
    data: &[u8],
    opts: super::DecodeOptions,
    x: Range<u32>,
    y: Range<u32>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    if opts.legacy == super::LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy window decoding".into()));
    }
    let parsed = super::validated_header::<u64>(data, 0, 0, opts, 0)?;
    let bounds = window_bounds(parsed.bounds().reduced(opts.reduce.into()), Some((x, y)))?;
    super::decode_window(&parsed, opts, bounds)
}

struct JptData {
    bytes: Vec<u8>,
    bounds: Rect,
    prefixes: Vec<usize>,
}

fn jpt_data(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    window: Option<(Range<u32>, Range<u32>)>,
    external: Option<&[u16]>,
    selecting: bool,
) -> Result<JptData, CodecError> {
    let reduce = opts.reduce;
    let pieces = messages(csn, responses)?;
    let (header, mut tiles) = pieces.split_at(pieces.partition_point(|p| p.bin == Bin::Main));
    let mut data = Vec::new();
    append(&mut data, header)?;
    let Main {
        bytes: mut out,
        grid,
        order,
        repeated_parts,
        ppm,
    } = main_header(&data, false, external)?;
    let full = reduced_bounds(&grid, reduce)?;
    let bounds = window_bounds(full, window)?;
    let outside =
        |i: usize| bounds != full && grid[i].reduced(reduce.into()).intersect(bounds).is_empty();
    let mut ranges = Vec::new();
    let mut received_parts = 0;
    let mut omitted = Vec::new();
    let mut prefixes = Vec::new();
    for i in 0..grid.len() {
        let tile = i as u16;
        let (bin, rest) = tiles.split_at(tiles.partition_point(|p| p.bin == Bin::Tile(tile)));
        tiles = rest;
        // Preserve the SIZ tile grid for header validation. No packets from
        // outside the window are consumed, even if the cache has partial bins.
        let start = out.len();
        if !outside(i) {
            let prefix = !append_prefix(&mut out, bin)?;
            if prefix {
                if !selecting
                    && opts.read_skip() == 0
                    && bounds == full
                    && opts.max_layers.is_none()
                {
                    return Err(invalid());
                }
                prefixes.push(i);
            }
            let (parts, extra) = tile_parts(&mut out[start..], tile, prefix)?;
            received_parts += parts;
            out.truncate(out.len() - extra);
            if prefix && grid.len() == 1 {
                if let Some(mut main) = MainHeaders::new(ppm.iter().copied()) {
                    let mut index = 0u8;
                    while main.has_record() {
                        main.take_part(&mut Default::default(), 0..0)?;
                        if usize::from(index) >= parts {
                            omitted_part(&mut out, tile, index)?;
                        }
                        index = index.checked_add(1).ok_or_else(invalid)?;
                    }
                }
            }
        } else if order.is_empty() {
            tile_header(&mut out, tile, &[])?;
            received_parts += 1;
            if repeated_parts.is_some() {
                omitted.push(tile);
            }
        }
        if !order.is_empty() {
            ranges.push(start..out.len());
        }
    }
    if !tiles.is_empty() {
        return Err(invalid());
    }
    if let Some(total) = repeated_parts {
        extra_parts(total, received_parts, &omitted, |tile, part| {
            omitted_part(&mut out, tile, part)
        })?;
    }
    if !order.is_empty() {
        // Complete reassembly in the original order preserves length tables.
        let mut ordered = if bounds == full && prefixes.is_empty() {
            data
        } else {
            out[..ranges[0].start].to_vec()
        };
        for (tile, size, index) in order {
            let range = &mut ranges[tile];
            let prefix = prefixes.binary_search(&tile).is_ok();
            if outside(tile) || (prefix && range.start == range.end) {
                omitted_part(&mut ordered, tile as u16, index)?;
                continue;
            }
            let size = if external.is_some() {
                let header = out[range.clone()].first_chunk::<10>().ok_or_else(invalid)?;
                u32::from_be_bytes(header[6..10].try_into().unwrap()) as usize
            } else if prefix {
                size.min(range.len())
            } else {
                size
            };
            let part = out[range.clone()].get(..size).ok_or_else(invalid)?;
            if part.len() < 14 || part[6..10] != (size as u32).to_be_bytes() {
                return Err(invalid());
            }
            ordered.extend_from_slice(part);
            range.start += size;
        }
        if ranges.iter().any(|r| !r.is_empty()) {
            return Err(invalid());
        }
        out = ordered;
    }
    out.extend(MARKER_EOC.to_be_bytes());
    Ok(JptData {
        bytes: out,
        bounds,
        prefixes,
    })
}

/// Decode complete image/jpp-stream responses for one wire codestream ID.
/// Pass responses from one target, each including EOR. Requires a main
/// header and every tile header. With `reduce` or `skip_read_resolutions`, finer precincts may be absent.
/// With `max_layers` below the tile layer count, a contiguous prefix covering
/// those layers suffices for each requested precinct. Supports inline and packed
/// headers. PPM ordering follows [reassemble_jpt]. Separate PPT index sets with SOD.
/// The same message and retransmission limits apply as for [reassemble_jpt].
pub fn decode_jpp_planar64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpp(csn, responses, opts, None, None, None)
}

/// Like [decode_jpp_planar64], with the original tile-part order for
/// multi-tile PPM without TLM. See [reassemble_jpt_with_order] for the
/// index format and trust requirements.
pub fn decode_jpp_planar64_with_order(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    order: &[u16],
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpp(csn, responses, opts, None, Some(order), None)
}

/// Decode a nonempty, half-open window relative to the reduced image's
/// top-left corner. The result retains its absolute reduced grid origin.
/// Only intersecting tiles need headers. Supply precincts affecting the
/// window, including wavelet support outside its edges. The main header,
/// packed header streams and requested quality layers must be available.
pub fn decode_jpp_window64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    x: Range<u32>,
    y: Range<u32>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpp(csn, responses, opts, Some((x, y)), None, None)
}

fn reduced_bounds(grid: &[Rect], reduce: u8) -> Result<Rect, CodecError> {
    if reduce > 32 {
        return Err(invalid());
    }
    let last = grid.last().ok_or_else(invalid)?;
    Ok(Rect {
        x1: last.x1,
        y1: last.y1,
        ..grid[0]
    }
    .reduced(reduce.into()))
}

pub(super) fn window_bounds(
    full: Rect,
    window: Option<(Range<u32>, Range<u32>)>,
) -> Result<Rect, CodecError> {
    let Some((x, y)) = window else {
        return Ok(full);
    };
    if x.is_empty() || y.is_empty() || x.end > full.width() || y.end > full.height() {
        return Err(CodecError::InvalidData(
            "JPEG 2000 window outside reduced image".into(),
        ));
    }
    Ok(Rect {
        x0: full.x0 + x.start,
        x1: full.x0 + x.end,
        y0: full.y0 + y.start,
        y1: full.y0 + y.end,
    })
}

/// Decode distinct coded JPP components in caller order without inverse
/// component transforms. Precinct bins for unselected components may be omitted. Packed
/// header streams must still contain the intervening packet headers.
pub fn decode_jpp_components64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    components: &[usize],
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpp(csn, responses, opts, None, None, Some(components))
}

/// Combine [decode_jpp_components64] with the reduced, half-open coordinates
/// of [decode_jpp_window64].
pub fn decode_jpp_window_components64(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    components: &[usize],
    x: Range<u32>,
    y: Range<u32>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    decode_jpp(csn, responses, opts, Some((x, y)), None, Some(components))
}

fn decode_jpp(
    csn: u64,
    responses: &[&[u8]],
    opts: super::DecodeOptions,
    window: Option<(Range<u32>, Range<u32>)>,
    external: Option<&[u16]>,
    components: Option<&[usize]>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    if opts.legacy == super::LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy JPP".into()));
    }
    let pieces = messages(csn, responses)?;
    let mut bins = pieces.chunk_by(|a, b| a.bin == b.bin).peekable();
    let mut data = Vec::new();
    append(
        &mut data,
        bins.next()
            .filter(|b| b[0].bin == Bin::Main)
            .ok_or_else(invalid)?,
    )?;
    let Main {
        bytes: mut headers,
        grid,
        mut order,
        repeated_parts,
        ppm,
    } = main_header(&data, true, external)?;
    let count = grid.len();
    let full = reduced_bounds(&grid, opts.reduce)?;
    let bounds = window_bounds(full, window)?;
    let mut local = Vec::new();
    let mut omitted = Vec::new();
    for (i, tile) in grid.iter().enumerate() {
        local.clear();
        if let Some(bin) = bins.next_if(|b| b[0].bin == Bin::TileHeader(i as u16)) {
            append(&mut local, bin)?;
        } else if bounds == full
            || !tile
                .reduced(opts.reduce.into())
                .intersect(bounds)
                .is_empty()
        {
            return Err(invalid());
        } else if repeated_parts.is_some() {
            omitted.push(i as u16);
        }
        let n = tile_header(&mut headers, i as u16, &local)?;
        if let Some(total) = repeated_parts {
            if order.len() + usize::from(n) > total {
                return Err(invalid());
            }
            order.extend((0..n).map(|part| (i, 0, part)));
        }
    }
    if let Some(total) = repeated_parts {
        extra_parts(total, order.len(), &omitted, |tile, part| {
            order.push((usize::from(tile), 0, part));
            Ok(())
        })?;
    }
    headers.extend(MARKER_EOC.to_be_bytes());
    let mut parsed = super::validated_header::<u64>(&headers, 0, 0, opts, 0)?;
    if let Some(mut main) = MainHeaders::new(ppm.into_iter()) {
        if parsed.tiles.iter().any(|t| t.headers.is_some()) {
            return Err(invalid());
        }
        // Packet bodies are in precinct bins. Only the packed-header
        // cursor advances in the synthetic (zero-byte) tile-part.
        let mut parts = 0;
        while main.has_record() {
            let tile = if count == 1 {
                0
            } else {
                order.get(parts).ok_or_else(invalid)?.0
            };
            main.take_part(
                parsed.tiles[tile]
                    .headers
                    .get_or_insert_with(Default::default),
                0..0,
            )?;
            parts += 1;
            if count == 1 && parts > 255 {
                return Err(invalid());
            }
        }
        if count > 1 && parts != order.len().max(count) {
            return Err(invalid());
        }
    }
    for tile in &mut parsed.tiles {
        tile.precincts = Some(Default::default());
    }
    for bin in bins {
        let Bin::Precinct(id) = bin[0].bin else {
            return Err(invalid());
        };
        let tile = &mut parsed.tiles[(id % count as u64) as usize];
        let mut data = Vec::new();
        let complete = append_prefix(&mut data, bin)?;
        tile.precincts.as_mut().unwrap().insert(
            id / count as u64,
            crate::tile::PrecinctBin { data, complete },
        );
    }
    decode_planes(&parsed, opts, bounds, components)
}

fn decode_planes(
    parsed: &super::Parsed<'_>,
    opts: super::DecodeOptions,
    bounds: Rect,
    components: Option<&[usize]>,
) -> Result<super::PlanarImage<u64>, CodecError> {
    if let Some(ids) = components {
        super::selected_image(parsed.coded(), ids, bounds, |mask| {
            super::decode_region(parsed, opts, bounds, Some(mask))
        })
    } else {
        super::decode_window(parsed, opts, bounds)
    }
}
