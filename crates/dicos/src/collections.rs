//! Frame boundaries and transform headers for JPEG 2000 Part 2 collections (PS3.5 A.4.4).
use crate::{modality::invalid, tag, Dataset, DicosError, PixelData};

impl Dataset {
    /// Logical frame starts, including the exclusive end of the last collection.
    pub(crate) fn collection_boundaries(&self) -> Result<Vec<usize>, DicosError> {
        let bad = || {
            invalid(
                tag::NUMBER_OF_FRAMES,
                "invalid JPEG 2000 Part 2 collection count",
            )
        };
        let channels = match self.get_u16(tag::SAMPLES_PER_PIXEL) {
            Some(n @ (1 | 3)) => usize::from(n),
            _ => {
                return Err(invalid(
                    tag::SAMPLES_PER_PIXEL,
                    "expected one or three channels",
                ))
            }
        };
        let streams = self
            .pixel_data()
            .and_then(PixelData::encapsulated_frames)
            .ok_or_else(bad)?;
        let frames = self.frame_count_for_groups()?;
        let mut end = 0usize;
        let mut boundaries = vec![0];
        for stream in streams {
            let data = crate::codec_registry::jpeg2k_payload(stream);
            #[cfg(feature = "jpeg2k-decode")]
            let count = jpeg2k::part2_component_count(data)
                .map_err(crate::color::backend("JPEG 2000 Part 2"))?;
            #[cfg(not(feature = "jpeg2k-decode"))]
            let (count, _) = header_components(data)
                .ok_or_else(|| invalid(tag::PIXEL_DATA, "invalid JPEG 2000 Part 2 header"))?;
            if count % channels != 0 {
                return Err(bad());
            }
            end = end.checked_add(count / channels).ok_or_else(bad)?;
            boundaries.push(end);
        }
        if end != frames {
            return Err(bad());
        }
        Ok(boundaries)
    }
}

// Read the output count and shared or per-component depths without decoding.
// SIZ describes coded inputs, which may differ from reconstructed outputs.
pub(crate) fn header_components(data: &[u8]) -> Option<(usize, &[u8])> {
    if !crate::codec_registry::matches_jpeg2k_profile(data, crate::transfer::JPEG_2000_MC) {
        return None;
    }
    let mut rest = &data.strip_suffix(&[0xff, 0xd9])?[2..];
    let mut outputs = None;
    loop {
        let [0xff, marker, tail @ ..] = rest else {
            return None;
        };
        match marker {
            0x90 => return outputs,
            0x30..=0x3f => {
                rest = tail;
                continue;
            }
            0x4f | 0x93 | 0xd9 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes(*tail.first_chunk::<2>()?));
        let (segment, next) = tail.split_at_checked(len)?;
        let body = segment.get(2..)?;
        match marker {
            0x51 => {
                let inputs = usize::from(u16::from_be_bytes(body.get(34..36)?.try_into().ok()?));
                if !(1..=16384).contains(&inputs) || len != 38 + 3 * inputs {
                    return None;
                }
            }
            0x78 => {
                let (field, depths) = body.split_first_chunk::<2>()?;
                let field = u16::from_be_bytes(*field);
                let n = usize::from(field & 0x7fff);
                let expected = if field & 0x8000 != 0 { 1 } else { n };
                if outputs.is_some()
                    || !(1..=16384).contains(&n)
                    || depths.len() != expected
                    || depths.iter().any(|d| d & 127 >= 38)
                {
                    return None;
                }
                outputs = Some((n, depths));
            }
            _ => {}
        }
        rest = next;
    }
}

#[test]
fn count_reconstructed_components() {
    let mut header = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0x81, 0];
    header.resize(40, 0);
    header.extend([0, 1, 7, 1, 1]); // One coded input
    let inspect = |cbd: &[u8]| {
        let mut data = header.clone();
        data.extend_from_slice(cbd);
        data.extend([0xff, 0x90, 0xff, 0xd9]);
        header_components(&data).map(|(n, _)| n)
    };
    let common = [0xff, 0x78, 0, 5, 0x80, 2, 7];
    assert_eq!(inspect(&common), Some(2));
    assert_eq!(inspect(&[0xff, 0x78, 0, 6, 0, 2, 7, 7]), Some(2));
    assert_eq!(inspect(&common.repeat(2)), None);
    assert_eq!(inspect(&[0xff, 0x78, 0, 5, 0, 2, 7]), None);
    assert_eq!(inspect(&[0xff, 0x78, 0, 0]), None);
    for end in 0..common.len() {
        assert_eq!(inspect(&common[..end]), None);
    }
}

// T.801 Annex J. Retain the coding mode of each MCC stage so tile-local
// definitions and MCO ordering can override the main header independently.
#[derive(Default, PartialEq)]
pub(crate) struct Transforms {
    order: Option<Vec<u8>>,
    stages: std::collections::BTreeMap<u8, Stage>,
    pending: std::collections::BTreeMap<u8, (u16, u16, Vec<u8>)>,
    buffered: usize,
}

