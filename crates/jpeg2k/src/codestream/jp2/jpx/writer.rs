//! One contiguous codestream per layer, in display order (T.801 Annex M).
use super::{invalid, CodecError, SIGNATURE};
use crate::codestream::parse_codestream;
use std::{collections::BTreeSet, io::Write, time::Duration};

/// One independently encoded layer in a JPX composition.
///
/// Supply a raw JPEG 2000 codestream, with channel order gray, gray-alpha,
/// RGB or RGBA. The last channel of two- and four-channel streams is alpha.
/// Each layer is used once, in slice order. No pixel transcoding is performed.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct JpxLayer<'a> {
    pub codestream: &'a [u8],
    /// Interpret the reconstructed words as binary16 or binary32, according
    /// to each component's precision. All channels must be floating point.
    pub floating_point: bool,
    /// Alpha, when present, multiplies the stored color samples.
    pub premultiplied: bool,
    /// Top-left position on the canvas.
    pub offset: (u32, u32),
    /// Optional destination dimensions after cropping. Defaults to source size.
    pub size: Option<(u32, u32)>,
    /// Optional source rectangle (left, top, width, height).
    pub crop: Option<(u32, u32, u32, u32)>,
    /// Zero combines the layer with the next draw. None pauses indefinitely.
    /// Use whole milliseconds up to u32::MAX.
    pub duration: Option<Duration>,
    /// Keep the displayed frame as the background for the next one.
    pub persist: bool,
}

impl<'a> JpxLayer<'a> {
    /// Create a persistent, zero-duration draw at the origin.
    pub fn new(codestream: &'a [u8]) -> Self {
        Self {
            codestream,
            floating_point: false,
            premultiplied: false,
            offset: (0, 0),
            size: None,
            crop: None,
            duration: Some(Duration::ZERO),
            persist: true,
        }
    }
}

fn length(body: &[u8]) -> Result<[u8; 4], CodecError> {
    let n = u32::try_from(body.len())
        .ok()
        .and_then(|v| v.checked_add(8))
        .ok_or_else(|| CodecError::Unsupported("JPX box exceeds 32-bit length".into()))?;
    Ok(n.to_be_bytes())
}

fn write_box(out: &mut dyn Write, kind: &[u8; 4], body: &[u8]) -> Result<(), CodecError> {
    out.write_all(&length(body)?)?;
    out.write_all(kind)?;
    out.write_all(body)?;
    Ok(())
}

