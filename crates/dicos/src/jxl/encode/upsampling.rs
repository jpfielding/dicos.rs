use super::{checked_samples, config, encode_integer, CodecError};
use crate::{
    img::Image, JpegXlBitDepth, JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlModularOptions,
};

/// Encode integer-scaled artwork losslessly using nearest-neighbor upsampling.
/// Uniform 2×2, 4×4 or 8×8 cells are stored at reduced resolution, including
/// partial cells at image boundaries. Other content can remain full size.
/// An RGB image with a repeated region can gain an opaque alpha channel.
/// Supply 8-, 10-, 12- or 16-bit samples with straight alpha if present.
pub fn encode_jpeg_xl_with_upsampling<const N: usize>(
    image: &Image<[u16; N]>,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    let samples = checked_samples(image, bits)?;
    // jixel 0.5.16 downsample indexes two empty planes for gray input.
    // Its nonprogressive RGB path also auto-detects neutral colors.
    let color = N >= 3 && image.data().iter().any(|p| p[0] != p[1] || p[1] != p[2]);
    if !color {
        return encode_neutral(image, bits);
    }
    let options = config(100)
        .with_lossless(true)
        .with_fill_invisible(false)
        .with_progressive(false)
        .with_upsampling(true);
    encode_integer(samples, image.width(), image.height(), N, bits, &options)
}

fn encode_neutral<const N: usize>(
    image: &Image<[u16; N]>,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    let canvas = (image.width(), image.height());
    let width = canvas.0 as usize;
    let pixels = image.data();
    let step = [8, 4, 2]
        .into_iter()
        .find(|&step| {
            pixels.chunks_exact(width).enumerate().all(|(y, row)| {
                let first = (y - y % step) * width;
                row.iter()
                    .enumerate()
                    .all(|(x, p)| *p == pixels[first + x - x % step])
            })
        })
        .unwrap_or(1);
    let factor = step as u32;
    let mut planes = Vec::with_capacity(N);
    for c in 0..N {
        let values = pixels
            .chunks_exact(width)
            .step_by(step)
            .flat_map(|row| row.iter().step_by(step).map(|p| u32::from(p[c])))
            .collect();
        planes.push(
            Image::from_data(canvas.0.div_ceil(factor), canvas.1.div_ceil(factor), values)
                .ok_or_else(super::invalid)?,
        );
    }
    let depth = JpegXlBitDepth::IntegerSample {
        bits_per_sample: bits.into(),
    };
    let alpha = JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    };
    let extras = if N % 2 == 0 {
        std::slice::from_ref(&alpha)
    } else {
        &[]
    };
    let options = JpegXlModularOptions::default();
    if factor == 1 {
        options.encode(&planes, depth, extras)
    } else {
        options.encode_nearest(canvas, factor, &planes, depth, extras)
    }
}
