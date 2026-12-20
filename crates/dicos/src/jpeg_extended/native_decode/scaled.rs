//! Separable scaled IDCT with 13-bit fixed-point basis weights.
//! The first pass retains two fractional bits at 8-bit precision and
//! one at 12-bit precision. The row pass includes JPEG's factor of 1/8.
use super::{fast, integer, reduced, sample_count_error, CodecError, DctMethod, GrayImage};
use crate::jpeg_extended::{hierarchy::dct, DctCrop};

fn dot(a: &[i64; 8], weights: &[i32; 8], shift: u32) -> i64 {
    let sum: i64 = a.iter().zip(weights).map(|(&x, &w)| x * i64::from(w)).sum();
    (sum + (1 << (shift - 1))) >> shift
}

pub(super) fn write_block(
    output: &mut GrayImage<u16>,
    precision: u8,
    method: DctMethod,
    size: usize,
    (col, row): (usize, usize),
    block: &[i32; 64],
    quantization: &[u16; 64],
) -> Result<(), CodecError> {
    let (width, height) = (output.width() as usize, output.height() as usize);
    let samples = output.data_mut();
    let (x, y) = (col * size, row * size);
    if x >= width || y >= height {
        return Err(sample_count_error());
    }
    let center = 1i64 << (precision - 1);
    let extra = if precision == 8 { 2 } else { 1 };
    if block[1..].iter().all(|&ac| ac == 0) {
        let dc = i64::from(block[0]) * i64::from(quantization[0]);
        // The fast 8×8 transform truncates its final shift.
        let bias = if size == 8 && method == DctMethod::Fast {
            0
        } else {
            4
        };
        let sample = (center + ((dc + bias) >> 3)).clamp(0, 2 * center - 1) as u16;
        for r in y..(y + size).min(height) {
            let start = r * width + x;
            samples[start..start + (width - x).min(size)].fill(sample);
        }
        return Ok(());
    }
    if matches!(size, 1 | 2 | 4 | 8) {
        let full;
        let small;
        let values: &[i32] = if size == 8 {
            full = match method {
                DctMethod::Float => dct::idct::<false>(block, quantization),
                DctMethod::Integer => integer::idct(block, quantization, precision),
                DctMethod::Fast => fast::idct(block, quantization, precision),
            };
            &full
        } else {
            small = reduced::idct(block, quantization, precision, size);
            &small
        };
        for r in 0..size.min(height - y) {
            let start = (y + r) * width + x;
            let dst = &mut samples[start..start + (width - x).min(size)];
            for (sample, &v) in dst.iter_mut().zip(&values[r * size..]) {
                *sample = (i64::from(v) + center).clamp(0, 2 * center - 1) as u16;
            }
        }
        return Ok(());
    }
    let basis = match size {
        3 | 5..=7 => super::downscale::basis(size),
        9..=16 => super::upscale::basis(size),
        _ => return Err(sample_count_error()),
    };
    let mut rows = [[0i64; 8]; 16];
    for col in 0..size.min(8) {
        let column = std::array::from_fn(|k| {
            let i = 8 * k + col;
            let value = i64::from(block[i]) * i64::from(quantization[i]);
            value.clamp(i32::MIN.into(), i32::MAX.into())
        });
        for (row, weights) in rows.iter_mut().zip(basis) {
            row[col] = dot(&column, weights, 13 - extra);
        }
    }
    for (r, row) in rows.iter().take(size.min(height - y)).enumerate() {
        let start = (y + r) * width + x;
        for (dst, weights) in samples[start..start + (width - x).min(size)]
            .iter_mut()
            .zip(basis)
        {
            let value = center + dot(row, weights, 16 + extra);
            *dst = value.clamp(0, 2 * center - 1) as u16;
        }
    }
    Ok(())
}

// Progressive scans revisit earlier blocks. For oversized frames, replay
// the scans for aligned strips, retaining significance outside each strip.
pub(super) fn progressive(
    data: &[u8],
    info: &crate::jpeg_markers::Header,
    (mx, my): (u8, u8),
    scans: u32,
    mut visit: impl FnMut(usize, usize, usize, &[i32; 64], &[u16; 64]) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    let rows = 8 * usize::from(my);
    let per_row = usize::from(info.width).div_ceil(8 * usize::from(mx))
        * info
            .components
            .iter()
            .map(|c| usize::from(c.horizontal_sampling) * usize::from(c.vertical_sampling))
            .sum::<usize>();
    let height = usize::from(info.height);
    let full = height.div_ceil(rows) * per_row <= 1 << 21;
    // At most 64 MiB of significance masks plus 448 MiB of blocks.
    let strip = if full {
        height
    } else {
        // Balance the strips to minimize peak storage without adding passes.
        let total = height.div_ceil(rows);
        let passes = total.div_ceil((7 << 18) / per_row);
        total.div_ceil(passes) * rows
    };
    for top in (0..height).step_by(strip) {
        let planes = if full {
            dct::read_coefficients_with_scan_limit(data, scans)?
        } else {
            dct::read_cropped_coefficients(
                data,
                DctCrop {
                    x: 0,
                    y: top as u16,
                    width: info.width,
                    height: strip.min(height - top) as u16,
                },
                Some(scans),
            )?
        };
        for (i, plane) in planes.into_iter().enumerate() {
            let cols = plane.width.div_ceil(8);
            let start = top / rows * usize::from(info.components[i].vertical_sampling);
            for (j, block) in plane.blocks.iter().enumerate() {
                visit(i, j % cols, start + j / cols, block, &plane.quantization)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_rounding_and_ac_truncation() {
        for size in [3, 5, 6, 7, 9, 10, 11, 12, 13, 14, 15, 16] {
            for precision in [8, 12] {
                let mut blocks = [[0; 64]; 4];
                for (block, dc) in blocks.iter_mut().zip([-5, -4, 3, 4]) {
                    block[0] = dc;
                    if size < 8 && dc > 0 {
                        // The first excluded frequency must not affect the output.
                        block[size] = 1024;
                        block[size * 8] = -1024;
                    }
                }
                let mut out = GrayImage::new(size as u32 + 1, size as u32 + 1, 0);
                for (i, block) in blocks.iter().enumerate() {
                    write_block(
                        &mut out,
                        precision,
                        DctMethod::Integer,
                        size,
                        (i % 2, i / 2),
                        block,
                        &[1; 64],
                    )
                    .unwrap();
                }
                let mid = 1u16 << (precision - 1);
                for y in 0..=size {
                    for x in 0..=size {
                        let value = match (x == size, y == size) {
                            (false, false) => mid - 1,
                            (true, true) => mid + 1,
                            _ => mid,
                        };
                        assert_eq!(out.row(y as u32)[x], value);
                    }
                }
            }
        }
    }
}
