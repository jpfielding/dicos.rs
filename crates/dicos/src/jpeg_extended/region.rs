use super::{
    jpeg_dimensions, pixels, sample_count_error, standalone_samples, CodecError, ColorSpace,
    DctDecodeOptions, Image,
};

/// Exact rectangle in scaled output pixels, measured from the top left.
/// Unlike coefficient crops, neither edge is rounded to block boundaries.
/// The decoder reads every scan but can retain just the selected blocks
/// and their neighbors. Progressive scans also use one 64-bit significance
/// mask per coded block. Unsupported crops fall back to full reconstruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DctRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DctDecodeOptions {
    pub(super) fn full_region(self, width: u32, height: u32) -> Result<DctRegion, CodecError> {
        jpeg_dimensions(width, height)?;
        super::check_source_pixels(width, height, self.max_pixels)?;
        let scaled = |v: u32| (v * u32::from(self.scale_eighths)).div_ceil(8);
        Ok(DctRegion {
            x: 0,
            y: 0,
            width: scaled(width),
            height: scaled(height),
        })
    }

    /// Decode a scaled [region](DctRegion) of grayscale, RGB or YCbCr JPEG as luma.
    pub fn decode_luma_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<Image<u16>, CodecError> {
        let samples = self.region_samples(
            data,
            width,
            height,
            region,
            super::gray_or_color(data)?.1,
            Some(ColorSpace::Luma),
        )?;
        Image::from_data(region.width, region.height, samples).ok_or_else(sample_count_error)
    }

    /// Decode a grayscale [region](DctRegion) given the original frame dimensions.
    pub fn decode_gray_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<Image<u16>, CodecError> {
        let samples = self.region_samples(data, width, height, region, 1, None)?;
        Image::from_data(region.width, region.height, samples).ok_or_else(sample_count_error)
    }

    /// Decode two independent components in a scaled [region](DctRegion).
    pub fn decode_pair_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<Image<[u16; 2]>, CodecError> {
        let samples = self.region_samples(data, width, height, region, 2, None)?;
        Image::from_data(region.width, region.height, pixels(&samples))
            .ok_or_else(sample_count_error)
    }

    /// Decode an RGB [region](DctRegion), converting YCbCr as needed.
    pub fn decode_rgb_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<Image<[u16; 3]>, CodecError> {
        let samples = self.region_samples(data, width, height, region, 3, Some(ColorSpace::Rgb))?;
        Image::from_data(region.width, region.height, pixels(&samples))
            .ok_or_else(sample_count_error)
    }

    /// Decode a CMYK [region](DctRegion), converting YCCK as needed.
    pub fn decode_cmyk_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<Image<[u16; 4]>, CodecError> {
        let samples =
            self.region_samples(data, width, height, region, 4, Some(ColorSpace::Cmyk))?;
        Image::from_data(region.width, region.height, pixels(&samples))
            .ok_or_else(sample_count_error)
    }

    pub(super) fn rewrite_header(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Option<crate::jpeg_markers::Header> {
        let header = crate::jpeg_markers::read_header(data).ok()?;
        // A coefficient rewrite emits sequential JPEG. Enforce
        // the progressive limit before the original scans disappear.
        if !(1..=16).contains(&self.scale_eighths)
            || !matches!(header.marker, 0xc0..=0xc2 | 0xc9 | 0xca)
            || (matches!(header.marker, 0xc2 | 0xca)
                && super::scans::validate_with_limit(data, header.marker, self.max_scans).is_none())
            || !matches!(header.precision, 8 | 12)
            || (header.marker == 0xc0 && header.precision != 8)
            || (u32::from(header.width), u32::from(header.height)) != (width, height)
        {
            return None;
        }
        Some(header)
    }

    pub(super) fn region_samples(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
        components: u8,
        output: Option<ColorSpace>,
    ) -> Result<Vec<u16>, CodecError> {
        let full = self.full_region(width, height)?;
        if region == full {
            return standalone_samples(data, width, height, components, output, Some(self))
                .map(|(_, _, samples)| samples);
        }
        if region.width == 0
            || region.height == 0
            || region.width > full.width.saturating_sub(region.x)
            || region.height > full.height.saturating_sub(region.y)
        {
            return Err(CodecError::InvalidData("invalid scaled JPEG region".into()));
        }
        let cropped = region.block_crop(data, width, height, components, self);
        let (data, width, height, region) = match &cropped {
            Some((bytes, crop, local)) => (
                bytes.as_slice(),
                u32::from(crop.width),
                u32::from(crop.height),
                *local,
            ),
            None => (data, width, height, region),
        };
        let (w, h, mut samples) =
            standalone_samples(data, width, height, components, output, Some(self))?;
        let n = if output == Some(ColorSpace::Luma) {
            1
        } else {
            usize::from(components)
        };
        let stride = w as usize * n;
        if stride.checked_mul(h as usize) != Some(samples.len()) {
            return Err(sample_count_error());
        }
        let len = region.width as usize * n;
        for row in 0..region.height as usize {
            let start = (region.y as usize + row) * stride + region.x as usize * n;
            samples.copy_within(start..start + len, row * len);
        }
        samples.truncate(len * region.height as usize);
        samples.shrink_to_fit();
        Ok(samples)
    }
}

