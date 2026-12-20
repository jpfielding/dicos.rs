//! OpenJPEG-style and OpenJPH-style raw frame presets. These are not conformance checks.
//! Packed input is 12-bit. Planar IMF input supports unsigned 8–16-bit samples.
//! HT sequences support cumulative byte limits. No cinema XYZ conversion or container metadata.

use crate::{
    encode_rgb, CodecError, Jpeg2kOptions, ProgressionChange, ProgressionOrder::Cprl, Quantization,
    QuantizationStep, TileParts,
};

#[derive(Clone, Copy, Debug)]
pub enum Profile {
    Cinema2K24,
    Cinema2K48,
    Cinema4K24,
    /// Single tile, unrestricted main level and sublevel (both zero).
    Imf2K {
        reversible: bool,
    },
    Imf4K {
        reversible: bool,
    },
    Imf8K {
        reversible: bool,
    },
}

impl Profile {
    /// Encode a single frame. Cinema checks both the codestream budget and
    /// the combined tile-part payloads of each transformed component.
    pub fn encode(
        self,
        pixels: &[[u16; 3]],
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, CodecError> {
        let (options, rsiz) = self.options(width, height, 12)?;
        use Profile::*;
        let mut data = Vec::new();
        encode_rgb(pixels, width, height, &options, &mut data)?;
        if matches!(self, Cinema2K24 | Cinema2K48 | Cinema4K24) {
            let lengths = crate::codestream::single_tile_lengths(&data)?;
            self.check_cinema_budget(data.len(), &lengths)?;
        }
        stamp_profile(&mut data, rsiz, 3)?;
        Ok(data)
    }

    /// Encode a Cinema frame within both the requested byte ceiling and
    /// the preset frame and component limits. Try the preset first, then
    /// search scalar quantization steps as in [crate::rate::select].
    pub fn encode_cinema(
        self,
        pixels: &[[u16; 3]],
        width: u32,
        height: u32,
        target_bytes: usize,
    ) -> Result<Vec<u8>, CodecError> {
        if !matches!(self, Self::Cinema2K24 | Self::Cinema2K48 | Self::Cinema4K24) {
            return Err(CodecError::InvalidData("expected a Cinema profile".into()));
        }
        let (options, rsiz) = self.options(width, height, 12)?;
        let result = crate::rate::select_fit(&options, false, |opts, bytes| {
            encode_rgb(pixels, width, height, opts, bytes)?;
            if bytes.len() > target_bytes {
                return Ok(false);
            }
            let parts = crate::codestream::single_tile_lengths(bytes)?;
            Ok(self.check_cinema_budget(bytes.len(), &parts).is_ok())
        })?;
        let mut bytes = result.bytes;
        stamp_profile(&mut bytes, rsiz, 3)?;
        Ok(bytes)
    }

    fn options(
        self,
        width: u32,
        height: u32,
        precision: u8,
    ) -> Result<(Jpeg2kOptions, u16), CodecError> {
        use Profile::*;
        let (rsiz, scale, reversible): (u16, u32, bool) = match self {
            Cinema2K24 | Cinema2K48 => (3, 1, false),
            Cinema4K24 => (4, 2, false),
            Imf2K { reversible } => (0x400, 1, reversible),
            Imf4K { reversible } => (0x500, 2, reversible),
            Imf8K { reversible } => (0x600, 4, reversible),
        };
        if !(32..=2048 * scale).contains(&width) || !(32..=1080 * scale).contains(&height) {
            return Err(CodecError::InvalidData(
                "frame outside preset dimensions for five decompositions".into(),
            ));
        }
        let mut precinct_exponents = vec![(8, 8); 6];
        precinct_exponents[0] = (7, 7);
        let mut options = Jpeg2kOptions {
            precision,
            num_decomp_levels: 5,
            cb_width_exp: 5,
            cb_height_exp: 5,
            multi_component_transform: true,
            progression: Cprl,
            tile_parts: TileParts::Component,
            tlm: true,
            precinct_exponents,
            guard_bits: Some(if rsiz == 3 { 1 } else { 2 }),
            ..Default::default()
        };
        if !reversible {
            // QCD words from opj_compress -cinema2K 24, 12-bit input, six resolutions.
            let words: [u16; 16] = [
                0x9720, 0x96f0, 0x96f0, 0x96c0, 0x8f00, 0x8f00, 0x8ee0, 0x8750, 0x8750, 0x8768,
                0x7005, 0x7005, 0x7047, 0x77d3, 0x77d3, 0x7762,
            ];
            options.quantization = Quantization::ScalarExpounded(
                words
                    .into_iter()
                    .map(|word| QuantizationStep {
                        exponent: (word >> 11) as u8 + precision - 12,
                        mantissa: word & 2047,
                    })
                    .collect(),
            );
        }
        if matches!(self, Cinema4K24) {
            options.progression_changes = [0..5, 5..6]
                .into_iter()
                .map(|resolutions| ProgressionChange {
                    resolutions,
                    components: 0..3,
                    layer_end: 1,
                    order: Cprl,
                })
                .collect();
        }
        Ok((options, rsiz + if reversible { 0x300 } else { 0 }))
    }

    fn check_cinema_budget(self, bytes: usize, parts: &[usize]) -> Result<(), CodecError> {
        let (frame_limit, component_limit, count) = match self {
            Self::Cinema2K48 => (651_041, 520_833, 3),
            Self::Cinema2K24 => (1_302_083, 1_041_666, 3),
            Self::Cinema4K24 => (1_302_083, 1_041_666, 6),
            _ => unreachable!(),
        };
        if bytes > frame_limit || parts.len() != count {
            return Err(CodecError::InvalidData(
                "invalid Cinema frame size or part count".into(),
            ));
        }
        // Each CPRL progression volume emits one tile-part per component.
        // The fixed SOT and SOD markers account for 14 bytes per part.
        let mut components = [0; 3];
        for (i, &length) in parts.iter().enumerate() {
            components[i % 3] += length - 14;
        }
        if components.into_iter().any(|n| n > component_limit) {
            return Err(CodecError::InvalidData(
                "Cinema component exceeds byte budget".into(),
            ));
        }
        Ok(())
    }
}

// The ordinary writer emits a raw SOC and SIZ. Never overwrite extension flags.
fn stamp_profile(data: &mut [u8], rsiz: u16, components: u8) -> Result<(), CodecError> {
    if !data.starts_with(&[255, 79, 255, 81, 0, 38 + 3 * components, 0, 0]) {
        return Err(CodecError::InvalidData("unexpected profile SIZ".into()));
    }
    data[6..8].copy_from_slice(&rsiz.to_be_bytes());
    Ok(())
}

#[cfg(feature = "htj2k")]
mod ht;
#[cfg(feature = "htj2k")]
pub use ht::{HtProfile, HtSequence};

mod imf;

#[test]
fn cinema_budgets() {
    use Profile::*;
    for (profile, limit, component) in [
        (Cinema2K24, 1_302_083, 1_041_666),
        (Cinema2K48, 651_041, 520_833),
    ] {
        let lengths = [component + 14, 100, 100];
        assert!(profile.check_cinema_budget(limit, &lengths).is_ok());
        assert!(profile.check_cinema_budget(limit + 1, &lengths).is_err());
        assert!(profile
            .check_cinema_budget(limit, &[component + 15, 100, 100])
            .is_err());
    }
    let mut parts = [520_847, 100, 100, 520_847, 100, 100];
    assert!(Cinema4K24.check_cinema_budget(1_100_000, &parts).is_ok());
    parts[3] += 1;
    assert!(Cinema4K24.check_cinema_budget(1_100_000, &parts).is_err());
}
