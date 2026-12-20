use crate::{
    encode_planar, CodecError, HtBlockCoding, Jpeg2kOptions, PlanarImage, ProgressionOrder,
    TileParts,
};

/// OpenJPH-style HTJ2K presets for raw frames. These check coding geometry,
/// not sequence rates or conformance levels, and do not stamp a profile in Rsiz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HtProfile {
    /// Up to four unsigned 8–12-bit planes in one or four tiles.
    Broadcast,
    /// Up to three unsigned 8–16-bit planes, at most 8192 by 6224.
    Imf,
}

impl HtProfile {
    fn max_levels(self) -> u8 {
        match self {
            Self::Broadcast => 5,
            Self::Imf => 7,
        }
    }

    /// Reversible HT coding with 32×32 blocks, CPRL progression, TLM and a
    /// tile-part per component. Choose 1–5 decompositions for Broadcast or
    /// 1–7 for IMF. Planar input supplies precision and sampling per component.
    pub fn options(self, levels: u8) -> Result<Jpeg2kOptions, CodecError> {
        if !(1..=self.max_levels()).contains(&levels) {
            return Err(CodecError::InvalidData(
                "invalid HT preset decomposition count".into(),
            ));
        }
        let mut precinct_exponents = vec![(8, 8); usize::from(levels) + 1];
        precinct_exponents[0] = (7, 7);
        Ok(Jpeg2kOptions {
            high_throughput: true,
            num_decomp_levels: levels,
            cb_width_exp: 5,
            cb_height_exp: 5,
            precinct_exponents,
            progression: ProgressionOrder::Cprl,
            tile_parts: TileParts::Component,
            tlm: true,
            ..Default::default()
        })
    }

    /// Encode native planes with zero origins, either full resolution or
    /// horizontal 2:1 subsampling on the second and third planes. Lossy IMF
    /// uses one tile. Reversible IMF also permits square 1024, 2048 or 4096
    /// tiles with at most four, five or six decompositions respectively.
    pub fn encode(
        self,
        image: &PlanarImage,
        options: &Jpeg2kOptions,
    ) -> Result<Vec<u8>, CodecError> {
        let (components, max_bits, max_block) = match self {
            Self::Broadcast => (4, 12, 7),
            Self::Imf => (3, 16, 5),
        };
        if image.width == 0
            || image.height == 0
            || (self == Self::Imf && (image.width > 8192 || image.height > 6224))
            || image.origin != (0, 0)
            || options.image_origin != (0, 0)
            || options.tile_origin != (0, 0)
            || !(1..=components).contains(&image.components.len())
        {
            return Err(CodecError::InvalidData(
                "invalid HT preset image geometry".into(),
            ));
        }
        let subsampled = image.components.get(1).is_some_and(|c| c.sampling.0 == 2);
        for (index, plane) in image.components.iter().enumerate() {
            let step = if subsampled && matches!(index, 1 | 2) {
                2
            } else {
                1
            };
            if plane.signed
                || !(8..=max_bits).contains(&plane.precision)
                || plane.sampling != (step, 1)
            {
                return Err(CodecError::InvalidData(
                    "invalid HT preset precision or sampling".into(),
                ));
            }
        }
        if !options.high_throughput
            || options.ht_block_coding != HtBlockCoding::HtOnly
            || options.progression != ProgressionOrder::Cprl
            || !options.progression_changes.is_empty()
            || !options.tile_progression_changes.is_empty()
            || !options.tlm
            || options.tile_parts != TileParts::Component
            || options.spatial_kernel.is_some()
            || options.has_point_transforms()
        {
            return Err(CodecError::InvalidData(
                "incompatible HT preset coding options".into(),
            ));
        }
        let max_levels = self.tile_levels(image, options)?;
        let default = options.default_coding();
        for style in std::iter::once(&default).chain(options.component_styles().flatten()) {
            if !(1..=max_levels).contains(&style.num_decomp_levels)
                || !(5..=max_block).contains(&style.cb_width_exp)
                || !(5..=max_block).contains(&style.cb_height_exp)
                || style.precinct_exponents.len() != usize::from(style.num_decomp_levels) + 1
                || style.precinct_exponents[0] != (7, 7)
                || style.precinct_exponents[1..].iter().any(|&p| p != (8, 8))
            {
                return Err(CodecError::InvalidData(
                    "invalid HT preset block, precinct or decomposition settings".into(),
                ));
            }
        }
        let mut data = Vec::new();
        encode_planar(image, options, &mut data)?;
        Ok(data)
    }

