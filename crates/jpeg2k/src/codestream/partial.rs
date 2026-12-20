use super::{
    decode_planar64, jp2, parse_main, CodecError, DecodeOptions, LegacyPolicy, PlanarImage,
    MARKER_EOC, MARKER_SOC, MARKER_SOT,
};

use std::ops::Range;

/// Decode a raw, JP2 or JPH prefix through all packets needed by the request.
/// A boxed prefix must end inside the first contiguous codestream box
/// or use a codestream box extending to EOF. Earlier boxes must be complete.
///
/// A missing final EOC is allowed. For a resolution read limit or layer limit,
/// the prefix can stop before or within later, unrequested packets. Every
/// nonempty tile must still be present. Missing requested packets are errors,
/// never filled with substitute pixels. Packed headers must be complete.
/// Complete files retain the strict behavior of [decode_planar64].
pub fn decode_partial_planar64(
    data: &[u8],
    opts: DecodeOptions,
) -> Result<PlanarImage<u64>, CodecError> {
    decode_prefix(data, opts, Area::Full, None)
}

/// Like [super::decode_window64], accepting a prefix through the last
/// required packet. Later tiles outside the window may be absent.
pub fn decode_partial_window64(
    data: &[u8],
    opts: DecodeOptions,
    x: Range<u32>,
    y: Range<u32>,
) -> Result<PlanarImage<u64>, CodecError> {
    decode_prefix(data, opts, Area::Window(x, y), None)
}

/// Like [super::decode_components64], accepting a prefix through the last
/// required coded component packet in codestream order.
pub fn decode_partial_components64(
    data: &[u8],
    opts: DecodeOptions,
    components: &[usize],
) -> Result<PlanarImage<u64>, CodecError> {
    decode_prefix(data, opts, Area::Full, Some(components))
}

/// Combine [decode_partial_window64] with coded component selection.
/// No inverse component transform is applied. Earlier packets still
/// need to be present, including those of unselected components.
pub fn decode_partial_window_components64(
    data: &[u8],
    opts: DecodeOptions,
    components: &[usize],
    x: Range<u32>,
    y: Range<u32>,
) -> Result<PlanarImage<u64>, CodecError> {
    decode_prefix(data, opts, Area::Window(x, y), Some(components))
}

/// Like [super::decode_tile64], accepting a prefix through the requested
/// tile's last required packet. Tile indices use the original SIZ grid.
pub fn decode_partial_tile64(
    data: &[u8],
    opts: DecodeOptions,
    index: usize,
) -> Result<PlanarImage<u64>, CodecError> {
    decode_prefix(data, opts, Area::Tile(index), None)
}

/// Like [super::decode_tile_components64], accepting a prefix through the
/// last required packet of the selected coded components of one tile.
pub fn decode_partial_tile_components64(
    data: &[u8],
    opts: DecodeOptions,
    index: usize,
    components: &[usize],
) -> Result<PlanarImage<u64>, CodecError> {
    decode_prefix(data, opts, Area::Tile(index), Some(components))
}

enum Area {
    Full,
    Window(Range<u32>, Range<u32>),
    Tile(usize),
}

// A prefix can stop inside an informational marker of the next part.
// Follow segment lengths because marker-like bytes can occur in payloads.
// Leave coding overrides and complete headers to the normal tile parser.
pub(super) fn incomplete_header(part: &[u8], size: usize) -> bool {
    use crate::markers::{MARKER_COM, MARKER_PLT, MARKER_PPT};
    if part.len() < 12 || (size != 0 && (size < 14 || size <= part.len())) {
        return false;
    }
    let mut pos = 12;
    loop {
        let tail = &part[pos..];
        let [hi, lo, ..] = tail else {
            return tail.is_empty() || tail == [0xff];
        };
        let minimum = match u16::from_be_bytes([*hi, *lo]) {
            MARKER_COM | MARKER_PPT => 4,
            MARKER_PLT => 3,
            _ => return false,
        };
        let [_, _, a, b, ..] = tail else {
            // A present high byte already bounds the shortest possible
            // segment, even if the low byte has not arrived yet.
            let lower = usize::from(tail.get(2).copied().unwrap_or(0)) << 8;
            return size == 0 || size - pos >= minimum.max(lower) + 4;
        };
        let len = usize::from(u16::from_be_bytes([*a, *b]));
        // The marker code and a subsequent SOD each need two bytes.
        if len < minimum || (size != 0 && size - pos < len + 4) {
            return false;
        }
        if len + 2 > tail.len() {
            return true;
        }
        pos += len + 2;
    }
}

