//! JP2 and JPH box framing and presentation (T.800 Annex I, T.814 Annex D).
mod cicp;
#[cfg(feature = "htj2k")]
mod hdr;
#[cfg(feature = "htj2k")]
pub use hdr::{decode_jph_hdr, HdrImage};
mod icc;
mod jpx;
mod layout;
mod resolution;
use super::{
    decode_standard, validated_header, ByteReader, CodecError, DecodeOptions, Jpeg2kOptions,
    PlanarImage, Sample,
};
use crate::geometry::Rect;
pub use jpx::{encode_jpx, JpxAnimation, JpxFile, JpxFrame, JpxLayer};
pub use layout::{
    encode_jp2_with_layout, encode_jp2_with_layout32, encode_jp2_with_layout64, Jp2Association,
    Jp2Channel, Jp2Layout, Jp2PaletteColumn,
};
pub use resolution::{GridDensity, Jp2Resolution};
use std::io::Write;

pub(super) const SIGNATURE: &[u8] = b"\0\0\0\x0cjP  \r\n\x87\n";

fn malformed() -> CodecError {
    CodecError::InvalidData("malformed JP2 box or channel mapping".into())
}

fn next_box<'a>(bytes: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8]), CodecError> {
    let mut br = ByteReader::new(bytes);
    let length = br.read_u32()?;
    let kind = br.read_u32()?.to_be_bytes();
    let end = match length {
        0 => bytes.len(),
        1 => {
            let size = (u64::from(br.read_u32()?) << 32) | u64::from(br.read_u32()?);
            usize::try_from(size).map_err(|_| malformed())?
        }
        n => n as usize,
    };
    let content = bytes.get(br.position()..end).ok_or_else(malformed)?;
    *bytes = &bytes[end..];
    Ok((kind, content))
}

pub(super) struct File<'a> {
    pub stream: &'a [u8],
    pub header: Option<&'a [u8]>,
    pub jph: bool,
}

// Some DICOM producers encapsulate a JP2 file. Never search metadata for SOC.
pub(super) fn split(mut bytes: &[u8]) -> Result<File<'_>, CodecError> {
    let Some(rest) = bytes.strip_prefix(SIGNATURE) else {
        return Ok(File {
            stream: bytes,
            header: None,
            jph: false,
        });
    };
    bytes = rest;
    let mut stream = None;
    let mut header = None;
    let mut jph = false;
    let mut first = true;
    while !bytes.is_empty() {
        let (kind, content) = next_box(&mut bytes)?;
        match &kind {
            b"ftyp" if content.starts_with(b"jph ") => {
                // T.814 D.3 requires a zero minor version and JPH compatibility.
                if !first
                    || !content.starts_with(b"jph \0\0\0\0")
                    || content.len() % 4 != 0
                    || !content[8..].chunks_exact(4).any(|v| v == b"jph ")
                {
                    return Err(malformed());
                }
                jph = true;
            }
            b"ftyp" if jph => return Err(malformed()),
            b"jp2c" => {
                if jph && header.is_none() || !jph && stream.is_some() {
                    return Err(malformed());
                }
                // D.5: display the first contiguous codestream.
                stream.get_or_insert(content);
            }
            b"jp2h" if header.replace(content).is_some() => return Err(malformed()),
            _ => {}
        }
        first = false;
    }
    let stream = stream.ok_or_else(malformed)?;
    if !stream.starts_with(&[0xff, 0x4f]) {
        return Err(malformed());
    }
    Ok(File {
        stream,
        header,
        jph,
    })
}

#[derive(Default)]
pub(super) struct Header<'a> {
    image: Option<&'a [u8]>,
    depths: Option<&'a [u8]>,
    color: Option<&'a [u8]>,
    palette: Option<&'a [u8]>,
    mapping: Option<&'a [u8]>,
    definitions: Option<&'a [u8]>,
    opacity: Option<&'a [u8]>,
    resolution: Jp2Resolution,
}

impl<'a> Header<'a> {
    fn parse(mut bytes: &'a [u8]) -> Result<Self, CodecError> {
        let mut header = Self::default();
        while !bytes.is_empty() {
            let (kind, content) = next_box(&mut bytes)?;
            let slot = match &kind {
                b"ihdr" => &mut header.image,
                b"bpcc" => &mut header.depths,
                b"colr" if header.color.is_none() => &mut header.color,
                b"pclr" => &mut header.palette,
                b"cmap" => &mut header.mapping,
                b"cdef" => &mut header.definitions,
                b"res " => {
                    if header.resolution != Jp2Resolution::default() {
                        return Err(malformed());
                    }
                    header.resolution = Jp2Resolution::parse(content)?;
                    continue;
                }
                _ => continue,
            };
            if slot.replace(content).is_some() {
                return Err(malformed());
            }
        }
        Ok(header)
    }

