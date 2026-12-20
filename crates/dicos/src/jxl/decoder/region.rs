use super::{CodecError, Image, JpegXlDecoder, LIMIT};
use half::f16;
use jxl_oxide::CropInfo;

/// Nonempty rectangle in oriented display pixels, measured from the top left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegXlRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl JpegXlRegion {
    fn check(self, (w, h): (u32, u32)) -> Result<(), CodecError> {
        if self.width == 0
            || self.height == 0
            || self.width > w.saturating_sub(self.x)
            || self.height > h.saturating_sub(self.y)
        {
            return Err(CodecError::InvalidData("invalid JPEG XL region".into()));
        }
        Ok(())
    }

    /// Minimum number of pixels (or single-channel samples) for this region.
    /// The last row needs no padding. This checks layout independently of the canvas.
    pub fn destination_len(self, stride: usize) -> Result<usize, CodecError> {
        let width = self.width as usize;
        if width == 0 || self.height == 0 || stride < width {
            return Err(super::super::invalid());
        }
        stride
            .checked_mul(self.height as usize - 1)
            .and_then(|n| n.checked_add(width))
            .ok_or_else(super::super::invalid)
    }

    fn check_output(self, stride: usize, len: usize) -> Result<(), CodecError> {
        if self.destination_len(stride)? > len {
            return Err(CodecError::InvalidData(
                "JPEG XL output buffer too small".into(),
            ));
        }
        Ok(())
    }

    fn crop<T: Copy>(self, image: Image<T>) -> Result<Image<T>, CodecError> {
        self.check((image.width(), image.height()))?;
        let stride = image.width() as usize;
        let width = self.width as usize;
        let mut data = image.into_data();
        for row in 0..self.height as usize {
            let start = (self.y as usize + row) * stride + self.x as usize;
            data.copy_within(start..start + width, row * width);
        }
        data.truncate(width * self.height as usize);
        data.shrink_to_fit();
        Image::from_data(self.width, self.height, data).ok_or_else(super::super::invalid)
    }
}

impl JpegXlDecoder {
    /// Render an oriented rectangle with the same channel order and precision as
    /// [Self::planar_frame]. This resets the render cache. Layouts needing
    /// full-frame corrections are cropped after those corrections.
    pub fn planar_region(
        &mut self,
        index: usize,
        region: JpegXlRegion,
    ) -> Result<Vec<Image<f32>>, CodecError> {
        let (width, height) = self.dimensions();
        region.check((width, height))?;
        if index >= self.frame_count() {
            return Err(super::super::invalid());
        }
        if !self.direct_render(index) {
            return self
                .planar_frame(index)?
                .into_iter()
                .map(|p| region.crop(p))
                .collect();
        }
        self.image.set_image_region(CropInfo {
            left: region.x,
            top: region.y,
            width: region.width,
            height: region.height,
        });
        let rendered = self.render(index);
        self.image.set_image_region(CropInfo {
            left: 0,
            top: 0,
            width,
            height,
        });
        let rendered = rendered?;
        let channels = rendered.color_channels().len() + self.extra_channels().len();
        if region.width as usize * region.height as usize
            > LIMIT / size_of::<f32>() / (channels + 1)
        {
            return Err(CodecError::InvalidData(
                "JPEG XL planar size limit exceeded".into(),
            ));
        }
        let mut planes = rendered.image_planar();
        if planes.len() != channels {
            return Err(super::super::invalid());
        }
        if self.expanded_gray(rendered.color_channels().len()) {
            planes.drain(1..3);
        }
        planes
            .into_iter()
            .map(|p| {
                Image::from_data(region.width, region.height, p.buf().to_vec())
                    .ok_or_else(super::super::invalid)
            })
            .collect()
    }

    /// Convert a display rectangle using the same profile and alpha rules as
    /// [Self::rgba_frame_with_icc]. CMYK uses full-frame conversion before cropping.
    #[cfg(feature = "icc")]
    pub fn rgba_region_with_icc(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        target_icc: &[u8],
    ) -> Result<Image<[f32; 4]>, CodecError> {
        region.check(self.dimensions())?;
        if self.cmyk {
            return region.crop(self.rgba_frame_with_icc(index, target_icc)?);
        }
        let target = Self::output_profile(target_icc)?;
        let output = self.rgba_region(index, region)?;
        self.convert_rgba(output, &target)
    }

    /// Render an oriented RGBA rectangle. Color conversions and extra channels
    /// that require full-frame rendering use [Self::rgba_frame] before cropping.
    pub fn rgba_region(
        &mut self,
        index: usize,
        region: JpegXlRegion,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        region.check(self.dimensions())?;
        if index >= self.frame_count() {
            return Err(super::super::invalid());
        }
        if !self.direct_render(index) || self.extra_channels().iter().any(|ec| !ec.is_alpha()) {
            return region.crop(self.rgba_frame(index)?);
        }
        let planes = self.planar_region(index, region)?;
        let colors = planes.len() - self.extra_channels().len();
        if !matches!(colors, 1 | 3) {
            return Err(super::super::invalid());
        }
        let mut image = Image::new(region.width, region.height, [1.; 4]);
        for (i, pixel) in image.data_mut().iter_mut().enumerate() {
            for c in 0..3 {
                pixel[c] = planes[c % colors].data()[i];
            }
            if let Some(alpha) = planes.get(colors) {
                pixel[3] = alpha.data()[i];
            }
        }
        Ok(image)
    }
}

