//! T.800 I.5.3.7 — grid resolution, independent of wavelet decomposition.
use super::{malformed, next_box, split, CodecError, Header};
use crate::bitstream::ByteWriter;
use std::num::NonZeroU16;

/// Exact resolution of one reference-grid axis, in grid points per meter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridDensity {
    pub numerator: NonZeroU16,
    pub denominator: NonZeroU16,
    /// Signed power of ten applied to the fraction.
    pub exponent: i8,
}

impl GridDensity {
    /// Returns None if either part of the fraction is zero.
    pub fn new(numerator: u16, denominator: u16, exponent: i8) -> Option<Self> {
        Some(Self {
            numerator: NonZeroU16::new(numerator)?,
            denominator: NonZeroU16::new(denominator)?,
            exponent,
        })
    }

    pub fn points_per_meter(self) -> f64 {
        f64::from(self.numerator.get()) / f64::from(self.denominator.get())
            * 10f64.powi(i32::from(self.exponent))
    }
}

/// Optional JP2/JPH grid resolutions in [vertical, horizontal] order.
/// Both fields absent means no Resolution box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Jp2Resolution {
    /// Source grid when captured or created (resc).
    pub capture: Option<[GridDensity; 2]>,
    /// Intended grid for display or printing (resd).
    pub default_display: Option<[GridDensity; 2]>,
}

impl Jp2Resolution {
    /// Read file metadata without decoding pixels. Raw codestreams have no boxes.
    pub fn read(data: &[u8]) -> Result<Self, CodecError> {
        let file = split(data)?;
        if file.header.is_none() && !file.stream.starts_with(&[0xff, 0x4f]) {
            return Err(malformed());
        }
        Ok(Header::parse(file.header.unwrap_or_default())?.resolution)
    }

    pub(super) fn parse(mut data: &[u8]) -> Result<Self, CodecError> {
        let mut result = Self::default();
        while !data.is_empty() {
            let (kind, body) = next_box(&mut data)?;
            let slot = match &kind {
                b"resc" => &mut result.capture,
                b"resd" => &mut result.default_display,
                _ => continue,
            };
            if body.len() != 10 || slot.is_some() {
                return Err(malformed());
            }
            let word = |i: usize| u16::from_be_bytes([body[i], body[i + 1]]);
            *slot = Some([
                GridDensity::new(word(0), word(2), body[8] as i8).ok_or_else(malformed)?,
                GridDensity::new(word(4), word(6), body[9] as i8).ok_or_else(malformed)?,
            ]);
        }
        if result == Self::default() {
            return Err(malformed());
        }
        Ok(result)
    }

    pub(super) fn box_len(self) -> u32 {
        match (self.capture, self.default_display) {
            (None, None) => 0,
            (Some(_), Some(_)) => 44,
            _ => 26,
        }
    }

    pub(super) fn write(self, out: &mut ByteWriter) {
        if self.box_len() == 0 {
            return;
        }
        out.write_u32(self.box_len());
        out.write_bytes(b"res ");
        for (kind, axes) in [(b"resc", self.capture), (b"resd", self.default_display)] {
            let Some(axes) = axes else { continue };
            out.write_u32(18);
            out.write_bytes(kind);
            for axis in axes {
                out.write_u16(axis.numerator.get());
                out.write_u16(axis.denominator.get());
            }
            out.write_bytes(&axes.map(|axis| axis.exponent as u8));
        }
    }
}
