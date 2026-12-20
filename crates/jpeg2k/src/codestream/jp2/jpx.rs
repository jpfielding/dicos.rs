//! JPX codestream access (T.801 Annex M). Codestreams and compositing
//! layers are different index spaces.
use super::{next_box, CodecError, DecodeOptions, PlanarImage, Sample, SIGNATURE};
use crate::ComponentPlane;
use std::{borrow::Cow, collections::BTreeMap};
mod binary;
mod composition;
mod exponent;
pub use composition::{JpxAnimation, JpxFrame, JpxFrameInfo, JpxInstructionInfo};
#[cfg(any(feature = "encode", test))]
mod fragments;
#[cfg(any(feature = "encode", test))]
pub use fragments::{externalize_jpx, externalize_jpx_selected, JpxFragment, JpxFragmentStorage};
mod groups;
mod registration;
pub use registration::{JpxLayerInfo, JpxSourceInfo};
#[cfg(any(feature = "encode", test))]
mod writer;
#[cfg(any(feature = "encode", test))]
pub use writer::{encode_jpx, encode_jpx_legacy_timing, JpxLab, JpxLayer, JpxSource};

/// Orientation after cropping and before scaling (T.801 Table M.40bis).
/// Rotations are clockwise. Reflections flip left to right after rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum JpxOrientation {
    #[default]
    Identity = 1,
    Rotate90 = 2,
    Rotate180 = 3,
    Rotate270 = 4,
    FlipHorizontal = 17,
    Transpose = 18,
    FlipVertical = 19,
    Transverse = 20,
}

type RangeReader<'r> = dyn FnMut(&str, u64, &mut [u8]) -> std::io::Result<()> + 'r;
type Fields<'a> = BTreeMap<[u8; 4], Cow<'a, [u8]>>;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPX file or fragment table".into())
}

fn unsupported() -> CodecError {
    CodecError::Unsupported("unsupported or missing JPX pixel format".into())
}

