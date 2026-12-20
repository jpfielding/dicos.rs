//! T.801 M.5.1 and M.11.7.7. Each source maps its image origin to a
//! fractional offset on the layer grid. Channels follow registration order.
use super::super::{decode_standard, mapped_channel, parse_palette, validated_header, Sample};
use super::{
    invalid, limit, next_box, CodecError, ComponentPlane, DecodeOptions, Fields, JpxFile,
    PlanarImage,
};

/// Full-resolution layer geometry before composition, cropping or rotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpxLayerInfo {
    /// Width of the common layer grid in pixels.
    pub width: u32,
    /// Height of the common layer grid in pixels.
    pub height: u32,
    /// Whether this layer has an explicit Codestream Registration box.
    pub registered: bool,
    /// Sources in layer channel order, including separate opacity streams.
    pub sources: Vec<JpxSourceInfo>,
}

/// Registration of one codestream on a compositing layer's grid.
/// Each pair is horizontal then vertical. A source coordinate maps to
/// `(offset + coordinate * step) / grid` on each axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpxSourceInfo {
    /// Resolved zero-based index for [JpxFile::codestream].
    pub codestream: usize,
    /// Width declared by the source image header, before registration.
    pub width: u32,
    /// Height declared by the source image header, before registration.
    pub height: u32,
    /// Registration units per layer pixel.
    pub grid: (u16, u16),
    /// Registration units per source pixel.
    pub step: (u8, u8),
    /// Source origin in registration units.
    pub offset: (u8, u8),
}

pub(super) struct Layer<'a> {
    pub fields: Fields<'a>,
    pub sources: Vec<Source<'a>>,
    pub width: u32,
    pub height: u32,
    pub registered: bool,
    pub stream_budget: usize,
}

pub(super) struct Source<'a> {
    id: usize,
    fields: Fields<'a>,
    axes: [Axis; 2],
    size: [u32; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Axis {
    pub(super) grid: u16,
    pub(super) step: u8,
    pub(super) offset: u8,
}

impl Axis {
    pub(super) fn extent(self, size: u32) -> Result<u64, CodecError> {
        if self.step == 0 || u16::from(self.offset) >= self.grid || size == 0 {
            return Err(invalid());
        }
        Ok(
            (u64::from(size) * u64::from(self.step) + u64::from(self.offset))
                .div_ceil(u64::from(self.grid)),
        )
    }

    // Use the preceding sample, extending the first sample over the fractional
    // leading edge. The source and output are reduced by the same power of two.
    fn sample(self, coordinate: u32, reduction: u64, size: u32) -> u32 {
        let position = u64::from(coordinate) * u64::from(self.grid) * reduction;
        let index =
            position.saturating_sub(u64::from(self.offset)) / (u64::from(self.step) * reduction);
        index.min(u64::from(size - 1)) as u32
    }
}

impl Source<'_> {
    pub(super) fn field<'b>(&'b self, defaults: &'b Fields<'_>, key: &[u8; 4]) -> Option<&'b [u8]> {
        self.fields
            .get(key)
            .or_else(|| defaults.get(key))
            .map(AsRef::as_ref)
    }
}

fn has_registration(mut boxes: &[u8], layer: bool) -> Result<bool, CodecError> {
    let mut found = false;
    let mut channel_layout = false;
    while !boxes.is_empty() {
        let (kind, body) = next_box(&mut boxes)?;
        let kind = if &kind == b"cref" {
            body.get(..4).ok_or_else(invalid)?
        } else {
            &kind
        };
        if kind == b"opct" && !layer {
            return Err(invalid());
        }
        if layer && matches!(kind, b"opct" | b"cdef") {
            if channel_layout {
                return Err(invalid());
            }
            channel_layout = true;
        }
        if kind == b"creg" {
            if found {
                return Err(invalid());
            }
            found = true;
        }
    }
    Ok(found)
}