impl DctRegion {
    // Rewrite only complete iMCUs, retaining a neighbor on every side for
    // fancy upsampling. Whole iMCU offsets keep the scaled sample phase.
    fn block_crop(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        components: u8,
        options: DctDecodeOptions,
    ) -> Option<(Vec<u8>, super::DctCrop, Self)> {
        let scale = options.scale_eighths;
        let header = options.rewrite_header(data, width, height)?;
        if header.components.len() != usize::from(components) {
            return None;
        }
        let axis = |start: u32, size: u32, limit: u32, factor: usize| {
            let source = 8 * factor as u32;
            let scaled = u32::from(scale) * factor as u32;
            let first = (start / scaled).saturating_sub(1);
            let end = ((start + size).div_ceil(scaled) + 1) * source;
            let origin = first * source;
            (
                origin as u16,
                (end.min(limit) - origin) as u16,
                start - first * scaled,
            )
        };
        let (h, v) = super::coefficient_writer::max_factors(&header);
        let (x, crop_width, local_x) = axis(self.x, self.width, width, h);
        let (y, crop_height, local_y) = axis(self.y, self.height, height, v);
        if (crop_width, crop_height) == (header.width, header.height) {
            return None;
        }
        let crop = super::DctCrop {
            x,
            y,
            width: crop_width,
            height: crop_height,
        };
        let bytes = super::DctTransformOptions {
            crop: Some(crop),
            max_pixels: options.max_pixels,
            max_blocks: options.max_blocks,
            markers: super::MarkerCopy::None,
            ..Default::default()
        }
        .apply_with_scan_limit(data, options.max_scans)
        .ok()?;
        Some((
            bytes,
            crop,
            Self {
                x: local_x,
                y: local_y,
                ..self
            },
        ))
    }
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn interior_crop_reconstructs_only_neighboring_blocks() {
    let image = Image::from_data(128, 128, vec![123u16; 128 * 128]).unwrap();
    let bytes = super::DctOptions::new(8, 90)
        .encode_gray(&image, crate::transfer::JPEG_EXTENDED)
        .unwrap();
    let region = DctRegion {
        x: 33,
        y: 34,
        width: 2,
        height: 2,
    };
    let (coded, crop, local) = region
        .block_crop(
            &bytes,
            128,
            128,
            1,
            DctDecodeOptions {
                scale_eighths: 4,
                ..Default::default()
            },
        )
        .unwrap();
    let header = crate::jpeg_markers::read_header(&coded).unwrap();
    assert_eq!((header.width, header.height), (24, 24));
    assert_eq!((crop.x, crop.y), (56, 56));
    assert_eq!((local.x, local.y), (5, 6));
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn crop_keeps_adobe_transform_and_extended_precision() {
    let image = Image::from_data(
        128,
        128,
        (0..16384u16).map(|i| [i % 4096, 3000, 600, 100]).collect(),
    )
    .unwrap();
    let opts = DctDecodeOptions::default();
    for color in [super::CmykColor::Cmyk, super::CmykColor::Ycck420] {
        let mut bytes = super::DctOptions::new(12, 90)
            .encode_cmyk(&image, crate::transfer::JPEG_EXTENDED, color)
            .unwrap();
        let region = DctRegion {
            x: 65,
            y: 63,
            width: 3,
            height: 4,
        };
        let (coded, _, _) = region.block_crop(&bytes, 128, 128, 4, opts).unwrap();
        let header = crate::jpeg_markers::read_header(&coded).unwrap();
        assert_eq!((header.marker, header.precision), (0xc1, 12));
        let adobe = bytes.windows(12).find(|b| b.starts_with(b"Adobe")).unwrap();
        assert!(coded.windows(12).any(|b| b == adobe));
        let full = opts.decode_cmyk(&bytes, 128, 128).unwrap();
        let crop = opts.decode_cmyk_region(&bytes, 128, 128, region).unwrap();
        for y in 0..4 {
            for x in 0..3 {
                assert_eq!(crop.pixel(x, y), full.pixel(region.x + x, region.y + y));
            }
        }
        let sof = super::jpeg_sof_index(&bytes).unwrap();
        bytes[sof + 10] = 0;
        assert!(region.block_crop(&bytes, 128, 128, 4, opts).is_none());
        assert!(opts.decode_cmyk_region(&bytes, 128, 128, region).is_err());
    }
}
