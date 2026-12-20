//! Uniform one-pass color grids compatible with libjpeg's jquant1.
use super::{IndexedRgb, PaletteDither};
use crate::img::Image;

pub(super) fn quantize(
    image: &Image<[u16; 3]>,
    bits: u8,
    colors: usize,
    dither: PaletteDither,
) -> IndexedRgb {
    // Start with a cube, then spend remaining colors on green, red and blue.
    let mut root = 2usize;
    while (root + 1).pow(3) <= colors {
        root += 1;
    }
    let mut levels = [root; 3];
    loop {
        let mut changed = false;
        for c in [1, 0, 2] {
            let mut next = levels;
            next[c] += 1;
            if next.iter().product::<usize>() > colors {
                break;
            }
            levels = next;
            changed = true;
        }
        if !changed {
            break;
        }
    }
    grid(
        image.width(),
        image.height(),
        image.data().as_flattened(),
        levels,
        bits,
        dither,
    )
}

pub(super) fn gray(
    image: &Image<u16>,
    bits: u8,
    colors: usize,
    dither: PaletteDither,
) -> IndexedRgb {
    grid(
        image.width(),
        image.height(),
        image.data(),
        [colors],
        bits,
        dither,
    )
}

// Generate the 16x16 Bayer matrix by recursively subdividing quadrants.
fn bayer(x: usize, y: usize) -> i32 {
    (0..4).fold(0, |v, i| {
        4 * v + [[0, 3], [2, 1]][(y >> i) & 1][(x >> i) & 1]
    })
}

fn grid<const N: usize>(
    width: u32,
    height: u32,
    samples: &[u16],
    levels: [usize; N],
    bits: u8,
    dither: PaletteDither,
) -> IndexedRgb {
    let max = (1i32 << bits) - 1;
    let mut palette = vec![[0; 3]; levels.iter().product()];
    let mut indices = Image::new(width, height, 0u16);
    let width = width as usize;
    let diffuse = matches!(dither, PaletteDither::FloydSteinberg);
    let mut stride = 1;
    for c in (0..N).rev() {
        let steps = levels[c] as i32 - 1;
        let representative = |level: i32| (level * max + steps / 2) / steps;
        for (i, color) in palette.iter_mut().enumerate() {
            let value = representative((i / stride % levels[c]) as i32) as u16;
            if N == 1 {
                color.fill(value);
            } else {
                color[c] = value;
            }
        }
        let size = if diffuse { width + 2 } else { 0 };
        let mut current = vec![0i32; size];
        let mut next = vec![0i32; size];
        for (y, row) in indices.data_mut().chunks_exact_mut(width).enumerate() {
            let reverse = diffuse && y % 2 == 1;
            for col in 0..width {
                let x = if reverse { width - 1 - col } else { col };
                let correction = match dither {
                    PaletteDither::None => 0,
                    PaletteDither::Ordered => (255 - 2 * bayer(x, y)) * max / (512 * steps),
                    PaletteDither::FloydSteinberg => (current[x + 1] + 8) >> 4,
                };
                let sample = i32::from(samples[(y * width + x) * N + c]);
                let value = (sample + correction).clamp(0, max);
                // Round the midpoint first, assigning ties to the lower level.
                let level = ((2 * value - 1) * steps + max - 1) / (2 * max);
                row[x] += (level as usize * stride) as u16;
                if diffuse {
                    let error = value - representative(level);
                    let (back, forward) = if reverse { (x + 2, x) } else { (x, x + 2) };
                    current[forward] += 7 * error;
                    next[back] += 3 * error;
                    next[x + 1] += 5 * error;
                    next[forward] += error;
                }
            }
            std::mem::swap(&mut current, &mut next);
            next.fill(0);
        }
        stride *= levels[c];
    }
    IndexedRgb { palette, indices }
}
