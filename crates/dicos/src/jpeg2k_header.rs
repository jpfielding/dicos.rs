//! JPEG 2000 and HTJ2K header checks for DICOS file I/O.
//! Skip packet bodies by Psot. No decoder feature is required.
use crate::{
    collections::Transforms, modality::invalid, tag, transfer, Dataset, DicosError, PixelData,
};
use std::collections::BTreeMap;

pub(crate) fn validate(
    ds: &Dataset,
    syntax: &transfer::TransferSyntax,
    stored: u16,
    photo: &str,
) -> Result<(), DicosError> {
    let frames = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_frames)
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing JPEG 2000 frames"))?;
    let count = usize::from(ds.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default());
    let depth = (stored - 1) as u8
        | if ds.pixel_representation() == Some(1) {
            0x80
        } else {
            0
        };
    let width = ds.columns().map(u32::from);
    let height = ds.rows().map(u32::from);
    for (index, frame) in frames.iter().enumerate() {
        // PS3.5 A.4.4 requires a raw codestream. SIZ dimensions include the grid origin.
        let word = |i| u32::from_be_bytes(frame[i..i + 4].try_into().unwrap());
        if frame.len() < 42
            || word(8).checked_sub(word(16)) != width
            || word(12).checked_sub(word(20)) != height
        {
            return Err(invalid(
                tag::PIXEL_DATA,
                &format!("inconsistent JPEG 2000 grid in codestream {index}"),
            ));
        }
        // Annex J reconstructs the CBD outputs from the SIZ inputs. Their
        // counts and depths can differ, including for a single logical frame.
        let inputs = usize::from(u16::from_be_bytes([frame[40], frame[41]]));
        let part2 = syntax.is_jpeg_2000_mc();
        if !crate::codec_registry::matches_jpeg2k_profile(frame, syntax.uid())
            || !(1..=16384).contains(&inputs)
            || (!part2 && inputs != count)
            || frame.len() < 42 + 3 * inputs
            || usize::from(u16::from_be_bytes([frame[4], frame[5]])) != 38 + 3 * inputs
            || frame[42..42 + 3 * inputs].chunks_exact(3).any(|c| {
                c[1] == 0
                    || c[2] == 0
                    || if part2 {
                        c[0] & 127 >= 38 || c[1..] != frame[43..45]
                    } else {
                        c[0] != depth
                    }
            })
        {
            return Err(invalid(
                tag::PIXEL_DATA,
                &format!("invalid or inconsistent JPEG 2000 SIZ in frame {index}"),
            ));
        }
        let outputs = if part2 {
            let data = crate::codec_registry::jpeg2k_payload(frame);
            let (n, _) = crate::collections::header_components(data)
                .filter(|(_, depths)| depths.iter().all(|&d| d == depth))
                .ok_or_else(|| {
                    invalid(
                        tag::PIXEL_DATA,
                        &format!("inconsistent JPEG 2000 CBD in collection {index}"),
                    )
                })?;
            Some(n)
        } else {
            None
        };
        if check_styles(frame, inputs, outputs, photo, syntax.uid()).is_none() {
            return Err(invalid(
                tag::PIXEL_DATA,
                &format!("invalid or inconsistent JPEG 2000 coding style in frame {index}"),
            ));
        }
    }
    Ok(())
}

// T.800 A.7.1. Borrow the entries and compare them in Ztlm order without
// allocating a record per tile-part. At most 256 segments can occur.
type Table<'a> = std::collections::BTreeMap<u8, (usize, std::slice::ChunksExact<'a, u8>)>;

fn add_lengths<'a>(table: &mut Table<'a>, body: &'a [u8]) -> Option<()> {
    let [index, flags, entries @ ..] = body else {
        return None;
    };
    let width = usize::from(flags >> 4 & 3);
    let stride = width + if flags & 0x40 == 0 { 2 } else { 4 };
    if flags & 0x8f != 0 || width == 3 || entries.is_empty() || entries.len() % stride != 0 {
        return None;
    }
    table
        .insert(*index, (width, entries.chunks_exact(stride)))
        .is_none()
        .then_some(())
}

#[derive(Clone, Copy, PartialEq)]
struct Coding {
    levels: u8,
    wavelet: u8,
}

// COD and COC share the same SPcod/SPcoc fields.
fn coding(flags: u8, data: &[u8]) -> Option<Coding> {
    let (&[levels, x, y, _, wavelet], precincts) = data.split_first_chunk()?;
    let count = if flags & 1 == 0 {
        0
    } else {
        usize::from(levels) + 1
    };
    if levels > 32
        || x.checked_add(y)? > 8
        || precincts.len() != count
        || precincts
            .iter()
            .skip(1)
            .any(|&p| p & 15 == 0 || p >> 4 == 0)
    {
        return None;
    }
    Some(Coding { levels, wavelet })
}