/// Borrow a JPX file. Contiguous codestreams and fragment tables are
/// numbered together in file order, starting at zero.
#[derive(Debug)]
pub struct JpxFile<'a> {
    automatic_block_coding: bool,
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
    /// Select classic or HT block coding independently for each codestream.
    /// Overrides only `DecodeOptions::high_throughput`. Decoding HT streams
    /// requires the `htj2k` feature. By default the caller's choice is enforced.
    pub fn with_automatic_block_coding(mut self) -> Self {
        self.automatic_block_coding = true;
        self
    }

    fn stream_options(&self, stream: &[u8], mut opts: DecodeOptions) -> DecodeOptions {
        if self.automatic_block_coding {
            // Raw JPX streams start with SOC, SIZ, Lsiz and Rsiz. The decoder
            // still validates the HT capability bit against CAP and COD.
            opts.high_throughput =
                matches!(stream, [0xff,0x4f,0xff,0x51,_,_,rsiz,..] if rsiz & 0x40 != 0);
        }
        opts
    }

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
            automatic_block_coding: false,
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
        self.read_codestream(index, max_bytes, None)
    }

    /// Assemble a codestream by reading only unbound external fragments.
    /// The callback must fill the entire buffer at the supplied byte offset
    /// or return an I/O error. URL strings are untrusted. Resolve them only
    /// against caller-approved resources.
    ///
    /// The full fragment table, known resource bounds and cumulative byte
    /// limit are checked before the first read. Reads follow table order,
    /// including repeated ranges. A single local or bound range is borrowed.
    pub fn codestream_with_ranges(
        &self,
        index: usize,
        max_bytes: usize,
        mut read: impl FnMut(&str, u64, &mut [u8]) -> std::io::Result<()>,
    ) -> Result<Cow<'a, [u8]>, CodecError> {
        self.read_codestream(index, max_bytes, Some(&mut read))
    }

    fn read_codestream(
        &self,
        index: usize,
        max_bytes: usize,
        read: Option<&mut RangeReader<'_>>,
    ) -> Result<Cow<'a, [u8]>, CodecError> {
        let &(kind, body) = self.streams.get(index).ok_or_else(invalid)?;
        let bytes = if &kind == b"jp2c" {
            if body.len() > max_bytes {
                return Err(limit());
            }
            Cow::Borrowed(body)
        } else {
            self.fragments(body, max_bytes, read)?
        };
        if !bytes.starts_with(&[0xff, 0x4f]) {
            return Err(invalid());
        }
        Ok(bytes)
    }

    fn fragments(
        &self,
        body: &[u8],
        max_bytes: usize,
        mut read: Option<&mut RangeReader<'_>>,
    ) -> Result<Cow<'a, [u8]>, CodecError> {
        let mut rest = body;
        let (kind, list) = next_box(&mut rest)?;
        if &kind != b"flst" || !rest.is_empty() || list.len() < 2 {
            return Err(invalid());
        }
        let count = usize::from(u16::from_be_bytes([list[0], list[1]]));
        if count == 0 || list.len() != 2 + 14 * count {
            return Err(invalid());
        }
        enum Part<'a> {
            Bound(&'a [u8]),
            External(&'a str, u64, usize),
        }
        let mut fragments = Vec::with_capacity(count);
        let mut total = 0usize;
        for entry in list[2..].chunks_exact(14) {
            let offset = u64::from_be_bytes(entry[..8].try_into().unwrap());
            let len = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
            let end = offset.checked_add(len as u64).ok_or_else(invalid)?;
            total = total
                .checked_add(len)
                .filter(|&n| n <= max_bytes)
                .ok_or_else(limit)?;
            // DR=0 denotes this file. External references start at one.
            let source = match usize::from(u16::from_be_bytes([entry[12], entry[13]])) {
                0 => self.data,
                id => {
                    let reference = self.references.get(id - 1).ok_or_else(invalid)?;
                    match reference.data {
                        Some(data) => data,
                        None if read.is_some() => {
                            fragments.push(Part::External(reference.location, offset, len));
                            continue;
                        }
                        None => {
                            return Err(CodecError::Unsupported(format!(
                                "unresolved JPX data reference {id}"
                            )))
                        }
                    }
                }
            };
            let start = usize::try_from(offset).map_err(|_| invalid())?;
            let end = usize::try_from(end).map_err(|_| invalid())?;
            fragments.push(Part::Bound(source.get(start..end).ok_or_else(invalid)?));
        }
        if let [Part::Bound(bytes)] = fragments.as_slice() {
            return Ok(Cow::Borrowed(bytes));
        }
        let mut joined = Vec::new();
        joined.try_reserve_exact(total).map_err(|_| limit())?;
        for part in fragments {
            match part {
                Part::Bound(bytes) => joined.extend_from_slice(bytes),
                Part::External(url, offset, len) => {
                    let start = joined.len();
                    joined.resize(start + len, 0);
                    read.as_mut().ok_or_else(invalid)?(url, offset, &mut joined[start..])?;
                }
            }
        }
        Ok(Cow::Owned(joined))
    }

    /// Decode a single fixed- or floating-point image. For multiple images use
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

    /// Decode fixed-point, shared-exponent or binary floating-point channels through 38 bits.
    /// Fixed-point samples are divided by two to the power of the channel's
    /// fractional bit count, without clipping or normalizing to the sample range.
    /// Mantissa channels are reconstructed on the layer grid using their
    /// associated exponent. Exponent planes are omitted from the result.
    /// Other direct channels retain native sampling. Mapped or registered channels
    /// are returned on the common layer grid, after palette lookup and before
    /// color conversion or layer composition. The byte budget includes
    /// the stream and referenced header payloads.
    pub fn decode_layer_float32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<PlanarImage<f32>, CodecError> {
        self.read_layer_float32(index, max_bytes, opts, None)
    }

    /// Like [Self::decode_layer_float32], reading unbound external header and
    /// codestream fragments as in [Self::codestream_with_ranges].
    /// The byte budget is shared by all references and sources. A later
    /// error can occur after earlier ranges have been read.
    pub fn decode_layer_float32_with_ranges(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        mut read: impl FnMut(&str, u64, &mut [u8]) -> std::io::Result<()>,
    ) -> Result<PlanarImage<f32>, CodecError> {
        self.read_layer_float32(index, max_bytes, opts, Some(&mut read))
    }

    fn read_layer_float32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        mut read: Option<&mut RangeReader<'_>>,
    ) -> Result<PlanarImage<f32>, CodecError> {
        let layer = self.layer(index, max_bytes, &mut read)?;
        let formats = pixel_formats(&layer)?;
        self.float_planes(index, &layer, opts, &formats, read)
    }

    fn float_planes(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
        formats: &[PixelFormat],
        read: Option<&mut RangeReader<'_>>,
    ) -> Result<PlanarImage<f32>, CodecError> {
        let expand = formats.contains(&PixelFormat::Exponent);
        let image = self.float_words(index, layer, opts, expand, formats, read)?;
        let mut components = Vec::with_capacity(image.components.len());
        for (plane, format) in image.components.iter().zip(formats) {
            if *format == PixelFormat::Exponent {
                continue;
            }
            let depth = plane.precision;
            let samples = plane
                .samples
                .iter()
                .enumerate()
                .map(|(i, &v)| format.sample(v, plane, &image.components, i))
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
        formats: &[PixelFormat],
        read: Option<&mut RangeReader<'_>>,
    ) -> Result<PlanarImage<u64>, CodecError> {
        let count = formats.len();
        let image = if expand || layer.registered || layer.has_mapping() {
            layer.planes::<u64>(self, opts, count, read)?
        } else {
            let stream = self.read_codestream(index, layer.stream_budget, read)?;
            let opts = self.stream_options(&stream, opts);
            let parsed = super::validated_header::<u64>(&stream, 0, 0, opts, 0)?;
            super::super::decode_image(&parsed, opts)?
        };
        if image.components.len() != count {
            return Err(invalid());
        }
        for (plane, format) in image.components.iter().zip(formats) {
            let valid = match format {
                PixelFormat::Binary(f) => plane.precision >= *f + 3,
                PixelFormat::Fixed(f) => *f <= plane.precision,
                PixelFormat::Mantissa(_) | PixelFormat::Exponent => true,
            };
            if !valid {
                return Err(invalid());
            }
        }
        Ok(image)
    }
}

