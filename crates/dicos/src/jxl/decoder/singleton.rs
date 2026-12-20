//! Reconstruct unblended Modular layers and repair one-sample extra planes.
use super::*;
use jxl_oxide::frame::{BlendMode, Encoding};

impl JpegXlDecoder {
    // Repairs affect returned planes only, never the backend reference cache.
    // Hidden replacement layers are harmless if no frame consumes them.
    pub(super) fn independent_frames(image: &JxlImage) -> bool {
        (0..image.num_loaded_frames()).all(|index| {
            image.frame(index).is_some_and(|raw| {
                let frame = raw.header();
                let size = &image.image_header().size;
                frame.upsampling == 1
                    && !frame.flags.patches()
                    && !frame.flags.use_lf_frame()
                    && (frame.x0, frame.y0) == (0, 0)
                    && (frame.width, frame.height) == (size.width, size.height)
                    && frame.blending_info.mode == BlendMode::Replace
                    && frame
                        .ec_blending_info
                        .iter()
                        .all(|b| b.mode == BlendMode::Replace)
            })
        })
    }

    // Replay only when all frames share the same grids and extra channels
    // cannot affect the color blend. Mixing Replace with other modes on one frame
    // have an ambiguous source-field layout in this backend.
    pub(super) fn replayable_frames(image: &JxlImage) -> bool {
        let Some(first) = image.frame(0) else {
            return false;
        };
        let size = &image.image_header().size;
        (0..image.num_loaded_frames()).all(|index| {
            image.frame(index).is_some_and(|raw| {
                let f = raw.header();
                f.frame_type.is_normal_frame()
                    && f.encoding == Encoding::Modular
                    && f.upsampling == 1
                    && f.ec_upsampling == first.header().ec_upsampling
                    && !f.flags.patches()
                    && !f.flags.use_lf_frame()
                    && !f.save_before_ct
                    && (f.x0, f.y0) == (0, 0)
                    && (f.width, f.height) == (size.width, size.height)
                    && f.ec_blending_info.len() == f.ec_upsampling.len()
                    && match f.blending_info.mode {
                        BlendMode::Replace => f
                            .ec_blending_info
                            .iter()
                            .all(|b| b.mode == BlendMode::Replace),
                        BlendMode::Add | BlendMode::Mul => f
                            .ec_blending_info
                            .iter()
                            .enumerate()
                            .all(|(c, b)| match b.mode {
                                BlendMode::Add | BlendMode::Mul => true,
                                BlendMode::Blend | BlendMode::MulAdd => {
                                    b.alpha_channel as usize == c
                                        && image
                                            .image_header()
                                            .metadata
                                            .ec_info
                                            .get(c)
                                            .is_some_and(|ec| ec.is_alpha())
                                }
                                BlendMode::Replace => false,
                            }),
                        _ => false,
                    }
            })
        })
    }

    pub(super) fn repairable(&self, index: usize) -> bool {
        let Some(frame) = self.image.frame_header(index) else {
            return false;
        };
        self.repairable_header(frame)
    }

    pub(super) fn repairable_header(&self, frame: &jxl_oxide::FrameHeader) -> bool {
        self.can_repair_singletons
            && frame.encoding == Encoding::Modular
            && frame.upsampling == 1
            && self
                .extra_channels()
                .iter()
                .zip(&frame.ec_upsampling)
                .all(|(ec, &up)| matches!(up.checked_shl(ec.dim_shift), Some(1 | 2 | 4 | 8)))
            && self
                .extra_channels()
                .iter()
                .zip(&frame.ec_upsampling)
                .any(|(ec, &up)| {
                    let k = up << ec.dim_shift;
                    k > 1 && (frame.width <= k || frame.height <= k)
                })
    }