#[derive(Default, PartialEq)]
struct Styles {
    // COD selects the color transform, progression and default coding style.
    cod: Option<(u8, u8, Coding)>,
    qcd: Option<u8>,
    coc: BTreeMap<usize, Coding>,
    qcc: BTreeMap<usize, u8>,
    transforms: Transforms,
}

fn set<T>(slot: &mut Option<T>, value: T) -> Option<()> {
    slot.replace(value).is_none().then_some(())
}

fn component(body: &[u8], count: usize) -> Option<(usize, &[u8])> {
    let (index, rest) = if count > 256 {
        let (id, rest) = body.split_first_chunk()?;
        (usize::from(u16::from_be_bytes(*id)), rest)
    } else {
        let (&id, rest) = body.split_first()?;
        (usize::from(id), rest)
    };
    (index < count).then_some((index, rest))
}

// The main header ends before SOT. A tile-part header ends after SOD.
fn header<'a>(
    mut rest: &'a [u8],
    count: usize,
    rpcl: bool,
    part2: bool,
    mut main_table: Option<&mut Table<'a>>,
) -> Option<(Styles, &'a [u8])> {
    let mut styles = Styles::default();
    loop {
        let [0xff, marker, tail @ ..] = rest else {
            return None;
        };
        match *marker {
            0x90 if main_table.is_some() => return Some((styles, rest)),
            0x93 if main_table.is_none() => return Some((styles, tail)),
            0x30..=0x3f => {
                rest = tail;
                continue;
            }
            0x4f | 0x51 | 0x90..=0x93 | 0xd9 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes(*tail.first_chunk()?));
        let (segment, next) = tail.split_at_checked(len)?;
        let body = segment.get(2..)?;
        match *marker {
            0x52 => {
                let (&[flags, order, hi, lo, mct], style) = body.split_first_chunk()?;
                if flags > 7
                    || order > 4
                    || (hi == 0 && lo == 0)
                    || !matches!(mct, 0 | 1 | 2 | 4 | 6)
                {
                    return None;
                }
                set(&mut styles.cod, (mct, order, coding(flags, style)?))?;
            }
            0x53 => {
                let (id, style) = component(body, count)?;
                let (&flags, style) = style.split_first()?;
                if flags > 1 {
                    return None;
                }
                let coding = coding(flags, style)?;
                if styles.coc.insert(id, coding).is_some() {
                    return None;
                }
            }
            0x55 if main_table.is_none() => return None,
            0x55 if rpcl => add_lengths(main_table.as_deref_mut()?, body)?,
            0x5f if rpcl => {
                // POC uses seven bytes per entry with one-byte component indices.
                if body.is_empty()
                    || body.len() % 7 != 0
                    || body.chunks_exact(7).any(|change| change[6] != 2)
                {
                    return None;
                }
            }
            0x5c => set(&mut styles.qcd, body.first()? & 31)?,
            0x5d => {
                let (id, style) = component(body, count)?;
                if styles.qcc.insert(id, style.first()? & 31).is_some() {
                    return None;
                }
            }
            0x75 if part2 => styles.transforms.collection(body)?,
            0x77 if part2 => styles.transforms.order(body)?,
            0x74 if part2 => {}
            0x78 if part2 && main_table.is_some() => {}
            0x74..=0x79 => return None,
            _ => {}
        }
        rest = next;
    }
}

// The first tile must contain the image origin. Limit bookkeeping to
// the tile indices representable by Isot (65535 is reserved).
fn tile_count(data: &[u8]) -> Option<usize> {
    let word = |i| Some(u32::from_be_bytes(*data.get(i..)?.first_chunk()?));
    let axis = |i: usize| {
        let size = word(24 + i)?;
        let origin = word(32 + i)?;
        if word(16 + i)?.checked_sub(origin)? >= size {
            return None;
        }
        Some(word(8 + i)?.checked_sub(origin)?.div_ceil(size))
    };
    let tiles = axis(0)?.checked_mul(axis(4)?)?;
    (1..=65535).contains(&tiles).then_some(tiles as usize)
}

