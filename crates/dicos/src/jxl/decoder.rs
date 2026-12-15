//! Standalone JPEG XL presentation. Dataset frames have stricter layout rules.
use super::{backend, prepare_render, read_image, JxlImage, LIMIT};
use crate::{img::Image, CodecError};

pub use jxl_oxide::image::{
    BitDepth as JpegXlBitDepth, ExtraChannelInfo as JpegXlExtraChannel,
    ExtraChannelType as JpegXlExtraChannelType,
};

// jxl-image 0.13 rebiases exponent zero as a normal exponent when
// the source exponent is narrower than binary32. Probe the actual
// conversion so a corrected backend needs no adjustment.
fn zero_bias(depth: JpegXlBitDepth) -> f32 {
    match depth {
        JpegXlBitDepth::FloatSample { .. } => depth.parse_integer_sample(0),
        _ => 0.0,
    }
}

/// Timing of a JPEG XL animation. A tick lasts denominator / numerator seconds.
/// Encoders write a standalone lossless Level 10 file of up to 512 MiB.
/// Supply equally sized frames in display order. Only the last duration may be zero.
///
/// ```
/// use dicos::{JpegXlAnimation, JpegXlDecoder, RgbImage};
///
/// let timing = JpegXlAnimation {
///     ticks_per_second_numerator: 30_000,
///     ticks_per_second_denominator: 1001,
///     loop_count: 0,
/// };
/// let red = RgbImage::new(32, 16, [255, 0, 0]);
/// let blue = RgbImage::new(32, 16, [0, 0, 255]);
/// let bytes = timing.encode_rgb(&[(&red, 1), (&blue, 2)], 8)?;
/// let decoder = JpegXlDecoder::new(&bytes)?;
/// assert_eq!(decoder.animation(), Some(timing));
/// assert_eq!(decoder.duration_ticks(1), Some(2));
/// # Ok::<(), dicos::CodecError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegXlAnimation {
    /// Numerator from 1 through 2³⁰.
    pub ticks_per_second_numerator: u32,
    /// Denominator from 1 through 1024.
    pub ticks_per_second_denominator: u32,
    /// Zero means repeat indefinitely.
    pub loop_count: u32,
}

/// Metadata for one displayed JPEG XL frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JpegXlFrameInfo<'a> {
    /// Display duration in animation ticks. Zero for a still.
    pub duration_ticks: u32,
    /// UTF-8 frame name, empty if unnamed. Maximum 1,071 bytes.
    pub name: &'a str,
    /// Packed SMPTE timecode (0xHHMMSSFF), or zero when unspecified.
    pub timecode: u32,
}

impl From<u32> for JpegXlFrameInfo<'_> {
    fn from(duration_ticks: u32) -> Self {
        Self {
            duration_ticks,
            ..Self::default()
        }
    }
}

// malmal-jxl-render 0.12.4 attempts to truncate three base color planes
// to four after a YCbCr transform with an identity CMYK profile. Use its
// CMS hook to keep CMY in the base planes and K as an extra channel.
// The renderer complements all four channels before invoking this hook.
struct PreserveCmyk;
type CmsError = Box<dyn std::error::Error + Send + Sync>;

impl jxl_oxide::ColorManagementSystem for PreserveCmyk {
    fn prepare_transform(
        &self,
        from: &[u8],
        _: &[u8],
        _: jxl_oxide::RenderingIntent,
    ) -> Result<Box<dyn jxl_oxide::PreparedTransform>, CmsError> {
        if from.get(16..20) != Some(b"CMYK") {
            return Err("expected CMYK input".into());
        }
        Ok(Box::new(Self))
    }
}

impl jxl_oxide::PreparedTransform for PreserveCmyk {
    fn num_input_channels(&self) -> usize {
        4
    }
    fn num_output_channels(&self) -> usize {
        3
    }
    fn transform(&self, channels: &mut [&mut [f32]]) -> Result<(), CmsError> {
        if channels.len() != 4 {
            return Err("expected four CMYK planes".into());
        }
        for channel in channels {
            for value in channel.iter_mut() {
                *value = 1.0 - *value;
            }
        }
        Ok(())
    }
}

/// A standalone JPEG XL codestream or container, including animated images.
/// DICOM datasets use the separate single-frame readers on [`crate::Dataset`].
///
/// The current renderer can interpolate incorrect values when a subsampled
/// extra channel is one sample wide or tall before upsampling. This affects
/// planar output and any RGBA output using that channel. Use
/// [Self::new_checked] to reject layouts with known rendering risks.
pub struct JpegXlDecoder {
    image: JxlImage,
    cmyk: bool,
}