impl<'a> JpxFile<'a> {
    pub(super) fn check_registration(&self) -> Result<(), CodecError> {
        for &body in self.header.iter().chain(&self.codestream_headers).chain(
            self.extensions
                .iter()
                .flat_map(|ext| &ext.codestream_headers),
        ) {
            if has_registration(body, false)? {
                return Err(invalid());
            }
        }
        let mut registered = None;
        for &header in self
            .layer_headers
            .iter()
            .chain(self.extensions.iter().flat_map(|ext| &ext.layer_headers))
        {
            let present = has_registration(header, true)?;
            if registered
                .replace(present)
                .is_some_and(|old| old != present)
            {
                return Err(invalid());
            }
        }
        if registered == Some(false)
            && (self.layer_headers.len() > self.top_streams
                || self.layer_count() > self.codestream_count())
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// Full-resolution width and height of the layer's common grid.
    /// Only referenced header payloads count against the byte limit. Source
    /// codestreams are not assembled or decoded to inspect layer geometry.
    pub fn layer_dimensions(
        &self,
        index: usize,
        max_bytes: usize,
    ) -> Result<(u32, u32), CodecError> {
        let layer = self.layer(index, max_bytes, &mut None)?;
        Ok((layer.width, layer.height))
    }

    /// Inspect a zero-based layer and its source geometry from headers alone.
    /// Only cross-referenced header payloads count against `max_bytes`.
    /// This does not read codestreams or check that their dimensions agree
    /// with the headers. Unregistered layers have one identity-mapped source.
    pub fn layer_info(&self, index: usize, max_bytes: usize) -> Result<JpxLayerInfo, CodecError> {
        self.read_layer_info(index, max_bytes, None)
    }

    /// Like [Self::layer_info], reading unbound header fragments via
    /// [Self::codestream_with_ranges]'s callback protocol. No codestream
    /// fragments are requested.
    pub fn layer_info_with_ranges(
        &self,
        index: usize,
        max_bytes: usize,
        mut read: impl FnMut(&str, u64, &mut [u8]) -> std::io::Result<()>,
    ) -> Result<JpxLayerInfo, CodecError> {
        self.read_layer_info(index, max_bytes, Some(&mut read))
    }

    fn read_layer_info(
        &self,
        index: usize,
        max_bytes: usize,
        mut read: Option<&mut super::RangeReader<'_>>,
    ) -> Result<JpxLayerInfo, CodecError> {
        let layer = self.layer(index, max_bytes, &mut read)?;
        let sources = layer
            .sources
            .into_iter()
            .map(|source| {
                let [x, y] = source.axes;
                JpxSourceInfo {
                    codestream: source.id,
                    width: source.size[0],
                    height: source.size[1],
                    grid: (x.grid, y.grid),
                    step: (x.step, y.step),
                    offset: (x.offset, y.offset),
                }
            })
            .collect();
        Ok(JpxLayerInfo {
            width: layer.width,
            height: layer.height,
            registered: layer.registered,
            sources,
        })
    }

    pub(super) fn layer(
        &self,
        index: usize,
        mut remaining: usize,
        read: &mut Option<&mut super::RangeReader<'_>>,
    ) -> Result<Layer<'a>, CodecError> {
        if index >= self.layer_count() {
            return Err(invalid());
        }
        let mut fields = Fields::new();
        if let Some(body) = self.header {
            self.collect_fields(body, false, &mut remaining, &mut fields, read)?;
        }
        let extension = self.extension_for_layer(index);
        let layer_header = match extension {
            Some(ext) => {
                Some(ext.layer_headers[(index - ext.layers.start) % ext.layer_headers.len()])
            }
            None => self.layer_headers.get(index).copied(),
        };
        if let Some(body) = layer_header {
            let mut local = Fields::new();
            self.collect_fields(body, false, &mut remaining, &mut local, read)?;
            if local.contains_key(b"opct") {
                fields.remove(b"cdef");
            }
            fields.extend(local);
        }

        let registration = fields.remove(b"creg");
        let (grid, entries) = match registration.as_deref() {
            Some([xh, xl, yh, yl, entries @ ..])
                if !entries.is_empty() && entries.len() % 6 == 0 =>
            {
                (
                    [
                        u16::from_be_bytes([*xh, *xl]),
                        u16::from_be_bytes([*yh, *yl]),
                    ],
                    entries,
                )
            }
            Some(_) => return Err(invalid()),
            None => ([1, 1], &[][..]),
        };
        let count = (entries.len() / 6).max(1);
        let mut sources = Vec::new();
        let mut extent = [u64::MAX; 2];
        for n in 0..count {
            let (id, step, offset) = if entries.is_empty() {
                (index, [1, 1], [0, 0])
            } else {
                let e = &entries[6 * n..];
                (
                    usize::from(u16::from_be_bytes([e[0], e[1]])),
                    [e[2], e[3]],
                    [e[4], e[5]],
                )
            };
            let id = match extension {
                Some(ext) if registration.is_some() => {
                    ext.map_stream(index, id, self.codestream_headers.len())?
                }
                None if id >= self.top_streams => return Err(invalid()),
                _ => id,
            };
            if id >= self.streams.len() {
                return Err(invalid());
            }
            let mut local = Fields::new();
            if let Some(body) = self.stream_header(id) {
                self.collect_fields(body, false, &mut remaining, &mut local, read)?;
            }
            let image = local
                .get(b"ihdr")
                .or_else(|| fields.get(b"ihdr"))
                .ok_or_else(invalid)?;
            if image.len() != 14 || image[11] != 7 {
                return Err(invalid());
            }
            let size = [
                u32::from_be_bytes(image[4..8].try_into().unwrap()),
                u32::from_be_bytes(image[..4].try_into().unwrap()),
            ];
            let axes = std::array::from_fn(|i| Axis {
                grid: grid[i],
                step: step[i],
                offset: offset[i],
            });
            for i in 0..2 {
                extent[i] = extent[i].min(axes[i].extent(size[i])?);
            }
            sources.push(Source {
                id,
                fields: local,
                axes,
                size,
            });
        }
        Ok(Layer {
            fields,
            sources,
            registered: registration.is_some(),
            stream_budget: remaining,
            width: u32::try_from(extent[0]).map_err(|_| limit())?,
            height: u32::try_from(extent[1]).map_err(|_| limit())?,
        })
    }
}