// T.800 A.6 priority is tile component, tile default, main component, main default.
fn check_styles(
    frame: &[u8],
    count: usize,
    outputs: Option<usize>,
    photo: &str,
    uid: &str,
) -> Option<()> {
    let part2 = outputs.is_some();
    let lossless = matches!(
        uid,
        transfer::JPEG_2000_LOSSLESS
            | transfer::JPEG_2000_MC_LOSSLESS
            | transfer::HTJ2K_LOSSLESS
            | transfer::HTJ2K_LOSSLESS_RPCL
    );
    let transform = match photo {
        _ if part2 => None,
        "YBR_RCT" => Some(1),
        "YBR_ICT" => Some(0),
        _ => None,
    };
    let data = crate::codec_registry::jpeg2k_payload(frame).strip_suffix(&[0xff, 0xd9])?;
    let rpcl = uid == transfer::HTJ2K_LOSSLESS_RPCL;
    let mut table = Table::new();
    let (main, mut rest) = header(
        data.get(42 + 3 * count..)?,
        count,
        rpcl,
        part2,
        Some(&mut table),
    )?;
    if rpcl && (table.is_empty() || table.keys().enumerate().any(|(i, &k)| i != usize::from(k))) {
        return None;
    }
    let mut lengths = table
        .into_values()
        .flat_map(|(width, entries)| entries.map(move |entry| entry.split_at(width)))
        .enumerate();
    let value = |bytes: &[u8]| bytes.iter().fold(0usize, |n, &b| (n << 8) | usize::from(b));
    let min_size = value(&data[8..12])
        .checked_sub(value(&data[16..20]))?
        .min(value(&data[12..16]).checked_sub(value(&data[20..24]))?);
    let tiles = tile_count(data)?;
    if tiles > rest.len() / 14 {
        return None;
    }
    let mut parts = vec![(0u8, 0u8); tiles];
    let default = main.cod?;
    let quant = main.qcd?;
    if !main.transforms.complete() {
        return None;
    }
    let coding_ok = |coding: Coding| {
        (!rpcl || min_size as u64 <= 64u64 << coding.levels)
            && coding.wavelet <= 1
            && transform.is_none_or(|v| v == coding.wavelet)
            && (!lossless || coding.wavelet == 1)
    };
    let quant_ok = |v: u8| v <= 2 && (!lossless || v == 0);
    let inherited_coding = invalid_components(count, default.2, &main.coc, coding_ok);
    let inherited_quant = invalid_components(count, quant, &main.qcc, quant_ok);
    while !rest.is_empty() {
        let [0xff, 0x90, 0, 10, hi, lo, a, b, c, d, part, total] = *rest.first_chunk()? else {
            return None;
        };
        let index = usize::from(u16::from_be_bytes([hi, lo]));
        let (seen, declared) = parts.get_mut(index)?;
        if part != *seen || (total != 0 && *declared != 0 && total != *declared) {
            return None;
        }
        *seen = seen.checked_add(1)?;
        if total != 0 {
            *declared = total;
        }
        let len = u32::from_be_bytes([a, b, c, d]) as usize;
        let (tile, next) = rest.split_at_checked(if len == 0 { rest.len() } else { len })?;
        if rpcl {
            let (i, (id, size)) = lengths.next()?;
            let expected = if id.is_empty() { i } else { value(id) };
            if expected != index || value(size) != tile.len() {
                return None;
            }
        }
        let (styles, _) = header(tile.get(12..)?, count, rpcl, part2, None)?;
        rest = next;
        if part != 0 {
            if styles != Styles::default() {
                return None;
            }
            continue;
        }
        let (color, order, _) = styles.cod.unwrap_or(default);
        if let Some(n) = outputs {
            if !styles.transforms.complete()
                || !styles
                    .transforms
                    .matches(&main.transforms, color, lossless, count, n)
            {
                return None;
            }
        } else if color != u8::from(transform.is_some()) || (rpcl && order != 2) {
            return None;
        }
        if !valid_tile(
            count,
            &inherited_coding,
            styles.cod.map(|v| v.2),
            &styles.coc,
            coding_ok,
        ) || !valid_tile(count, &inherited_quant, styles.qcd, &styles.qcc, quant_ok)
        {
            return None;
        }
    }
    if lengths.next().is_some() {
        return None;
    }
    parts
        .iter()
        .all(|&(seen, total)| seen > 0 && (total == 0 || total == seen))
        .then_some(())
}

// Compute inherited failures once. A tile default supersedes all main
// component overrides. Otherwise only local overrides can repair failures.
fn invalid_components<T: Copy>(
    count: usize,
    default: T,
    overrides: &BTreeMap<usize, T>,
    valid: impl Fn(T) -> bool,
) -> Vec<usize> {
    (0..count)
        .filter(|i| !valid(*overrides.get(i).unwrap_or(&default)))
        .collect()
}

fn valid_tile<T: Copy>(
    count: usize,
    inherited: &[usize],
    default: Option<T>,
    overrides: &BTreeMap<usize, T>,
    valid: impl Fn(T) -> bool,
) -> bool {
    let defaults_ok = match default {
        Some(v) => valid(v) || overrides.len() == count,
        None => {
            inherited.len() <= overrides.len()
                && inherited.iter().all(|i| overrides.contains_key(i))
        }
    };
    defaults_ok && overrides.values().copied().all(valid)
}

#[test]
fn component_index_width_tracks_coded_count() {
    assert_eq!(component(&[255, 7], 256), Some((255, &[7][..])));
    assert_eq!(component(&[1, 0, 7], 257), Some((256, &[7][..])));
    assert_eq!(component(&[1, 1, 7], 257), None);
    assert_eq!(component(&[1], 257), None);
}
