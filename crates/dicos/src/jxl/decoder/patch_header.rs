//! Read the patch dictionary before other LFGlobal features. jxl-frame
//! 0.13 counts only alpha channels when deciding whether a selector is
//! present. The wire format counts all extra channels.
use super::{super::invalid, CodecError, JpegXlDecoder, LIMIT};
use jxl_bitstream::{unpack_signed, Bitstream};
use jxl_frame::data::{
    BlendingModeInformation, PatchBlendMode, PatchRef, PatchTarget, Patches, TocGroupKind,
};

pub(super) fn global(frame: &jxl_oxide::Frame) -> Result<Bitstream<'_>, CodecError> {
    let kind = if frame.toc().is_single_entry() {
        TocGroupKind::All
    } else {
        TocGroupKind::LfGlobal
    };
    Ok(Bitstream::new(frame.data(kind).ok_or_else(invalid)?))
}

impl JpegXlDecoder {
    pub(super) fn patch_slots(&self, index: usize) -> Result<u8, CodecError> {
        let frame = self.image.frame(index).ok_or_else(invalid)?;
        if !frame.header().flags.patches() {
            return Ok(0);
        }
        let mut bits = global(frame)?;
        let dict = parse(&mut bits, frame)?;
        Ok(dict
            .patches
            .iter()
            .fold(0, |mask, p| mask | (1 << p.ref_idx)))
    }
}

pub(super) fn parse(
    bits: &mut Bitstream<'_>,
    frame: &jxl_oxide::Frame,
) -> Result<Patches, CodecError> {
    let h = frame.header();
    let channels = &frame.image_header().metadata.ec_info;
    let extras = channels.len();
    // Only full-rate color permits a separate early upsampling step for
    // extras. Otherwise all patched channels must share the same grid.
    if h.upsampling != 1
        && channels
            .iter()
            .zip(&h.ec_upsampling)
            .any(|(ec, up)| up.checked_shl(ec.dim_shift) != Some(h.upsampling))
    {
        return Err(invalid());
    }
    let mut decoder = jxl_coding::Decoder::parse(bits, 10).map_err(|_| invalid())?;
    decoder.begin(bits).map_err(|_| invalid())?;
    let mut read = |ctx| decoder.read_varint(bits, ctx).map_err(|_| invalid());
    let limit = (u64::from(h.width) * u64::from(h.height) / 16).min(1 << 24) as usize;
    let count = read(0)? as usize;
    if count > limit {
        return Err(invalid());
    }
    let target_bytes =
        size_of::<PatchTarget>() + (extras + 1) * size_of::<BlendingModeInformation>();
    let mut remaining = (LIMIT
        .checked_sub(count * size_of::<PatchRef>())
        .ok_or_else(invalid)?
        / target_bytes)
        .min(limit * 4);
    let mut patches = Vec::new();
    for _ in 0..count {
        let ref_idx = read(1)?;
        if ref_idx >= 4 {
            return Err(invalid());
        }
        let x0 = read(3)?;
        let y0 = read(3)?;
        let width = read(2)?.checked_add(1).ok_or_else(invalid)?;
        let height = read(2)?.checked_add(1).ok_or_else(invalid)?;
        let targets = read(7)?.checked_add(1).ok_or_else(invalid)? as usize;
        remaining = remaining.checked_sub(targets).ok_or_else(invalid)?;
        let mut patch_targets = Vec::new();
        let (mut x, mut y) = (0i32, 0i32);
        for i in 0..targets {
            if i == 0 {
                x = read(4)?.try_into().map_err(|_| invalid())?;
                y = read(4)?.try_into().map_err(|_| invalid())?;
            } else {
                x = x.checked_add(unpack_signed(read(6)?)).ok_or_else(invalid)?;
                y = y.checked_add(unpack_signed(read(6)?)).ok_or_else(invalid)?;
            }
            if x < 0
                || y < 0
                || u64::from(x as u32) + u64::from(width) > u64::from(h.color_sample_width())
                || u64::from(y as u32) + u64::from(height) > u64::from(h.color_sample_height())
            {
                return Err(invalid());
            }
            let mut blending = Vec::with_capacity(extras + 1);
            for _ in 0..=extras {
                let mode = PatchBlendMode::try_from(read(5)?).map_err(|_| invalid())?;
                let alpha_channel = if mode.use_alpha() && extras > 1 {
                    let idx = read(8)?;
                    if idx as usize >= extras {
                        return Err(invalid());
                    }
                    idx
                } else {
                    0
                };
                let clamp = matches!(mode, PatchBlendMode::Mul) || mode.use_alpha();
                blending.push(BlendingModeInformation {
                    mode,
                    alpha_channel,
                    clamp: clamp && read(9)? != 0,
                });
            }
            patch_targets.push(PatchTarget { x, y, blending });
        }
        patches.push(PatchRef {
            ref_idx,
            x0,
            y0,
            width,
            height,
            patch_targets,
        });
    }
    decoder.finalize().map_err(|_| invalid())?;
    Ok(Patches { patches })
}
