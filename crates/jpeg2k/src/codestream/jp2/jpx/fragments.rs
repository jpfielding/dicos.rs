use super::{invalid, next_box, BTreeMap, CodecError, JpxFile, SIGNATURE};

/// Resource accessibility advertised in the JPX reader requirements.
#[derive(Clone, Copy, Debug)]
pub enum JpxFragmentStorage {
    Local,
    Remote,
}

/// A byte range within a caller-managed resource.
#[derive(Clone, Copy, Debug)]
pub struct JpxFragment<'a> {
    pub url: &'a str,
    pub offset: u64,
    pub length: u32,
}

fn append_box(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) -> Result<(), CodecError> {
    let size = u32::try_from(body.len())
        .map_err(|_| invalid())?
        .checked_add(8)
        .ok_or_else(invalid)?;
    out.extend(size.to_be_bytes());
    out.extend(kind);
    out.extend(body);
    Ok(())
}

fn append_url(table: &mut Vec<u8>, location: &str) -> Result<(), CodecError> {
    let mut url = vec![0; 4];
    url.extend(location.as_bytes());
    url.push(0);
    append_box(table, b"url ", &url)
}

/// Replace every contiguous stream in an [`super::encode_jpx`] result with
/// an external fragment table. Supply one nonempty list per codestream in
/// file order, including separate opacity streams. Each list must concatenate
/// to the original raw bytes. Only lengths are checked. The caller stores
/// those bytes and chooses the storage class. No resources are opened.
/// To retain existing fragment tables, use [externalize_jpx_selected].
/// Cross-references must point into retained box contents.
pub fn externalize_jpx(
    data: &[u8],
    streams: &[&[JpxFragment<'_>]],
    storage: JpxFragmentStorage,
) -> Result<Vec<u8>, CodecError> {
    let selected: Vec<_> = streams.iter().copied().map(Some).collect();
    externalize_jpx_selected(data, &selected, storage)
}

// T.801 M.11.4 references address contents, potentially split across
// several boxes. Walk only known superboxes, never opaque metadata.
#[derive(Default)]
struct References {
    retained: BTreeMap<usize, (usize, usize, bool)>,
    patches: Vec<(usize, usize, usize, bool)>,
    forbidden: BTreeMap<usize, usize>,
}

impl References {
    fn scan(
        &mut self,
        data: &[u8],
        old: usize,
        new: usize,
        tail: bool,
        existing: usize,
    ) -> Result<(), CodecError> {
        let mut pending = vec![(data, data.len())];
        while let Some((mut children, base)) = pending.pop() {
            while !children.is_empty() {
                let start = base - children.len();
                let (kind, body) = next_box(&mut children)?;
                let end = base - children.len();
                match &kind {
                    b"jpch" | b"jplh" | b"asoc" | b"cgrp" | b"jclx" | b"jp2h" => {
                        pending.push((body, end))
                    }
                    b"cref" => {
                        self.forbidden.insert(old + start, old + end);
                        if body.get(..4) == Some(b"cref") {
                            return Err(invalid());
                        }
                        let mut rest = body.get(4..).ok_or_else(invalid)?;
                        let (kind, list) = next_box(&mut rest)?;
                        if &kind != b"flst" || !rest.is_empty() || list.len() < 2 {
                            return Err(invalid());
                        }
                        let n = u16::from_be_bytes([list[0], list[1]]) as usize;
                        if n == 0 || list.len() != 2 + 14 * n {
                            return Err(invalid());
                        }
                        for (i, entry) in list[2..].chunks_exact(14).enumerate() {
                            let id = u16::from_be_bytes([entry[12], entry[13]]) as usize;
                            let offset = u64::from_be_bytes(entry[..8].try_into().unwrap());
                            let length = u32::from_be_bytes(entry[8..12].try_into().unwrap());
                            let limit = offset.checked_add(length.into()).ok_or_else(invalid)?;
                            if id > existing || length == 0 {
                                return Err(invalid());
                            }
                            if id == 0 {
                                self.patches.push((
                                    usize::try_from(offset).map_err(|_| invalid())?,
                                    usize::try_from(limit).map_err(|_| invalid())?,
                                    new + end - list.len() + 2 + 14 * i,
                                    tail,
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn relocate(self, out: &mut [u8], tail: &mut [u8]) -> Result<(), CodecError> {
        for (start, end, patch, in_tail) in self.patches {
            let (&old, &(limit, new, after)) = self
                .retained
                .range(..=start)
                .next_back()
                .ok_or_else(invalid)?;
            if end > limit
                || self
                    .forbidden
                    .range(..end)
                    .next_back()
                    .is_some_and(|(_, &e)| e > start)
            {
                return Err(invalid());
            }
            let offset = new
                .checked_add(start - old)
                .and_then(|n| n.checked_add(if after { out.len() } else { 0 }))
                .ok_or_else(invalid)?;
            let target = if in_tail { &mut *tail } else { &mut *out };
            target[patch..patch + 8].copy_from_slice(&(offset as u64).to_be_bytes());
        }
        Ok(())
    }
}

/// Replace selected streams from [super::encode_jpx] with external fragments.
/// Use `None` to retain an inline stream or an existing fragment table.
/// Nested groups retain their stream order and use variable child lengths.
/// Use `Some(parts)` for inline streams as in [externalize_jpx]. Existing
/// resource indices and storage requirements are preserved. File-relative
/// codestream fragments must target Media Data boxes. Header and metadata
/// cross-references may target retained box contents. Their offsets follow the relocated boxes.
pub fn externalize_jpx_selected(
    data: &[u8],
    streams: &[Option<&[JpxFragment<'_>]>],
    storage: JpxFragmentStorage,
) -> Result<Vec<u8>, CodecError> {
    let file = JpxFile::parse(data)?;
    if file.codestream_count() != streams.len() {
        return Err(invalid());
    }
    let mut ids = BTreeMap::new();
    let mut table = vec![0, 0];
    for (index, url) in file.data_references().enumerate() {
        append_url(&mut table, url)?;
        if ids.insert(url, (index + 1) as u16).is_some() {
            return Err(invalid());
        }
    }
    let existing = ids.len();
    let mut out = SIGNATURE.to_vec();
    let mut tail = Vec::new();
    let mut rest = &data[SIGNATURE.len()..];
    let mut index = 0;
    let mut requirements = false;
    let mut local_flags = false;
    let mut external_flags = false;
    let mut ranges = Vec::new();
    let mut references = References::default();
    let mut media = BTreeMap::new();
    // Parse already checked group counts and nesting. Rewrite iteratively
    // so deeply nested j2cx boxes neither recurse nor copy their children.
    let mut parents: Vec<(&[u8], usize, usize)> = Vec::new();
    let mut input_end = data.len();
    loop {
        if rest.is_empty() {
            let Some((outer, end, start)) = parents.pop() else {
                break;
            };
            let size = u32::try_from(tail.len() - start).map_err(|_| invalid())?;
            tail[start..start + 4].copy_from_slice(&size.to_be_bytes());
            rest = outer;
            input_end = end;
            continue;
        }
        let original = rest;
        let (kind, body) = next_box(&mut rest)?;
        if !matches!(
            &kind,
            b"rreq" | b"dtbl" | b"ftbl" | b"j2cx" | b"jp2c" | b"cref"
        ) {
            let start = input_end - original.len();
            let end = input_end - rest.len();
            let after = index != 0;
            let dest = if after { tail.len() } else { out.len() };
            references.retained.insert(start, (end, dest, after));
            if matches!(&kind, b"jpch" | b"jplh" | b"asoc" | b"jclx" | b"jp2h") {
                references.scan(&data[start..end], start, dest, after, existing)?;
            }
        }
        match &kind {
            b"ftyp" if body != b"jpx \0\0\0\0jpx " => return Err(invalid()),
            b"dtbl" => {
                if index != 0 {
                    return Err(invalid());
                }
            }
            b"mdat" => {
                let in_tail = index != 0;
                let target = if in_tail { &mut tail } else { &mut out };
                target.extend(&original[..original.len() - rest.len()]);
                let end = input_end - rest.len();
                media.insert(end - body.len(), (end, target.len() - body.len(), in_tail));
            }
            b"ftbl" => {
                if !requirements || streams[index].is_some() {
                    return Err(invalid());
                }
                let mut children = body;
                let (kind, list) = next_box(&mut children)?;
                if &kind != b"flst" || !children.is_empty() || list.len() < 2 {
                    return Err(invalid());
                }
                let count = usize::from(u16::from_be_bytes([list[0], list[1]]));
                if count == 0 || list.len() != 2 + 14 * count {
                    return Err(invalid());
                }
                let mut external = false;
                let first = tail.len() + (original.len() - rest.len() - list.len()) + 2;
                for (i, entry) in list[2..].chunks_exact(14).enumerate() {
                    let id = usize::from(u16::from_be_bytes([entry[12], entry[13]]));
                    let offset = u64::from_be_bytes(entry[..8].try_into().unwrap());
                    let length = u32::from_be_bytes(entry[8..12].try_into().unwrap());
                    if id > existing
                        || length == 0
                        || offset.checked_add(u64::from(length)).is_none()
                    {
                        return Err(invalid());
                    }
                    if id == 0 {
                        let start = usize::try_from(offset).map_err(|_| invalid())?;
                        let end = start
                            .checked_add(length as usize)
                            .filter(|&e| e <= data.len())
                            .ok_or_else(invalid)?;
                        ranges.push((start, end, first + 14 * i));
                    } else {
                        external = true;
                    }
                }
                if (external && !external_flags) || (!external && !local_flags) {
                    return Err(invalid());
                }
                tail.extend(&original[..original.len() - rest.len()]);
                index += 1;
            }
            b"j2cx" => {
                parents.push((rest, input_end, tail.len()));
                input_end -= rest.len();
                rest = body;
                let (_, info) = next_box(&mut rest)?;
                // M.11.24: externalization can invalidate the common child
                // stride. Keep Ncs and use the zero hint for variable lengths.
                tail.extend_from_slice(b"\0\0\0\0j2cx");
                let mut updated = [0; 8];
                updated[..4].copy_from_slice(&info[..4]);
                append_box(&mut tail, b"j2ci", &updated)?;
            }
            b"cref" => return Err(invalid()),
            b"rreq" => {
                if requirements || index != 0 {
                    return Err(invalid());
                }
                requirements = true;
                // Only rewrite the writer's canonical all-required masks.
                // Adding an external requirement can grow the mask width.
                let width = usize::from(*body.first().ok_or_else(invalid)?);
                let entries = body.get(3 + 2 * width..).ok_or_else(invalid)?;
                let mut flags = std::collections::BTreeSet::new();
                for entry in entries.chunks_exact(width + 2) {
                    let flag = u16::from_be_bytes([entry[0], entry[1]]);
                    if !flags.insert(flag) || flags.len() > 86 {
                        return Err(invalid());
                    }
                }
                if existing == 0 && (flags.contains(&15) || flags.contains(&16))
                    || width == 0
                    || super::writer::requirements(flags.clone()) != body
                {
                    return Err(invalid());
                }
                local_flags = flags.contains(&13) || flags.contains(&14);
                external_flags = flags.contains(&15) || flags.contains(&16);
                // Also accept the earlier writer's deprecated feature codes.
                flags.retain(|v| !matches!(v, 8 | 12 | 20 | 22 | 24 | 27 | 29 | 31 | 45 | 46));
                if streams.iter().any(Option::is_some) {
                    flags.insert(match storage {
                        JpxFragmentStorage::Local => 15,
                        JpxFragmentStorage::Remote => 16,
                    });
                }
                append_box(&mut out, b"rreq", &super::writer::requirements(flags))?;
            }
            b"jp2c" => {
                if !requirements {
                    return Err(invalid());
                }
                let Some(parts) = streams[index] else {
                    tail.extend(&original[..original.len() - rest.len()]);
                    index += 1;
                    continue;
                };
                let count = u16::try_from(parts.len()).map_err(|_| invalid())?;
                if count == 0 {
                    return Err(invalid());
                }
                let mut list = count.to_be_bytes().to_vec();
                let mut remaining = file.codestream(index, body.len())?.len();
                for part in parts {
                    if part.length == 0 || part.url.is_empty() || part.url.contains('\0') {
                        return Err(invalid());
                    }
                    part.offset
                        .checked_add(u64::from(part.length))
                        .ok_or_else(invalid)?;
                    remaining = remaining
                        .checked_sub(part.length as usize)
                        .ok_or_else(invalid)?;
                    let id = match ids.get(part.url) {
                        Some(&id) => id,
                        None => {
                            let id = u16::try_from(ids.len() + 1).map_err(|_| invalid())?;
                            ids.insert(part.url, id);
                            append_url(&mut table, part.url)?;
                            id
                        }
                    };
                    list.extend(part.offset.to_be_bytes());
                    list.extend(part.length.to_be_bytes());
                    list.extend(id.to_be_bytes());
                }
                if remaining != 0 {
                    return Err(invalid());
                }
                let mut fragments = Vec::new();
                append_box(&mut fragments, b"flst", &list)?;
                append_box(&mut tail, b"ftbl", &fragments)?;
                index += 1;
            }
            _ if index > 0 => tail.extend(&original[..original.len() - rest.len()]),
            _ => out.extend(&original[..original.len() - rest.len()]),
        }
    }
    table[..2].copy_from_slice(&(ids.len() as u16).to_be_bytes());
    if !ids.is_empty() {
        append_box(&mut out, b"dtbl", &table)?;
    }
    // T.801 M.11.9. Preserve aliases and ordering by relocating each
    // fragment within its original Media Data box, never across headers.
    for (start, end, patch) in ranges {
        let (&old, &(limit, new, in_tail)) =
            media.range(..=start).next_back().ok_or_else(invalid)?;
        if end > limit {
            return Err(invalid());
        }
        let offset = new
            .checked_add(start - old)
            .and_then(|v| v.checked_add(if in_tail { out.len() } else { 0 }))
            .ok_or_else(invalid)?;
        tail[patch..patch + 8].copy_from_slice(&(offset as u64).to_be_bytes());
    }
    references.relocate(&mut out, &mut tail)?;
    out.extend(tail);
    Ok(out)
}

#[cfg(test)]
mod tests;
