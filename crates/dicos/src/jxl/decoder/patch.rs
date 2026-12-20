//! Apply patches in layer coordinates before spline rendering and color conversion.
use super::{super::invalid, JpegXlExtraChannel};
use crate::{CodecError, GrayImage};
use jxl_frame::data::{PatchBlendMode, Patches};

pub(super) fn apply(
    planes: &mut [GrayImage<f32>],
    extras: &[JpegXlExtraChannel],
    refs: &[Option<Vec<GrayImage<f32>>>; 4],
    patches: &Patches,
) -> Result<(), CodecError> {
    use PatchBlendMode::*;
    let colors = planes.len().checked_sub(extras.len()).ok_or_else(invalid)?;
    if !matches!(colors, 1 | 3) {
        return Err(invalid());
    }
    let shape = |p: &GrayImage<f32>| (p.width(), p.height());
    let (w, h) = shape(&planes[0]);
    if !planes.iter().all(|p| shape(p) == (w, h)) {
        return Err(invalid());
    }
    let has_alpha = extras.iter().any(|ec| ec.is_alpha());
    let mut original = vec![0.; planes.len()];
    // Limit repeated writes even when thousands of patches overlap.
    let mut remaining = super::LIMIT / size_of::<f32>();
    for patch in &patches.patches {
        let source = refs
            .get(patch.ref_idx as usize)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if source.len() != planes.len() || patch.width == 0 || patch.height == 0 {
            return Err(invalid());
        }
        let (sw, sh) = shape(&source[0]);
        if !source.iter().all(|p| shape(p) == (sw, sh))
            || patch.width > sw.saturating_sub(patch.x0)
            || patch.height > sh.saturating_sub(patch.y0)
        {
            return Err(invalid());
        }
        let cost = (patch.width as usize)
            .checked_mul(patch.height as usize)
            .and_then(|v| v.checked_mul(planes.len()))
            .ok_or_else(invalid)?;
        for target in &patch.patch_targets {
            remaining = remaining.checked_sub(cost).ok_or_else(invalid)?;
            if target.x < 0
                || target.y < 0
                || patch.width > w.saturating_sub(target.x as u32)
                || patch.height > h.saturating_sub(target.y as u32)
                || target.blending.len() != extras.len() + 1
            {
                return Err(invalid());
            }
            for (i, mode) in target.blending.iter().enumerate() {
                if mode.mode.use_alpha()
                    && (i != 0 || has_alpha)
                    && mode.alpha_channel as usize >= extras.len()
                {
                    return Err(invalid());
                }
            }
            let color = &target.blending[0];
            // Color Over also produces the output alpha, regardless of its own mode.
            let opacity = (has_alpha && matches!(color.mode, BlendAbove | BlendBelow))
                .then(|| colors + color.alpha_channel as usize);
            for y in 0..patch.height {
                let dest = (target.y as usize + y as usize) * w as usize + target.x as usize;
                let src = (patch.y0 + y) as usize * sw as usize + patch.x0 as usize;
                for dx in 0..patch.width as usize {
                    // All channels of a target read the same pre-patch background.
                    for (v, p) in original.iter_mut().zip(&*planes) {
                        *v = p.data()[dest + dx];
                    }
                    let sample = |c: usize| source[c].data()[src + dx];
                    for (c, p) in planes.iter_mut().enumerate() {
                        let mode = if c < colors || opacity == Some(c) {
                            color
                        } else {
                            &target.blending[1 + c - colors]
                        };
                        let clamp = |v: f32| if mode.clamp { v.clamp(0., 1.) } else { v };
                        let (bg, fg) = (original[c], sample(c));
                        p.data_mut()[dest + dx] = match mode.mode {
                            None => bg,
                            Replace => fg,
                            Add => bg + fg,
                            Mul => bg * clamp(fg),
                            BlendAbove | BlendBelow if c < colors && !has_alpha => fg,
                            MulAddAbove | MulAddBelow if c < colors && !has_alpha => bg + fg,
                            _ => {
                                let a = mode.alpha_channel as usize;
                                let alpha = colors + a;
                                let (top, bottom, ta, ba) =
                                    if matches!(mode.mode, BlendBelow | MulAddBelow) {
                                        (bg, fg, clamp(original[alpha]), sample(alpha))
                                    } else {
                                        (fg, bg, clamp(sample(alpha)), original[alpha])
                                    };
                                if matches!(mode.mode, MulAddAbove | MulAddBelow) {
                                    if c == alpha {
                                        bottom
                                    } else {
                                        bottom + top * ta
                                    }
                                } else {
                                    let out = 1. - (1. - ta) * (1. - ba);
                                    if c == alpha {
                                        out
                                    } else if extras[a].alpha_associated() == Some(true) {
                                        top + bottom * (1. - ta)
                                    } else if out > 0. {
                                        (top * ta + bottom * ba * (1. - ta)) / out
                                    } else {
                                        0.
                                    }
                                }
                            }
                        };
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jxl_frame::data::{BlendingModeInformation, PatchRef, PatchTarget};
    use PatchBlendMode::*;

    fn patch(mode: PatchBlendMode) -> Patches {
        let info = |mode| BlendingModeInformation {
            mode,
            alpha_channel: 0,
            clamp: true,
        };
        Patches {
            patches: vec![PatchRef {
                ref_idx: 1,
                x0: 1,
                y0: 0,
                width: 1,
                height: 1,
                patch_targets: vec![PatchTarget {
                    x: 0,
                    y: 1,
                    blending: vec![info(mode), info(None)],
                }],
            }],
        }
    }

    #[test]
    fn opaque_color_copies_patch_in_both_directions() {
        let mut refs: [Option<Vec<GrayImage<f32>>>; 4] = Default::default();
        refs[1] = Some(vec![GrayImage::new(2, 1, 2.)]);
        for mode in [BlendAbove, BlendBelow] {
            let mut patches = patch(mode);
            patches.patches[0].patch_targets[0].blending.pop();
            let mut planes = [GrayImage::new(1, 2, 4.)];
            apply(&mut planes, &[], &refs, &patches).unwrap();
            assert_eq!(planes[0].data(), &[4., 2.]);
        }
    }

    #[test]
    fn all_modes_and_alpha_override() {
        let alpha = JpegXlExtraChannel {
            ty: super::super::JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            ..Default::default()
        };
        let mut refs: [Option<Vec<GrayImage<f32>>>; 4] = Default::default();
        refs[1] = Some(vec![GrayImage::new(2, 1, 2.), GrayImage::new(2, 1, 0.25)]);
        for (mode, color, a) in [
            (None, 4., 0.5),
            (Replace, 2., 0.5),
            (Add, 6., 0.5),
            (Mul, 4., 0.5),
            (BlendAbove, 3.2, 0.625),
            (BlendBelow, 3.6, 0.625),
            (MulAddAbove, 4.5, 0.5),
            (MulAddBelow, 4., 0.5),
        ] {
            let mut planes = [GrayImage::new(1, 2, 4.), GrayImage::new(1, 2, 0.5)];
            apply(
                &mut planes,
                std::slice::from_ref(&alpha),
                &refs,
                &patch(mode),
            )
            .unwrap();
            assert_eq!(planes[0].data(), &[4., color], "{mode:?}");
            assert_eq!(planes[1].data(), &[0.5, a], "{mode:?}");
        }
    }

    #[test]
    fn extra_reads_original_alpha_before_replacement() {
        let mut refs: [Option<Vec<GrayImage<f32>>>; 4] = Default::default();
        let alpha = JpegXlExtraChannel {
            ty: super::super::JpegXlExtraChannelType::Alpha {
                alpha_associated: true,
            },
            ..Default::default()
        };
        let mut patches = patch(Replace);
        let modes = &mut patches.patches[0].patch_targets[0].blending;
        modes[1].mode = Replace;
        modes.push(BlendingModeInformation {
            mode: BlendBelow,
            alpha_channel: 0,
            clamp: true,
        });
        refs[1] = Some([2., 0.25, 8.].map(|v| GrayImage::new(2, 1, v)).into());
        let mut planes = [4., 0.5, 1.].map(|v| GrayImage::new(1, 2, v));
        apply(&mut planes, &[alpha, Default::default()], &refs, &patches).unwrap();
        assert_eq!(planes.map(|p| p.data()[1]), [2., 0.25, 5.]);
    }

    #[test]
    fn invalid_patch_coordinates_and_missing_references() {
        let mut planes = [GrayImage::new(1, 2, 0.)];
        let mut refs: [Option<Vec<GrayImage<f32>>>; 4] = Default::default();
        let mut patches = patch(Replace);
        patches.patches[0].patch_targets[0].blending.pop();
        assert!(apply(&mut planes, &[], &refs, &patches).is_err());
        refs[1] = Some(vec![GrayImage::new(2, 1, 1.)]);
        apply(&mut planes, &[], &refs, &patches).unwrap();
        patches.patches[0].patch_targets[0].y = -1;
        assert!(apply(&mut planes, &[], &refs, &patches).is_err());
        patches.patches[0].patch_targets[0].y = 0;
        patches.patches[0].x0 = u32::MAX;
        assert!(apply(&mut planes, &[], &refs, &patches).is_err());
    }
}