    fn tile_levels(self, image: &PlanarImage, options: &Jpeg2kOptions) -> Result<u8, CodecError> {
        let extent = |tile, image| if tile == 0 { image } else { tile };
        let w = extent(options.tile_width, image.width);
        let h = extent(options.tile_height, image.height);
        let count = u64::from(image.width.div_ceil(w)) * u64::from(image.height.div_ceil(h));
        if count == 1 || (self == Self::Broadcast && count == 4) {
            return Ok(self.max_levels());
        }
        match (self, options.quantization.is_lossy(), w, h) {
            (Self::Imf, false, 1024, 1024) => Ok(4),
            (Self::Imf, false, 2048, 2048) => Ok(5),
            (Self::Imf, false, 4096, 4096) => Ok(6),
            _ => Err(CodecError::InvalidData(
                "invalid HT preset tile geometry or quantization".into(),
            )),
        }
    }
}

/// Cumulative raw codestream budget for a timed sequence. Every successful
/// prefix fits floor(bits_per_second * elapsed_ticks / (8 * ticks_per_second)).
/// Unspent capacity carries forward without a burst limit. This does not
/// enforce profile levels or account for container overhead.
#[derive(Debug)]
pub struct HtSequence {
    profile: HtProfile,
    bits_per_second: u64,
    units_per_byte: u128,
    credit: u128,
}

impl HtProfile {
    /// Start with zero credit. For 30000/1001 fps use 30000 ticks per
    /// second and a duration of 1001 ticks for each frame.
    pub fn sequence(
        self,
        bits_per_second: u64,
        ticks_per_second: u32,
    ) -> Result<HtSequence, CodecError> {
        if bits_per_second == 0 || ticks_per_second == 0 {
            return Err(CodecError::InvalidData(
                "zero HT bitrate or timebase".into(),
            ));
        }
        Ok(HtSequence {
            profile: self,
            bits_per_second,
            units_per_byte: 8 * u128::from(ticks_per_second),
            credit: 0,
        })
    }
}

impl HtSequence {
    fn available(&self, ticks: u32) -> Result<u128, CodecError> {
        if ticks == 0 {
            return Err(CodecError::InvalidData("zero HT frame duration".into()));
        }
        self.credit
            .checked_add(u128::from(ticks) * u128::from(self.bits_per_second))
            .ok_or_else(|| CodecError::InvalidData("HT sequence credit overflow".into()))
    }

    /// Bytes available for the next frame, including its duration.
    pub fn budget(&self, ticks: u32) -> Result<u128, CodecError> {
        Ok(self.available(ticks)? / self.units_per_byte)
    }

    /// Try the supplied settings first, then allow lossy quantization
    /// according to [crate::rate::select]. Every candidate passes through
    /// [HtProfile::encode], so tiled IMF cannot fall back to lossy coding.
    /// On error no duration or bytes are charged. Retry the same frame
    /// with different settings or duration.
    pub fn encode(
        &mut self,
        image: &PlanarImage,
        options: &Jpeg2kOptions,
        ticks: u32,
    ) -> Result<crate::rate::RateResult, CodecError> {
        let available = self.available(ticks)?;
        let limit = usize::try_from(available / self.units_per_byte).unwrap_or(usize::MAX);
        let mut opts = options.clone();
        opts.precision = image
            .components
            .iter()
            .map(|c| c.precision)
            .max()
            .unwrap_or(0);
        let result = crate::rate::select(&opts, limit, |candidate, out| {
            *out = self.profile.encode(image, candidate)?;
            Ok(())
        })?;
        self.credit = available - result.bytes.len() as u128 * self.units_per_byte;
        Ok(result)
    }
}

#[test]
fn credit_overflow_is_checked() {
    let mut sequence = HtProfile::Imf.sequence(u64::MAX, 1).unwrap();
    assert_eq!(
        sequence.budget(u32::MAX).unwrap(),
        u128::from(u32::MAX) * u128::from(u64::MAX) / 8
    );
    sequence.credit = u128::MAX;
    assert!(sequence.budget(1).is_err());
}