impl JpegXlDecoder {
    /// Parse a complete standalone image with any declared extra channels.
    /// Tracked decoder allocations and each RGBA output have separate 512 MiB limits.
    pub fn new(data: &[u8]) -> Result<Self, CodecError> {
        let mut image = read_image(data)?;
        let pixels = u64::from(image.width()) * u64::from(image.height());
        if pixels == 0 || pixels > (LIMIT / size_of::<[f32; 4]>()) as u64 {
            return Err(CodecError::InvalidData(
                "JPEG XL RGBA size limit exceeded".into(),
            ));
        }
        prepare_render(&mut image)?;
        let cmyk = image.pixel_format().has_black();
        if cmyk
            && (0..image.num_loaded_keyframes())
                .any(|i| image.frame_header(i).is_some_and(|h| h.do_ycbcr))
        {
            image.set_cms(PreserveCmyk);
            // Linear transfer ensures no extra transfer function is applied
            // after the hook. Keep reporting the original device profile.
            image.request_color_encoding(jxl_oxide::EnumColourEncoding::srgb_linear(
                jxl_oxide::RenderingIntent::Relative,
            ));
        }
        Ok(Self { image, cmyk })
    }

    /// Parse and reject known renderer hazards before returning any pixels.
    ///
    /// This checks every frame, including hidden reference layers. It is
    /// conservative even for constant planes and for layers that later frames
    /// overwrite. [Self::new] remains available for metadata inspection and
    /// applications that can tolerate these layouts.
    pub fn new_checked(data: &[u8]) -> Result<Self, CodecError> {
        use jxl_oxide::frame::BlendMode::Replace;
        let decoder = Self::new(data)?;
        let canvas = &decoder.image.image_header().size;
        for index in 0..decoder.image.num_loaded_frames() {
            let frame = decoder
                .image
                .frame(index)
                .ok_or_else(super::invalid)?
                .header();
            let narrow = |factor| {
                factor > 1 && (frame.sample_width(factor) == 1 || frame.sample_height(factor) == 1)
            };
            if narrow(frame.upsampling)
                || decoder
                    .extra_channels()
                    .iter()
                    .zip(&frame.ec_upsampling)
                    .any(|(ec, &up)| narrow(up.checked_shl(ec.dim_shift).unwrap_or(u32::MAX)))
            {
                return Err(CodecError::Unsupported(format!(
                    "JPEG XL frame {index} has a subsampled plane one sample wide or tall"
                )));
            }
            // The backend uses the color blend mode to decide whether *all*
            // extra-channel source fields are present on full-canvas layers.
            let full = frame.x0 <= 0
                && frame.y0 <= 0
                && i64::from(frame.x0) + i64::from(frame.width) >= i64::from(canvas.width)
                && i64::from(frame.y0) + i64::from(frame.height) >= i64::from(canvas.height);
            if full
                && frame
                    .ec_blending_info
                    .iter()
                    .any(|extra| (extra.mode == Replace) != (frame.blending_info.mode == Replace))
            {
                return Err(CodecError::Unsupported(format!(
                    "JPEG XL frame {index} mixes replacement with other full-canvas blend modes"
                )));
            }
        }
        Ok(decoder)
    }