// Each feature is one required term in both masks. The number of possible
// features in this writer is bounded by its fixed set of supported layouts.
fn requirements(flags: BTreeSet<u16>) -> Vec<u8> {
    let width = flags.len().div_ceil(8);
    let mut out = vec![width as u8];
    let mut mask = vec![0; width];
    for i in 0..flags.len() {
        mask[i / 8] |= 128 >> (i % 8);
    }
    out.extend_from_slice(&mask);
    out.extend_from_slice(&mask);
    out.extend_from_slice(&(flags.len() as u16).to_be_bytes());
    for (i, flag) in flags.into_iter().enumerate() {
        out.extend_from_slice(&flag.to_be_bytes());
        mask.fill(0);
        mask[i / 8] = 128 >> (i % 8);
        out.extend_from_slice(&mask);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

impl JpxLayer<'_> {
    fn headers(
        &self,
        out: &mut Vec<u8>,
        flags: &mut BTreeSet<u16>,
    ) -> Result<(u32, u32), CodecError> {
        let stream = self.codestream;
        if !stream.starts_with(&[255, 79, 255, 81]) || !stream.ends_with(&[255, 217]) {
            return Err(invalid());
        }
        length(stream)?;
        let parsed = parse_codestream(stream, 0)?;
        if parsed.high_throughput {
            return Err(CodecError::Unsupported(
                "HT codestream in JPX writer".into(),
            ));
        }
        flags.insert(if stream[6] & 0x80 == 0 { 5 } else { 6 });
        let n = parsed.infos.len();
        if !(1..=4).contains(&n) || self.premultiplied && n % 2 != 0 {
            return Err(invalid());
        }
        let mut header = Vec::new();
        let mut image = Vec::new();
        image.extend_from_slice(&parsed.img_h.to_be_bytes());
        image.extend_from_slice(&parsed.img_w.to_be_bytes());
        image.extend_from_slice(&(n as u16).to_be_bytes());
        let depths: Vec<_> = parsed
            .infos
            .iter()
            .map(|info| (info.precision - 1) | (u8::from(info.signed) << 7))
            .collect();
        let mixed = depths.iter().any(|d| *d != depths[0]);
        image.extend_from_slice(&[if mixed { 255 } else { depths[0] }, 7, 0, 0]);
        write_box(&mut header, b"ihdr", &image)?;
        if mixed {
            write_box(&mut header, b"bpcc", &depths)?;
        }
        write_box(out, b"jpch", &header)?;

        header.clear();
        let mut group = Vec::new();
        let gray = n <= 2;
        flags.insert(if gray { 46 } else { 45 });
        write_box(
            &mut group,
            b"colr",
            &[1, 0, 0, 0, 0, 0, if gray { 17 } else { 16 }],
        )?;
        write_box(&mut header, b"cgrp", &group)?;
        if n % 2 == 0 {
            flags.insert(if self.premultiplied { 10 } else { 9 });
            write_box(&mut header, b"opct", &[u8::from(self.premultiplied)])?;
        }
        if self.floating_point {
            flags.insert(81);
            let mut format = (n as u16).to_be_bytes().to_vec();
            for (i, info) in parsed.infos.iter().enumerate() {
                let bits = match info.precision {
                    16 => 10,
                    32 => 23,
                    _ => return Err(super::unsupported()),
                };
                format.extend_from_slice(&[0, i as u8, 0x40, bits]);
            }
            write_box(&mut header, b"pxfm", &format)?;
        }
        write_box(out, b"jplh", &header)?;
        Ok((parsed.img_w, parsed.img_h))
    }

    fn instruction(
        &self,
        out: &mut Vec<u8>,
        (width, height): (u32, u32),
    ) -> Result<(), CodecError> {
        let (x, y, w, h) = self.crop.unwrap_or((0, 0, width, height));
        let (dw, dh) = self.size.unwrap_or((w, h));
        if w == 0
            || h == 0
            || w > width.saturating_sub(x)
            || h > height.saturating_sub(y)
            || dw == 0
            || dh == 0
        {
            return Err(invalid());
        }
        // One instruction per set allows an exact millisecond tick per draw.
        let (tick, life) = match self.duration {
            None => (1, 0x7fff_ffffu32),
            Some(t) if t.is_zero() && self.persist => (1, 0),
            Some(t) if !t.is_zero() && t.subsec_nanos() % 1_000_000 == 0 => {
                (u32::try_from(t.as_millis()).map_err(|_| invalid())?, 1)
            }
            _ => return Err(invalid()),
        };
        let mut body = vec![0, 0x1b, 0, 0];
        for v in [
            tick,
            self.offset.0,
            self.offset.1,
            dw,
            dh,
            life | (u32::from(self.persist) << 31),
            0,
            x,
            y,
            w,
            h,
        ] {
            body.extend_from_slice(&v.to_be_bytes());
        }
        write_box(out, b"inst", &body)
    }
}

/// Package raw codestreams into a JPX still composition or animation.
/// The canvas starts transparent. Each layer draws with source-over.
/// A zero-duration final draw produces a still. `repetitions` is the number
/// of additional passes (0–254), or None to loop indefinitely.
/// Headers and instructions are checked before writing. Entropy data is copied
/// unchanged and must already be valid.
pub fn encode_jpx(
    layers: &[JpxLayer<'_>],
    width: u32,
    height: u32,
    repetitions: Option<u8>,
    writer: &mut dyn Write,
) -> Result<(), CodecError> {
    if layers.is_empty() || width == 0 || height == 0 || repetitions == Some(255) {
        return Err(invalid());
    }
    let mut flags = BTreeSet::from([12, 17, 20]);
    if layers.len() > 1 {
        flags.insert(2);
    }
    let mut headers = Vec::new();
    let mut comp = Vec::new();
    let mut canvas = height.to_be_bytes().to_vec();
    canvas.extend_from_slice(&width.to_be_bytes());
    canvas.push(repetitions.unwrap_or(255));
    write_box(&mut comp, b"copt", &canvas)?;
    let mut scaled = false;
    let mut animated = false;
    for layer in layers {
        let dims = layer.headers(&mut headers, &mut flags)?;
        layer.instruction(&mut comp, dims)?;
        let source = layer.crop.map(|(_, _, w, h)| (w, h)).unwrap_or(dims);
        scaled |= layer.size.is_some_and(|size| size != source);
        animated |= layer.duration != Some(Duration::ZERO);
    }
    if animated {
        flags.insert(27);
        flags.insert(if layers.iter().all(|l| l.persist) {
            29
        } else {
            30
        });
    } else {
        flags.insert(24);
    }
    flags.insert(if scaled { 33 } else { 31 });
    flags.insert(if flags.contains(&45) && flags.contains(&46) {
        23
    } else {
        22
    });
    if !flags.contains(&9) && !flags.contains(&10) {
        flags.insert(8);
    }
    length(&comp)?;
    writer.write_all(SIGNATURE)?;
    write_box(writer, b"ftyp", b"jpx \0\0\0\0jpx ")?;
    write_box(writer, b"rreq", &requirements(flags))?;
    write_box(writer, b"comp", &comp)?;
    writer.write_all(&headers)?;
    for layer in layers {
        write_box(writer, b"jp2c", layer.codestream)?;
    }
    Ok(())
}