    pub(super) fn repair(&self, index: usize, planes: &mut [Image<f32>]) -> Result<(), CodecError> {
        let invalid = super::super::invalid;
        let frame = self.image.frame_by_keyframe(index).ok_or_else(invalid)?;
        let target = frame.index();
        if frame.header().blending_info.mode == BlendMode::Replace {
            return self.repair_layer(target, planes, &[]);
        }
        // Follow each extra channel's source backwards, then blend in display
        // order to preserve rounding. A frame can read the slot it overwrites.
        // Unwritten slots supply transparent black. No canvas copies are needed.
        let n = planes.len();
        let len = (target + 1)
            .checked_mul(n)
            .filter(|&v| v <= LIMIT)
            .ok_or_else(invalid)?;
        let mut selected = vec![false; len];
        let mut wanted = vec![None; n];
        for (c, ((ec, &up), plane)) in self
            .extra_channels()
            .iter()
            .zip(&frame.header().ec_upsampling)
            .zip(planes.iter_mut())
            .enumerate()
        {
            let k = up << ec.dim_shift;
            if k > 1 && (frame.header().width <= k || frame.header().height <= k) {
                selected[target * n + c] = true;
                plane.data_mut().fill(0.);
            }
        }
        for idx in (0..=target).rev() {
            let h = self.image.frame(idx).ok_or_else(invalid)?.header();
            for (c, slot) in wanted.iter_mut().enumerate() {
                if idx != target && h.can_reference() && *slot == Some(h.save_as_reference) {
                    selected[idx * n + c] = true;
                }
                if selected[idx * n + c] {
                    let blend = &h.ec_blending_info[c];
                    *slot = (blend.mode != BlendMode::Replace).then_some(blend.source);
                }
            }
        }
        for (idx, mask) in selected.chunks_exact(n).enumerate() {
            if mask.contains(&true) {
                self.repair_layer(idx, planes, mask)?;
            }
        }
        Ok(())
    }

    pub(super) fn raw_header_supported(&self, frame: &jxl_oxide::FrameHeader) -> bool {
        let header = self.image.image_header();
        (frame.frame_type.is_normal_frame()
            || (frame.frame_type == jxl_frame::header::FrameType::ReferenceOnly
                && (frame.save_before_ct || Self::covers_canvas(&self.image, frame))))
            && frame.encoding == Encoding::Modular
            && (!frame.frame_type.is_normal_frame()
                || frame.ec_blending_info.len() == frame.ec_upsampling.len())
            && (!header.metadata.xyb_encoded
                || (frame.encoded_color_channels() == 3
                    && self.xyb_target.as_ref().is_some_and(xyb::supported)))
            && (!frame.do_ycbcr || frame.encoded_color_channels() == 3)
            && matches!(frame.upsampling, 1 | 2 | 4 | 8)
            && matches!(frame.encoded_color_channels(), 1 | 3)
            && frame.ec_upsampling.len() == self.extra_channels().len()
            && frame
                .ec_upsampling
                .iter()
                .zip(self.extra_channels())
                .all(|(&up, ec)| matches!(up.checked_shl(ec.dim_shift), Some(1 | 2 | 4 | 8)))
    }

    // Raw frame index, including hidden layers. Do not apply blend modes:
    // the caller composites the oriented samples against its own references.
    #[cfg(all(test, feature = "jpeg-xl"))]
    pub(super) fn raw_layer(
        &self,
        index: usize,
        planes: &mut [Image<f32>],
    ) -> Result<(), CodecError> {
        self.raw_layer_with_refs(index, planes, &Default::default(), false)
    }

    pub(super) fn raw_layer_with_refs(
        &self,
        index: usize,
        planes: &mut [Image<f32>],
        refs: &[Option<Vec<Image<f32>>>; 4],
        pre_transform: bool,
    ) -> Result<(), CodecError> {
        self.unpack_layer(index, planes, None, refs, pre_transform)
    }

    fn repair_layer(
        &self,
        index: usize,
        planes: &mut [Image<f32>],
        mask: &[bool],
    ) -> Result<(), CodecError> {
        self.unpack_layer(index, planes, Some(mask), &Default::default(), false)
    }