// T.801 M.11.7.8 interprets each mapped word before color conversion.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelFormat {
    Mantissa(usize),
    Exponent,
    Binary(u8),
    Fixed(u8),
}

fn pixel_formats(layer: &registration::Layer<'_>) -> Result<Vec<PixelFormat>, CodecError> {
    let format = layer.fields.get(b"pxfm").ok_or_else(unsupported)?.as_ref();
    let [hi, lo, records @ ..] = format else {
        return Err(invalid());
    };
    let count = usize::from(u16::from_be_bytes([*hi, *lo]));
    if count == 0 || records.len() != count * 4 {
        return Err(invalid());
    }
    let mut formats = vec![None; count];
    for record in records.chunks_exact(4) {
        let channel = usize::from(u16::from_be_bytes([record[0], record[1]]));
        let slot = formats.get_mut(channel).ok_or_else(invalid)?;
        if slot.is_some() {
            return Err(invalid());
        }
        *slot = Some(match u16::from_be_bytes([record[2], record[3]]) {
            0x1000 => PixelFormat::Mantissa(usize::MAX),
            0x2000 => PixelFormat::Exponent,
            code @ 0x4001..=0x4023 => PixelFormat::Binary((code & 0xff) as u8),
            code @ 0x3000..=0x3026 => PixelFormat::Fixed((code & 0xff) as u8),
            _ => return Err(unsupported()),
        });
    }
    let mut formats = formats
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid)?;
    if formats
        .iter()
        .any(|f| matches!(f, PixelFormat::Mantissa(_) | PixelFormat::Exponent))
    {
        let defs = layer.fields.get(b"cdef").ok_or_else(invalid)?;
        pair_exponents(&mut formats, defs)?;
    }
    Ok(formats)
}

