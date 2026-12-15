//! JPX codestream access (T.801 Annex M). Codestreams and compositing
//! layers are different index spaces. No layer rendering is implied here.
use super::{next_box, CodecError, DecodeOptions, PlanarImage, SIGNATURE};
use crate::{decode_planar32, ComponentPlane};
use std::{borrow::Cow, collections::BTreeMap};
mod composition;
pub use composition::{JpxAnimation, JpxFrame};
mod groups;
mod registration;

type Fields<'a> = BTreeMap<[u8; 4], Cow<'a, [u8]>>;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPX file or fragment table".into())
}

fn unsupported() -> CodecError {
    CodecError::Unsupported("expected direct JPX binary16 or binary32 channels".into())
}

/// Borrow a JPX file. Contiguous codestreams and fragment tables are
/// numbered together in file order, starting at zero.
#[derive(Debug)]
pub struct JpxFile<'a> {
    data: &'a [u8],
    streams: Vec<([u8; 4], &'a [u8])>,
    top_streams: usize,
    extensions: Vec<groups::Extension<'a>>,
    composition: Option<&'a [u8]>,
    header: Option<&'a [u8]>,
    codestream_headers: Vec<&'a [u8]>,
    layer_headers: Vec<&'a [u8]>,
    references: Vec<DataReference<'a>>,
}

#[derive(Debug)]
struct DataReference<'a> {
    location: &'a str,
    data: Option<&'a [u8]>,
}

// T.801 M.11.2 uses the version-zero URL boxes from T.800 I.7.3.2.
fn data_table(mut body: &[u8]) -> Result<Vec<DataReference<'_>>, CodecError> {
    let [hi, lo, rest @ ..] = body else {
        return Err(invalid());
    };
    let count = usize::from(u16::from_be_bytes([*hi, *lo]));
    body = rest;
    let mut entries = Vec::new();
    for _ in 0..count {
        let (kind, content) = next_box(&mut body)?;
        let [0, 0, 0, 0, location @ .., 0] = content else {
            return Err(invalid());
        };
        if &kind != b"url " || location.is_empty() || location.contains(&0) {
            return Err(invalid());
        }
        entries.push(DataReference {
            location: std::str::from_utf8(location).map_err(|_| invalid())?,
            data: None,
        });
    }
    if !body.is_empty() {
        return Err(invalid());
    }
    Ok(entries)
}

impl<'a> JpxFile<'a> {
    /// Read top-level box boundaries without copying or decoding image data.
    pub fn parse(data: &'a [u8]) -> Result<Self, CodecError> {
        let mut rest = data.strip_prefix(SIGNATURE).ok_or_else(invalid)?;
        let (kind, file_type) = next_box(&mut rest)?;
        if &kind != b"ftyp"
            || file_type.len() < 12
            || file_type.len() % 4 != 0
            || !file_type[8..]
                .chunks_exact(4)
                .any(|brand| matches!(brand, b"jpx " | b"jpxb"))
        {
            return Err(invalid());
        }
        let mut file = Self {
            data,
            streams: Vec::new(),
            top_streams: 0,
            extensions: Vec::new(),
            composition: None,
            header: None,
            codestream_headers: Vec::new(),
            layer_headers: Vec::new(),
            references: Vec::new(),
        };
        let mut table = None;
        let mut extensions = Vec::new();
        while !rest.is_empty() {
            let (kind, body) = next_box(&mut rest)?;
            match &kind {
                b"jp2c" | b"ftbl" => {
                    if file.streams.len() != file.top_streams {
                        return Err(invalid());
                    }
                    file.streams.push((kind, body));
                    file.top_streams += 1;
                }
                b"j2cx" if file.top_streams > 0 => file.index_group(body)?,
                b"j2cx" | b"j2ci" | b"jlxi" | b"opct" => return Err(invalid()),
                b"jpch" | b"jplh" | b"comp" if !extensions.is_empty() => return Err(invalid()),
                b"comp" if file.composition.replace(body).is_some() => return Err(invalid()),
                b"jclx" => {
                    if file.composition.is_none()
                        || file.codestream_headers.is_empty()
                        || file.layer_headers.is_empty()
                    {
                        return Err(invalid());
                    }
                    extensions.push(body);
                }
                b"jp2h" if file.header.replace(body).is_some() => return Err(invalid()),
                b"jpch" => file.codestream_headers.push(body),
                b"jplh" => file.layer_headers.push(body),
                b"dtbl" if table.replace(body).is_some() => return Err(invalid()),
                b"ftyp" => return Err(invalid()),
                _ => {}
            }
        }
        if file.streams.is_empty() {
            return Err(invalid());
        }
        if let Some(body) = table {
            file.references = data_table(body)?;
        }
        file.index_extensions(&extensions)?;
        file.check_registration()?;
        Ok(file)
    }

    /// Untrusted URL strings in data-reference table order, without the NUL terminators.
    pub fn data_references(&self) -> impl ExactSizeIterator<Item = &'a str> + '_ {
        self.references.iter().map(|r| r.location)
    }