    fn unpack_layer(
        &self,
        index: usize,
        planes: &mut [Image<f32>],
        repair: Option<&[bool]>,
        refs: &[Option<Vec<Image<f32>>>; 4],
        pre_transform: bool,
    ) -> Result<(), CodecError> {
        let invalid = super::super::invalid;
        let frame = self.image.frame(index).ok_or_else(invalid)?;
        let raw = repair.is_none();
        let header = frame.header();
        if raw && !self.raw_header_supported(header) {
            return Err(CodecError::Unsupported(
                "unsupported raw JPEG XL layer".into(),
            ));
        }
        // jxl-modular 0.11.3 rounds full-rate JPEG grids to an even
        // dimension. Modular entropy coding uses the actual sample count.
        let native = raw
            && (header.flags.patches() || (header.do_ycbcr && header.jpeg_upsampling != [0; 3]));
        let mut dequant = None;
        let (mut modular, config, patches, splines, noise) = if native {
            let grid = native_grid::decode(frame)?;
            if frame.image_header().metadata.xyb_encoded {
                dequant = Some(grid.weights);
            }
            (
                grid.modular,
                grid.config,
                grid.patches,
                grid.splines,
                grid.noise,
            )
        } else {
            let global = frame
                .try_parse_lf_global::<i32>()
                .ok_or_else(invalid)?
                .map_err(|e| backend(Box::new(e)))?;
            if raw && self.image.image_header().metadata.xyb_encoded {
                dequant = Some(global.lf_dequant);
            }
            (
                global.gmodular.modular,
                global.gmodular.ma_config,
                global.patches,
                global.splines,
                global.noise,
            )
        };
        let image = modular.image_mut().ok_or_else(invalid)?;
        let pool = jxl_oxide::JxlThreadPool::none();
        let config = config.as_ref();
        if !native || !frame.toc().is_single_entry() {
            let groups = image
                .prepare_groups(frame.pass_shifts())
                .map_err(|e| backend(Box::new(e)))?;
            for (idx, group) in groups.lf_groups.into_iter().enumerate() {
                frame
                    .try_parse_lf_group(None, config, Some(group), idx as u32)
                    .ok_or_else(invalid)?
                    .map_err(|e| backend(Box::new(e)))?;
            }
            for (pass, groups) in groups.pass_groups.into_iter().enumerate() {
                for (idx, group) in groups.into_iter().enumerate() {
                    if group.is_empty() {
                        continue;
                    }
                    let mut bits = frame
                        .pass_group_bitstream(pass as u32, idx as u32)
                        .ok_or_else(invalid)?
                        .map_err(|e| backend(Box::new(e)))?;
                    jxl_frame::data::decode_pass_group_modular(
                        &mut bits.bitstream,
                        frame.header(),
                        config,
                        pass as u32,
                        idx as u32,
                        group,
                        false,
                        frame.alloc_tracker(),
                        &pool,
                    )
                    .map_err(|e| backend(Box::new(e)))?;
                }
            }
        }
        image
            .prepare_subimage()
            .map_err(|e| backend(Box::new(e)))?
            .finish(&pool);
        let metadata = &self.image.image_header().metadata;
        let colors = header.encoded_color_channels();
        let skip = if raw { 0 } else { colors };
        let grids = image.image_channels().get(skip..).ok_or_else(invalid)?;
        if grids.len() != planes.len() || grids.len() + skip != colors + self.extra_channels().len()
        {
            return Err(invalid());
        }
        // Restoration operates in layer coordinates before upsampling,
        // cropping, orientation and compositing. Gray uses three identical
        // inputs for the cross-channel edge metric.
        let filter = &header.restoration_filter;
        let mut restored = Vec::new();
        if raw
            && (patches.is_some()
                || splines.is_some()
                || dequant.is_some()
                || header.do_ycbcr
                || filter.gab.enabled()
                || filter.epf.enabled())
        {
            use jxl_frame::filter::{EdgePreservingFilter, Gabor};
            let (w, h) = (header.color_sample_width(), header.color_sample_height());
            if w == 0
                || h == 0
                || u64::from(w) * u64::from(h) > (LIMIT / (6 * size_of::<f32>())) as u64
            {
                return Err(invalid());
            }
            if let Some(scale) = dequant {
                let [y, x, delta, ..] = grids else {
                    return Err(invalid());
                };
                if [x, y, delta]
                    .iter()
                    .any(|g| (g.width(), g.height()) != (w as usize, h as usize))
                {
                    return Err(invalid());
                }
                restored = xyb::dequantize([y.buf(), x.buf(), delta.buf()], w, h, &scale)?;
            } else {
                let depth = self.bit_depth();
                let bias = zero_bias(depth);
                for (channel, grid) in grids[..colors].iter().enumerate() {
                    if !header.do_ycbcr && (grid.width(), grid.height()) != (w as usize, h as usize)
                    {
                        return Err(invalid());
                    }
                    let samples = grid
                        .buf()
                        .iter()
                        .map(|&v| correct_zero_bias(depth.parse_integer_sample(v), bias))
                        .collect();
                    let plane =
                        Image::from_data(grid.width() as u32, grid.height() as u32, samples)
                            .ok_or_else(invalid)?;
                    // JPEG sampling is expanded before restoration, unlike the
                    // frame's independent 2×, 4× or 8× upsampling stage.
                    restored.push(if header.do_ycbcr {
                        chroma::expand(plane, header, channel)?
                    } else {
                        plane
                    });
                }
            }
            if colors == 1 {
                restored.resize(3, restored[0].clone());
            }
            if let Gabor::Enabled(weights) = filter.gab {
                gabor::apply(&mut restored, weights)?;
            }
            if let EdgePreservingFilter::Enabled(params) = &filter.epf {
                epf::apply(&mut restored, params)?;
            }
            restored.truncate(colors);
            if let Some(dict) = patches {
                let k = header.upsampling as usize;
                let count = w as usize * h as usize;
                if grids.len() > LIMIT / size_of::<f32>() / count {
                    return Err(invalid());
                }
                for (i, grid) in grids[colors..].iter().enumerate() {
                    let ec = &self.extra_channels()[i];
                    let factor = header.ec_upsampling[i]
                        .checked_shl(ec.dim_shift)
                        .ok_or_else(invalid)? as usize;
                    let ratio = factor.checked_div(k).ok_or_else(invalid)?;
                    let (gw, gh) = (grid.width(), grid.height());
                    if ratio == 0
                        || gw != (w as usize).div_ceil(ratio)
                        || gh != (h as usize).div_ceil(ratio)
                    {
                        return Err(invalid());
                    }
                    let bias = zero_bias(ec.bit_depth);
                    let mut values: Vec<_> = grid
                        .buf()
                        .iter()
                        .map(|&v| correct_zero_bias(ec.bit_depth.parse_integer_sample(v), bias))
                        .collect();
                    if ratio != 1 {
                        let weights: &[f32] = match ratio {
                            2 => &metadata.up2_weight,
                            4 => &metadata.up4_weight,
                            8 => &metadata.up8_weight,
                            _ => return Err(invalid()),
                        };
                        values = (0..count)
                            .map(|p| {
                                interpolate(
                                    &values,
                                    gw,
                                    gh,
                                    ratio,
                                    weights,
                                    p % w as usize,
                                    p / w as usize,
                                )
                            })
                            .collect();
                    }
                    restored.push(Image::from_data(w, h, values).ok_or_else(invalid)?);
                }
                patch::apply(&mut restored, self.extra_channels(), refs, &dict)?;
            }
            // Spline coordinates refer to the restored, pre-upsampling grid.
            if let Some(curves) = splines {
                if colors == 1 {
                    let mut gray = vec![restored[0].clone(); 3];
                    spline::apply(&mut gray, &curves)?;
                    restored[0] = gray.swap_remove(0);
                } else {
                    spline::apply(&mut restored[..colors], &curves)?;
                }
            }
        }
        let (width, height) = if pre_transform {
            (header.width, header.height)
        } else {
            self.dimensions()
        };
        for (c, (grid, plane)) in grids.iter().zip(planes.iter_mut()).enumerate() {
            if repair.is_some_and(|mask| !mask.is_empty() && !mask[c]) {
                continue;
            }
            let blend = repair.and_then(|_| header.ec_blending_info.get(c));
            let mode = blend.map_or(BlendMode::Replace, |b| b.mode);
            // Self MulAdd keeps the selected background, ignoring the foreground.
            if mode == BlendMode::MulAdd {
                continue;
            }
            let clamp = blend.is_some_and(|b| b.clamp);
            let (depth, k) = if let Some(channel) = (c + skip).checked_sub(colors) {
                let ec = &self.extra_channels()[channel];
                let up = *header.ec_upsampling.get(channel).ok_or_else(invalid)?;
                (
                    ec.bit_depth,
                    up.checked_shl(ec.dim_shift).ok_or_else(invalid)? as usize,
                )
            } else {
                (self.bit_depth(), header.upsampling as usize)
            };
            let filtered = restored.get(c);
            let k = if filtered.is_some() {
                header.upsampling as usize
            } else {
                k
            };
            let (w, h) = filtered.map_or((grid.width(), grid.height()), |p| {
                (p.width() as usize, p.height() as usize)
            });
            if k == 0 || w == 0 || h == 0 || (plane.width(), plane.height()) != (width, height) {
                return Err(invalid());
            }
            if !raw && (k == 1 || (w != 1 && h != 1)) {
                continue;
            }
            if w != (header.width as usize).div_ceil(k) || h != (header.height as usize).div_ceil(k)
            {
                return Err(invalid());
            }
            let bias = zero_bias(depth);
            let sample = |v| correct_zero_bias(depth.parse_integer_sample(v), bias);
            let filtered = filtered.map(Image::data);
            let position = |i: usize| {
                if pre_transform {
                    return Some((i % width as usize, i / width as usize));
                }
                let (_, _, x, y) = metadata.apply_orientation(
                    width,
                    height,
                    (i as u32 % width) as i32,
                    (i as u32 / width) as i32,
                    true,
                );
                // Origins refer to the unoriented canvas. Keep the layer's
                // original sampling phase and mirror at its own boundaries.
                let x = i64::from(x) - i64::from(header.x0);
                let y = i64::from(y) - i64::from(header.y0);
                ((0..i64::from(header.width)).contains(&x)
                    && (0..i64::from(header.height)).contains(&y))
                .then_some((x as usize, y as usize))
            };
            if k == 1 {
                for (i, v) in plane.data_mut().iter_mut().enumerate() {
                    let Some((x, y)) = position(i) else {
                        continue;
                    };
                    let idx = y * w + x;
                    *v = filtered.map_or_else(|| sample(grid.buf()[idx]), |p| p[idx]);
                }
                continue;
            }
            let weights: &[f32] = match k {
                2 => &metadata.up2_weight,
                4 => &metadata.up4_weight,
                8 => &metadata.up8_weight,
                _ => return Err(invalid()),
            };
            let converted;
            let samples = if let Some(data) = filtered {
                data
            } else {
                converted = grid.buf().iter().copied().map(sample).collect::<Vec<_>>();
                &converted
            };
            for (i, v) in plane.data_mut().iter_mut().enumerate() {
                let Some((x, y)) = position(i) else {
                    continue;
                };
                let value = interpolate(samples, w, h, k, weights, x, y);
                // Clamp only the new sample, never the product or sum.
                let new = if clamp { value.clamp(0., 1.) } else { value };
                match mode {
                    BlendMode::Replace => *v = new,
                    BlendMode::Add => *v += new,
                    BlendMode::Mul => *v *= new,
                    BlendMode::Blend => *v += new * (1. - *v),
                    BlendMode::MulAdd => (),
                }
            }
        }
        // Noise is synthesized on the upsampled frame, before color
        // conversion and before this layer is blended onto its background.
        if let Some(params) = noise.filter(|_| raw) {
            self.apply_noise(index, &mut planes[..colors], &params.lut, pre_transform)?;
        }
        if pre_transform {
            return Ok(());
        }
        if raw && header.do_ycbcr {
            let [cb, y, cr, ..] = planes else {
                return Err(invalid());
            };
            jxl_color::ycbcr_to_rgb([cb.data_mut(), y.data_mut(), cr.data_mut()]);
        } else if raw && metadata.xyb_encoded {
            xyb::convert(
                &mut planes[..colors],
                metadata,
                self.xyb_target.as_ref().ok_or_else(invalid)?,
            )?;
        }
        Ok(())
    }
}

