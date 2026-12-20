use super::{hierarchy::dct, sample_count_error, CodecError, DctDecodeOptions};
use crate::{jpeg_markers::read_header, GrayImage};

mod downscale;
pub(super) mod fast;
mod integer;
mod reduced;
mod scaled;
mod upscale;

/// Transform used for JPEG encoding or full-size reconstruction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DctMethod {
    /// Accurate integer transform.
    #[default]
    Integer,
    /// Lower-precision integer transform with fewer multiplications.
    Fast,
    /// Floating-point transform.
    Float,
}

/// Reconstruct the native planes of an 8- or 12-bit DCT JPEG in frame order.
///
/// Each plane excludes block padding and retains its own sampling resolution.
/// No chroma interpolation, color conversion or Adobe inversion is applied.
/// Uses the floating-point IDCT. See [DctDecodeOptions::decode_native_planes] for scaling.
pub fn decode_native_planes(data: &[u8]) -> Result<Vec<GrayImage<u16>>, CodecError> {
    decode_native_planes_with_scan_limit(data, super::DEFAULT_COEFFICIENT_SCAN_LIMIT)
}

/// As [decode_native_planes] with a progressive input scan limit.
/// Zero permits any structurally valid progression.
pub fn decode_native_planes_with_scan_limit(
    data: &[u8],
    max_scans: u32,
) -> Result<Vec<GrayImage<u16>>, CodecError> {
    decode_native_planes_with_method(data, DctMethod::Float, max_scans)
}

/// Reconstruct native planes with the chosen inverse transform and progressive
/// scan limit. Zero permits any structurally valid progression.
pub fn decode_native_planes_with_method(
    data: &[u8],
    method: DctMethod,
    max_scans: u32,
) -> Result<Vec<GrayImage<u16>>, CodecError> {
    DctDecodeOptions {
        method,
        max_scans,
        ..Default::default()
    }
    .decode_native_planes(data)
}

impl DctDecodeOptions {
    /// Reconstruct unpadded component planes in frame order before color
    /// conversion or upsampling. At reduced scales, a larger component IDCT
    /// can expand chroma directly. The upsampling preference has no effect.
    pub fn decode_native_planes(&self, data: &[u8]) -> Result<Vec<GrayImage<u16>>, CodecError> {
        let resolved = crate::jpeg_header::resolve_heights(data)?;
        Ok(reconstruct(&resolved, *self)?.planes)
    }
}

struct Native {
    planes: Vec<GrayImage<u16>>,
    factors: Vec<(u8, u8)>,
    grid: (u8, u8),
}

fn reconstruct(data: &[u8], options: DctDecodeOptions) -> Result<Native, CodecError> {
    let header = read_header(data)?;
    let precision = header.precision;
    if !matches!(header.marker, 0xc0..=0xc2 | 0xc9 | 0xca) || !matches!(precision, 8 | 12) {
        return Err(CodecError::Unsupported(
            "expected 8- or 12-bit JPEG DCT".into(),
        ));
    }
    let scale = usize::from(options.scale_eighths);
    if !(1..=16).contains(&scale) || header.height == 0 {
        return Err(sample_count_error());
    }
    super::check_source_pixels(
        header.width.into(),
        header.height.into(),
        options.max_pixels,
    )?;
    let limit = if options.max_blocks == 0 {
        1 << 23
    } else {
        options.max_blocks.min(1 << 23)
    };
    super::coefficient_writer::check_source_blocks(&header, limit)?;
    let (mx, my) = header.components.iter().fold((1, 1), |(x, y), c| {
        (x.max(c.horizontal_sampling), y.max(c.vertical_sampling))
    });
    let mut factors = Vec::new();
    let mut dimensions = Vec::new();
    let mut remaining = 1usize << 28;
    for c in &header.components {
        let (mut x, mut y) = (c.horizontal_sampling, c.vertical_sampling);
        // Grow both axes together when the IDCT can expand chroma directly.
        while scale * usize::from(x / c.horizontal_sampling) < 8
            && mx % (2 * x) == 0
            && my % (2 * y) == 0
        {
            x *= 2;
            y *= 2;
        }
        let w = (usize::from(header.width) * scale * usize::from(x)).div_ceil(8 * usize::from(mx));
        let h = (usize::from(header.height) * scale * usize::from(y)).div_ceil(8 * usize::from(my));
        remaining = remaining
            .checked_sub(w.checked_mul(h).ok_or_else(sample_count_error)?)
            .ok_or_else(sample_count_error)?;
        factors.push((x, y));
        dimensions.push((w as u32, h as u32));
    }
    let mut planes: Vec<_> = dimensions
        .into_iter()
        .map(|(w, h)| GrayImage::new(w, h, 0))
        .collect();
    let visit = |i: usize, x, y, block: &[i32; 64], quant: &[u16; 64]| {
        let plane = planes.get_mut(i).ok_or_else(sample_count_error)?;
        let size = scale * usize::from(factors[i].0 / header.components[i].horizontal_sampling);
        scaled::write_block(plane, precision, options.method, size, (x, y), block, quant)
    };
    if matches!(header.marker, 0xc2 | 0xca) {
        scaled::progressive(data, &header, (mx, my), options.max_scans, visit)?;
    } else {
        dct::visit_sequential_blocks(data, visit)?;
    }
    Ok(Native {
        planes,
        factors,
        grid: (mx, my),
    })
}