fn decode_prefix(
    data: &[u8],
    mut opts: DecodeOptions,
    area: Area,
    components: Option<&[usize]>,
) -> Result<PlanarImage<u64>, CodecError> {
    // A short response must not masquerade as a complete preview.
    opts.conceal_packet_errors = false;
    let strict = || match (&area, components) {
        (Area::Tile(i), Some(ids)) => super::decode_tile_components64(data, opts, *i, ids),
        (Area::Tile(i), None) => super::decode_tile64(data, opts, *i),
        (Area::Window(x, y), Some(ids)) => {
            super::decode_window_components64(data, opts, ids, x.clone(), y.clone())
        }
        (Area::Window(x, y), None) => super::decode_window64(data, opts, x.clone(), y.clone()),
        (Area::Full, Some(ids)) => super::decode_components64(data, opts, ids),
        (Area::Full, None) => decode_planar64(data, opts),
    };
    if opts.reduce > 32 || opts.legacy == LegacyPolicy::LegacyOnly {
        return strict();
    }
    let invalid = || CodecError::InvalidData("invalid JPEG 2000 tile-part prefix".into());
    let mut bytes = if data.starts_with(jp2::SIGNATURE) {
        let Some(bytes) = jp2::partial_stream(data)? else {
            return strict();
        };
        bytes
    } else if data.starts_with(&MARKER_SOC.to_be_bytes()) {
        let mut bytes = Vec::with_capacity(data.len() + 2);
        bytes.extend_from_slice(data);
        bytes
    } else {
        return Err(invalid());
    };
    let main = parse_main(&bytes, 0, None, false)?;
    if main.boxed && !main.jph {
        let header = jp2::split(&bytes)?.header.ok_or_else(invalid)?;
        jp2::Header::validate_dimensions(header, main.img_w, main.img_h, &main.siz.components)?;
    }
    let mut offset = bytes.len() - main.data.len() + main.sot_marker_off;
    let full = super::Rect {
        x0: main.siz.x_osiz,
        y0: main.siz.y_osiz,
        x1: main.siz.x_siz,
        y1: main.siz.y_siz,
    }
    .reduced(opts.reduce.into());
    let bounds = match &area {
        Area::Full => full,
        Area::Window(x, y) => super::jpip::window_bounds(full, Some((x.clone(), y.clone())))?,
        Area::Tile(index) => {
            let bounds = super::tile_grid(&main.siz)?
                .get(*index)
                .ok_or_else(|| CodecError::InvalidData("tile index outside SIZ grid".into()))?
                .reduced(opts.reduce.into());
            if bounds.is_empty() {
                return Err(CodecError::Unsupported(
                    "empty reduced JPEG 2000 tile".into(),
                ));
            }
            bounds
        }
    };
    let subset = bounds != full || components.is_some();
    drop(main);
    let mut declared = std::collections::BTreeMap::new();
    let mut clipped = None;
    let mut unfinished = None;
    while offset < bytes.len() {
        let rest = &bytes[offset..];
        let remaining = rest.len();
        if rest == MARKER_EOC.to_be_bytes() {
            return strict();
        }
        if rest == [255] {
            bytes.truncate(offset);
            break;
        }
        // A layer preview can end inside the following SOT. Validate
        // the available fields without treating it as a complete part.
        if remaining < 14 {
            let n = remaining.min(4);
            if rest[..n] != [0xff, 0x90, 0, 10][..n] || (remaining == 13 && rest[12] != 0xff) {
                return Err(invalid());
            }
            unfinished = Some(rest.to_vec());
            bytes.truncate(offset);
            break;
        }
        if !rest.starts_with(&MARKER_SOT.to_be_bytes()) {
            return Err(invalid());
        }
        let tile = u16::from_be_bytes([rest[4], rest[5]]);
        let size = u32::from_be_bytes(rest[6..10].try_into().unwrap()) as usize;
        if rest[2..4] != [0, 10] {
            return Err(invalid());
        }
        if incomplete_header(rest, size) {
            unfinished = Some(rest[..12].to_vec());
            bytes.truncate(offset);
            break;
        }
        let count = rest[11];
        if count != 0 {
            if rest[10] >= count || declared.insert(tile, count).is_some_and(|old| old != count) {
                return Err(invalid());
            }
            // A truncated stream may omit entire later tile-parts. The
            // normal parser still checks consecutive part indices.
            bytes[offset + 11] = 0;
        }
        if size == 0 || size > remaining {
            // Marker-like bytes inside a partial COM or PPT are payload.
            // Once past the header, preserve strict checks for a final EOC.
            if bytes.ends_with(&MARKER_EOC.to_be_bytes()) {
                return strict();
            }
            bytes[offset + 6..offset + 10].fill(0);
            clipped = Some(tile);
            break;
        }
        if size < 14 {
            return Err(invalid());
        }
        offset += size;
    }
    bytes.extend(MARKER_EOC.to_be_bytes());
    let parsed = super::parse_parts(
        &bytes,
        0,
        None,
        None,
        None,
        subset.then_some((bounds, opts.reduce)),
        false,
    )?;
    let mut parsed = super::validate_parsed::<u64>(parsed, 0, 0, opts, 0)?;
    if let Some(sot) = unfinished {
        if !subset && opts.read_skip() == 0 && opts.max_layers.is_none() {
            return Err(invalid());
        }
        if sot.len() >= 6 {
            let index = u16::from_be_bytes([sot[4], sot[5]]);
            let tile = parsed.tiles.get(usize::from(index)).ok_or_else(invalid)?;
            if sot
                .get(10)
                .is_some_and(|&part| u16::from(part) != tile.parts)
                || declared
                    .get(&index)
                    .is_some_and(|&n| u16::from(n) <= tile.parts)
            {
                return Err(invalid());
            }
            if sot.len() >= 10 {
                let size = u32::from_be_bytes(sot[6..10].try_into().unwrap());
                if (1..14).contains(&size) {
                    return Err(invalid());
                }
            }
            if let Some(&count) = sot.get(11).filter(|&&n| n != 0) {
                if count <= sot[10] || declared.get(&index).is_some_and(|&n| n != count) {
                    return Err(invalid());
                }
            }
        }
    }
    for (i, tile) in parsed.tiles.iter_mut().enumerate() {
        let layers = tile.cod.as_ref().unwrap_or(&parsed.cod).num_layers;
        let preview =
            subset || opts.read_skip() != 0 || opts.max_layers.is_some_and(|n| n.get() < layers);
        let count = declared.get(&(i as u16)).copied().map(u16::from);
        if let Some(expected) = count {
            if tile.parts > expected || (!preview && tile.parts < expected) {
                return Err(invalid());
            }
        }
        tile.jpt_prefix = preview && (count != Some(tile.parts) || clipped == Some(i as u16));
    }
    if let Area::Tile(index) = area {
        let decoder = super::TileDecoder64 { parsed, opts };
        return match components {
            Some(ids) => decoder.decode_components(index, ids),
            None => decoder.decode(index),
        };
    }
    if let Some(ids) = components {
        super::selected_image(parsed.coded(), ids, bounds, |mask| {
            super::decode_region(&parsed, opts, bounds, Some(mask))
        })
    } else {
        super::decode_window(&parsed, opts, bounds)
    }
}

