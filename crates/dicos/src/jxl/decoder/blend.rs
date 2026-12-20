//! Oriented frame blending following libjxl's blending.cc and alpha.cc.
use super::*;
use jxl_oxide::frame::BlendMode;

/// All planes are oriented and at canvas resolution. Each background
/// plane, including alpha, comes from its own reference slot.
pub(super) fn composite(
    header: &jxl_oxide::FrameHeader,
    extras: &[JpegXlExtraChannel],
    refs: &[Option<Vec<Image<f32>>>; 4],
    foreground: &mut [Image<f32>],
    metadata: &jxl_oxide::image::ImageMetadata,
    (color, extra_modes): (&BlendingInfo, &[BlendingInfo]),
) -> Result<(), CodecError> {
    use BlendMode::*;
    let invalid = super::super::invalid;
    let colors = foreground
        .len()
        .checked_sub(extras.len())
        .ok_or_else(invalid)?;
    if !matches!(colors, 1 | 3) || extras.len() != extra_modes.len() {
        return Err(invalid());
    }
    let (width, height) = (foreground[0].width(), foreground[0].height());
    let same_size = |p: &Image<f32>| (p.width(), p.height()) == (width, height);
    if width == 0 || height == 0 || !foreground.iter().all(same_size) {
        return Err(invalid());
    }

    let has_alpha = extras.iter().any(|ec| ec.is_alpha());
    let modes = std::iter::repeat_n(color, colors).chain(extra_modes);
    let mut sources = Vec::with_capacity(foreground.len());
    for (channel, mode) in modes.clone().enumerate() {
        if matches!(mode.mode, Blend | MulAdd)
            && (channel >= colors || has_alpha)
            && mode.alpha_channel as usize >= extras.len()
        {
            return Err(invalid());
        }
        let source = mode.source;
        let slot = refs.get(source as usize).ok_or_else(invalid)?;
        let plane = if let Some(frame) = slot {
            if frame.len() != foreground.len() || !same_size(&frame[channel]) {
                return Err(invalid());
            }
            Some(frame[channel].data())
        } else {
            None
        };
        sources.push(plane);
    }

    // Clip in encoded coordinates before orienting the inclusive corners.
    // This also handles negative origins without overflowing i32.
    let (w, h, _, _) = metadata.apply_orientation(width, height, 0, 0, true);
    let clip = |start: i32, size: u32, limit: u32| {
        let end = (i64::from(start) + i64::from(size)).min(i64::from(limit));
        (start.max(0), end.max(0) as i32)
    };
    let (x0, x1) = clip(header.x0, header.width, w);
    let (y0, y1) = clip(header.y0, header.height, h);
    let (left, right, top, bottom) = if x0 >= x1 || y0 >= y1 {
        (0, 0, 0, 0)
    } else {
        let (_, _, ax, ay) = metadata.apply_orientation(w, h, x0, y0, false);
        let (_, _, bx, by) = metadata.apply_orientation(w, h, x1 - 1, y1 - 1, false);
        (
            ax.min(bx) as usize,
            ax.max(bx) as usize + 1,
            ay.min(by) as usize,
            ay.max(by) as usize + 1,
        )
    };
    let stride = width as usize;
    if (left, right, top, bottom) != (0, stride, 0, height as usize) {
        // Even Replace inherits the selected reference outside the crop.
        for (plane, source) in foreground.iter_mut().zip(&sources) {
            let mut copy = |range: std::ops::Range<usize>| {
                let dst = &mut plane.data_mut()[range.clone()];
                if let Some(src) = source {
                    dst.copy_from_slice(&src[range]);
                } else {
                    dst.fill(0.);
                }
            };
            copy(0..top * stride);
            copy(bottom * stride..height as usize * stride);
            for row in top..bottom {
                let offset = row * stride;
                copy(offset..offset + left);
                copy(offset + right..offset + stride);
            }
        }
    }

    // The color Over operation produces its own alpha, superseding the
    // corresponding extra-channel output, even if its blend mode differs.
    let override_alpha =
        (has_alpha && color.mode == Blend).then_some(colors + color.alpha_channel as usize);
    let mut original = vec![0.; foreground.len()];
    for row in top..bottom {
        for i in row * stride + left..row * stride + right {
            for (value, plane) in original.iter_mut().zip(foreground.iter()) {
                *value = plane.data()[i];
            }
            let base = |c: usize| sources[c].map_or(0., |p| p[i]);
            for (c, (mode, plane)) in modes.clone().zip(foreground.iter_mut()).enumerate() {
                let mode = if override_alpha == Some(c) {
                    color
                } else {
                    mode
                };
                let clamp = |v: f32| if mode.clamp { v.clamp(0., 1.) } else { v };
                let fg = original[c];
                let bg = base(c);
                plane.data_mut()[i] = match mode.mode {
                    Replace => fg,
                    Add => bg + fg,
                    Mul => bg * clamp(fg),
                    Blend if c < colors && !has_alpha => fg,
                    MulAdd if c < colors && !has_alpha => bg + fg,
                    MulAdd => {
                        let alpha = colors + mode.alpha_channel as usize;
                        if alpha == c {
                            bg
                        } else {
                            bg + fg * clamp(original[alpha])
                        }
                    }
                    Blend => {
                        let a = mode.alpha_channel as usize;
                        let alpha = colors + a;
                        let top = clamp(original[alpha]);
                        let bottom = base(alpha);
                        let opacity = 1. - (1. - top) * (1. - bottom);
                        if alpha == c {
                            opacity
                        } else if extras[a].alpha_associated() == Some(true) {
                            fg + bg * (1. - top)
                        } else {
                            let inv = if opacity > 0. { opacity.recip() } else { 0. };
                            (fg * top + bg * bottom * (1. - top)) * inv
                        }
                    }
                };
            }
        }
    }
    Ok(())
}
