//! T.801 M.11.21–24. Stream grouping and header repetition are independent.
use super::{invalid, next_box, CodecError, JpxFile};
use std::ops::Range;

struct Group<'a> {
    rest: &'a [u8],
    end: usize,
    hint: u32,
    previous: Option<(usize, usize)>,
    padding: bool,
}

impl<'a> Group<'a> {
    fn new(mut rest: &'a [u8], start: usize) -> Result<Self, CodecError> {
        let (kind, info) = next_box(&mut rest)?;
        if &kind != b"j2ci" || info.len() != 8 {
            return Err(invalid());
        }
        let count = u32::from_be_bytes(info[..4].try_into().unwrap()) as usize;
        let hint = u32::from_be_bytes(info[4..].try_into().unwrap());
        if count == 0 {
            return Err(invalid());
        }
        Ok(Self {
            rest,
            end: start.checked_add(count).ok_or_else(invalid)?,
            hint,
            previous: None,
            padding: false,
        })
    }

    fn child(&mut self, start: usize, length: usize) -> Result<(), CodecError> {
        if self.padding || start >= self.end {
            return Err(invalid());
        }
        // Ltbl describes every immediate child except possibly the last.
        // Compare the preceding child only once we see another one.
        if let Some((offset, size)) = self.previous.replace((start, length)) {
            if self.hint != 0 {
                let expected_count = 1u64 << (self.hint >> 26);
                let expected_size = self.hint & ((1 << 26) - 1);
                if (start - offset) as u64 != expected_count || size != expected_size as usize {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Thread<'a> {
    pub layers: Range<usize>,
    pub instructions: &'a [u8],
}

#[derive(Debug)]
pub(super) struct Extension<'a> {
    pub streams: Range<usize>,
    pub layers: Range<usize>,
    pub codestream_headers: Vec<&'a [u8]>,
    pub layer_headers: Vec<&'a [u8]>,
    pub threads: Vec<Thread<'a>>,
    pub frames: usize,
    pub start_ms: u32,
}

impl Extension<'_> {
    // Registration entries below Ctop remain global. The local template
    // starts at Ctop and moves by Cjclx per repetition (M.11.21 Cmap).
    pub(super) fn map_stream(
        &self,
        layer: usize,
        id: usize,
        top: usize,
    ) -> Result<usize, CodecError> {
        if id < top {
            return Ok(id);
        }
        let local = id - top;
        if local >= self.codestream_headers.len() {
            return Err(invalid());
        }
        let repeat = (layer - self.layers.start) / self.layer_headers.len();
        Ok(self.streams.start + repeat * self.codestream_headers.len() + local)
    }
}

impl<'a> JpxFile<'a> {
    pub(super) fn index_group(&mut self, body: &'a [u8]) -> Result<(), CodecError> {
        // Walk nested boxes without recursion or reserving space from Ncs.
        let mut stack = vec![Group::new(body, self.streams.len())?];
        while let Some(group) = stack.last_mut() {
            if group.rest.is_empty() {
                if self.streams.len() != group.end {
                    return Err(invalid());
                }
                stack.pop();
                continue;
            }
            let before = group.rest.len();
            let (kind, content) = next_box(&mut group.rest)?;
            let size = before - group.rest.len();
            match &kind {
                b"free" | b"mdat" => group.padding = true,
                b"jp2c" | b"ftbl" => {
                    group.child(self.streams.len(), size)?;
                    self.streams.push((kind, content));
                }
                b"j2cx" => {
                    group.child(self.streams.len(), size)?;
                    stack.push(Group::new(content, self.streams.len())?);
                }
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }

    pub(super) fn index_extensions(&mut self, boxes: &[&'a [u8]]) -> Result<(), CodecError> {
        let mut streams = self.codestream_headers.len();
        let mut layers = self.layer_headers.len();
        for (index, mut body) in boxes.iter().copied().enumerate() {
            let (kind, info) = next_box(&mut body)?;
            if &kind != b"jlxi" || info.len() < 20 {
                return Err(invalid());
            }
            let word = |i: usize| u32::from_be_bytes(info[i..i + 4].try_into().unwrap()) as usize;
            let (mut repeats, nc, nl, threads, frames) =
                (word(0), word(4), word(8), word(12), word(16));
            let last = index + 1 == boxes.len();
            if nl == 0
                || info.len() != if threads == 0 { 20 } else { 24 }
                || (threads > 0 && frames == 0 && !last)
            {
                return Err(invalid());
            }
            if repeats == 0 {
                if !last || nc == 0 {
                    return Err(invalid());
                }
                repeats = self
                    .streams
                    .len()
                    .checked_sub(streams)
                    .ok_or_else(invalid)?
                    / nc;
            }
            let end = |start: usize, count: usize| {
                count
                    .checked_mul(repeats)
                    .and_then(|n| start.checked_add(n))
                    .ok_or_else(invalid)
            };
            let mut ext = Extension {
                streams: streams..end(streams, nc)?,
                layers: layers..end(layers, nl)?,
                codestream_headers: Vec::new(),
                layer_headers: Vec::new(),
                threads: Vec::new(),
                frames,
                start_ms: if threads == 0 { 0 } else { word(20) as u32 },
            };
            if repeats == 0 || ext.streams.end > self.streams.len() {
                return Err(invalid());
            }
            let mut first_layer = 0;
            let mut instructions = body;
            let mut in_instructions = false;
            let mut metadata = false;
            while !body.is_empty() {
                let before = body;
                let (kind, content) = next_box(&mut body)?;
                match &kind {
                    b"jpch" if !metadata && ext.layer_headers.is_empty() => {
                        ext.codestream_headers.push(content)
                    }
                    b"jplh" if !metadata => {
                        in_instructions = false;
                        ext.layer_headers.push(content);
                    }
                    b"inst" if !metadata && !ext.layer_headers.is_empty() => {
                        if !in_instructions {
                            instructions = before;
                            ext.threads.push(Thread {
                                layers: first_layer..ext.layer_headers.len(),
                                instructions: &[],
                            });
                            first_layer = ext.layer_headers.len();
                            in_instructions = true;
                        }
                        // Keep the contiguous inst boxes, including their headers.
                        ext.threads.last_mut().unwrap().instructions =
                            &instructions[..instructions.len() - body.len()];
                    }
                    b"jpch" | b"jplh" | b"inst" | b"jlxi" | b"jclx" | b"j2cx" | b"jp2c"
                    | b"ftbl" => return Err(invalid()),
                    _ => metadata = true,
                }
            }
            if ext.codestream_headers.len() != nc
                || ext.layer_headers.len() != nl
                || ext.threads.len() != threads
            {
                return Err(invalid());
            }
            streams = ext.streams.end;
            layers = ext.layers.end;
            self.extensions.push(ext);
        }
        if !boxes.is_empty() && streams != self.streams.len() {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn extension_for_layer(&self, index: usize) -> Option<&Extension<'a>> {
        let i = self
            .extensions
            .partition_point(|ext| ext.layers.end <= index);
        self.extensions
            .get(i)
            .filter(|ext| ext.layers.contains(&index))
    }

    pub(super) fn stream_header(&self, index: usize) -> Option<&'a [u8]> {
        if let Some(&header) = self.codestream_headers.get(index) {
            return Some(header);
        }
        let i = self
            .extensions
            .partition_point(|ext| ext.streams.end <= index);
        let ext = self.extensions.get(i)?;
        Some(ext.codestream_headers[(index - ext.streams.start) % ext.codestream_headers.len()])
    }
}