    // Validate the native layout even when the caller asks for planes
    // without color conversion. Repeated color associations and application
    // channels are legal in JPH and remain accessible as native planes.
    pub(super) fn validate_jph(
        bytes: &'a [u8],
        w: u32,
        h: u32,
        infos: &[super::ComponentInfo],
    ) -> Result<(), CodecError> {
        let header = Self::parse(bytes)?;
        let mut br = ByteReader::new(header.image.ok_or_else(malformed)?);
        if br.read_u32()? != h || br.read_u32()? != w || usize::from(br.read_u16()?) != infos.len()
        {
            return Err(malformed());
        }
        let depth = br.read_u8()?;
        if br.read_u8()? != 7
            || (br.read_u8()? == 0 && header.color.is_none())
            || br.read_u8()? > 1
            || br.remaining() != 0
        {
            return Err(malformed());
        }
        if (depth == 255 && header.depths.map(|v| v.len()) != Some(infos.len()))
            || (depth != 255 && header.depths.is_some())
        {
            return Err(malformed());
        }
        for (i, info) in infos.iter().enumerate() {
            if header.depths.map_or(depth, |v| v[i])
                != (info.precision - 1) | (u8::from(info.signed) << 7)
            {
                return Err(malformed());
            }
        }
        if let Some(color) = header.color {
            if color.len() < 3
                || match color[0] {
                    1 => color.len() != 7,
                    2 | 3 => color.len() < 3 + 132,
                    5 => color.len() != 10 || color[9] & 0x7f != 0,
                    _ => true,
                }
            {
                return Err(malformed());
            }
        }
        if let Some(defs) = header.definitions {
            let channels = header.mapping.map_or(infos.len(), |m| m.len() / 4);
            let mut br = ByteReader::new(defs);
            let count = usize::from(br.read_u16()?);
            if count != channels || br.remaining() != 6 * count {
                return Err(malformed());
            }
            let mut seen = vec![false; count];
            let mut alpha = false;
            for _ in 0..count {
                let index = usize::from(br.read_u16()?);
                if index >= count || std::mem::replace(&mut seen[index], true) {
                    return Err(malformed());
                }
                let kind = br.read_u16()?;
                let association = br.read_u16()?;
                match kind {
                    0 if header.color.is_some() => (),
                    1 | 2 if !alpha && association == 0 => alpha = true,
                    3 | 65535 => (),
                    _ => return Err(malformed()),
                }
            }
        }
        Ok(())
    }

    fn order(&self, colors: usize, count: usize) -> Result<ChannelOrder, CodecError> {
        if count != colors && count != colors + 1 {
            return Err(malformed());
        }
        let mut rgb = [0, 1, 2];
        let mut alpha = (count > colors).then_some(colors);
        let mut premultiplied = match self.opacity {
            None => false,
            Some([mode @ (0 | 1)]) if alpha.is_some() => *mode == 1,
            Some([2, n, ..]) if alpha.is_none() && usize::from(*n) == colors => false,
            _ => return Err(malformed()),
        };
        if let Some(bytes) = self.definitions {
            let mut br = ByteReader::new(bytes);
            if usize::from(br.read_u16()?) != count || bytes.len() != 2 + count * 6 {
                return Err(malformed());
            }
            let mut seen = [false; 4];
            rgb.fill(usize::MAX);
            alpha = None;
            for _ in 0..count {
                let channel = usize::from(br.read_u16()?);
                let kind = br.read_u16()?;
                let association = usize::from(br.read_u16()?);
                if channel >= count || seen[channel] {
                    return Err(malformed());
                }
                seen[channel] = true;
                match kind {
                    0 => {
                        // Some gray files associate the sole color with the whole image.
                        let index = if colors == 1 && association == 0 {
                            0
                        } else {
                            association.checked_sub(1).ok_or_else(malformed)?
                        };
                        if index >= colors || rgb[index] != usize::MAX {
                            return Err(malformed());
                        }
                        rgb[index] = channel;
                    }
                    1 | 2
                        if alpha.is_none()
                            && (association == 0 || (colors == 1 && association == 1)) =>
                    {
                        alpha = Some(channel);
                        premultiplied = kind == 2;
                    }
                    _ => return Err(CodecError::Unsupported("JP2 channel definition".into())),
                }
            }
            if rgb[..colors].contains(&usize::MAX) {
                return Err(malformed());
            }
        }
        if colors == 1 {
            rgb = [rgb[0]; 3];
        }
        Ok(ChannelOrder {
            rgb,
            alpha,
            premultiplied,
        })
    }
}

struct ChannelOrder {
    rgb: [usize; 3],
    alpha: Option<usize>,
    premultiplied: bool,
}

struct PaletteColumn {
    bits: u8,
    signed: bool,
    entries: Vec<i64>,
}

// NPC counts palette columns, not output channels. A mapping may mix
// direct components with palette lookups (T.800 I.5.3.4–5).
fn parse_palette(bytes: &[u8]) -> Result<Vec<PaletteColumn>, CodecError> {
    let [hi, lo, columns, rest @ ..] = bytes else {
        return Err(malformed());
    };
    let entries = usize::from(u16::from_be_bytes([*hi, *lo]));
    let count = usize::from(*columns);
    if !(1..=1024).contains(&entries) || count == 0 || rest.len() < count {
        return Err(malformed());
    }
    let (depths, data) = rest.split_at(count);
    if depths.iter().any(|&d| d & 127 >= 38) {
        return Err(CodecError::Unsupported(
            "JP2 palette requires depths up to 38 bits".into(),
        ));
    }
    let stride: usize = depths.iter().map(|d| usize::from((d & 127) / 8 + 1)).sum();
    if data.len() != entries * stride {
        return Err(malformed());
    }
    let mut columns: Vec<_> = depths
        .iter()
        .map(|d| PaletteColumn {
            bits: (d & 127) + 1,
            signed: d & 128 != 0,
            entries: Vec::with_capacity(entries),
        })
        .collect();
    for mut row in data.chunks_exact(stride) {
        for (column, depth) in columns.iter_mut().zip(depths) {
            let (field, rest) = row.split_at(usize::from(column.bits.div_ceil(8)));
            row = rest;
            let value = field.iter().fold(0i64, |v, &b| (v << 8) | i64::from(b));
            // Flipping the sign bit maps two's complement to display range.
            let bias = if depth & 128 != 0 {
                1i64 << (column.bits - 1)
            } else {
                0
            };
            column
                .entries
                .push((value ^ bias) & ((1i64 << column.bits) - 1));
        }
    }
    Ok(columns)
}