// CDEF and PXFM records are independently ordered. An exponent's type
// is ignored. Its association is either one color or the whole image.
fn pair_exponents(formats: &mut [PixelFormat], defs: &[u8]) -> Result<(), CodecError> {
    let n = formats.len();
    if defs.len() != 2 + 6 * n || usize::from(u16::from_be_bytes([defs[0], defs[1]])) != n {
        return Err(invalid());
    }
    let mut associations = vec![None; n];
    let mut exponents = BTreeMap::new();
    let mut used = vec![false; n];
    for entry in defs[2..].chunks_exact(6) {
        let c = usize::from(u16::from_be_bytes([entry[0], entry[1]]));
        let a = u16::from_be_bytes([entry[4], entry[5]]);
        if associations
            .get_mut(c)
            .ok_or_else(invalid)?
            .replace(a)
            .is_some()
        {
            return Err(invalid());
        }
        if formats[c] == PixelFormat::Exponent
            && (a == u16::MAX || exponents.insert(a, c).is_some())
        {
            return Err(invalid());
        }
    }
    for (format, a) in formats.iter_mut().zip(associations) {
        if let PixelFormat::Mantissa(index) = format {
            let a = a.ok_or_else(invalid)?;
            if a == u16::MAX {
                return Err(invalid());
            }
            *index = if a == 0 {
                if exponents.len() != 1 {
                    return Err(invalid());
                }
                *exponents.values().next().ok_or_else(invalid)?
            } else {
                match (exponents.get(&a), exponents.get(&0)) {
                    (Some(&i), None) | (None, Some(&i)) => i,
                    _ => return Err(invalid()),
                }
            };
            used[*index] = true;
        }
    }
    if exponents.values().any(|&i| !used[i]) {
        return Err(invalid());
    }
    Ok(())
}

#[test]
fn separate_exponents_and_fixed_alpha() {
    use PixelFormat::{Exponent, Fixed, Mantissa};
    let mut formats = [
        Mantissa(0),
        Exponent,
        Mantissa(0),
        Exponent,
        Mantissa(0),
        Exponent,
        Fixed(7),
    ];
    let mut defs = vec![0, 7];
    for (i, a) in [3, 1, 2, 3, 1, 2, 0].into_iter().enumerate() {
        defs.extend([0, i as u8, 0, u8::from(i == 6), 0, a]);
    }
    pair_exponents(&mut formats, &defs).unwrap();
    assert!(
        formats
            == [
                Mantissa(3),
                Exponent,
                Mantissa(5),
                Exponent,
                Mantissa(1),
                Exponent,
                Fixed(7)
            ]
    );
    let header = super::Header {
        definitions: Some(&defs),
        ..Default::default()
    };
    let order = formatted_order(&header, 3, &formats).unwrap();
    assert_eq!(order.rgb, [4, 2, 0]);
    assert_eq!(order.alpha, Some(6));
    defs[13] = 0;
    assert!(pair_exponents(&mut formats, &defs).is_err());
}

