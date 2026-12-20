use super::{invalid, CodecError, JpegXlPerceptual};
use jxl_bitstream::{Bitstream, U};
use jxl_oxide::image::{BitDepth, ExtraChannelInfo, SizeHeader};
use jxl_oxide_common::Bundle;

// jixel 0.5.16 forwards only the peak through several of its internal
// configurations. Locate the explicit fixed-size ToneMapping in our own
// still output. Reject unexpected layouts before changing any bits.
fn tone_offset(data: &[u8]) -> Option<usize> {
    let mut bits = Bitstream::new(data.strip_prefix(&[255, 10])?);
    SizeHeader::parse(&mut bits, ()).ok()?;
    if bits.read_bits(2).ok()? != 2 {
        return None;
    }
    bits.skip_bits(3).ok()?;

    // Perceptual stills omit intrinsic size, preview and animation.
    if bits.read_bits(3).ok()? != 0 {
        return None;
    }
    BitDepth::parse(&mut bits, ()).ok()?;
    bits.skip_bits(1).ok()?;
    for _ in 0..bits.read_u32(0, 1, 2 + U(4), 1 + U(12)).ok()? {
        ExtraChannelInfo::parse(&mut bits, ()).ok()?;
    }
    bits.skip_bits(1).ok()?; // XYB
    jxl_color::ColourEncoding::parse(&mut bits, ()).ok()?;
    if bits.read_bool().ok()? {
        return None;
    }
    Some(16 + bits.num_read_bits())
}

impl JpegXlPerceptual {
    pub(super) fn finish_tone(&self, mut data: Vec<u8>) -> Result<Vec<u8>, CodecError> {
        let config = &self.config;
        if config.min_nits == 0. && !config.relative_to_max_display && config.linear_below == 0. {
            return Ok(data);
        }
        let mut stream = data.as_mut_slice();
        if !stream.starts_with(&[255, 10]) {
            loop {
                let (header, len) = crate::jxl_header::box_lengths(stream).ok_or_else(invalid)?;
                let (item, rest) = stream.split_at_mut(len);
                if &item[4..8] == b"jxlc" {
                    stream = &mut item[header..];
                    break;
                }
                stream = rest;
            }
        }
        let offset = tone_offset(stream).ok_or_else(invalid)?;
        let half = |v| u64::from(half::f16::from_f32(v).to_bits());
        let fields = half(config.intensity_target.ok_or_else(invalid)?)
            | (half(config.min_nits) << 16)
            | (u64::from(config.relative_to_max_display) << 32)
            | (half(config.linear_below) << 33);
        for i in 0..49 {
            let at = offset + i;
            let byte = stream.get_mut(at / 8).ok_or_else(invalid)?;
            let mask = 1 << (at % 8);
            *byte = (*byte & !mask) | (((fields >> i) as u8 & 1) << (at % 8));
        }
        Ok(data)
    }
}
