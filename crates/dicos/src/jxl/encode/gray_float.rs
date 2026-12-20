use super::{backend, find_box, invalid, CodecError, JpegXlPerceptual};
use jxl_bitstream::{Bitstream, U};
use jxl_oxide::{
    image::{BitDepth, ExtraChannelInfo, SizeHeader},
    ImageHeader,
};
use jxl_oxide_common::Bundle;

impl JpegXlPerceptual {
    pub(super) fn encode_gray_alpha_float(
        &self,
        samples: &[f32],
        width: u32,
        height: u32,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        super::super::sample_count(width, height, 4)?;
        let encode = match bits {
            16 => jixel::encode_image_with_alpha_f16,
            32 => jixel::encode_image_with_alpha_f32,
            _ => return Err(invalid()),
        };
        let rgba: Vec<_> = samples
            .chunks_exact(2)
            .map(|p| [p[0], p[0], p[0], p[1]])
            .collect();
        // A Modular RGB frame has a different plane count from Modular gray.
        // Float gray-alpha needs VarDCT even when lossy Modular is preferred.
        let mut vardct;
        let config = if self.config.lossy_modular == jixel::LossyModular::Off {
            &self.config
        } else {
            vardct = self.config.clone();
            vardct.lossy_modular = jixel::LossyModular::Off;
            &vardct
        };
        let mut data = encode(rgba.as_flattened(), width as usize, height as usize, config)
            .map_err(|e| backend(Box::new(e)))?;
        drop(rgba);
        let boxed = !data.starts_with(&[255, 10]);
        let range = if boxed {
            find_box(&data, b"jxlc")?
        } else {
            0..data.len()
        };
        let start = range.start + if boxed { 8 } else { 0 };
        let stream = data.get(start..range.end).ok_or_else(invalid)?;
        let (old, header) = gray_header(stream).ok_or_else(invalid)?;
        let size = range.len() - old + header.len();
        data.splice(start..start + old, header);
        if boxed {
            data[range.start..range.start + 4]
                .copy_from_slice(&u32::try_from(size).map_err(|_| invalid())?.to_be_bytes());
        }
        self.finish_tone(data)
    }
}

// VarDCT always codes three planes. Keep jixel's frame data and alpha,
// changing only the color declaration and re-aligning the image header.
fn gray_header(stream: &[u8]) -> Option<(usize, Vec<u8>)> {
    let mut all = Bitstream::new(stream);
    ImageHeader::parse(&mut all, ()).ok()?;
    let end = all.num_read_bits();
    let old = end.div_ceil(8);
    let mut bits = Bitstream::new(stream);
    bits.skip_bits(16).ok()?;
    SizeHeader::parse(&mut bits, ()).ok()?;
    if bits.read_bool().ok()? {
        return None;
    }
    if bits.read_bool().ok()? {
        bits.skip_bits(3).ok()?;
        if bits.read_bits(3).ok()? != 0 {
            return None;
        }
    }
    BitDepth::parse(&mut bits, ()).ok()?;
    bits.skip_bits(1).ok()?;
    if bits.read_u32(0, 1, 2 + U(4), 1 + U(12)).ok()? != 1 {
        return None;
    }
    ExtraChannelInfo::parse(&mut bits, ()).ok()?;
    bits.skip_bits(1).ok()?;
    let start = bits.num_read_bits();
    let color = jxl_color::ColourEncoding::parse(&mut bits, ()).ok()?;
    let tail = bits.num_read_bits();
    let fields = match color {
        jxl_color::ColourEncoding::IccProfile(jxl_color::ColourSpace::Rgb) if tail == start + 4 => {
            // RGB (0) and gray (1) are both two-bit enums. Patch just the
            // low bit, preserving ICC data beginning in the last header byte.
            let mut header = stream[..old].to_vec();
            let at = start + 2;
            header[at / 8] |= 1 << (at % 8);
            return Some((old, header));
        }
        jxl_color::ColourEncoding::IccProfile(_) => return None,
        jxl_color::ColourEncoding::Enum(mut color) => {
            color.colour_space = jxl_color::ColourSpace::Grey;
            super::super::modular::color_bytes(&color).ok()?
        }
    };
    let mut probe = Bitstream::new(&fields);
    jxl_color::ColourEncoding::parse(&mut probe, ()).ok()?;
    let n = probe.num_read_bits();
    let mut header = vec![0; (start + n + end - tail).div_ceil(8)];
    for i in 0..start + n + end - tail {
        let (src, j) = if i < start {
            (stream, i)
        } else if i < start + n {
            (&fields[..], i - start)
        } else {
            (stream, i - start - n + tail)
        };
        header[i / 8] |= ((src[j / 8] >> (j % 8)) & 1) << (i % 8);
    }
    Some((old, header))
}

#[test]
fn gray_alpha_keeps_float_depth_with_modular_preference() {
    use super::super::{JpegXlBitDepth, JpegXlDecoder};
    let image = crate::img::Image::new(73, 67, [0.4, 0.6]);
    let writer = JpegXlPerceptual::new(100)
        .unwrap()
        .with_lossy_modular(jixel::LossyModular::Force)
        .with_coding_transform(jixel::CodingTransform::Rgb)
        .unwrap();
    let bytes = writer.encode_float(&image, 32).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert!(matches!(
        decoder.bit_depth(),
        JpegXlBitDepth::FloatSample {
            bits_per_sample: 32,
            ..
        }
    ));
    let planes = decoder.planar_frame(0).unwrap();
    assert_eq!(planes.len(), 2);
    for (p, v) in planes.iter().zip([0.4, 0.6]) {
        assert!(p.data().iter().all(|x| (x - v).abs() < 0.01));
    }
}