fn interpolate(
    samples: &[f32],
    w: usize,
    h: usize,
    k: usize,
    weights: &[f32],
    x: usize,
    y: usize,
) -> f32 {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    let mut sum = 0.;
    for dy in 0..5 {
        let (sy, a) = tap(y, dy, h, k);
        for dx in 0..5 {
            let (sx, b) = tap(x, dx, w, k);
            let value = samples[sy * w + sx];
            lo = lo.min(value);
            hi = hi.max(value);
            // The symmetric filter stores its upper triangle row by row.
            let r = a.min(b);
            sum += value * weights[r * (5 * k - r - 1) / 2 + a.max(b)];
        }
    }
    if lo <= hi {
        sum.clamp(lo, hi)
    } else {
        f32::NAN
    }
}

fn tap(pos: usize, offset: usize, len: usize, k: usize) -> (usize, usize) {
    let idx = (pos / k + offset + 2 * len - 2) % (2 * len);
    let phase = pos % k;
    let weight = if phase < k / 2 {
        5 * phase + offset
    } else {
        5 * (k - phase - 1) + 4 - offset
    };
    (idx.min(2 * len - 1 - idx), weight)
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn singleton_multiply_clamps_only_the_foreground() {
    use crate::{
        JpegXlAnimation,
        JpegXlBlend::{Add, Multiply, Replace},
        JpegXlLayer,
    };
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [
        JpegXlExtraChannelType::Depth,
        JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    });
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let planes = |z: f32, a: f32| {
        [
            Image::new(2, 8, 0.5f32.to_bits()),
            Image::new(1, 4, z.to_bits()),
            Image::new(1, 4, a.to_bits()),
        ]
    };
    let bg = planes(2., 0.25);
    let fg = planes(1.5, 0.5);
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    for clamp in [false, true] {
        for color in [Add, Multiply { clamp }] {
            let overlay = JpegXlLayer {
                planes: &fg,
                blend: color,
                extra_blends: &[Multiply { clamp }, Add],
                info: 1u32.into(),
                ..base
            };
            let bytes = timing
                .encode_layers((2, 8), &[base, overlay], depth, &extras)
                .unwrap();
            let output = JpegXlDecoder::new_checked(&bytes)
                .unwrap()
                .planar_frame(0)
                .unwrap();
            assert_eq!(output[1].data(), &[if clamp { 2. } else { 3. }; 16]);
            assert_eq!(output[2].data(), &[0.75; 16]);
        }
    }
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn raw_color_and_extra_grids_match_independent_render() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [0, 1, 2, 3].map(|dim_shift| JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        dim_shift,
        ..Default::default()
    });
    let plane = |w: u32, h: u32, offset: u32| {
        Image::from_data(w, h, (0..w * h).map(|i| (i * 29 + offset) % 256).collect()).unwrap()
    };
    let mut source = vec![plane(57, 33, 1), plane(57, 33, 2), plane(57, 33, 3)];
    for extra in &extras {
        let k = 1 << extra.dim_shift;
        source.push(plane(57u32.div_ceil(k), 33u32.div_ceil(k), 4));
    }
    let bytes = crate::encode_jpeg_xl_planar_with_metadata(&source, depth, &extras).unwrap();
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    let expected = decoder.planar_frame(0).unwrap();
    let mut raw = vec![Image::new(57, 33, 0.); source.len()];
    decoder.raw_layer(0, &mut raw).unwrap();
    for (c, (plane, reference)) in raw.iter().zip(&expected).enumerate() {
        for (&actual, &value) in plane.data().iter().zip(reference.data()) {
            assert!(
                (actual - value).abs() < 1e-5,
                "channel {c}: {actual} != {value}"
            );
        }
    }
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn cropped_raw_planes_use_layer_local_filter_phase() {
    use crate::{JpegXlAnimation, JpegXlBlend, JpegXlLayer};
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    }];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let source = [
        Image::from_data(2, 7, (0..14).map(|x| x * 13u32).collect()).unwrap(),
        Image::from_data(1, 4, vec![1, 220, 78, 246]).unwrap(),
    ];
    let still = crate::encode_jpeg_xl_planar_with_metadata(&source, depth, &extras).unwrap();
    let expected = JpegXlDecoder::new_checked(&still)
        .unwrap()
        .planar_frame(0)
        .unwrap();
    for origin in [(-1, -1), (3, 1), (1, -3)] {
        let layer = JpegXlLayer {
            planes: &source,
            origin,
            blend: JpegXlBlend::Replace,
            extra_blends: &[],
            references: Default::default(),
            info: 1u32.into(),
        };
        let bytes = timing
            .encode_layers((4, 5), &[layer], depth, &extras)
            .unwrap();
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        let mut raw = vec![Image::new(4, 5, -1.); 2];
        decoder.raw_layer(0, &mut raw).unwrap();
        for (plane, reference) in raw.iter().zip(&expected) {
            for (i, &actual) in plane.data().iter().enumerate() {
                let x = i as i32 % 4 - origin.0;
                let y = i as i32 / 4 - origin.1;
                let value = if (0..2).contains(&x) && (0..7).contains(&y) {
                    reference.data()[(2 * y + x) as usize]
                } else {
                    -1.
                };
                assert_eq!(actual, value);
            }
        }
    }
}
