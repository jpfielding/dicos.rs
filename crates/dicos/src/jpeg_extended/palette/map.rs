use super::PaletteDither;
use crate::img::Image;

// The two-pass quantizer chooses a color for each occupied 5:6:5 cell,
// measuring weighted distance from the cell center. Ties favor earlier entries.
fn lookup(rgb: [i32; 3], bits: u8, palette: &[[u16; 3]], cache: &mut [u16]) -> u16 {
    let shifts = [bits - 5, bits - 6, bits - 5];
    let bin: [usize; 3] = std::array::from_fn(|i| (rgb[i] >> shifts[i]) as usize);
    let index = &mut cache[(bin[0] << 11) | (bin[1] << 5) | bin[2]];
    if *index == u16::MAX {
        let [r, g, b] =
            std::array::from_fn(|i| ((bin[i] as i32) << shifts[i]) + (1 << (shifts[i] - 1)));
        *index = palette
            .iter()
            .enumerate()
            .min_by_key(|(_, p)| {
                (2 * (r - i32::from(p[0]))).pow(2)
                    + (3 * (g - i32::from(p[1]))).pow(2)
                    + (b - i32::from(p[2])).pow(2)
            })
            .unwrap()
            .0 as u16;
    }
    *index
}

// Keep small corrections intact, halve the slope above 1/16 of the
// sample range and cap at 1/8 to avoid streaking in saturated areas.
fn correction(sum: i32, step: i32) -> i32 {
    let error = (sum + 8) >> 4;
    let m = error.abs();
    error.signum() * m.min((step + m) / 2).min(2 * step)
}

pub(super) fn map(
    image: &Image<[u16; 3]>,
    bits: u8,
    palette: &[[u16; 3]],
    dither: PaletteDither,
) -> Image<u16> {
    let range = 1i32 << bits;
    let mut cache = vec![u16::MAX; 1 << 16];
    let mut out = Image::new(image.width(), image.height(), 0);
    if matches!(dither, PaletteDither::None) {
        for (index, rgb) in out.data_mut().iter_mut().zip(image.data()) {
            *index = lookup(rgb.map(i32::from), bits, palette, &mut cache);
        }
        return out;
    }

    // Like djpeg, both dither requests use serpentine Floyd-Steinberg
    // for adaptive or externally supplied palettes. Padding absorbs edges.
    let width = image.width() as usize;
    let mut current = vec![[0; 3]; width + 2];
    let mut next = current.clone();
    for (y, row) in out.data_mut().chunks_exact_mut(width).enumerate() {
        let reverse = y % 2 != 0;
        for i in 0..width {
            let x = if reverse { width - 1 - i } else { i };
            let (back, ahead) = if reverse { (x + 2, x) } else { (x, x + 2) };
            let pixel = image.data()[y * width + x];
            let rgb = std::array::from_fn(|c| {
                (i32::from(pixel[c]) + correction(current[x + 1][c], range / 16))
                    .clamp(0, range - 1)
            });
            row[x] = lookup(rgb, bits, palette, &mut cache);
            let selected = palette[usize::from(row[x])];
            for c in 0..3 {
                let e = rgb[c] - i32::from(selected[c]);
                current[ahead][c] += 7 * e;
                next[back][c] += 3 * e;
                next[x + 1][c] += 5 * e;
                next[ahead][c] += e;
            }
        }
        std::mem::swap(&mut current, &mut next);
        next.fill([0; 3]);
    }
    out
}

#[test]
fn map_prefers_first_entry_at_equal_cell_distance() {
    let image = Image::new(2, 1, [7, 3, 7]);
    // Both entries are equidistant from [4, 2, 4], the cell center.
    let palette = [[1, 2, 4], [7, 2, 4]];
    let indices = map(&image, 8, &palette, PaletteDither::None);
    assert_eq!(indices.data(), &[0, 0]);
}