    /// Bind complete resources by URL from a caller-controlled source.
    /// The callback runs once per table entry. Returning None leaves that
    /// entry unavailable. Each call replaces all previous bindings.
    /// Do not open arbitrary paths or URLs obtained from an untrusted file.
    pub fn resolve_references(&mut self, mut resolve: impl FnMut(&str) -> Option<&'a [u8]>) {
        for entry in &mut self.references {
            entry.data = resolve(entry.location);
        }
    }

    pub fn codestream_count(&self) -> usize {
        self.streams.len()
    }

    /// Number of compositing layers, independent of the number of codestreams.
    pub fn layer_count(&self) -> usize {
        if let Some(last) = self.extensions.last() {
            last.layers.end
        } else if self.layer_headers.is_empty() {
            self.top_streams
        } else {
            self.layer_headers.len()
        }
    }

    /// Return a raw codestream, borrowing contiguous data. The byte limit
    /// applies before any fragment allocation, including repeated ranges.
    /// External file references are never fetched.
    pub fn codestream(&self, index: usize, max_bytes: usize) -> Result<Cow<'a, [u8]>, CodecError> {
        let &(kind, body) = self.streams.get(index).ok_or_else(invalid)?;
        let bytes = if &kind == b"jp2c" {
            if body.len() > max_bytes {
                return Err(limit());
            }
            Cow::Borrowed(body)
        } else {
            self.fragments(body, max_bytes)?
        };
        if !bytes.starts_with(&[0xff, 0x4f]) {
            return Err(invalid());
        }
        Ok(bytes)
    }

    fn fragments(&self, body: &[u8], max_bytes: usize) -> Result<Cow<'a, [u8]>, CodecError> {
        let mut rest = body;
        let (kind, list) = next_box(&mut rest)?;
        if &kind != b"flst" || !rest.is_empty() || list.len() < 2 {
            return Err(invalid());
        }
        let count = usize::from(u16::from_be_bytes([list[0], list[1]]));
        if count == 0 || list.len() != 2 + 14 * count {
            return Err(invalid());
        }
        let mut fragments = Vec::with_capacity(count);
        let mut total = 0usize;
        for entry in list[2..].chunks_exact(14) {
            // DR=0 denotes this file. External references start at one.
            let source = match usize::from(u16::from_be_bytes([entry[12], entry[13]])) {
                0 => self.data,
                id => self
                    .references
                    .get(id - 1)
                    .ok_or_else(invalid)?
                    .data
                    .ok_or_else(|| {
                        CodecError::Unsupported(format!("unresolved JPX data reference {id}"))
                    })?,
            };
            let start = usize::try_from(u64::from_be_bytes(entry[..8].try_into().unwrap()))
                .map_err(|_| invalid())?;
            let len = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
            let end = start.checked_add(len).ok_or_else(invalid)?;
            let part = source.get(start..end).ok_or_else(invalid)?;
            total = total
                .checked_add(len)
                .filter(|&n| n <= max_bytes)
                .ok_or_else(limit)?;
            fragments.push(part);
        }
        if count == 1 {
            return Ok(Cow::Borrowed(fragments[0]));
        }
        let mut joined = Vec::new();
        joined.try_reserve_exact(total).map_err(|_| limit())?;
        for part in fragments {
            joined.extend_from_slice(part);
        }
        Ok(Cow::Owned(joined))
    }

    /// Decode a single floating-point image. For multiple images use
    /// [Self::decode_layer_float32] with the desired layer index.
    pub fn decode_float32(
        &self,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<PlanarImage<f32>, CodecError> {
        if self.layer_count() != 1 {
            return Err(unsupported());
        }
        self.decode_layer_float32(0, max_bytes, opts)
    }

    /// Decode a direct-channel layer with binary16 or binary32 pixel formats.
    /// Returns native planes with source precision retained. No color conversion,
    /// palette lookup or layer composition is applied. The byte budget includes
    /// the stream and referenced header payloads.
    pub fn decode_layer_float32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<PlanarImage<f32>, CodecError> {
        let layer = self.layer(index, max_bytes)?;
        let fields = &layer.fields;
        if layer.has_mapping() {
            return Err(unsupported());
        }
        let format = fields.get(b"pxfm").ok_or_else(unsupported)?.as_ref();
        let [hi, lo, records @ ..] = format else {
            return Err(invalid());
        };
        let count = usize::from(u16::from_be_bytes([*hi, *lo]));
        if count == 0 || records.len() != count * 4 {
            return Err(invalid());
        }
        let mut depths = vec![0; count];
        for record in records.chunks_exact(4) {
            let channel = usize::from(u16::from_be_bytes([record[0], record[1]]));
            let depth = depths.get_mut(channel).ok_or_else(invalid)?;
            if *depth != 0 {
                return Err(invalid());
            }
            *depth = match u16::from_be_bytes([record[2], record[3]]) {
                0x400a => 16,
                0x4017 => 32,
                _ => return Err(unsupported()),
            };
        }
        let image = if layer.registered {
            layer.planes::<u32>(self, opts, count)?
        } else {
            decode_planar32(&self.codestream(index, layer.stream_budget)?, opts)?
        };
        if image.components.len() != count {
            return Err(invalid());
        }
        let mut components = Vec::with_capacity(count);
        for (plane, depth) in image.components.into_iter().zip(depths) {
            if plane.precision != depth {
                return Err(invalid());
            }
            let samples = plane
                .samples
                .into_iter()
                .map(|v| {
                    if depth == 16 {
                        half::f16::from_bits(v as u16).to_f32()
                    } else {
                        f32::from_bits(v)
                    }
                })
                .collect();
            components.push(ComponentPlane {
                width: plane.width,
                height: plane.height,
                precision: depth,
                signed: plane.signed,
                sampling: plane.sampling,
                samples,
            });
        }
        Ok(PlanarImage {
            width: image.width,
            height: image.height,
            origin: image.origin,
            components,
        })
    }
}

