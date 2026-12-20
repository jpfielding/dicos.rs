//! Standalone JPEG XL presentation. Dataset frames have stricter layout rules.
use jxl_frame::header::BlendingInfo;
mod alpha;
#[cfg(feature = "jpeg-xl-encode")]
mod gain_hdr;
#[cfg(feature = "jpeg-xl-encode")]
mod gain_icc;
#[cfg(feature = "jpeg-xl-encode")]
mod gain_render;
pub use alpha::JpegXlAlphaMode;
#[cfg(feature = "jpeg-xl-encode")]
pub use gain_render::decode_jpeg_xl_gain_map;
mod blend;
mod chroma;
mod epf;
mod gabor;
mod header;
mod hlg;
mod info;
pub use info::{JpegXlHdrType, JpegXlToneMapping};
mod region;
pub use region::JpegXlRegion;
mod matrix;
mod mixed;
mod native_grid;
mod noise;
mod noise_grid;
mod normalize;
mod patch;
mod patch_header;
mod preview_header;
mod singleton;
mod spline;
mod spline_path;
mod xyb;
#[cfg(all(test, feature = "jpeg-xl"))]
use super::read_image;
use super::{backend, gray_hlg, prepare_render, JxlImage, LIMIT};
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

// Remove the implicit leading one and use the minimum normal exponent,
// preserving the sign of zero. Apply before filtering raw Modular samples.
fn correct_zero_bias(value: f32, bias: f32) -> f32 {
    if (bias..2.0 * bias).contains(&value.abs()) {
        ((value.abs() - bias) * 2.0).copysign(value)
    } else {
        value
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
/// Modular canvas replay supports JPEG chroma upsampling, YCbCr and XYB conversion,
/// Gabor and edge-preserving restoration,
/// crops, mixed replacement and subsampled alpha for Over or MulAdd.
/// It corrects mirror padding for 2×, 4× and 8× color and extra channels.
/// Other layouts may interpolate incorrectly when a subsampled channel
/// is one sample wide or tall before upsampling. This affects
/// planar output and any RGBA output using that channel. Use
/// [Self::new_checked] to reject layouts with known rendering risks.
pub struct JpegXlDecoder {
    pub(super) image: JxlImage,
    cmyk: bool,
    xyb_target: Option<jxl_color::EnumColourEncoding>,
    can_repair_singletons: bool,
    replay_canvas: bool,
    #[cfg(feature = "jpeg-xl-reference-decode")]
    reference_hdr: Option<Box<[u8]>>,
    frame_blends: Vec<Vec<BlendingInfo>>,
}

pub(super) fn direct_transfer(target: &jxl_color::EnumColourEncoding) -> bool {
    gray_hlg(target) || matrix::supported(target)
}

#[cfg(feature = "jpeg-xl-reference-decode")]
pub(super) struct Correction {
    pub raw: usize,
    pub visible: usize,
    pub color: bool,
    pub extras: Vec<usize>,
}

impl JpegXlDecoder {
    /// Parse a complete standalone image with any declared extra channels.
    /// Tracked decoder allocations and each RGBA output have separate 512 MiB limits.
    pub fn new(data: &[u8]) -> Result<Self, CodecError> {
        let (mut image, frame_blends) = mixed::read(data, false)?;
        let target = prepare_render(&mut image)?;
        Self::from_prepared(image, frame_blends, target, Some(data))
    }

    pub(super) fn from_prepared(
        mut image: JxlImage,
        frame_blends: Vec<Vec<BlendingInfo>>,
        xyb_target: Option<jxl_color::EnumColourEncoding>,
        source: Option<&[u8]>,
    ) -> Result<Self, CodecError> {
        let pixels = u64::from(image.width()) * u64::from(image.height());
        if pixels == 0 || pixels > (LIMIT / size_of::<[f32; 4]>()) as u64 {
            return Err(CodecError::InvalidData(
                "JPEG XL RGBA size limit exceeded".into(),
            ));
        }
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
        let mut decoder = Self {
            replay_canvas: false,
            #[cfg(feature = "jpeg-xl-reference-decode")]
            reference_hdr: None,
            xyb_target,
            frame_blends,
            can_repair_singletons: Self::independent_frames(&image)
                || Self::replayable_frames(&image),
            image,
            cmyk,
        };
        decoder.replay_canvas = decoder.supports_canvas_replay();
        if !decoder.replay_canvas && decoder.xyb_target.as_ref().is_some_and(direct_transfer) {
            // Only a final independent frame can bypass conversion into the
            // blending space. Animation needs the correct transfer before blending.
            if decoder.independent_still() {
                decoder
                    .image
                    .request_color_encoding(jxl_color::EnumColourEncoding::xyb(
                        jxl_color::RenderingIntent::Perceptual,
                    ));
            } else {
                #[cfg(feature = "jpeg-xl-reference-decode")]
                if let Some(data) = source.filter(|bytes| {
                    bytes.len() <= LIMIT
                        && decoder.image.original_icc().is_none()
                        && decoder.xyb_target.as_ref().is_some_and(|t| {
                            matches!(
                                t.tf,
                                jxl_color::TransferFunction::Pq | jxl_color::TransferFunction::Hlg
                            )
                        })
                }) {
                    decoder.reference_hdr = Some(data.into());
                    return Ok(decoder);
                }
                #[cfg(not(feature = "jpeg-xl-reference-decode"))]
                let _ = source;
                // The native renderer supports PQ with gamut mapping, but its
                // HLG operator requires three planes.
                if decoder.xyb_target.as_ref().is_some_and(gray_hlg) {
                    return Err(CodecError::Unsupported(
                        "JPEG XL grayscale HLG needs an independent still, Modular replay or an enumerated profile with jpeg-xl-reference-decode".into(),
                    ));
                }
            }
        }
        if !decoder.frame_blends.is_empty() && !decoder.replay_canvas {
            return Err(CodecError::Unsupported(
                "JPEG XL mixed frame needs raw Modular replay".into(),
            ));
        }
        Ok(decoder)
    }

    fn independent_still(&self) -> bool {
        self.image.num_loaded_frames() == 1
            && self.image.frame(0).is_some_and(|frame| {
                let h = frame.header();
                h.frame_type.is_normal_frame() && h.is_last && h.resets_canvas
            })
    }

    fn raw_transfer_target(&self) -> Option<&jxl_color::EnumColourEncoding> {
        self.xyb_target.as_ref().filter(|target| {
            !self.replay_canvas && self.independent_still() && direct_transfer(target)
        })
    }

    fn adapted(&self, i: usize) -> bool {
        self.frame_blends.get(i).is_some_and(|v| !v.is_empty())
    }
    pub(super) fn blends<'a>(
        &'a self,
        i: usize,
        h: &'a jxl_oxide::FrameHeader,
    ) -> (&'a BlendingInfo, &'a [BlendingInfo]) {
        self.frame_blends
            .get(i)
            .and_then(|v| v.split_first())
            .unwrap_or((&h.blending_info, &h.ec_blending_info))
    }

    fn covers_canvas(image: &JxlImage, frame: &jxl_oxide::FrameHeader) -> bool {
        let canvas = &image.image_header().size;
        frame.x0 <= 0
            && frame.y0 <= 0
            && i64::from(frame.x0) + i64::from(frame.width) >= i64::from(canvas.width)
            && i64::from(frame.y0) + i64::from(frame.height) >= i64::from(canvas.height)
    }

    // jxl-rs 0.8 clamps the background instead of the foreground. Follow
    // affected planes through saved layers, including alpha read by Over.
    // Entry zero represents the shared color blend, followed by extras.
    #[cfg(feature = "jpeg-xl-reference-decode")]
    pub(super) fn corrections(&self, range: std::ops::RangeInclusive<usize>) -> Vec<Correction> {
        use jxl_oxide::frame::BlendMode::{Blend, Mul, Replace};
        let mut corrections = Vec::new();
        if self.reference_hdr.is_some() {
            return corrections;
        }
        let has_alpha = self.extra_channels().iter().any(|ec| ec.is_alpha());
        let mut affected = vec![false; self.extra_channels().len() + 1];
        let mut slots = [const { Vec::new() }; 4];
        let mut start = 0;
        for visible in range {
            let Some(target) = self.image.frame_by_keyframe(visible) else {
                break;
            };
            for i in start..=target.index() {
                let Some(frame) = self.image.frame(i) else {
                    return corrections;
                };
                let h = frame.header();
                // Low-frequency frames supply coefficients, never a canvas
                // or a reference slot. Keep tracking earlier display layers.
                if h.frame_type == jxl_frame::header::FrameType::LfFrame {
                    continue;
                }
                if !self.raw_header_supported(h) {
                    return corrections;
                }
                let full = Self::covers_canvas(&self.image, h);
                let background =
                    |c: usize, source: u32| slots[source as usize].get(c).copied().unwrap_or(false);
                // jxl-rs keeps the background for opaque BlendBelow patches.
                // A saved patch source may itself contain a corrected patch.
                let patch_color = if !has_alpha && h.flags.patches() {
                    use jxl_frame::data::PatchBlendMode;
                    let Ok(dict) = patch_header::global(frame)
                        .and_then(|mut bits| patch_header::parse(&mut bits, frame))
                    else {
                        return corrections;
                    };
                    dict.patches.iter().any(|p| {
                        p.patch_targets.iter().any(|t| {
                            let mode = t.blending[0].mode;
                            matches!(mode, PatchBlendMode::BlendBelow)
                                || (!matches!(mode, PatchBlendMode::None)
                                    && background(0, p.ref_idx))
                        })
                    })
                } else {
                    false
                };
                let (color, extras) = self.blends(i, h);
                for (c, b) in std::iter::once(color).chain(extras).enumerate() {
                    let mut flag = (!full || b.mode != Replace) && background(c, b.source);
                    flag |= c == 0 && patch_color;
                    flag |= b.mode == Mul && b.clamp;
                    if b.mode == Blend && (c != 0 || has_alpha) {
                        let a = b.alpha_channel as usize;
                        if let Some(alpha) = extras.get(a) {
                            flag |= background(a + 1, alpha.source);
                        }
                    }
                    affected[c] = flag;
                }
                // Color Over replaces the selected extra's own blend result.
                if has_alpha && color.mode == Blend {
                    let a = color.alpha_channel as usize;
                    if let Some(alpha) = extras.get(a) {
                        affected[a + 1] = background(a + 1, alpha.source);
                    }
                }
                if h.can_reference() {
                    slots[h.save_as_reference as usize].clone_from(&affected);
                }
            }
            start = target.index() + 1;
            if !affected.iter().any(|&flag| flag) {
                continue;
            }
            let extras = affected[1..]
                .iter()
                .enumerate()
                .filter_map(|(i, &flag)| flag.then_some(i))
                .collect();
            corrections.push(Correction {
                raw: target.index(),
                visible,
                color: affected[0],
                extras,
            });
        }
        corrections
    }

    // When a singleton feeds another channel, correcting just the returned
    // extra planes would leave the renderer's blended colors contaminated.
    fn supports_canvas_replay(&self) -> bool {
        use jxl_oxide::frame::BlendMode::{Blend, MulAdd, Replace};
        let mut narrow = false;
        let mut jpeg_sampling = false;
        // A narrow floating exponent can turn zero into a small normal
        // value. Correct raw samples before blending destroys that evidence.
        let biased = zero_bias(self.bit_depth()) != 0.
            || self
                .extra_channels()
                .iter()
                .any(|ec| zero_bias(ec.bit_depth) != 0.);
        let mut biased_blend = false;
        let mut auxiliary_blend = false;
        let mut canvas_reference = false;
        let mut patches = false;
        let mut pre_transform = 0u8;
        let mut patch_sources = 0u8;
        for i in 0..self.image.num_loaded_frames() {
            let Some(raw) = self.image.frame(i) else {
                return false;
            };
            let h = raw.header();
            // LF frames supply VarDCT coefficients, never a Modular
            // canvas or reference slot. The parser has already checked
            // the presence of every signalled LF dependency.
            if h.frame_type == jxl_frame::header::FrameType::LfFrame {
                continue;
            }
            let supported = self.raw_header_supported(h)
                && (!h.flags.patches()
                    || self
                        .patch_slots(i)
                        .is_ok_and(|slots| slots & !patch_sources == 0));
            let slot = 1u8 << h.save_as_reference;
            // Unsupported hidden references are harmless until a patch needs them.
            if h.save_before_ct && !h.is_keyframe() && h.can_reference() {
                pre_transform |= slot;
                patch_sources &= !slot;
                if supported {
                    patch_sources |= slot;
                }
                continue;
            }
            if !supported {
                return false;
            }
            patches |= h.flags.patches();
            jpeg_sampling |= h.do_ycbcr && h.jpeg_upsampling != [0; 3];
            // ReferenceOnly has no blend fields. A post-transform reference
            // replaces its entire slot, including every extra channel.
            if h.frame_type == jxl_frame::header::FrameType::ReferenceOnly {
                canvas_reference = true;
                pre_transform &= !slot;
                patch_sources &= !slot;
                continue;
            }
            let full = Self::covers_canvas(&self.image, h);
            let (color, extras) = self.blends(i, h);
            if self.background_slots(full, color, extras) & pre_transform != 0 {
                return false;
            }
            for b in std::iter::once(color).chain(extras) {
                biased_blend |= biased && (b.mode != Replace || !full);
                if full && !self.adapted(i) && (b.mode == Replace) != (color.mode == Replace) {
                    return false;
                }
                if matches!(b.mode, Blend | MulAdd) && !self.extra_channels().is_empty() {
                    let Some(selected) = self.extra_channels().get(b.alpha_channel as usize) else {
                        return false;
                    };
                    // An auxiliary selector can weight extra planes even when
                    // color uses the no-alpha fallback.
                    auxiliary_blend |= !selected.is_alpha();
                }
            }
            if h.can_reference() {
                if h.save_before_ct {
                    pre_transform |= slot;
                    patch_sources |= slot;
                } else {
                    pre_transform &= !slot;
                    patch_sources &= !slot;
                }
            }
            narrow |=
                h.upsampling > 1 && (h.color_sample_width() == 1 || h.color_sample_height() == 1);
            narrow |= self
                .extra_channels()
                .iter()
                .zip(&h.ec_upsampling)
                .any(|(ec, up)| {
                    let factor = up << ec.dim_shift;
                    factor > 1 && (h.width <= factor || h.height <= factor)
                });
        }
        patches
            || canvas_reference
            || biased_blend
            || auxiliary_blend
            || jpeg_sampling
            || (narrow
                && (!self.can_repair_singletons
                    || (self.xyb_target.is_some() && self.image.original_icc().is_some())))
            || !self.frame_blends.is_empty()
            || self.xyb_target.as_ref().is_some_and(direct_transfer)
    }

    // Over reads the original background opacity even when its own
    // plane is replaced. Track those reads before releasing saved canvases.
    fn background_slots(&self, full: bool, color: &BlendingInfo, extras: &[BlendingInfo]) -> u8 {
        use jxl_oxide::frame::BlendMode::{Blend, Replace};
        let color_over =
            color.mode == Blend && self.extra_channels().iter().any(|ec| ec.is_alpha());
        let mut slots = 0;
        for (channel, mode) in std::iter::once(color).chain(extras).enumerate() {
            if !full || mode.mode != Replace {
                slots |= 1 << mode.source;
            }
            // Color Over writes its own opacity, superseding that extra's operation.
            if color_over && channel == 1 + color.alpha_channel as usize {
                continue;
            }
            if mode.mode == Blend && (channel != 0 || color_over) {
                if let Some(alpha) = extras.get(mode.alpha_channel as usize) {
                    slots |= 1 << alpha.source;
                }
            }
        }
        slots
    }

    #[cfg(feature = "jpeg-xl-reference-decode")]
    pub(super) fn oversized_reference_before(
        &self,
        index: usize,
        expected: (usize, usize),
    ) -> bool {
        if !self.replay_canvas || self.reference_hdr.is_some() {
            return false;
        }
        let Some(target) = self.image.frame_by_keyframe(index) else {
            return false;
        };
        let size = &self.image.image_header().size;
        (0..target.index()).any(|i| {
            self.image.frame(i).is_some_and(|frame| {
                let h = frame.header();
                h.frame_type == jxl_frame::header::FrameType::ReferenceOnly
                    && !h.save_before_ct
                    && (h.width > size.width || h.height > size.height)
                    && (expected == (h.width as usize, h.height as usize)
                        || expected == (h.height as usize, h.width as usize))
            })
        })
    }

    #[cfg(feature = "jpeg-xl-reference-decode")]
    pub(super) fn raw_targets(
        &self,
        range: std::ops::Range<usize>,
    ) -> Result<Vec<usize>, CodecError> {
        range
            .map(|i| {
                self.image
                    .frame_by_keyframe(i)
                    .map(|f| f.index())
                    .ok_or_else(super::invalid)
            })
            .collect()
    }

    pub(super) fn replay_planes(&self, index: usize) -> Result<Vec<Image<f32>>, CodecError> {
        let invalid = super::invalid;
        let target = self
            .image
            .frame_by_keyframe(index)
            .ok_or_else(invalid)?
            .index();
        self.replay_targets(&[target], |_, _| {})
    }

    // Targets are increasing raw frame indices. Share the live references
    // across all requested outputs, visiting each contributing layer once.
    pub(super) fn replay_targets(
        &self,
        targets: &[usize],
        mut visit: impl FnMut(usize, &[Image<f32>]),
    ) -> Result<Vec<Image<f32>>, CodecError> {
        let invalid = super::invalid;
        let target = *targets.last().ok_or_else(invalid)?;
        let mut remaining = targets.len();
        let (w, h) = self.dimensions();
        let mut refs: [Option<Vec<Image<f32>>>; 4] = Default::default();
        let mut patch_refs: [Option<Vec<Image<f32>>>; 4] = Default::default();
        // Work backwards before allocating canvases. A hidden layer may
        // overwrite a slot it reads, so consume the write before the reads.
        let mut needed = 0u8;
        let mut patch_needed = 0u8;
        let mut schedule = Vec::new();
        for i in (0..=target).rev() {
            let header = self.image.frame(i).ok_or_else(invalid)?.header();
            let output = remaining.checked_sub(1).filter(|&n| targets[n] == i);
            let slot = 1u8 << header.save_as_reference;
            let save = header.can_reference() && (needed | patch_needed) & slot != 0;
            if output.is_some() {
                remaining -= 1;
            } else if !save {
                continue;
            }
            if save {
                if (header.save_before_ct && needed & slot != 0)
                    || (!header.save_before_ct && patch_needed & slot != 0)
                {
                    return Err(invalid());
                }
                needed &= !slot;
                patch_needed &= !slot;
            }
            schedule.push((i, needed | patch_needed, save, output));
            if header.flags.patches() {
                patch_needed |= self.patch_slots(i)?;
            }
            if !header.frame_type.is_normal_frame() || (header.save_before_ct && output.is_none()) {
                continue;
            }
            // Partial replacement reads the source outside the layer rectangle.
            let full = Self::covers_canvas(&self.image, header);
            let (color, extras) = self.blends(i, header);
            needed |= self.background_slots(full, color, extras);
            if needed == 0 && patch_needed == 0 && remaining == 0 {
                break;
            }
        }
        if patch_needed != 0 {
            return Err(invalid());
        }
        for (i, keep, save, output) in schedule.into_iter().rev() {
            let header = self.image.frame(i).ok_or_else(invalid)?.header();
            let channels = header.encoded_color_channels() + self.extra_channels().len();
            // Patch references retain their own layer geometry and encoded
            // channels. Charge these alongside the oriented display canvases.
            let mut available = LIMIT;
            for plane in refs.iter().chain(&patch_refs).flatten().flatten() {
                available = available
                    .checked_sub(size_of_val(plane.data()) + size_of::<Image<f32>>())
                    .ok_or_else(invalid)?;
            }
            let mut allocate = |width: u32, height: u32| {
                let bytes = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(size_of::<f32>()))
                    .and_then(|n| n.checked_add(size_of::<Image<f32>>()))
                    .and_then(|n| n.checked_mul(channels))
                    .ok_or_else(invalid)?;
                available = available.checked_sub(bytes).ok_or_else(|| {
                    CodecError::InvalidData("JPEG XL reference canvas size limit exceeded".into())
                })?;
                Ok::<_, CodecError>(vec![Image::new(width, height, 0.); channels])
            };
            let saved = if save && header.save_before_ct {
                let mut local = allocate(header.width, header.height)?;
                self.raw_layer_with_refs(i, &mut local, &patch_refs, true)?;
                Some(local)
            } else {
                None
            };
            let planes = if header.save_before_ct && output.is_none() {
                Vec::new()
            } else {
                let mut planes = allocate(w, h)?;
                self.raw_layer_with_refs(i, &mut planes, &patch_refs, false)?;
                if header.encoded_color_channels() == 3
                    && self.image.image_header().metadata.grayscale()
                    && self
                        .xyb_target
                        .as_ref()
                        .is_none_or(|t| t.colour_space == jxl_color::ColourSpace::Grey)
                {
                    // YCbCr and XYB supply three planes. Grayscale
                    // references retain only the first converted channel.
                    planes.drain(1..3);
                }
                if header.frame_type.is_normal_frame() {
                    blend::composite(
                        header,
                        self.extra_channels(),
                        &refs,
                        &mut planes,
                        &self.image.image_header().metadata,
                        self.blends(i, header),
                    )?;
                }
                planes
            };
            if let Some(n) = output {
                visit(n, &planes);
            }
            if i == target {
                return Ok(planes);
            }
            for (slot, canvas) in refs.iter_mut().enumerate() {
                if keep & (1 << slot) == 0 {
                    *canvas = None;
                    patch_refs[slot] = None;
                }
            }
            let slot = header.save_as_reference as usize;
            if let Some(local) = saved {
                patch_refs[slot] = Some(local);
            } else if save {
                refs[slot] = Some(planes);
            }
        }
        Err(invalid())
    }

    /// Parse and reject known renderer hazards before returning any pixels.
    ///
    /// This checks every frame, including hidden reference layers. It is
    /// conservative even for constant planes and for layers that later frames
    /// overwrite. [Self::new] remains available for metadata inspection and
    /// applications that can tolerate these layouts.
    pub fn new_checked(data: &[u8]) -> Result<Self, CodecError> {
        Self::new(data)?.checked()
    }

    // jxl-rs requests linear sRGB for floating-point XYB output with an
    // embedded ICC profile. Choose this before compositing saved layers,
    // without changing the original-profile behavior of the public decoder.
    #[cfg(feature = "jpeg-xl-reference-decode")]
    pub(super) fn for_reference(data: &[u8], prefix: bool) -> Result<Self, CodecError> {
        let (mut image, sources) = mixed::read(data, prefix)?;
        let m = &image.image_header().metadata;
        let target = if m.xyb_encoded && m.colour_encoding.want_icc() {
            Some(jxl_color::EnumColourEncoding::srgb_linear(
                jxl_color::RenderingIntent::Relative,
            ))
        } else if m.xyb_encoded
            && m.grayscale()
            && matches!(&m.colour_encoding,
            jxl_color::ColourEncoding::Enum(t) if t.white_point != jxl_color::WhitePoint::D65)
        {
            // The backend retains its grayscale matrix but selects a
            // linear transfer for gray profiles requiring adaptation.
            let mut gray =
                jxl_color::EnumColourEncoding::gray_srgb(jxl_color::RenderingIntent::Relative);
            gray.tf = jxl_color::TransferFunction::Linear;
            Some(gray)
        } else {
            prepare_render(&mut image)?
        };
        Self::from_prepared(image, sources, target, Some(data))?.checked()
    }

    fn checked(self) -> Result<Self, CodecError> {
        use jxl_oxide::frame::BlendMode::Replace;
        let decoder = self;
        #[cfg(feature = "jpeg-xl-reference-decode")]
        if decoder.reference_hdr.is_some() {
            return Ok(decoder);
        }
        for index in 0..decoder.image.num_loaded_frames() {
            let frame = decoder
                .image
                .frame(index)
                .ok_or_else(super::invalid)?
                .header();
            if frame.frame_type == jxl_frame::header::FrameType::ReferenceOnly
                && !frame.save_before_ct
                && !Self::covers_canvas(&decoder.image, frame)
            {
                return Err(CodecError::InvalidData(format!(
                    "JPEG XL post-transform reference {index} does not cover the canvas"
                )));
            }
            if !decoder.replay_canvas
                && frame.do_ycbcr
                && frame.encoding == jxl_oxide::frame::Encoding::Modular
                && frame.jpeg_upsampling.iter().any(|&sampling| {
                    (frame.color_sample_width() % 2 != 0 && matches!(sampling, 1 | 2))
                        || (frame.color_sample_height() % 2 != 0 && matches!(sampling, 1 | 3))
                })
            {
                return Err(CodecError::Unsupported(format!(
                    "JPEG XL frame {index} requires unpadded Modular YCbCr grids"
                )));
            }
            let narrow = |factor| {
                factor > 1 && (frame.sample_width(factor) == 1 || frame.sample_height(factor) == 1)
            };
            if !decoder.replay_canvas
                && !decoder.repairable_header(frame)
                && (narrow(frame.upsampling)
                    || decoder
                        .extra_channels()
                        .iter()
                        .zip(&frame.ec_upsampling)
                        .any(|(ec, &up)| narrow(up.checked_shl(ec.dim_shift).unwrap_or(u32::MAX))))
            {
                return Err(CodecError::Unsupported(format!(
                    "JPEG XL frame {index} has a subsampled plane one sample wide or tall"
                )));
            }
            // The backend uses the color blend mode to decide whether *all*
            // extra-channel source fields are present on full-canvas layers.
            if !decoder.adapted(index)
                && Self::covers_canvas(&decoder.image, frame)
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
        #[cfg(feature = "jpeg-xl-reference-decode")]
        if let Some(data) = &self.reference_hdr {
            if index >= self.frame_count() {
                return Err(super::invalid());
            }
            let target = self.xyb_target.as_ref().ok_or_else(super::invalid)?;
            let planes = super::reference::hdr_planes(data, index, target)?;
            let colors = if target.colour_space == jxl_color::ColourSpace::Grey {
                1
            } else {
                3
            };
            if planes.len() != colors + self.extra_channels().len()
                || planes
                    .iter()
                    .any(|p| (p.width(), p.height()) != self.dimensions())
            {
                return Err(super::invalid());
            }
            return Ok(planes);
        }
        if self.replay_canvas {
            return self.replay_planes(index);
        }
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
        let mut output = planes
            .into_iter()
            .zip(depths)
            .zip(grids)
            .map(|((mut plane, depth), grid)| {
                let bias = zero_bias(depth);
                if bias != 0.0 && grid.as_float().is_none() {
                    for value in plane.buf_mut() {
                        *value = correct_zero_bias(*value, bias);
                    }
                }
                Image::from_data(w, h, plane.buf().to_vec()).ok_or_else(super::invalid)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(target) = self.raw_transfer_target() {
            if colors.len() != 3 {
                return Err(super::invalid());
            }
            xyb::convert(&mut output, &self.image.image_header().metadata, target)?;
            if target.colour_space == jxl_color::ColourSpace::Grey {
                output.drain(1..3);
            }
        }
        if self.repairable(index) {
            self.repair(index, &mut output[colors.len()..])?;
        }
        if self.expanded_gray(colors.len()) {
            output.drain(1..3);
        }
        Ok(output)
    }

    // For direct grayscale VarDCT, jxl-oxide can return three
    // distinct planes. libjxl exposes the first as gray. Keep extras in order.
    fn expanded_gray(&self, colors: usize) -> bool {
        colors == 3
            && self.image.pixel_format().is_grayscale()
            && !self.image.image_header().metadata.xyb_encoded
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
    /// Returns an empty vector when the color fields cannot describe an ICC
    /// profile, for example when the transfer function is unknown.
    pub fn rendered_icc(&self) -> Vec<u8> {
        use jxl_color::{ColourEncoding, ColourSpace, TransferFunction};
        // jxl-color cannot synthesize an ICC curve for an unspecified
        // transfer or a zero reciprocal gamma, or a profile for XYB.
        if let ColourEncoding::Enum(color) = self.original_color_encoding() {
            if !matches!(color.colour_space, ColourSpace::Rgb | ColourSpace::Grey)
                || matches!(
                    color.tf,
                    TransferFunction::Unknown | TransferFunction::Gamma { g: 0, .. }
                )
            {
                return Vec::new();
            }
        }
        if let Some(target) = self.raw_transfer_target() {
            return jxl_color::icc::colour_encoding_to_icc(target);
        }
        if self.cmyk {
            if let Some(profile) = self.original_icc() {
                return profile.to_vec();
            }
        }
        self.image.rendered_icc()
    }

    fn direct_render(&self, index: usize) -> bool {
        #[cfg(feature = "jpeg-xl-reference-decode")]
        if self.reference_hdr.is_some() {
            return false;
        }
        !self.cmyk
            && !self.replay_canvas
            && self.raw_transfer_target().is_none()
            && !self.repairable(index)
            && zero_bias(self.bit_depth()) == 0.
            && self
                .extra_channels()
                .iter()
                .all(|ec| zero_bias(ec.bit_depth) == 0.)
    }

    fn composite_spots(&self, planes: &[Image<f32>], output: &mut Image<[f32; 4]>) {
        if self.image.render_spot_color() {
            self.apply_spots(planes, output);
        }
    }

    pub(super) fn apply_spots(&self, planes: &[Image<f32>], output: &mut Image<[f32; 4]>) {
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
    fn icc_intent(profile: &rusty_icc::Profile) -> Result<rusty_icc::Intent, CodecError> {
        use rusty_icc::Intent;
        Ok(match profile.header.rendering_intent {
            0 => Intent::Perceptual,
            1 => Intent::RelativeColorimetric,
            2 => Intent::Saturation,
            3 => Intent::AbsoluteColorimetric,
            _ => return Err(super::invalid()),
        })
    }

    /// Convert [Self::rgba_frame] to an RGB or grayscale ICC profile using the source
    /// rendering intent. CMYK passes through sRGB only when compositing spot colors.
    /// Gray is replicated across RGB. Alpha retains its association.
    #[cfg(feature = "icc")]
    pub fn rgba_frame_with_icc(
        &self,
        index: usize,
        target_icc: &[u8],
    ) -> Result<Image<[f32; 4]>, CodecError> {
        let target = Self::output_profile(target_icc)?;
        if self.cmyk
            && !(self.image.render_spot_color()
                && self
                    .extra_channels()
                    .iter()
                    .any(|ec| matches!(ec.ty, JpegXlExtraChannelType::SpotColour { .. })))
        {
            return self.cmyk_rgba(index, &target);
        }
        self.convert_rgba(self.rgba_frame(index)?, &target)
    }

    #[cfg(feature = "icc")]
    fn output_profile(target_icc: &[u8]) -> Result<rusty_icc::Profile, CodecError> {
        use rusty_icc::{ColorSpace, Profile};
        let error = |source| CodecError::Backend {
            codec: "ICC",
            source: Box::new(source),
        };
        let target = Profile::new_from_slice(target_icc).map_err(error)?;
        if !matches!(
            target.header.color_space,
            ColorSpace::Rgb | ColorSpace::Gray
        ) {
            return Err(CodecError::Unsupported(
                "JPEG XL output requires an RGB or grayscale ICC profile".into(),
            ));
        }
        Ok(target)
    }

    #[cfg(feature = "icc")]
    fn convert_rgba(
        &self,
        mut output: Image<[f32; 4]>,
        target: &rusty_icc::Profile,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        use rusty_icc::{ColorSpace, Layout, Profile, Transform};
        let error = |source| CodecError::Backend {
            codec: "ICC",
            source: Box::new(source),
        };
        let gray = target.header.color_space == ColorSpace::Gray;
        let source = if self.cmyk {
            Profile::new_srgb()
        } else {
            Profile::new_from_slice(&self.rendered_icc()).map_err(error)?
        };
        let (layout, stride) = match source.header.color_space {
            ColorSpace::Gray => (Layout::Gray, 1),
            ColorSpace::Rgb => (Layout::Rgb, 3),
            _ => return Err(super::invalid()),
        };
        let transform = Transform::new(
            &source,
            layout,
            target,
            if gray { Layout::Gray } else { Layout::Rgb },
            Self::icc_intent(&source)?,
            Default::default(),
        )
        .map_err(error)?;
        let associated = self.alpha_associated() == Some(true);
        const CHUNK: usize = 256;
        let mut input = [0.; CHUNK * 3];
        let mut converted = [0.; 3 * CHUNK];
        let channels = if gray { 1 } else { 3 };
        for pixels in output.data_mut().chunks_mut(CHUNK) {
            let samples = &mut input[..pixels.len() * stride];
            for (src, px) in samples.chunks_exact_mut(stride).zip(pixels.iter()) {
                for (v, &c) in src.iter_mut().zip(px) {
                    *v = if associated && px[3] != 0. {
                        c / px[3]
                    } else {
                        c
                    };
                }
            }
            transform
                .transform(samples, &mut converted[..pixels.len() * channels])
                .map_err(error)?;
            for (px, colors) in pixels.iter_mut().zip(converted.chunks_exact(channels)) {
                let scale = if associated { px[3] } else { 1. };
                for (v, c) in px[..3].iter_mut().zip(colors.iter().cycle()) {
                    *v = c * scale;
                }
            }
        }
        Ok(output)
    }

    #[cfg(feature = "icc")]
    fn cmyk_rgba(
        &self,
        index: usize,
        target: &rusty_icc::Profile,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        use rusty_icc::{Layout, Profile, Transform};
        let icc_error = |source| CodecError::Backend {
            codec: "ICC",
            source: Box::new(source),
        };
        let profile = Profile::new_from_slice(self.original_icc().ok_or_else(super::invalid)?)
            .map_err(icc_error)?;
        let intent = Self::icc_intent(&profile)?;
        let gray = target.header.color_space == rusty_icc::ColorSpace::Gray;
        let transform = Transform::new(
            &profile,
            Layout::Cmyka,
            target,
            if gray {
                Layout::GrayAlpha
            } else {
                Layout::Rgba
            },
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
            let input = ink[..dest.len()].as_flattened();
            if gray {
                let mut pairs = [[0.; 2]; CHUNK];
                transform
                    .transform(input, pairs[..dest.len()].as_flattened_mut())
                    .map_err(icc_error)?;
                for (px, &[v, a]) in dest.iter_mut().zip(&pairs) {
                    *px = [v, v, v, a];
                }
            } else {
                transform
                    .transform(input, dest.as_flattened_mut())
                    .map_err(icc_error)?;
            }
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
            return self.cmyk_rgba(index, &rusty_icc::Profile::new_srgb());
            #[cfg(not(feature = "icc"))]
            return Err(CodecError::Unsupported(
                "use planar_frame for JPEG XL CMYK".into(),
            ));
        }
        if !self.direct_render(index) {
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
        let gray = self.expanded_gray(rendered.color_channels().len());
        let channels = self.image.pixel_format().channels() + if gray { 2 } else { 0 };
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
                    [v, _, _] if gray => [v, v, v, 1.],
                    [v, _, _, a] if gray => [v, v, v, a],
                    [r, g, b] => [r, g, b, 1.],
                    [r, g, b, a] => [r, g, b, a],
                    _ => unreachable!(),
                };
            }
        }
        Ok(output)
    }
}

impl JpegXlDecoder {
    /// First Exif box starting at the TIFF header, after the declared offset.
    pub fn exif(&self) -> Result<Option<&[u8]>, CodecError> {
        Ok(self
            .image
            .aux_boxes()
            .first_exif()
            .map_err(backend)?
            .map(|e| Some(&e.payload()[e.tiff_header_offset() as usize..]))
            .unwrap_or(None))
    }

    /// First XML box, typically an XMP packet. No XML parsing is performed.
    pub fn xml(&self) -> Option<&[u8]> {
        self.image.aux_boxes().first_xml().map(Some).unwrap_or(None)
    }
}