impl Transforms {
    pub(crate) fn order(&mut self, body: &[u8]) -> Option<()> {
        let (&n, ids) = body.split_first()?;
        if self.order.is_some() || ids.len() != usize::from(n) {
            return None;
        }
        self.order = Some(ids.to_vec());
        Some(())
    }

    pub(crate) fn collection(&mut self, body: &[u8]) -> Option<()> {
        let (prefix, mut data) = body.split_first_chunk::<3>()?;
        let part = u16::from_be_bytes([prefix[0], prefix[1]]);
        let id = prefix[2];
        if self.stages.contains_key(&id) {
            return None;
        }
        if part == 0 {
            if self.pending.contains_key(&id) {
                return None;
            }
            let (last, tail) = data.split_first_chunk()?;
            let last = u16::from_be_bytes(*last);
            if last == 0 {
                self.stages.insert(id, stage(tail)?);
                return Some(());
            }
            self.pending.insert(id, (0, last, Vec::new()));
            data = tail;
        }
        let (next, last, bytes) = self.pending.get_mut(&id)?;
        self.buffered = self.buffered.checked_add(data.len())?;
        if part != *next || self.buffered > 32 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(data);
        if part == *last {
            self.stages.insert(id, stage(bytes)?);
            self.pending.remove(&id);
        } else {
            *next += 1;
        }
        Some(())
    }

    pub(crate) fn complete(&self) -> bool {
        self.pending.is_empty()
    }

    pub(crate) fn matches(
        &self,
        main: &Self,
        flags: u8,
        lossless: bool,
        inputs: usize,
        outputs: usize,
    ) -> bool {
        let order = self.order.as_ref().or(main.order.as_ref());
        let Some(ids) = order else {
            return flags == 0 && inputs == outputs;
        };
        if ids.is_empty() {
            return inputs == outputs && matches!(flags, 0 | 2 | 4 | 6);
        }
        let mut used = 0;
        let mut width = inputs;
        for (i, id) in ids.iter().enumerate() {
            let Some(stage) = self.stages.get(id).or_else(|| main.stages.get(id)) else {
                return false;
            };
            // Later stages may read additional implicit zero planes.
            if (lossless && !stage.reversible)
                || stage.inputs < width
                || (i == 0 && stage.inputs != width)
            {
                return false;
            }
            width = stage.outputs;
            used |= stage.kind;
        }
        width <= outputs && used == flags
    }
}

#[derive(PartialEq)]
struct Stage {
    kind: u8,
    reversible: bool,
    inputs: usize,
    outputs: usize,
}

fn stage(mut data: &[u8]) -> Option<Stage> {
    fn indices(data: &mut &[u8], seen: &mut Vec<bool>, unique: bool) -> Option<usize> {
        let (field, tail) = data.split_first_chunk()?;
        let field = u16::from_be_bytes(*field);
        let n = usize::from(field & 0x7fff);
        if !(1..=16384).contains(&n) {
            return None;
        }
        let width = 1 + usize::from(field >> 15);
        let (list, rest) = tail.split_at_checked(n * width)?;
        for bytes in list.chunks_exact(width) {
            let index = match bytes {
                [a] => usize::from(*a),
                [a, b] => usize::from(u16::from_be_bytes([*a, *b])),
                _ => return None,
            };
            if index >= 16384 {
                return None;
            }
            if index >= seen.len() {
                seen.resize(index + 1, false);
            }
            if unique && seen[index] {
                return None;
            }
            seen[index] = true;
        }
        *data = rest;
        Some(n)
    }
    let (count, tail) = data.split_first_chunk()?;
    data = tail;
    let mut used = 0;
    let mut reversible = true;
    let mut read = Vec::new();
    let mut written = Vec::new();
    for _ in 0..u16::from_be_bytes(*count) {
        let (&kind, tail) = data.split_first()?;
        data = tail;
        let inputs = indices(&mut data, &mut read, false)?;
        let outputs = indices(&mut data, &mut written, true)?;
        let (&[flags, _, index], tail) = data.split_first_chunk()?;
        data = tail;
        match kind {
            0 | 1 if flags <= 1 && (inputs == outputs || (kind == 1 && flags == 0)) => {
                used |= 2;
                reversible &= flags == 1;
            }
            3 if inputs == outputs && flags <= 32 && index <= 1 => {
                used |= 4;
                reversible &= index == 1;
                let (origin, rest) = data.split_first_chunk()?;
                u32::from_be_bytes(*origin).checked_add(inputs as u32)?;
                data = rest;
            }
            _ => return None,
        }
    }
    (used != 0 && data.is_empty() && !read.contains(&false)).then_some(Stage {
        kind: used,
        reversible,
        inputs: read.len(),
        outputs: written.len(),
    })
}

#[test]
fn collection_component_indices() {
    // One reversible matrix with two-byte indices for both lists.
    let mut data = [0, 1, 1, 0x80, 2, 0, 1, 0, 0, 0x80, 2, 0, 0, 0, 1, 1, 0, 0];
    let parsed = stage(&data).unwrap();
    assert_eq!((parsed.inputs, parsed.outputs), (2, 2));
    data[14] = 0; // duplicate output
    assert!(stage(&data).is_none());
    data[13] = 0x40; // output 16384
    assert!(stage(&data).is_none());
}