fn limit() -> CodecError {
    CodecError::InvalidData("JPX data exceeds byte limit".into())
}

impl<'a> JpxFile<'a> {
    /// Render an independent compositing layer as straight RGBA in the
    /// widest color channel's precision (up to 16 bits). Explicit registration
    /// uses sample replication on the common layer grid. No
    /// animation or composition instructions are applied. The byte budget
    /// covers both the codestream and any indirectly referenced headers.
    pub fn decode_layer_rgba(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<Vec<[u16; 4]>, CodecError> {
        let layer = self.layer(index, max_bytes)?;
        Ok(self.render_layer(index, &layer, opts)?.pixels)
    }

    fn render_layer(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
    ) -> Result<super::Rendered<u16, 4>, CodecError> {
        let fields = &layer.fields;
        if fields.contains_key(b"pxfm") {
            return Err(CodecError::Unsupported("explicit JPX pixel format".into()));
        }
        let field = |key: &[u8; 4]| fields.get(key).map(|value| value.as_ref());
        if field(b"colr").is_none() {
            return Err(invalid());
        }
        let mut header = super::Header {
            color: field(b"colr"),
            definitions: field(b"cdef"),
            opacity: field(b"opct"),
            ..Default::default()
        };
        if layer.registered {
            let image = layer.planes::<u16>(self, opts, 4)?;
            let infos: Vec<_> = image
                .components
                .iter()
                .map(|p| crate::markers::ComponentInfo {
                    precision: p.precision,
                    signed: p.signed,
                    x_rsiz: 1,
                    y_rsiz: 1,
                })
                .collect();
            return super::render_planes(
                &infos,
                header,
                false,
                super::Rect::origin(layer.width, layer.height),
                || Ok(image),
            );
        }
        let source = &layer.sources[0];
        header.palette = source.field(fields, b"pclr");
        header.mapping = source.field(fields, b"cmap");
        super::render_header(
            &self.codestream(index, layer.stream_budget)?,
            header,
            layer.width,
            layer.height,
            opts,
            false,
        )
    }

    fn collect_fields(
        &self,
        mut boxes: &'a [u8],
        color_group: bool,
        remaining: &mut usize,
        fields: &mut Fields<'a>,
    ) -> Result<(), CodecError> {
        while !boxes.is_empty() {
            let (kind, body) = next_box(&mut boxes)?;
            if &kind == b"cgrp" && !color_group {
                self.collect_fields(body, true, remaining, fields)?;
                continue;
            }
            let (kind, content) = if &kind == b"cref" {
                let target = body.get(..4).ok_or_else(invalid)?.try_into().unwrap();
                let content = self.fragments(&body[4..], *remaining)?;
                *remaining -= content.len();
                (target, content)
            } else {
                (kind, Cow::Borrowed(body))
            };
            if color_group && &kind != b"colr" {
                return Err(invalid());
            }
            match &kind {
                b"colr" if fields.contains_key(&kind) => continue,
                b"ihdr" | b"bpcc" | b"colr" | b"pclr" | b"cmap" | b"cdef" | b"pxfm" | b"creg"
                | b"opct" => {
                    if fields.insert(kind, content).is_some() {
                        return Err(invalid());
                    }
                }
                b"cgrp" | b"cref" => {
                    return Err(CodecError::Unsupported(
                        "unsupported JPX layer mapping".into(),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

// T.801 M.11.7.6 stores each unsigned key sample in the low bits of
// its own byte-aligned field, using the mapped channel's bit depth.
pub(super) fn chroma_key(mut bytes: &[u8], depths: &[u8]) -> Result<[i64; 3], CodecError> {
    let mut key = [0; 3];
    for (value, &depth) in key.iter_mut().zip(depths) {
        let (field, rest) = bytes
            .split_at_checked(usize::from(depth.div_ceil(8)))
            .ok_or_else(invalid)?;
        bytes = rest;
        *value = field.iter().fold(0i64, |v, &b| (v << 8) | i64::from(b));
        if *value >= 1i64 << depth {
            return Err(invalid());
        }
    }
    if !bytes.is_empty() {
        return Err(invalid());
    }
    Ok(if depths.len() == 1 { [key[0]; 3] } else { key })
}