type Channel = (usize, Option<usize>);

fn mapped_channel(entry: &[u8], columns: usize) -> Result<Channel, CodecError> {
    let source = usize::from(u16::from_be_bytes([entry[0], entry[1]]));
    let column = match (entry[2], usize::from(entry[3])) {
        (0, 0) => None,
        (1, col) if col < columns => Some(col),
        _ => return Err(malformed()),
    };
    Ok((source, column))
}

struct Channels {
    palette: Option<Vec<PaletteColumn>>,
    rgb: [Channel; 3],
    alpha: Option<Channel>,
    precision: [u8; 4],
}

impl Channels {
    fn new<S: Sample>(
        infos: &[super::ComponentInfo],
        header: &Header,
        order: &ChannelOrder,
        count: usize,
        limited: bool,
    ) -> Result<Self, CodecError> {
        let palette = header.palette.map(parse_palette).transpose()?;
        let mut channels = [(0, None); 4];
        match (header.mapping, &palette) {
            (None, None) if infos.len() == count => {
                for (i, channel) in channels.iter_mut().enumerate() {
                    channel.0 = i;
                }
            }
            (Some(map), Some(columns)) if map.len() == count * 4 => {
                for (slot, entry) in channels.iter_mut().zip(map.chunks_exact(4)) {
                    *slot = mapped_channel(entry, columns.len())?;
                }
            }
            _ => return Err(malformed()),
        }
        let rgb_channels = order.rgb.map(|i| channels[i]);
        let alpha_channel = order.alpha.map(|i| channels[i]);
        let mut precision = [0; 4];
        for (i, (source, column)) in rgb_channels.into_iter().chain(alpha_channel).enumerate() {
            let info = infos.get(source).ok_or_else(malformed)?;
            let bits = match (&palette, column) {
                (Some(p), Some(col)) => p[col].bits,
                _ => info.precision,
            };
            S::check(bits)?;
            precision[i] = bits;
        }
        if limited && precision[..3].iter().any(|&b| b < 8) {
            return Err(CodecError::Unsupported(
                "limited-range JPH below 8 bits".into(),
            ));
        }
        Ok(Self {
            palette,
            rgb: rgb_channels,
            alpha: alpha_channel,
            precision,
        })
    }

    fn sample<S: Sample>(&self, image: &PlanarImage<S>, x: u32, y: u32) -> ([i64; 3], Option<i64>) {
        let sample = |(source, column): (usize, Option<usize>)| {
            let p = &image.components[source];
            let Some(&value) = p.sample_at(image.origin, x, y) else {
                return 0;
            };
            let v = value.value(p.signed);
            match (&self.palette, column) {
                (Some(table), Some(col)) => {
                    let entries = &table[col].entries;
                    entries[v.clamp(0, entries.len() as i64 - 1) as usize]
                }
                _ if p.signed => v + (1i64 << (p.precision - 1)),
                _ => v,
            }
        };
        let values = self.rgb.map(sample);
        let a = self.alpha.map(sample);
        (values, a)
    }
}

fn normalize(values: [i64; 3], maxima: [i64; 3], opacity: Option<(i64, i64)>) -> [f64; 3] {
    let factor = match opacity {
        None => 1.,
        Some((0, _)) => 0.,
        Some((v, full)) => full as f64 / v as f64,
    };
    [0, 1, 2].map(|i| (values[i] as f64 / maxima[i] as f64 * factor).min(1.))
}

fn srgb(v: f64, max: i64) -> i64 {
    let v = v.clamp(0.0, 1.0);
    let encoded = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (encoded * max as f64).round() as i64
}

