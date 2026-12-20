use super::{CodecError, Profile};

impl Profile {
    /// Encode an IMF frame at an integer frame rate (frames per second).
    ///
    /// A zero main level or sublevel leaves its respective sample or bit
    /// rate unrestricted. A positive frame rate is required. The whole
    /// codestream must fit one frame's bit budget. The encoder rejects
    /// oversized frames without changing quantization or truncating data.
    pub fn encode_imf(
        &self,
        pixels: &[[u16; 3]],
        width: u32,
        height: u32,
        main_level: u8,
        sub_level: u8,
        frame_rate: u32,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_imf_rational(
            pixels,
            width,
            height,
            main_level,
            sub_level,
            (frame_rate, 1),
        )
    }

    /// Like [Self::encode_imf] with exact (frames, seconds) timing.
    /// Both values must be positive, e.g. `(30000, 1001)`.
    pub fn encode_imf_rational(
        &self,
        pixels: &[[u16; 3]],
        width: u32,
        height: u32,
        main_level: u8,
        sub_level: u8,
        frame_rate: (u32, u32),
    ) -> Result<Vec<u8>, CodecError> {
        let samples = pixels.len() as u64 * 3;
        self.with_levels(samples, main_level, sub_level, frame_rate, || {
            self.encode(pixels, width, height)
        })
    }

    /// Encode one to three unsigned native planes without a color transform.
    /// The first plane is full resolution. Remaining planes share horizontal
    /// sampling of one or two and all planes use vertical sampling of one.
    /// Each precision must be 8 through 16 bits. Rate checks count stored samples.
    pub fn encode_imf_planar(
        &self,
        image: &crate::PlanarImage,
        main_level: u8,
        sub_level: u8,
        frame_rate: u32,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_imf_planar_rational(image, main_level, sub_level, (frame_rate, 1))
    }

    /// Like [Self::encode_imf_planar] with exact (frames, seconds) timing.
    /// Both values must be positive, e.g. `(30000, 1001)`.
    pub fn encode_imf_planar_rational(
        &self,
        image: &crate::PlanarImage,
        main_level: u8,
        sub_level: u8,
        frame_rate: (u32, u32),
    ) -> Result<Vec<u8>, CodecError> {
        let planes = &image.components;
        if image.origin != (0, 0)
            || !(1..=3).contains(&planes.len())
            || planes[0].sampling != (1, 1)
            || planes
                .iter()
                .any(|p| p.signed || !(8..=16).contains(&p.precision))
            || planes[1..]
                .iter()
                .any(|p| !matches!(p.sampling, (1 | 2, 1)) || p.sampling != planes[1].sampling)
        {
            return Err(CodecError::InvalidData("invalid IMF plane layout".into()));
        }
        let samples = planes.iter().map(|p| p.samples.len() as u64).sum();
        self.with_levels(samples, main_level, sub_level, frame_rate, || {
            // Use one common scalar step table based on the widest input.
            let precision = planes.iter().map(|p| p.precision).max().unwrap();
            let (mut options, rsiz) = self.options(image.width, image.height, precision)?;
            options.multi_component_transform = false;
            let mut data = Vec::new();
            crate::encode_planar(image, &options, &mut data)?;
            super::stamp_profile(&mut data, rsiz, planes.len() as u8)?;
            Ok(data)
        })
    }

    fn with_levels(
        &self,
        samples: u64,
        main_level: u8,
        sub_level: u8,
        (frames, seconds): (u32, u32),
        encode: impl FnOnce() -> Result<Vec<u8>, CodecError>,
    ) -> Result<Vec<u8>, CodecError> {
        // OpenJPEG 2.5.4 openjpeg.h OPJ_IMF_MAINLEVEL_*_MSAMPLESEC
        // and j2k.c tabMaxSubLevelFromMainLevel (Table A.53).
        const LEVELS: [(u64, u8); 12] = [
            (0, 9),
            (65, 1),
            (130, 1),
            (195, 1),
            (260, 2),
            (520, 3),
            (1200, 4),
            (2400, 5),
            (4800, 6),
            (9600, 7),
            (19200, 8),
            (38400, 9),
        ];
        if !matches!(
            self,
            Self::Imf2K { .. } | Self::Imf4K { .. } | Self::Imf8K { .. }
        ) {
            return Err(CodecError::InvalidData("expected an IMF profile".into()));
        }
        let &(rate, max_sub) = LEVELS
            .get(usize::from(main_level))
            .ok_or_else(|| CodecError::InvalidData("invalid IMF main level".into()))?;
        if sub_level > max_sub || frames == 0 || seconds == 0 {
            return Err(CodecError::InvalidData(
                "invalid IMF sublevel or frame rate".into(),
            ));
        }
        let frames = u128::from(frames);
        let seconds = u128::from(seconds);
        if rate != 0 && u128::from(samples) * frames > u128::from(rate) * 1_000_000 * seconds {
            return Err(CodecError::InvalidData("IMF sample rate exceeded".into()));
        }
        let mut data = encode()?;
        if sub_level != 0 {
            // OPJ_IMF_SUBLEVEL_*_MBITSSEC starts at 200 and doubles.
            let bits_per_second = 200_000_000u128 << (sub_level - 1);
            if data.len() as u128 * 8 * frames > bits_per_second * seconds {
                return Err(CodecError::InvalidData("IMF bit rate exceeded".into()));
            }
        }
        // Profile::encode emits a raw SIZ with both level nibbles zero.
        data[7] = sub_level << 4 | main_level;
        Ok(data)
    }
}
