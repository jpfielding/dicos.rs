//! Decode Modular global data with patches or native YCbCr grids.
//! jxl-frame 0.13 uses JPEG block padding even for Modular, which adds
//! spurious samples to full-rate channels when a subsampled axis is odd.
use super::{super::invalid, backend, chroma, patch_header, CodecError};
use jxl_frame::{data::Patches, header::Encoding};
use jxl_modular::{ChannelShift, MaConfig, MaConfigParams, Modular, ModularParams};
use jxl_oxide_common::Bundle;
use jxl_vardct::LfChannelDequantization;

pub(super) struct NativeGrid {
    pub modular: Modular<i32>,
    pub config: Option<MaConfig>,
    pub patches: Option<Patches>,
    pub weights: LfChannelDequantization,
    pub splines: Option<jxl_frame::data::Splines>,
    pub noise: Option<jxl_frame::data::NoiseParameters>,
}

pub(super) fn decode(frame: &jxl_oxide::Frame) -> Result<NativeGrid, CodecError> {
    let h = frame.header();
    let metadata = &frame.image_header().metadata;
    if !frame.is_loading_done()
        || h.encoding != Encoding::Modular
        || h.ec_upsampling.len() != metadata.ec_info.len()
    {
        return Err(invalid());
    }
    let mut bits = patch_header::global(frame)?;
    let patches = h
        .flags
        .patches()
        .then(|| patch_header::parse(&mut bits, frame))
        .transpose()?;
    // Follow jxl-frame's LFGlobal validation and allocation limits. Modular
    // has no VarDCT global section between dequantization and the MA tree.
    let splines = h
        .flags
        .splines()
        .then(|| jxl_frame::data::Splines::parse(&mut bits, h))
        .transpose()
        .map_err(|e| backend(Box::new(e)))?;
    let noise = h
        .flags
        .noise()
        .then(|| jxl_frame::data::NoiseParameters::parse(&mut bits, ()))
        .transpose()
        .map_err(|e| backend(Box::new(e)))?;
    let weights =
        LfChannelDequantization::parse(&mut bits, ()).map_err(|e| backend(Box::new(e)))?;
    if [
        weights.m_x_lf_unscaled(),
        weights.m_y_lf_unscaled(),
        weights.m_b_lf_unscaled(),
    ]
    .iter()
    .any(|&v| v < 1e-8 || !v.is_finite())
    {
        return Err(invalid());
    }
    let tracker = frame.alloc_tracker();
    let colors = h.encoded_color_channels();
    let channels = colors + metadata.ec_info.len();
    let samples = (u64::from(h.width) * u64::from(h.height))
        .checked_mul(channels as u64)
        .ok_or_else(invalid)?;
    let config = if bits.read_bool().map_err(|e| backend(Box::new(e)))? {
        let limits = MaConfigParams {
            tracker,
            node_limit: (1024 + samples / 16).min(1 << 22) as usize,
            depth_limit: 2048,
        };
        Some(MaConfig::parse(&mut bits, limits).map_err(|e| backend(Box::new(e)))?)
    } else {
        None
    };
    let mut shifts = Vec::with_capacity(channels);
    for i in 0..colors {
        let (x, y) = chroma::shifts(h.jpeg_upsampling, i);
        shifts.push(ChannelShift::Raw(x, y));
    }
    for (&up, extra) in h.ec_upsampling.iter().zip(&metadata.ec_info) {
        // Frame::parse has checked cumulative shifts against the color grid.
        let shift = (up.trailing_zeros() + extra.dim_shift)
            .checked_sub(h.upsampling.trailing_zeros())
            .ok_or_else(invalid)?;
        shifts.push(ChannelShift::from_shift(shift));
    }
    let params = ModularParams::new(
        h.color_sample_width(),
        h.color_sample_height(),
        h.group_dim(),
        metadata.bit_depth.bits_per_sample(),
        shifts,
        config.as_ref(),
        tracker,
    );
    let mut modular = Modular::<i32>::parse(&mut bits, params).map_err(|e| backend(Box::new(e)))?;
    let image = modular.image_mut().ok_or_else(invalid)?;
    let mut global = image.prepare_gmodular().map_err(|e| backend(Box::new(e)))?;
    global
        .decode(&mut bits, 0, false)
        .map_err(|e| backend(Box::new(e)))?;
    if global.is_partial() {
        return Err(invalid());
    }
    Ok(NativeGrid {
        modular,
        config,
        weights,
        patches,
        splines,
        noise,
    })
}
