//! JPX codestream access (T.801 Annex M). Codestreams and compositing
//! layers are different index spaces.
use super::{next_box, CodecError, DecodeOptions, PlanarImage, SIGNATURE};
use crate::{decode_planar32, ComponentPlane};
use std::{borrow::Cow, collections::BTreeMap};
mod composition;
pub use composition::{JpxAnimation, JpxFrame};
mod groups;
mod registration;
mod writer;
pub use writer::{encode_jpx, JpxLayer};

type Fields<'a> = BTreeMap<[u8; 4], Cow<'a, [u8]>>;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPX file or fragment table".into())
}

fn unsupported() -> CodecError {
    CodecError::Unsupported("expected JPX binary16 or binary32 channels".into())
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

    /// Decode a layer with binary16 or binary32 pixel formats.
    /// Direct channels retain native sampling. Mapped or registered channels
    /// are returned on the common layer grid, after palette lookup and before
    /// color conversion or layer composition. The byte budget includes
    /// the stream and referenced header payloads.
    pub fn decode_layer_float32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<PlanarImage<f32>, CodecError> {
        let layer = self.layer(index, max_bytes)?;
        let image = self.float_words(index, &layer, opts, false)?;
        let mut components = Vec::with_capacity(image.components.len());
        for plane in image.components {
            let depth = plane.precision;
            let samples = plane
                .samples
                .into_iter()
                .map(|v| float_value(v, depth))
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

    fn float_words(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
        expand: bool,
    ) -> Result<PlanarImage<u32>, CodecError> {
        let format = layer.fields.get(b"pxfm").ok_or_else(unsupported)?.as_ref();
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
        let image = if expand || layer.registered || layer.has_mapping() {
            layer.planes::<u32>(self, opts, count)?
        } else {
            decode_planar32(&self.codestream(index, layer.stream_budget)?, opts)?
        };
        if image.components.len() != count {
            return Err(invalid());
        }
        if image
            .components
            .iter()
            .zip(depths)
            .any(|(p, depth)| p.precision != depth)
        {
            return Err(invalid());
        }
        Ok(image)
    }
}

fn float_value(v: u32, depth: u8) -> f32 {
    if depth == 16 {
        half::f16::from_bits(v as u16).to_f32()
    } else {
        f32::from_bits(v)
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

    /// Render a layer as straight floating-point RGBA. Binary16 and binary32
    /// grayscale and sRGB retain their range. Alpha must be finite in 0..=1.
    /// Integer layers are rendered as in [Self::decode_layer_rgba] and normalized.
    pub fn decode_layer_rgba_f32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<Vec<[f32; 4]>, CodecError> {
        let layer = self.layer(index, max_bytes)?;
        Ok(self.render_float(index, &layer, opts)?.pixels)
    }

    fn render_float(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
    ) -> Result<super::Rendered<f32, 4>, CodecError> {
        use super::Sample;
        let bounds = super::Rect::origin(layer.width, layer.height);
        let limit = u32::MAX_SAMPLES.min(opts.max_samples.unwrap_or(usize::MAX) as u64);
        if bounds.area() > limit / 4 {
            return Err(CodecError::InvalidData(
                "JPX RGBA sample limit exceeded".into(),
            ));
        }
        if !layer.fields.contains_key(b"pxfm") {
            let image = self.render_layer::<u64>(index, layer, opts)?;
            let max = image.max as f64;
            return Ok(super::Rendered {
                bounds: image.bounds,
                pixels: image
                    .pixels
                    .into_iter()
                    .map(|p| p.map(|v| (v as f64 / max) as f32))
                    .collect(),
                max: 1,
            });
        }
        let field = |key: &[u8; 4]| layer.fields.get(key).map(AsRef::as_ref);
        let (colors, profile) = match field(b"colr") {
            Some([1, _, _, 0, 0, 0, 16]) => (3, None),
            Some([1, _, _, 0, 0, 0, 17]) => (1, None),
            Some([method @ (2 | 3), _, _, data @ ..]) => {
                let profile = super::icc::Profile::from_box(*method, data)?;
                (profile.channels(), Some(profile))
            }
            _ => {
                return Err(CodecError::Unsupported(
                    "floating-point JPX color space".into(),
                ))
            }
        };
        let header = super::Header {
            definitions: field(b"cdef"),
            opacity: field(b"opct"),
            ..Default::default()
        };
        let image = self.float_words(index, layer, opts, true)?;
        let order = header.order(colors, image.components.len())?;
        let depths = order.rgb.map(|c| image.components[c].precision);
        let key = match header.opacity {
            Some([2, _, bytes @ ..]) => Some(chroma_key(bytes, &depths[..colors])?),
            _ => None,
        };
        let count = image.width as usize * image.height as usize;
        let mut pixels = vec![[0.; 4]; count];
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let word = |c: usize| {
                let plane = &image.components[c];
                plane.samples[i] & (u32::MAX >> (32 - plane.precision))
            };
            let sample = |c: usize| float_value(word(c), image.components[c].precision);
            let alpha = if key.is_some_and(|k| k == order.rgb.map(|c| i64::from(word(c)))) {
                0.
            } else {
                order.alpha.map_or(1., sample)
            };
            if !(0.0..=1.0).contains(&alpha) {
                return Err(invalid());
            }
            let values = order.rgb.map(|c| {
                if order.premultiplied {
                    if alpha == 0. {
                        0.
                    } else {
                        sample(c) / alpha
                    }
                } else {
                    sample(c)
                }
            });
            let [r, g, b] = if let Some(profile) = &profile {
                let max = i64::from(u32::MAX);
                profile
                    .render(values.map(f64::from), max)?
                    .map(|v| (v as f64 / max as f64) as f32)
            } else {
                values
            };
            *pixel = [r, g, b, alpha];
        }
        Ok(super::Rendered {
            bounds,
            pixels,
            max: 1,
        })
    }

    fn render_layer<S: super::Sample>(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
    ) -> Result<super::Rendered<S, 4>, CodecError> {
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
            let image = layer.planes::<S>(self, opts, 4)?;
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