    /// Oriented canvas width and height in pixels.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.image.width(), self.image.height())
    }

    /// Number of displayed frames, excluding internal reference frames.
    pub fn frame_count(&self) -> usize {
        self.image.num_loaded_keyframes()
    }

    /// Timing information, or `None` for a still image.
    pub fn animation(&self) -> Option<JpegXlAnimation> {
        self.image
            .image_header()
            .metadata
            .animation
            .as_ref()
            .map(|a| JpegXlAnimation {
                ticks_per_second_numerator: a.tps_numerator,
                ticks_per_second_denominator: a.tps_denominator,
                loop_count: a.num_loops,
            })
    }

    /// Frame duration in animation ticks, or `None` for a missing frame or still.
    pub fn duration_ticks(&self, index: usize) -> Option<u32> {
        self.animation()?;
        Some(self.frame_info(index)?.duration_ticks)
    }

    /// Borrow a displayed frame's metadata without rendering its pixels.
    pub fn frame_info(&self, index: usize) -> Option<JpegXlFrameInfo<'_>> {
        let header = self.image.frame_header(index)?;
        Some(JpegXlFrameInfo {
            duration_ticks: header.duration,
            name: header.name.as_str(),
            timecode: header.timecode,
        })
    }

    /// Whether color samples are premultiplied by alpha, or `None` without alpha.
    pub fn alpha_associated(&self) -> Option<bool> {
        self.extra_channels()
            .iter()
            .find_map(|ec| ec.alpha_associated())
    }

    /// Bit depth of the base color planes.
    pub fn bit_depth(&self) -> JpegXlBitDepth {
        self.image.image_header().metadata.bit_depth
    }

    /// Extra channels in codestream order, including any alpha or black planes.
    pub fn extra_channels(&self) -> &[JpegXlExtraChannel] {
        &self.image.image_header().metadata.ec_info
    }

    /// Render the oriented, composited color planes followed by all
    /// [extra channels](Self::extra_channels) in declaration order.
    /// Grayscale occupies one plane, RGB and CMY occupy three. Black is
    /// an extra channel. Spot colors stay separate from the base colors.
    /// Integer channels are normalized to their nominal ranges without
    /// clipping. Floating-point channels retain their range.
    ///
    /// The renderer can interpolate incorrect values for subsampled extra
    /// channels that are only one sample wide or tall before upsampling.
    pub fn planar_frame(&self, index: usize) -> Result<Vec<Image<f32>>, CodecError> {
        let rendered = self.render(index)?;
        let (w, h) = self.dimensions();
        let channels = rendered.color_channels().len() + self.extra_channels().len();
        // image_planar allocates outside the backend tracker. Account for
        // one extra plane while transferring its borrowed samples to Image.
        if w as usize * h as usize > LIMIT / size_of::<f32>() / (channels + 1) {
            return Err(CodecError::InvalidData(
                "JPEG XL planar size limit exceeded".into(),
            ));
        }
        let planes = rendered.image_planar();
        if planes.len() != channels
            || rendered.extra_channels().1.len() != self.extra_channels().len()
        {
            return Err(super::invalid());
        }
        let colors = rendered.color_channels();
        let depths = std::iter::repeat_n(self.bit_depth(), colors.len())
            .chain(self.extra_channels().iter().map(|ec| ec.bit_depth));
        let grids = colors.iter().chain(rendered.extra_channels().1);
        planes
            .into_iter()
            .zip(depths)
            .zip(grids)
            .map(|((mut plane, depth), grid)| {
                let bias = zero_bias(depth);
                if bias != 0.0 && grid.as_float().is_none() {
                    // Only integer Modular grids use parse_integer_sample
                    // here. Remove the implicit leading one and use the
                    // minimum normal exponent, preserving the sign of zero.
                    for value in plane.buf_mut() {
                        if (bias..2.0 * bias).contains(&value.abs()) {
                            *value = ((value.abs() - bias) * 2.0).copysign(*value);
                        }
                    }
                }
                Image::from_data(w, h, plane.buf().to_vec()).ok_or_else(super::invalid)
            })
            .collect()
    }

    fn render(&self, index: usize) -> Result<jxl_oxide::Render, CodecError> {
        if index >= self.frame_count() {
            return Err(CodecError::InvalidData(
                "JPEG XL frame index out of range".into(),
            ));
        }
        self.image.render_frame(index).map_err(backend)
    }

    /// Original embedded ICC bytes, or None for a predefined color encoding.
    /// The rendered pixels may use a different profile. See [Self::rendered_icc].
    pub fn original_icc(&self) -> Option<&[u8]> {
        self.image.original_icc()
    }

    /// ICC profile describing planar colors, before grayscale replication
    /// or CMYK conversion to sRGB in [Self::rgba_frame].
    pub fn rendered_icc(&self) -> Vec<u8> {
        if self.cmyk {
            if let Some(profile) = self.original_icc() {
                return profile.to_vec();
            }
        }
        self.image.rendered_icc()
    }

    fn composite_spots(&self, planes: &[Image<f32>], output: &mut Image<[f32; 4]>) {
        for (ec, plane) in self.extra_channels().iter().zip(planes) {
            if let JpegXlExtraChannelType::SpotColour {
                red,
                green,
                blue,
                solidity,
            } = ec.ty
            {
                for (pixel, &sample) in output.data_mut().iter_mut().zip(plane.data()) {
                    let mix = sample * solidity;
                    for (v, spot) in pixel.iter_mut().zip([red, green, blue]) {
                        *v = *v * (1.0 - mix) + spot * mix;
                    }
                }
            }
        }
    }

    #[cfg(feature = "icc")]
    fn cmyk_rgba(&self, index: usize) -> Result<Image<[f32; 4]>, CodecError> {
        use rusty_icc::{Intent, Layout, Profile, Transform};
        let icc_error = |source| CodecError::Backend {
            codec: "ICC",
            source: Box::new(source),
        };
        let profile = Profile::new_from_slice(self.original_icc().ok_or_else(super::invalid)?)
            .map_err(icc_error)?;
        let intent = match profile.header.rendering_intent {
            0 => Intent::Perceptual,
            1 => Intent::RelativeColorimetric,
            2 => Intent::Saturation,
            3 => Intent::AbsoluteColorimetric,
            _ => return Err(super::invalid()),
        };
        let transform = Transform::new(
            &profile,
            Layout::Cmyka,
            &Profile::new_srgb(),
            Layout::Rgba,
            intent,
            Default::default(),
        )
        .map_err(icc_error)?;
        let planes = self.planar_frame(index)?;
        let extras = self.extra_channels();
        if planes.len() != extras.len() + 3 {
            return Err(super::invalid());
        }
        let k = extras
            .iter()
            .position(|ec| matches!(ec.ty, JpegXlExtraChannelType::Black))
            .ok_or_else(super::invalid)?;
        let alpha = extras.iter().position(|ec| ec.is_alpha());
        let associated = self.alpha_associated() == Some(true);
        let (w, h) = self.dimensions();
        let mut output = Image::new(w, h, [0.; 4]);
        const CHUNK: usize = 256;
        let mut ink = [[0.0; 5]; CHUNK];
        for (chunk, dest) in output.data_mut().chunks_mut(CHUNK).enumerate() {
            for (j, pixel) in ink[..dest.len()].iter_mut().enumerate() {
                let i = chunk * CHUNK + j;
                let a = alpha.map_or(1.0, |a| planes[3 + a].data()[i]);
                pixel[4] = a;
                // JPEG XL stores inverted ink amounts. Remove association
                // before applying the nonlinear color transform.
                for (v, c) in pixel[..4].iter_mut().zip([0, 1, 2, 3 + k]) {
                    let x = planes[c].data()[i];
                    *v = 1.0 - if associated && a != 0.0 { x / a } else { x };
                }
            }
            transform
                .transform(ink[..dest.len()].as_flattened(), dest.as_flattened_mut())
                .map_err(icc_error)?;
            if associated {
                for px in dest {
                    let a = px[3];
                    for c in &mut px[..3] {
                        *c *= a;
                    }
                }
            }
        }
        self.composite_spots(&planes[3..], &mut output);
        Ok(output)
    }

    /// Render an oriented, composited frame by zero-based display index.
    /// Each integer channel's nominal range maps to 0..=1 without clipping.
    /// Floating-point samples retain their range. Grayscale is replicated across
    /// RGB. The first alpha retains its association and defaults to 1 when
    /// absent. RGB spot colors are composited. With the `icc` feature, CMYK
    /// is converted to sRGB using its embedded profile and rendering intent.
    /// Use [Self::planar_frame] to retain CMYK or separate extra channels.
    ///
    /// Subsampled alpha and spot colors can render incorrectly when their
    /// stored plane is only one sample wide or tall. See [Self::planar_frame].
    pub fn rgba_frame(&self, index: usize) -> Result<Image<[f32; 4]>, CodecError> {
        if self.cmyk {
            #[cfg(feature = "icc")]
            return self.cmyk_rgba(index);
            #[cfg(not(feature = "icc"))]
            return Err(CodecError::Unsupported(
                "use planar_frame for JPEG XL CMYK".into(),
            ));
        }
        if zero_bias(self.bit_depth()) != 0.0
            || self
                .extra_channels()
                .iter()
                .any(|ec| zero_bias(ec.bit_depth) != 0.0)
        {
            // Correct samples before compositing spot colors.
            let planes = self.planar_frame(index)?;
            let colors = planes.len() - self.extra_channels().len();
            if !matches!(colors, 1 | 3) {
                return Err(super::invalid());
            }
            let (w, h) = self.dimensions();
            let mut output = Image::new(w, h, [0.; 4]);
            let alpha = self.extra_channels().iter().position(|ec| ec.is_alpha());
            for (i, pixel) in output.data_mut().iter_mut().enumerate() {
                for c in 0..3 {
                    pixel[c] = planes[c % colors].data()[i];
                }
                pixel[3] = alpha.map_or(1.0, |a| planes[colors + a].data()[i]);
            }
            if colors == 3 {
                self.composite_spots(&planes[colors..], &mut output);
            }
            return Ok(output);
        }
        let rendered = self.render(index)?;
        let mut stream = rendered.stream();
        let (w, h) = self.dimensions();
        let channels = self.image.pixel_format().channels();
        if (stream.width(), stream.height()) != (w, h)
            || stream.channels() as usize != channels
            || !(1..=4).contains(&channels)
        {
            return Err(CodecError::InvalidData(
                "unexpected JPEG XL output layout".into(),
            ));
        }
        let mut output = Image::new(w, h, [0.; 4]);
        let mut scratch = [0f32; 4096];
        for pixels in output.data_mut().chunks_mut(scratch.len() / channels) {
            let buf = &mut scratch[..pixels.len() * channels];
            if stream.write_to_buffer(buf) != buf.len() {
                return Err(CodecError::InvalidData("short JPEG XL frame".into()));
            }
            for (pixel, src) in pixels.iter_mut().zip(buf.chunks_exact(channels)) {
                *pixel = match *src {
                    [v] => [v, v, v, 1.],
                    [v, a] => [v, v, v, a],
                    [r, g, b] => [r, g, b, 1.],
                    [r, g, b, a] => [r, g, b, a],
                    _ => unreachable!(),
                };
            }
        }
        Ok(output)
    }
}