/// Sample on the frame grid. The 2:1 triangle filters alternate rounding
/// between adjacent output samples to avoid introducing a constant bias.
fn sample(
    plane: &GrayImage<u16>,
    point: (usize, usize),
    factors: (u8, u8),
    grid: (u8, u8),
    fancy: bool,
) -> u16 {
    let (x, y) = point;
    let (h, v) = factors;
    let (mx, my) = grid;
    let w = plane.width() as usize;
    let height = plane.height() as usize;
    let i = x * usize::from(h) / usize::from(mx);
    let j = y * usize::from(v) / usize::from(my);
    let at = |col: usize, row: usize| u32::from(plane.data()[row * w + col]);
    let a = at(i, j);
    if !fancy || (h == mx && v == my) {
        return a as u16;
    }
    let neighbor = |index: usize, pos: usize, size: usize| {
        if pos % 2 == 0 {
            index.saturating_sub(1)
        } else {
            (index + 1).min(size - 1)
        }
    };
    let right = neighbor(i, x, w);
    let below = neighbor(j, y, height);
    let horizontal = h * 2 == mx && w > 2;
    let vertical = v * 2 == my;
    let value = if horizontal && vertical {
        let b = at(right, j);
        let c = at(i, below);
        let d = at(right, below);
        (9 * a + 3 * (b + c) + d + 8 - (x as u32 & 1)) >> 4
    } else if horizontal && v == my {
        (3 * a + at(right, j) + 1 + (x as u32 & 1)) >> 2
    } else if vertical && h == mx {
        (3 * a + at(i, below) + 1 + (y as u32 & 1)) >> 2
    } else {
        a
    };
    value as u16
}

pub(super) fn render(
    data: &[u8],
    info: &oxiarc_jpeg::ImageInfo,
    options: super::DctDecodeOptions,
    output: Option<super::ColorSpace>,
) -> Result<Vec<u16>, CodecError> {
    use super::ColorSpace;
    let scale = usize::from(options.scale_eighths);
    let (width, height) = (usize::from(info.width), usize::from(info.height));
    let (w, h, n) = (
        (width * scale).div_ceil(8),
        (height * scale).div_ceil(8),
        usize::from(info.num_components),
    );
    let len = w
        .checked_mul(h)
        .and_then(|v| v.checked_mul(n))
        .filter(|&v| v <= 1 << 28)
        .ok_or_else(sample_count_error)?;
    let Native {
        mut planes,
        factors,
        grid,
    } = reconstruct(data, options)?;
    if planes.len() != n || !(1..=4).contains(&n) {
        return Err(sample_count_error());
    }
    if n == 1 {
        return Ok(planes.remove(0).into_data());
    }
    let max = (1u16 << info.precision) - 1;
    let center = i32::from(max / 2) + 1;
    let fancy = options.upsampling == super::Upsampling::Fancy;
    let mut samples = Vec::with_capacity(len);
    for y in 0..h {
        for x in 0..w {
            let mut pixel = [0; 4];
            for (i, (plane, &f)) in planes.iter().zip(&factors).enumerate() {
                pixel[i] = sample(plane, (x, y), f, grid, fancy);
            }
            if output.is_some() {
                if matches!(info.input_color_space, ColorSpace::Ycbcr | ColorSpace::Ycck) {
                    let luma = i32::from(pixel[0]);
                    let cb = i32::from(pixel[1]) - center;
                    let cr = i32::from(pixel[2]) - center;
                    for (channel, delta) in
                        pixel
                            .iter_mut()
                            .zip([91881 * cr, -22554 * cb - 46802 * cr, 116130 * cb])
                    {
                        let rgb = (luma + ((delta + 32768) >> 16)).clamp(0, i32::from(max)) as u16;
                        *channel = if info.input_color_space == ColorSpace::Ycck {
                            max - rgb
                        } else {
                            rgb
                        };
                    }
                }
                if n == 4 && info.has_adobe {
                    for c in &mut pixel {
                        *c = max - *c;
                    }
                }
            }
            samples.extend_from_slice(&pixel[..n]);
        }
    }
    Ok(samples)
}