pub(super) fn render<S: Sample, const N: usize>(
    stream: &[u8],
    header: Option<&[u8]>,
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[S; N]>, CodecError> {
    let boxed_ht = opts.high_throughput && header.is_some();
    let header = Header::parse(header.unwrap_or_default())?;
    Ok(render_header(stream, header, width, height, opts, boxed_ht)?.pixels)
}

struct Rendered<S, const N: usize> {
    bounds: Rect,
    pixels: Vec<[S; N]>,
    max: i64,
}

fn render_header<S: Sample, const N: usize>(
    stream: &[u8],
    header: Header<'_>,
    width: u32,
    height: u32,
    opts: DecodeOptions,
    boxed_ht: bool,
) -> Result<Rendered<S, N>, CodecError> {
    let parsed = validated_header::<S>(stream, 0, 0, opts, 0)?;
    let (w, h) = (parsed.img_w, parsed.img_h);
    if (width != 0 && width != w) || (height != 0 && height != h) {
        return Err(CodecError::DimensionMismatch {
            expected: (width as usize).saturating_mul(height as usize),
            actual: (w as usize).saturating_mul(h as usize),
        });
    }
    let limit = S::MAX_SAMPLES.min(opts.max_samples.unwrap_or(usize::MAX) as u64);
    if parsed.bounds().area() > limit / N as u64 {
        return Err(CodecError::InvalidData(
            "JP2 RGB sample limit exceeded".into(),
        ));
    }
    render_planes(&parsed.infos, header, boxed_ht, parsed.bounds(), || {
        decode_standard(&parsed, opts)
    })
}

fn render_planes<S: Sample, const N: usize>(
    infos: &[super::ComponentInfo],
    header: Header<'_>,
    boxed_ht: bool,
    bounds: Rect,
    decode: impl FnOnce() -> Result<PlanarImage<S>, CodecError>,
) -> Result<Rendered<S, N>, CodecError> {
    let count = header.mapping.map_or(infos.len(), |map| map.len() / 4);
    let mut cicp = None;
    let (colors, sycc, profile) = match header.color {
        None if boxed_ht => {
            return Err(CodecError::Unsupported(
                "unspecified JPH color space".into(),
            ))
        }
        None if N == 4 && count <= 2 => (1, false, None),
        Some([1, _, _, 0, 0, 0, 16]) | None => (3, false, None),
        Some([1, _, _, 0, 0, 0, 17]) => (1, false, None),
        Some([1, _, _, 0, 0, 0, 18]) => (3, true, None),
        // H.273 BT.709 primaries, sRGB transfer, identity matrix, full range.
        Some([5, _, _, 0, 1, 0, 13, 0, 0, 128]) if boxed_ht => (3, false, None),
        Some([5, _, _, 0, p, 0, t, 0, m, range]) if boxed_ht => {
            cicp = Some(cicp::Cicp::new(*p, *t, *m, *range == 128)?);
            (3, false, None)
        }
        Some([method @ (2 | 3), _, _, data @ ..]) => {
            let profile = icc::Profile::from_box(*method, data)?;
            (profile.channels(), false, Some(profile))
        }
        _ => return Err(CodecError::Unsupported("JP2 color space".into())),
    };
    let order = header.order(colors, count)?;
    if N == 3 && order.alpha.is_some() {
        return Err(CodecError::Unsupported(
            "JP2 opacity requires decode_rgba".into(),
        ));
    }
    let channels = Channels::new::<S>(
        infos,
        &header,
        &order,
        count,
        cicp.as_ref().is_some_and(|c| !c.full_range),
    )?;
    let precision = channels.precision;
    let key = match header.opacity {
        Some([2, _, bytes @ ..]) => Some(jpx::chroma_key(bytes, &precision[..colors])?),
        _ => None,
    };
    if let Some(color) = &cicp {
        color.check_depths(precision)?;
    }
    let image = decode()?;
    let [r, g, b, alpha_max] = precision.map(|bits| (1i64 << bits) - 1);
    let maxima = [r, g, b];
    let max = r.max(g).max(b);
    let mixed = maxima != [max; 3];
    let (w, h) = (image.width, image.height);
    let mut pixels = Vec::with_capacity(w as usize * h as usize);
    for y in 0..h {
        for x in 0..w {
            let (values, a) = channels.sample(&image, x, y);
            let alpha = if key == Some(values) {
                0
            } else {
                a.map_or(max, |v| scale(v, alpha_max, max, None))
            };
            let opacity = a.filter(|_| order.premultiplied).map(|v| (v, alpha_max));
            // T.800 I.5.3.3 maps each channel to its own full range. Keep
            // fractional inputs through ICC conversion and unpremultiplication.
            let normalized = || normalize(values, maxima, opacity);
            let rgb = if let Some(profile) = &profile {
                profile.render(normalized(), max)?
            } else if let Some(color) = &cicp {
                if opacity.is_some_and(|(a, _)| a == 0) {
                    [0; 3]
                } else {
                    color.render(values, maxima, max, opacity)
                }
            } else if sycc && mixed {
                // Table I.10 specifies an 8-bit sYCC domain.
                let [y, cb, cr] = normalized();
                let cb = cb - 128.0 / 255.0;
                let cr = cr - 128.0 / 255.0;
                [
                    y + 1.402 * cr,
                    y - 0.344136 * cb - 0.714136 * cr,
                    y + 1.772 * cb,
                ]
                .map(|v| (v.clamp(0., 1.) * max as f64).round() as i64)
            } else {
                let straight = if mixed || opacity.is_some() {
                    [0, 1, 2].map(|i| scale(values[i], maxima[i], max, opacity))
                } else {
                    values
                };
                if sycc {
                    sycc_to_rgb(straight, max)
                } else {
                    straight
                }
            };
            pixels.push(std::array::from_fn(|i| {
                S::word(if i == 3 { alpha } else { rgb[i] })
            }));
        }
    }
    Ok(Rendered {
        bounds,
        pixels,
        max,
    })
}

// Preserve OpenJPEG's integer rounding for equal-depth sYCC.
fn sycc_to_rgb([y, cb, cr]: [i64; 3], max: i64) -> [i64; 3] {
    let mid = (max + 1) / 2;
    let (cb, cr) = ((cb - mid) as f64, (cr - mid) as f64);
    [
        y + (1.402 * cr) as i64,
        y - 0.344_f64.mul_add(cb, 0.714 * cr) as i64,
        y + (1.772 * cb) as i64,
    ]
    .map(|v| v.clamp(0, max))
}

// Round only once when removing premultiplication and changing depth.
// The product of three 38-bit values fits i128.
fn scale(value: i64, from: i64, to: i64, opacity: Option<(i64, i64)>) -> i64 {
    let (alpha, full) = opacity.unwrap_or((1, 1));
    if alpha == 0 {
        return 0;
    }
    let numerator = i128::from(value) * i128::from(to) * i128::from(full);
    let denominator = i128::from(from) * i128::from(alpha);
    ((numerator + denominator / 2) / denominator).min(i128::from(to)) as i64
}

pub(super) fn encode_rgba<S: Sample>(
    pixels: &[[S; 4]],
    width: u32,
    height: u32,
    options: &super::Jpeg2kOptions,
    w: &mut dyn std::io::Write,
) -> Result<(), CodecError> {
    if options.requires_raw_part2() {
        return Err(CodecError::Unsupported(
            "Part 2 extensions require a raw codestream".into(),
        ));
    }
    let mut stream = Vec::new();
    super::encode_samples(pixels.iter().copied(), width, height, options, &mut stream)?;
    write_file(
        width,
        height,
        &[options.precision - 1; 4],
        options,
        (
            Jp2ColorSpace::Srgb,
            &Jp2Layout::new(Jp2ColorSpace::Srgb).boxes(4, options.high_throughput)?,
        ),
        &stream,
        w,
    )
}

/// Interpretation of the supplied JP2 color planes. No conversion
/// is applied to the samples before codestream encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Jp2ColorSpace<'a> {
    /// A single grayscale channel.
    Gray,
    /// Red, green, blue.
    Srgb,
    /// Luma, blue difference, red difference.
    Sycc,
    /// An ICC v2/v4 grayscale or matrix RGB input or display profile with XYZ PCS.
    RestrictedIcc(&'a [u8]),
    /// JPH only. Store native planes with no assumed color or opacity.
    Unspecified,
    /// JPH method 3. Embed an input ICC profile supported by the color engine.
    Icc(&'a [u8]),
    /// JPH method 5. H.273 color code points for three native channels.
    /// The caller supplies the code values and matching sample data.
    Cicp {
        primaries: u16,
        transfer: u16,
        matrix: u16,
        full_range: bool,
    },
}

impl Jp2ColorSpace<'_> {
    fn channels(self, jph: bool, count: usize) -> Result<usize, CodecError> {
        match self {
            Self::Gray => Ok(1),
            Self::Srgb | Self::Sycc => Ok(3),
            Self::RestrictedIcc(data) => icc::Profile::restricted_channels(data),
            Self::Unspecified if jph => Ok(count),
            Self::Icc(data) if jph => Ok(icc::Profile::from_box(3, data)?.channels()),
            Self::Cicp { .. } if jph => Ok(3),
            _ => Err(CodecError::Unsupported(
                "color specification requires JPH".into(),
            )),
        }
    }
}

/// Write a JP2 file or, with `high_throughput`, a JPH file. Signed channels are
/// biased by half their range for display. Supply one grayscale plane
/// or three color planes in the order specified by [`Jp2ColorSpace`].
/// An optional final plane is straight whole-image opacity.
/// Precision, sampling and origin come from the image as in [`crate::encode_planar`].
pub fn encode_jp2_planar(
    image: &PlanarImage,
    color: Jp2ColorSpace<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_image(image, Jp2Layout::new(color), options, w)
}

/// Like [`encode_jp2_planar`], accepting 32-bit words.
pub fn encode_jp2_planar32(
    image: &PlanarImage<u32>,
    color: Jp2ColorSpace<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_image(image, Jp2Layout::new(color), options, w)
}

/// Like [`encode_jp2_planar`], accepting 64-bit words with up to 38 significant bits.
pub fn encode_jp2_planar64(
    image: &PlanarImage<u64>,
    color: Jp2ColorSpace<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_image(image, Jp2Layout::new(color), options, w)
}

fn encode_image<S: Sample>(
    image: &PlanarImage<S>,
    layout: Jp2Layout<'_>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let boxes = layout.boxes(image.components.len(), options.high_throughput)?;
    if options.requires_raw_part2() {
        return Err(CodecError::Unsupported(
            "Part 2 extensions require a raw codestream".into(),
        ));
    }
    let mut stream = Vec::new();
    super::encode_native(image, options, &mut stream)?;
    let depths: Vec<_> = image
        .components
        .iter()
        .map(|p| (p.precision - 1) | (u8::from(p.signed) << 7))
        .collect();
    write_file(
        image.width,
        image.height,
        &depths,
        options,
        (layout.color, &boxes),
        &stream,
        w,
    )
}

fn write_file(
    width: u32,
    height: u32,
    depths: &[u8],
    options: &Jpeg2kOptions,
    (color, boxes): (Jp2ColorSpace<'_>, &[u8]),
    stream: &[u8],
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    // T.800 I.5.3.1–3. A common depth is stored inline. Otherwise
    // BPCC carries one Ssiz byte per codestream component.
    let count = depths.len() as u16;
    let mixed = depths.iter().any(|&d| d != depths[0]);
    let bpcc_len = if mixed { 8 + u32::from(count) } else { 0 };
    let unspecified = color == Jp2ColorSpace::Unspecified;
    let mut cicp = [0u8; 7];
    let (method, payload): (u8, &[u8]) = match color {
        Jp2ColorSpace::Gray => (1, &[0, 0, 0, 17]),
        Jp2ColorSpace::Srgb => (1, &[0, 0, 0, 16]),
        Jp2ColorSpace::Sycc => (1, &[0, 0, 0, 18]),
        Jp2ColorSpace::RestrictedIcc(data) => (2, data),
        Jp2ColorSpace::Unspecified => (0, &[]),
        Jp2ColorSpace::Icc(data) => (3, data),
        Jp2ColorSpace::Cicp {
            primaries,
            transfer,
            matrix,
            full_range,
        } => {
            cicp[0..2].copy_from_slice(&primaries.to_be_bytes());
            cicp[2..4].copy_from_slice(&transfer.to_be_bytes());
            cicp[4..6].copy_from_slice(&matrix.to_be_bytes());
            cicp[6] = u8::from(full_range) << 7;
            (5, &cicp)
        }
    };
    let too_large = || CodecError::Unsupported("JP2 box exceeds 32-bit length".into());
    let color_header = if unspecified { 0 } else { 11 };
    let header_len = u32::try_from(payload.len())
        .ok()
        .and_then(|n| {
            n.checked_add(
                8 + 22
                    + bpcc_len
                    + color_header
                    + boxes.len() as u32
                    + options.jp2_resolution.box_len(),
            )
        })
        .ok_or_else(too_large)?;
    let stream_len = u32::try_from(stream.len())
        .ok()
        .and_then(|n| n.checked_add(8))
        .ok_or_else(too_large)?;
    let mut out = super::ByteWriter::new();
    out.write_bytes(SIGNATURE);
    out.write_u32(20);
    out.write_bytes(if options.high_throughput {
        b"ftypjph \0\0\0\0jph "
    } else {
        b"ftypjp2 \0\0\0\0jp2 "
    });
    out.write_u32(header_len);
    out.write_bytes(b"jp2h");
    out.write_u32(22);
    out.write_bytes(b"ihdr");
    out.write_u32(height);
    out.write_u32(width);
    out.write_u16(count);
    out.write_u8(if mixed { 255 } else { depths[0] });
    out.write_bytes(&[7, u8::from(unspecified), 0]);
    if mixed {
        out.write_u32(bpcc_len);
        out.write_bytes(b"bpcc");
        out.write_bytes(depths);
    }
    if !unspecified {
        out.write_u32(11 + payload.len() as u32);
        out.write_bytes(b"colr");
        out.write_bytes(&[method, 0, 0]);
        out.write_bytes(payload);
    }
    out.write_bytes(boxes);
    options.jp2_resolution.write(&mut out);
    out.write_u32(stream_len);
    out.write_bytes(b"jp2c");
    w.write_all(&out.into_bytes())?;
    w.write_all(stream)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_planar, decode_rgb, decode_rgb32, decode_rgb64, encode, Jpeg2kOptions};

    fn append(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(8 + body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
    }

    fn indexed(palette: &[u8], map: &[u8]) -> Vec<u8> {
        let mut header = Vec::new();
        append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, 16]);
        append(&mut header, b"pclr", palette);
        append(&mut header, b"cmap", map);
        let mut out = SIGNATURE.to_vec();
        append(&mut out, b"jp2h", &header);
        let mut raw = Vec::new();
        let opts = Jpeg2kOptions {
            precision: 8,
            num_decomp_levels: 0,
            ..Default::default()
        };
        encode(&[0, 1, 255], 3, 1, &opts, &mut raw).unwrap();
        append(&mut out, b"jp2c", &raw);
        out
    }
    const MAP: &[u8] = &[0, 0, 1, 2, 0, 0, 1, 0, 0, 0, 1, 1];
    const TABLE: &[u8] = &[0, 2, 3, 11, 11, 11, 0, 1, 0, 2, 0, 3, 15, 255, 0, 4, 0, 5];

    #[test]
    fn indexed_rgb_preserves_native_indices() {
        let jp2 = indexed(TABLE, MAP);
        let opts = DecodeOptions::default();
        let native = decode_planar(&jp2, opts).unwrap();
        assert_eq!(native.components[0].samples, [0, 1, 255]);
        let expected = [[3, 1, 2], [5, 4095, 4], [5, 4095, 4]];
        assert_eq!(decode_rgb(&jp2, 3, 1, opts).unwrap(), expected);
        assert_eq!(
            decode_rgb32(&jp2, 0, 0, opts).unwrap(),
            expected.map(|p| p.map(u32::from))
        );
        assert_eq!(
            decode_rgb64(&jp2, 3, 1, opts).unwrap(),
            expected.map(|p| p.map(u64::from))
        );
        assert!(decode_rgb(&jp2, 1, 3, opts).is_err());
        let limited = DecodeOptions {
            max_samples: Some(8),
            ..opts
        };
        assert!(decode_planar(&jp2, limited).is_ok());
        assert!(decode_rgb(&jp2, 0, 0, limited).is_err());
    }

    #[test]
    fn mixed_direct_rgb_and_sycc_preserve_native_planes() {
        let image = crate::PlanarImage {
            width: 3,
            height: 1,
            origin: (0, 0),
            components: [(4, [0, 7, 15]), (8, [128; 3]), (8, [128; 3])]
                .into_iter()
                .map(|(precision, samples)| crate::ComponentPlane {
                    width: 3,
                    height: 1,
                    sampling: (1, 1),
                    signed: false,
                    precision,
                    samples: samples.to_vec(),
                })
                .collect(),
        };
        let mut stream = Vec::new();
        let options = Jpeg2kOptions {
            num_decomp_levels: 0,
            ..Default::default()
        };
        crate::encode_planar(&image, &options, &mut stream).unwrap();
        for (space, expected) in [
            (16, [[0, 128, 128], [119, 128, 128], [255, 128, 128]]),
            (18, [[0; 3], [119; 3], [255; 3]]),
        ] {
            let mut header = Vec::new();
            append(
                &mut header,
                b"ihdr",
                &[0, 0, 0, 1, 0, 0, 0, 3, 0, 3, 255, 7, 0, 0],
            );
            append(&mut header, b"bpcc", &[3, 7, 7]);
            append(&mut header, b"colr", &[1, 0, 0, 0, 0, 0, space]);
            let mut bytes = SIGNATURE.to_vec();
            append(&mut bytes, b"ftyp", b"jp2 \0\0\0\0jp2 ");
            append(&mut bytes, b"jp2h", &header);
            append(&mut bytes, b"jp2c", &stream);
            let color = if space == 16 {
                Jp2ColorSpace::Srgb
            } else {
                Jp2ColorSpace::Sycc
            };
            let mut encoded = Vec::new();
            encode_jp2_planar(&image, color, &options, &mut encoded).unwrap();
            assert_eq!(encoded, bytes);
            assert_eq!(decode_planar(&bytes, Default::default()).unwrap(), image);
            assert_eq!(
                decode_rgb(&bytes, 3, 1, Default::default()).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn wide_gray_alpha_and_invalid_layouts() {
        let mut image = PlanarImage {
            width: 2,
            height: 1,
            origin: (3, 1),
            components: vec![crate::ComponentPlane {
                width: 2,
                height: 1,
                precision: 32,
                signed: false,
                sampling: (1, 1),
                samples: vec![u32::MAX, 0],
            }],
        };
        let options = Jpeg2kOptions {
            num_decomp_levels: 0,
            ..Default::default()
        };
        let mut bytes = Vec::new();
        encode_jp2_planar32(&image, Jp2ColorSpace::Gray, &options, &mut bytes).unwrap();
        assert_eq!(
            decode_rgb32(&bytes, 2, 1, Default::default()).unwrap(),
            [[u32::MAX; 3], [0; 3]]
        );
        let mut header = split(&bytes).unwrap().header;
        let (_, ihdr) = next_box(header.as_mut().unwrap()).unwrap();
        assert_eq!(ihdr[10], 31);
        assert_eq!(next_box(header.as_mut().unwrap()).unwrap().0, *b"colr");
        assert_eq!(header, Some(&[][..]));
        image.components.push(crate::ComponentPlane {
            width: 2,
            height: 1,
            precision: 2,
            signed: false,
            sampling: (1, 1),
            samples: vec![1, 3],
        });
        bytes.clear();
        encode_jp2_planar32(&image, Jp2ColorSpace::Gray, &options, &mut bytes).unwrap();
        assert_eq!(
            crate::decode_planar32(&bytes, Default::default()).unwrap(),
            image
        );
        assert_eq!(
            crate::decode_rgba32(&bytes, 2, 1, Default::default()).unwrap(),
            [
                [u32::MAX, u32::MAX, u32::MAX, u32::MAX / 3],
                [0, 0, 0, u32::MAX]
            ]
        );
        bytes.clear();
        for color in [
            Jp2ColorSpace::Srgb,
            Jp2ColorSpace::Sycc,
            Jp2ColorSpace::RestrictedIcc(&[]),
        ] {
            assert!(encode_jp2_planar32(&image, color, &options, &mut bytes).is_err());
        }
        // Positive 3 is outside the signed two-bit range.
        image.components[1].signed = true;
        assert!(encode_jp2_planar32(&image, Jp2ColorSpace::Gray, &options, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }

    #[test]
    fn palette_and_direct_channels_have_independent_depths() {
        // Red comes directly from the 8-bit index, green from column 1
        // (12 bits), blue from column 0 (4 bits). The last index clamps.
        let bytes = indexed(
            &[0, 2, 2, 3, 11, 15, 0, 0, 7, 0x08, 0x01],
            &[0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 0],
        );
        assert_eq!(
            decode_rgb(&bytes, 3, 1, Default::default()).unwrap(),
            [[0, 0, 4095], [16, 2049, 1911], [4095, 2049, 1911]]
        );
        let bad = indexed(&[0, 1, 1, 7, 128], MAP);
        assert!(decode_rgb(&bad, 3, 1, Default::default()).is_err());
    }

    #[test]
    fn mixed_palette_depths_and_premultiplied_opacity() {
        let mut bytes = indexed(
            &[0, 2, 4, 3, 5, 7, 1, 0, 0, 0, 0, 5, 21, 85, 2],
            &[0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2, 0, 0, 1, 3],
        );
        let end = bytes.windows(4).position(|x| x == b"jp2c").unwrap() - 4;
        let tail = bytes.split_off(end);
        append(
            &mut bytes,
            b"cdef",
            &[
                0, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 2, 0, 2, 0, 0, 0, 3, 0, 3, 0, 2, 0, 0,
            ],
        );
        let length = (bytes.len() - SIGNATURE.len()) as u32;
        bytes[12..16].copy_from_slice(&length.to_be_bytes());
        bytes.extend(tail);
        assert_eq!(
            crate::decode_rgba(&bytes, 3, 1, Default::default()).unwrap(),
            [[0; 4], [128, 128, 128, 170], [128, 128, 128, 170]]
        );
        let max = (1i64 << 38) - 1;
        assert_eq!(scale(max - 1, max, max, Some((max - 1, max))), max);
        assert_eq!(scale(max, max, max, Some((1, max))), max);
    }

    #[test]
    fn invalid_palette_or_mapping_is_rejected() {
        for len in 0..TABLE.len() {
            assert!(decode_rgb(&indexed(&TABLE[..len], MAP), 0, 0, Default::default()).is_err());
        }
        for (offset, value) in [(1, 1), (2, 2), (3, 3)] {
            let mut bad = MAP.to_vec();
            bad[offset] = value;
            assert!(decode_rgb(&indexed(TABLE, &bad), 0, 0, Default::default()).is_err());
        }
        let mut data = indexed(TABLE, MAP);
        data[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode_rgb(&data, 0, 0, Default::default()).is_err());
    }

    #[test]
    fn channel_associations_must_be_a_permutation() {
        let mut defs = [0, 3, 0, 0, 0, 0, 0, 3, 0, 1, 0, 0, 0, 2, 0, 2, 0, 0, 0, 1];
        let order = |defs| {
            Header {
                definitions: Some(defs),
                ..Default::default()
            }
            .order(3, 3)
        };
        assert_eq!(order(&defs).unwrap().rgb, [2, 1, 0]);
        defs[19] = 2;
        assert!(Header {
            definitions: Some(&defs),
            ..Default::default()
        }
        .order(3, 3)
        .is_err());
    }
    #[test]
    fn palette_alpha_scales_and_counts_toward_limit() {
        let bytes = indexed(
            &[0, 2, 4, 7, 7, 7, 1, 1, 2, 3, 0, 10, 20, 30, 2],
            &[0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2, 0, 0, 1, 3],
        );
        let opts = DecodeOptions::default();
        assert_eq!(
            crate::decode_rgba(&bytes, 3, 1, opts).unwrap(),
            [[1, 2, 3, 0], [10, 20, 30, 170], [10, 20, 30, 170]]
        );
        let limited = DecodeOptions {
            max_samples: Some(11),
            ..opts
        };
        assert!(crate::decode_rgba(&bytes, 3, 1, limited).is_err());
        let opaque = indexed(TABLE, MAP);
        assert_eq!(
            crate::decode_rgba(&opaque, 0, 0, opts).unwrap()[0],
            [3, 1, 2, 4095]
        );
    }

    #[test]
    fn reordered_and_premultiplied_channels() {
        let opts = Jpeg2kOptions {
            precision: 8,
            num_decomp_levels: 0,
            ..Default::default()
        };
        let mut bytes = Vec::new();
        crate::encode_jp2_rgba(&[[85, 10, 20, 30], [0, 0, 0, 0]], 2, 1, &opts, &mut bytes).unwrap();
        let start = bytes.windows(4).position(|k| k == b"cdef").unwrap() + 6;
        let defs = &mut bytes[start..start + 24];
        for (entry, fields) in
            defs.chunks_exact_mut(6)
                .zip([[0, 2, 0], [1, 0, 3], [2, 0, 2], [3, 0, 1]])
        {
            entry.copy_from_slice(&[0, fields[0], 0, fields[1], 0, fields[2]]);
        }
        assert_eq!(
            crate::decode_rgba(&bytes, 2, 1, Default::default()).unwrap(),
            [[90, 60, 30, 85], [0; 4]]
        );
        bytes[start + 9] = 1;
        assert!(crate::decode_rgba(&bytes, 2, 1, Default::default()).is_err());
    }

    #[test]
    fn wide_rgba_roundtrip() {
        let mut opts = Jpeg2kOptions {
            precision: 32,
            num_decomp_levels: 0,
            ..Default::default()
        };
        let src = [[u32::MAX, 2, 3, 1], [0, 123, 456, u32::MAX]];
        let mut bytes = Vec::new();
        crate::encode_jp2_rgba32(&src, 2, 1, &opts, &mut bytes).unwrap();
        assert_eq!(
            crate::decode_rgba32(&bytes, 2, 1, Default::default()).unwrap(),
            src
        );
        opts.precision = 38;
        let mut src = [[(1u64 << 38) - 1, 2, 3, 1], [1, 123, 456, (1u64 << 38) - 1]];
        bytes.clear();
        crate::encode_jp2_rgba64(&src, 2, 1, &opts, &mut bytes).unwrap();
        assert_eq!(
            crate::decode_rgba64(&bytes, 2, 1, Default::default()).unwrap(),
            src
        );
        bytes.clear();
        // At zero decomposition, zero centers to -2^37, beyond the
        // largest magnitude the reversible QCD can signal.
        src[0][3] = 0;
        assert!(crate::encode_jp2_rgba64(&src, 2, 1, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
        src[0][3] = 1;
        opts.signed = true;
        assert!(crate::encode_jp2_rgba64(&src, 2, 1, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}