impl JpegXlDecoder {
    /// Write oriented floating-point RGBA pixels without clipping.
    /// Stride counts pixels. Row padding is left untouched.
    pub fn rgba_region_into(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        pixels: &mut [[f32; 4]],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_region(index, region, pixels, stride, std::convert::identity)
    }

    /// Write one zero-based extra channel from [Self::planar_region].
    /// Stride counts floating-point samples. Row padding is left untouched.
    pub fn extra_channel_region_into(
        &mut self,
        index: usize,
        channel: usize,
        region: JpegXlRegion,
        pixels: &mut [f32],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_extra(
            index,
            channel,
            region,
            pixels,
            stride,
            std::convert::identity,
        )
    }

    /// Write one extra channel with the layout of [Self::extra_channel_region_into]
    /// and the clipping and rounding rules of [Self::rgba8_region_into].
    pub fn extra_channel8_region_into(
        &mut self,
        index: usize,
        channel: usize,
        region: JpegXlRegion,
        pixels: &mut [u8],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_extra(index, channel, region, pixels, stride, to_u8)
    }

    /// Write one extra channel as unsigned 16-bit samples. Values are
    /// clipped to the unit interval and scaled to 0–65535. NaNs become zero.
    pub fn extra_channel16_region_into(
        &mut self,
        index: usize,
        channel: usize,
        region: JpegXlRegion,
        pixels: &mut [u16],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_extra(index, channel, region, pixels, stride, to_u16)
    }

    /// Write one extra channel as binary16 without clipping to the unit
    /// interval. Stride counts samples. Overflow rounds to signed infinity.
    pub fn extra_channel_f16_region_into(
        &mut self,
        index: usize,
        channel: usize,
        region: JpegXlRegion,
        pixels: &mut [f16],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_extra(index, channel, region, pixels, stride, f16::from_f32)
    }

    fn write_extra<T>(
        &mut self,
        index: usize,
        channel: usize,
        region: JpegXlRegion,
        pixels: &mut [T],
        stride: usize,
        convert: impl Fn(f32) -> T,
    ) -> Result<(), CodecError> {
        let extras = self.extra_channels().len();
        if channel >= extras {
            return Err(super::super::invalid());
        }
        region.check_output(stride, pixels.len())?;
        let planes = self.planar_region(index, region)?;
        let plane = planes
            .iter()
            .rev()
            .nth(extras - 1 - channel)
            .ok_or_else(super::super::invalid)?;
        let width = region.width as usize;
        for (row, src) in pixels
            .chunks_mut(stride)
            .zip(plane.data().chunks_exact(width))
        {
            for (dst, &value) in row.iter_mut().zip(src) {
                *dst = convert(value);
            }
        }
        Ok(())
    }

    /// Write oriented binary16 RGBA without clipping to the unit interval.
    /// Stride counts pixels. Overflow rounds to signed infinity.
    pub fn rgba_f16_region_into(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        pixels: &mut [[f16; 4]],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_region(index, region, pixels, stride, f16::from_f32)
    }

    /// Write an oriented region as 8-bit RGBA. The stride counts pixels.
    /// Values are clipped to [0, 1] and rounded to the nearest sample.
    /// NaNs become zero. Alpha association matches [Self::rgba_region].
    pub fn rgba8_region_into(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        pixels: &mut [[u8; 4]],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_region(index, region, pixels, stride, to_u8)
    }

    /// Write native 16-bit RGBA samples with the layout and clipping rules
    /// of [Self::rgba8_region_into]. Row padding is left untouched.
    pub fn rgba16_region_into(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        pixels: &mut [[u16; 4]],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.write_region(index, region, pixels, stride, to_u16)
    }

    fn write_region<T>(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        pixels: &mut [[T; 4]],
        stride: usize,
        convert: impl Fn(f32) -> T,
    ) -> Result<(), CodecError> {
        region.check(self.dimensions())?;
        let width = region.width as usize;
        region.check_output(stride, pixels.len())?;
        let frame = self.rgba_region(index, region)?;
        for (row, src) in pixels
            .chunks_mut(stride)
            .zip(frame.data().chunks_exact(width))
        {
            for (dst, pixel) in row.iter_mut().zip(src) {
                *dst = pixel.map(&convert);
            }
        }
        Ok(())
    }
}

fn to_u8(value: f32) -> u8 {
    (value * 255.).round() as u8
}

fn to_u16(value: f32) -> u16 {
    (value * 65535.).round() as u16
}