// Remove auxiliary exponent channels for the ordinary color/alpha ordering
// checks, then map the result back to the original sample plane indices.
fn formatted_order(
    header: &super::Header<'_>,
    colors: usize,
    formats: &[PixelFormat],
) -> Result<super::ChannelOrder, CodecError> {
    if !formats.contains(&PixelFormat::Exponent) {
        return header.order(colors, formats.len());
    }
    let defs = header.definitions.ok_or_else(invalid)?;
    let kept: Vec<_> = formats
        .iter()
        .enumerate()
        .filter_map(|(i, f)| (*f != PixelFormat::Exponent).then_some(i))
        .collect();
    if kept.len() > 4 || header.opacity.is_some() {
        return Err(invalid());
    }
    let mut compact = (kept.len() as u16).to_be_bytes().to_vec();
    for entry in defs[2..].chunks_exact(6) {
        let c = usize::from(u16::from_be_bytes([entry[0], entry[1]]));
        if let Some(i) = kept.iter().position(|&k| k == c) {
            compact.extend((i as u16).to_be_bytes());
            compact.extend_from_slice(&entry[2..]);
        }
    }
    let mut order = super::Header {
        definitions: Some(&compact),
        ..Default::default()
    }
    .order(colors, kept.len())?;
    order.rgb = order.rgb.map(|c| kept[c]);
    order.alpha = order.alpha.map(|c| kept[c]);
    Ok(order)
}

impl PixelFormat {
    fn sample(
        self,
        word: u64,
        plane: &ComponentPlane<u64>,
        planes: &[ComponentPlane<u64>],
        i: usize,
    ) -> f32 {
        let word = word.value(plane.signed);
        match self {
            Self::Mantissa(c) => {
                let e = &planes[c];
                exponent::reconstruct(word, e.samples[i].value(e.signed))
            }
            Self::Exponent => unreachable!("exponents are auxiliary channels"),
            Self::Binary(f) => match (plane.precision, f) {
                (16, 10) => half::f16::from_bits(word as u16).to_f32(),
                (32, 23) => f32::from_bits(word as u32),
                (bits, _) => binary::reconstruct(word as u64, bits, f),
            },
            Self::Fixed(f) => word as f32 / (1u64 << f) as f32,
        }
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
        self.read_layer_rgba(index, max_bytes, opts, None)
    }

    /// Like [Self::decode_layer_rgba], reading unbound external header and
    /// codestream fragments as in [Self::codestream_with_ranges].
    /// The byte budget is shared by all references and sources. A later
    /// error can occur after earlier ranges have been read.
    pub fn decode_layer_rgba_with_ranges(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        mut read: impl FnMut(&str, u64, &mut [u8]) -> std::io::Result<()>,
    ) -> Result<Vec<[u16; 4]>, CodecError> {
        self.read_layer_rgba(index, max_bytes, opts, Some(&mut read))
    }

    fn read_layer_rgba(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        mut read: Option<&mut RangeReader<'_>>,
    ) -> Result<Vec<[u16; 4]>, CodecError> {
        let layer = self.layer(index, max_bytes, &mut read)?;
        Ok(self.render_layer(index, &layer, opts, read)?.pixels)
    }