#[cfg(test)]
mod tests {
    use super::incomplete_header;
    use crate::markers::{MARKER_COM, MARKER_PLT, MARKER_PPT};

    #[test]
    fn truncated_marker_must_fit_before_sod() {
        for (marker, minimum) in [(MARKER_COM, 4), (MARKER_PLT, 3), (MARKER_PPT, 4)] {
            let mut part = vec![0; 12];
            part.extend(marker.to_be_bytes());
            let exact = 12 + 2 + minimum + 2;
            assert!(incomplete_header(&part, exact));
            assert!(!incomplete_header(&part, exact - 1));
            part.push(0);
            assert!(incomplete_header(&part, exact));
            assert!(!incomplete_header(&part, exact - 1));
            part[14] = 1;
            assert!(!incomplete_header(&part, 12 + 2 + 255 + 2));
            assert!(incomplete_header(&part, 12 + 2 + 256 + 2));
            assert!(incomplete_header(&part, 0));
            part.push(1);
            assert!(!incomplete_header(&part, 12 + 2 + 256 + 2));
            assert!(incomplete_header(&part, 12 + 2 + 257 + 2));
        }
    }

    #[test]
    fn marker_scan_requires_complete_sot_and_room_for_sod() {
        assert!(!incomplete_header(&[0; 11], 0));
        assert!(!incomplete_header(&[0; 12], 13));
        assert!(incomplete_header(&[0; 12], 14));
    }
}