impl Layer<'_> {
    pub(super) fn has_mapping(&self) -> bool {
        self.sources.iter().any(|s| {
            s.field(&self.fields, b"pclr").is_some() || s.field(&self.fields, b"cmap").is_some()
        })
    }

    pub(super) fn planes<S: Sample>(
        &self,
        file: &JpxFile<'_>,
        mut opts: DecodeOptions,
        channels: usize,
        mut read: Option<&mut super::RangeReader<'_>>,
    ) -> Result<PlanarImage<S>, CodecError> {
        let mut remaining = opts
            .max_samples
            .unwrap_or(usize::MAX)
            .min(S::MAX_SAMPLES as usize);
        let area = u64::from(self.width) * u64::from(self.height);
        if channels == 0
            || area > (remaining / channels) as u64
            || self.sources.len() > channels
            || opts.reduce > 32
        {
            return Err(limit());
        }
        let reduction = 1u64 << opts.reduce;
        let width = u64::from(self.width).div_ceil(reduction) as u32;
        let height = u64::from(self.height).div_ceil(reduction) as u32;
        let mut components = Vec::new();
        let mut bytes = self.stream_budget;
        for source in &self.sources {
            let stream = file.read_codestream(source.id, bytes, read.as_deref_mut())?;
            bytes -= stream.len();
            opts.max_samples = Some(remaining);
            let opts = file.stream_options(&stream, opts);
            let parsed = validated_header::<S>(&stream, 0, 0, opts, 0)?;
            if [parsed.img_w, parsed.img_h] != source.size {
                return Err(invalid());
            }
            for info in &parsed.infos {
                let samples = parsed.bounds().sampled(info.step()).area();
                remaining = remaining.checked_sub(samples as usize).ok_or_else(limit)?;
            }
            let palette = source
                .field(&self.fields, b"pclr")
                .map(parse_palette)
                .transpose()?;
            let map = source.field(&self.fields, b"cmap");
            if map.is_some_and(|v| v.is_empty() || v.len() % 4 != 0)
                || (palette.is_some() && map.is_none())
            {
                return Err(invalid());
            }
            let count = map.map_or(parsed.infos.len(), |m| m.len() / 4);
            if count > channels - components.len() {
                return Err(invalid());
            }
            let image = decode_standard::<S>(&parsed, opts)?;
            let palette = palette.as_deref().unwrap_or_default();
            for c in 0..count {
                let (id, column) = if let Some(map) = map {
                    let (id, col) = mapped_channel(&map[c * 4..], palette.len())?;
                    (id, col.map(|i| &palette[i]))
                } else {
                    (c, None)
                };
                let plane = image.components.get(id).ok_or_else(invalid)?;
                let precision = column.map_or(plane.precision, |col| col.bits);
                S::check(precision)?;
                let signed = column.map_or(plane.signed, |col| col.signed);
                // Palette parsing normalizes signed values for display. Restore
                // the signed word before exposing planes, including IEEE bits.
                let bias = if signed { 1i64 << (precision - 1) } else { 0 };
                let mut samples = Vec::with_capacity(width as usize * height as usize);
                for y in 0..height {
                    let sy = source.axes[1].sample(y, reduction, image.height);
                    for x in 0..width {
                        let sx = source.axes[0].sample(x, reduction, image.width);
                        let v = plane
                            .sample_at(image.origin, sx, sy)
                            .copied()
                            .unwrap_or_default();
                        samples.push(if let Some(col) = column {
                            let i = v.value(plane.signed).clamp(0, col.entries.len() as i64 - 1);
                            S::word(col.entries[i as usize] - bias)
                        } else {
                            v
                        });
                    }
                }
                components.push(ComponentPlane {
                    width,
                    height,
                    precision,
                    signed,
                    sampling: (1, 1),
                    samples,
                });
            }
        }
        Ok(PlanarImage {
            width,
            height,
            origin: (0, 0),
            components,
        })
    }
}
