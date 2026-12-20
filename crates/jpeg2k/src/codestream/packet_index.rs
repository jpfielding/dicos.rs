use super::*;

/// A packet in its original wire position. Both offsets include any JP2/JPH prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketInfo {
    pub tile: u16,
    pub component: u16,
    pub resolution: u8,
    /// Raster index in this component's resolution grid.
    pub precinct: u32,
    pub layer: u16,
    /// Inline packet or packed packet body, including SOP when present.
    /// A packed empty packet without SOP has a zero-length range.
    pub range: std::ops::Range<usize>,
    /// First payload byte, equal to the end for an empty packet.
    pub header_end: usize,
    /// Absolute PPM or PPT header bytes, including EPH when present.
    /// Inline headers occupy `range.start..header_end` instead.
    pub packed_header: Option<std::ops::Range<usize>>,
}

/// Parse packet headers in wire order without decoding code blocks.
/// Index all layers and resolutions, including packed PPM and PPT headers.
/// The index is limited to 524,288 packets.
pub fn packet_index(data: &[u8], opts: DecodeOptions) -> Result<Vec<PacketInfo>, CodecError> {
    Ok(index_parts(data, opts)?.1)
}

pub(super) fn index_parts(
    data: &[u8],
    opts: DecodeOptions,
) -> Result<(Vec<TilePartInfo>, Vec<PacketInfo>), CodecError> {
    if opts.legacy == LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy packet indexing".into()));
    }
    let mut parts = Vec::new();
    let parsed = parse_with_metadata(data, 0, None, Some(&mut parts))?;
    let parsed = validate_parsed::<u64>(parsed, 0, 0, opts, 0)?;
    parts.sort_unstable_by_key(|p| (p.tile, p.part));
    let mut pending = parts.as_slice();
    let mut out = Vec::new();
    let selected = vec![false; parsed.coded().len()];
    for (id, tile) in parsed.tiles.iter().enumerate() {
        if tile.parts == 0 {
            continue;
        }
        let (mut ranges, remaining) = pending.split_at(usize::from(tile.parts));
        pending = remaining;
        let first = out.len();
        decode_tile_coefficients::<u64, i64>(
            &parsed,
            tile,
            opts,
            None,
            Some(&selected),
            Some(&mut out),
        )?;
        // The tier-2 reader sees concatenated tile payloads. Translate back
        // to absolute input offsets, skipping each SOT..SOD and empty parts.
        let mut base = 0;
        let mut chunks = tile
            .headers
            .iter()
            .flat_map(|h| h.index_chunks())
            .peekable();
        for packet in &mut out[first..] {
            // Empty bodies can share an offset across multiple empty tile-parts.
            // Follow the header record, not just the concatenated byte count.
            let mut earliest = 0;
            if let Some(header) = &mut packet.packed_header {
                let invalid = || CodecError::InvalidData("packed header outside its marker".into());
                loop {
                    let (bytes, part) = chunks.peek().ok_or_else(invalid)?;
                    let start = bytes.as_ptr() as usize;
                    if (start..start + bytes.len()).contains(&header.start) {
                        if header.end > start + bytes.len() || header.start >= header.end {
                            return Err(invalid());
                        }
                        earliest = *part;
                        break;
                    }
                    chunks.next();
                }
                let origin = data.as_ptr() as usize;
                header.start = header.start.checked_sub(origin).ok_or_else(invalid)?;
                header.end = header
                    .end
                    .checked_sub(origin)
                    .filter(|&end| end <= data.len())
                    .ok_or_else(invalid)?;
            }
            loop {
                let Some((part, tail)) = ranges.split_first() else {
                    return Err(CodecError::InvalidData("packet outside tile".into()));
                };
                let end = base + (part.range.end - part.header_end);
                if usize::from(part.part) < earliest
                    || packet.range.start > end
                    || (packet.range.start == end && !packet.range.is_empty())
                {
                    base = end;
                    ranges = tail;
                    continue;
                }
                if packet.range.start < base || packet.range.end > end {
                    return Err(CodecError::InvalidData(
                        "packet crosses tile-part boundary".into(),
                    ));
                }
                packet.tile = id as u16;
                let offset = part.header_end - base;
                packet.range.start += offset;
                packet.range.end += offset;
                packet.header_end += offset;
                break;
            }
        }
    }
    out.sort_by_key(|p| p.range.start);
    parts.sort_unstable_by_key(|p| p.range.start);
    Ok((parts, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PacketHeaders, TileParts};
    #[test]
    fn inline_packet_ranges() {
        use ProgressionOrder::*;
        for progression in [Lrcp, Rlcp, Rpcl, Pcrl, Cprl] {
            let opts = Jpeg2kOptions {
                sop: true,
                eph: true,
                progression,
                tile_width: 16,
                tile_height: 16,
                num_decomp_levels: 2,
                preview_layers: vec![3],
                precinct_exponents: vec![(2, 2); 3],
                tile_parts: TileParts::Resolution,
                ..Default::default()
            };
            let mut bytes = Vec::new();
            let samples: Vec<_> = (0..512)
                .map(|x| {
                    if x % 32 < 16 {
                        [32768; 3]
                    } else {
                        [x, 2 * x, 3 * x]
                    }
                })
                .collect();
            encode_rgb(&samples, 32, 16, &opts, &mut bytes).unwrap();
            let parts = tile_part_index(&bytes, Default::default()).unwrap();
            let packets = packet_index(&bytes, Default::default()).unwrap();
            let restricted = DecodeOptions {
                reduce: 1,
                max_layers: std::num::NonZeroU16::new(1),
                ..Default::default()
            };
            assert_eq!(packet_index(&bytes, restricted).unwrap(), packets);
            assert!(packets.iter().any(|p| p.header_end == p.range.end));
            assert!(packets.iter().any(|p| p.header_end < p.range.end));
            let mut iter = packets.iter();
            for part in parts {
                let mut pos = part.header_end;
                while pos < part.range.end {
                    let p = iter.next().unwrap();
                    assert_eq!(p.tile, part.tile);
                    assert_eq!(p.range.start, pos);
                    assert_eq!(&bytes[pos..pos + 2], &[255, 145]);
                    assert_eq!(&bytes[p.header_end - 2..p.header_end], &[255, 146]);
                    pos = p.range.end;
                }
                assert_eq!(pos, part.range.end);
            }
            assert!(iter.next().is_none());
        }
    }
    #[test]
    fn locates_packed_header() {
        let opts = Jpeg2kOptions {
            packet_headers: PacketHeaders::Main,
            num_decomp_levels: 0,
            ..Default::default()
        };
        let mut bytes = Vec::new();
        encode(&[0; 4], 2, 2, &opts, &mut bytes).unwrap();
        let packets = packet_index(&bytes, Default::default()).unwrap();
        let header = packets[0].packed_header.clone().unwrap();
        assert!(header.end < packets[0].range.start);
        assert_eq!(packets[0].header_end, packets[0].range.start);
    }
}