    /// Render a layer as straight floating-point RGBA. Fixed-point and binary floating-point
    /// grayscale and sRGB retain their range. CIELab uses finite samples
    /// and renders to sRGB in 0..=1. Alpha must be finite in 0..=1.
    /// Integer layers are rendered as in [Self::decode_layer_rgba] and normalized.
    pub fn decode_layer_rgba_f32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
    ) -> Result<Vec<[f32; 4]>, CodecError> {
        self.read_layer_rgba_f32(index, max_bytes, opts, None)
    }

    /// Like [Self::decode_layer_rgba_f32], reading unbound external header and
    /// codestream fragments as in [Self::codestream_with_ranges].
    /// The byte budget is shared by all references and sources. A later
    /// error can occur after earlier ranges have been read.
    pub fn decode_layer_rgba_f32_with_ranges(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        mut read: impl FnMut(&str, u64, &mut [u8]) -> std::io::Result<()>,
    ) -> Result<Vec<[f32; 4]>, CodecError> {
        self.read_layer_rgba_f32(index, max_bytes, opts, Some(&mut read))
    }

    fn read_layer_rgba_f32(
        &self,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        mut read: Option<&mut RangeReader<'_>>,
    ) -> Result<Vec<[f32; 4]>, CodecError> {
        let layer = self.layer(index, max_bytes, &mut read)?;
        Ok(self.render_float(index, &layer, opts, read)?.pixels)
    }

    fn render_float(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
        read: Option<&mut RangeReader<'_>>,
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
            let image = self.render_layer::<u64>(index, layer, opts, read)?;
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
        let formats = pixel_formats(layer)?;
        self.render_formatted(index, layer, opts, &formats, read)
    }

    fn render_formatted(
        &self,
        index: usize,
        layer: &registration::Layer<'_>,
        opts: DecodeOptions,
        formats: &[PixelFormat],
        read: Option<&mut RangeReader<'_>>,
    ) -> Result<super::Rendered<f32, 4>, CodecError> {
        let bounds = super::Rect::origin(layer.width, layer.height);
        let field = |key: &[u8; 4]| layer.fields.get(key).map(AsRef::as_ref);
        let mut lab_params = None;
        let (colors, profile) = match field(b"colr") {
            Some([1, _, _, 0, 0, 0, 14, params @ ..]) => {
                lab_params = Some(params);
                (3, None)
            }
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
        let image = self.float_words(index, layer, opts, true, formats, read)?;
        let order = formatted_order(&header, colors, formats)?;
        let depths = order.rgb.map(|c| image.components[c].precision);
        let lab = lab_params
            .map(|params| {
                let signed = order.rgb.map(|c| image.components[c].signed);
                super::lab::Lab::formatted(params, depths, signed)
            })
            .transpose()?;
        // Transparency keys use raw bit patterns for binary floating point.
        let signed = order
            .rgb
            .map(|c| image.components[c].signed && matches!(formats[c], PixelFormat::Fixed(_)));
        let key = match header.opacity {
            Some([2, _, bytes @ ..]) => Some(chroma_key(bytes, &depths[..colors], signed)?),
            _ => None,
        };
        let count = image.width as usize * image.height as usize;
        let mut pixels = vec![[0.; 4]; count];
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let sample = |c: usize| {
                let plane = &image.components[c];
                formats[c].sample(plane.samples[i], plane, &image.components, i)
            };
            let alpha = if key.is_some_and(|k| {
                k == std::array::from_fn(|j| {
                    // Compare exact words before f32 rounding. chroma_key biases
                    // signed channels to the unsigned range.
                    let plane = &image.components[order.rgb[j]];
                    let raw = plane.samples[i].value(plane.signed);
                    if signed[j] {
                        raw + (1i64 << (depths[j] - 1))
                    } else {
                        raw & ((1i64 << depths[j]) - 1)
                    }
                })
            }) {
                0.
            } else if let Some(c) = order.alpha {
                let plane = &image.components[c];
                // Validate before rounding to f32, including negative values
                // that would underflow to negative zero.
                let raw = plane.samples[i].value(plane.signed);
                let valid = match formats[c] {
                    PixelFormat::Fixed(f) => (0..=1i64 << f).contains(&raw),
                    PixelFormat::Binary(f) => {
                        let sign = 1i64 << (plane.precision - 1);
                        let one = (sign >> 1) - (1i64 << f);
                        let bits = raw & (2 * sign - 1);
                        bits <= one || bits == sign
                    }
                    PixelFormat::Mantissa(e) => {
                        let exp = &image.components[e];
                        let power = exp.samples[i].value(exp.signed) - 136;
                        raw >= 0 && (raw == 0 || (power <= 0 && raw <= 1i64 << (-power).min(38)))
                    }
                    PixelFormat::Exponent => false,
                };
                if !valid {
                    return Err(invalid());
                }
                sample(c)
            } else {
                1.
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
            let [r, g, b] = if let Some(lab) = &lab {
                if !values.iter().all(|v| v.is_finite()) {
                    return Err(invalid());
                }
                if order.premultiplied && alpha == 0. {
                    [0.; 3]
                } else {
                    lab.render_f32(values)
                }
            } else if let Some(profile) = &profile {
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
        read: Option<&mut RangeReader<'_>>,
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
            // Four ink channels plus optional opacity for CMYK.
            let channels = if matches!(header.color, Some([1, _, _, 0, 0, 0, 12])) {
                5
            } else {
                4
            };
            let image = layer.planes::<S>(self, opts, channels, read)?;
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
        let stream = self.read_codestream(index, layer.stream_budget, read)?;
        let opts = self.stream_options(&stream, opts);
        super::render_header(&stream, header, layer.width, layer.height, opts, false)
    }

    fn collect_fields(
        &self,
        mut boxes: &'a [u8],
        color_group: bool,
        remaining: &mut usize,
        fields: &mut Fields<'a>,
        read: &mut Option<&mut RangeReader<'_>>,
    ) -> Result<(), CodecError> {
        while !boxes.is_empty() {
            let (kind, body) = next_box(&mut boxes)?;
            // The ISO reboxing fixture uses a cref to colr inside an
            // inline cgrp. Only descend into direct groups once.
            if &kind == b"cgrp" && !color_group {
                self.collect_fields(body, true, remaining, fields, read)?;
                continue;
            }
            let (kind, content) = if &kind == b"cref" {
                let target = body.get(..4).ok_or_else(invalid)?.try_into().unwrap();
                let content = self.fragments(&body[4..], *remaining, read.as_deref_mut())?;
                *remaining -= content.len();
                (target, content)
            } else {
                (kind, Cow::Borrowed(body))
            };
            if color_group && &kind != b"colr" {
                return Err(invalid());
            }
            // A cross-reference can reconstruct a complete Colour Group,
            // including child box headers split across several fragments.
            let (kind, content) = if &kind == b"cgrp" {
                let color = match content {
                    Cow::Borrowed(bytes) => Cow::Borrowed(group_color(bytes)?),
                    Cow::Owned(bytes) => Cow::Owned(group_color(&bytes)?.to_vec()),
                };
                (*b"colr", color)
            } else {
                (kind, content)
            };
            match &kind {
                b"colr" if fields.contains_key(&kind) => continue,
                b"ihdr" | b"bpcc" | b"colr" | b"pclr" | b"cmap" | b"cdef" | b"pxfm" | b"creg"
                | b"opct" => {
                    if fields.insert(kind, content).is_some() {
                        return Err(invalid());
                    }
                }
                b"cref" => return Err(invalid()),
                _ => {}
            }
        }
        Ok(())
    }
}

// T.801 M.11.7.6 stores each key sample in the low bits of
// its own byte-aligned field, using the mapped channel's bit depth.
pub(super) fn chroma_key<const N: usize>(
    mut bytes: &[u8],
    depths: &[u8],
    signed: [bool; N],
) -> Result<[i64; N], CodecError> {
    let mut key = [0; N];
    for ((value, &depth), signed) in key.iter_mut().zip(depths).zip(signed) {
        let (field, rest) = bytes
            .split_at_checked(usize::from(depth.div_ceil(8)))
            .ok_or_else(invalid)?;
        bytes = rest;
        *value = field.iter().fold(0i64, |v, &b| (v << 8) | i64::from(b));
        // T.801 M.11.7.6 requires sign extension to the byte boundary.
        // Match the level shift applied by Channels::sample and parse_palette.
        if signed {
            let shift = 64 - field.len() * 8;
            *value = ((*value << shift) >> shift) + (1i64 << (depth - 1));
        }
        if !(0..1i64 << depth).contains(value) {
            return Err(invalid());
        }
    }
    if !bytes.is_empty() {
        return Err(invalid());
    }
    Ok(if depths.len() == 1 { [key[0]; N] } else { key })
}

// Keep the first color specification, as for inline colr boxes, but
// validate every child even when a previous specification takes precedence.
fn group_color(mut boxes: &[u8]) -> Result<&[u8], CodecError> {
    let mut first = None;
    while !boxes.is_empty() {
        let (kind, body) = next_box(&mut boxes)?;
        if &kind != b"colr" {
            return Err(invalid());
        }
        first.get_or_insert(body);
    }
    first.ok_or_else(invalid)
}
