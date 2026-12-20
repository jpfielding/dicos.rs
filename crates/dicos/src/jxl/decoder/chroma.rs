//! JPEG XL's centered 2:1 JPEG chroma reconstruction, before restoration.
use super::*;

pub(super) fn expand(
    plane: Image<f32>,
    header: &jxl_oxide::FrameHeader,
    channel: usize,
) -> Result<Image<f32>, CodecError> {
    resize(
        plane,
        header.color_sample_width(),
        header.color_sample_height(),
        header.jpeg_upsampling,
        channel,
    )
}

// Sampling selectors 1, 2 and 3 double both axes, X only and Y
// only, respectively. The largest factor sets each axis's grid.
pub(super) fn shifts(sampling: [u32; 3], channel: usize) -> (i32, i32) {
    let axis = |selector| {
        let full = |s: u32| s == 1 || s == selector;
        i32::from(sampling.into_iter().any(full) && !full(sampling[channel]))
    };
    (axis(2), axis(3))
}

fn resize(
    plane: Image<f32>,
    width: u32,
    height: u32,
    sampling: [u32; 3],
    channel: usize,
) -> Result<Image<f32>, CodecError> {
    let invalid = super::super::invalid;
    if channel >= 3
        || sampling.iter().any(|&s| s > 3)
        || width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > (LIMIT / size_of::<f32>()) as u64
    {
        return Err(invalid());
    }
    let (sx, sy) = shifts(sampling, channel);
    let w = width.div_ceil(1 << sx);
    let h = height.div_ceil(1 << sy);
    if plane.width() != w || plane.height() != h {
        return Err(invalid());
    }
    if (w, h) == (width, height) {
        return Ok(plane);
    }
    let mut output = Image::new(width, height, 0.);
    let indices = |pos: usize, len: usize| {
        let center = pos / 2;
        let adjacent = if pos % 2 == 0 {
            center.saturating_sub(1)
        } else {
            (center + 1).min(len - 1)
        };
        (center, adjacent)
    };
    let interpolate = |center: f32, adjacent: f32| adjacent.mul_add(0.25, center * 0.75);
    let w = w as usize;
    let horizontal_sample = |x: usize, y: usize| {
        let row = &plane.data()[y * w..][..w];
        if sx != 0 {
            let (c, a) = indices(x, w);
            interpolate(row[c], row[a])
        } else {
            row[x]
        }
    };
    for (y, row) in output
        .data_mut()
        .chunks_exact_mut(width as usize)
        .enumerate()
    {
        if sy != 0 {
            let (c, a) = indices(y, h as usize);
            for (x, v) in row.iter_mut().enumerate() {
                *v = interpolate(horizontal_sample(x, c), horizontal_sample(x, a));
            }
        } else {
            for (x, v) in row.iter_mut().enumerate() {
                *v = horizontal_sample(x, y);
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_canvas_preserves_native_grid_and_interpolates_both_axes() {
        let sampling = [0, 1, 0];
        let cb = Image::from_data(2, 2, vec![0., 4., 8., 12.]).unwrap();
        assert_eq!(
            resize(cb, 3, 3, sampling, 0).unwrap().data(),
            &[0., 1., 3., 2., 3., 5., 6., 7., 9.]
        );
        let y = Image::from_data(3, 3, (0..9).map(|i| i as f32).collect()).unwrap();
        assert_eq!(resize(y.clone(), 3, 3, sampling, 1).unwrap(), y);
        assert!(resize(Image::new(4, 4, 0.), 3, 3, sampling, 1).is_err());
    }

    #[test]
    fn shifts_use_relative_channel_sampling() {
        for selector in 0..=3 {
            assert_eq!(shifts([selector; 3], 1), (0, 0));
        }
        let mixed = [2, 3, 0];
        assert_eq!(shifts(mixed, 0), (0, 1));
        assert_eq!(shifts(mixed, 1), (1, 0));
        assert_eq!(shifts(mixed, 2), (1, 1));
        let plane = Image::new(3, 2, 1.);
        assert_eq!(resize(plane, 3, 3, mixed, 0).unwrap(), Image::new(3, 3, 1.));
    }
    #[test]
    fn horizontal_vertical_and_singleton_axes() {
        for (sampling, w, h) in [([0, 2, 0], 4u32, 1u32), ([0, 3, 0], 1, 4)] {
            let plane = Image::from_data(w.div_ceil(2), h.div_ceil(2), vec![-2., 2.]).unwrap();
            assert_eq!(
                resize(plane, w, h, sampling, 2).unwrap().data(),
                &[-2., -1., 1., 2.]
            );
        }
        let pixel = Image::new(1, 1, -7.);
        assert_eq!(resize(pixel.clone(), 1, 1, [0, 1, 0], 0).unwrap(), pixel);
        assert!(resize(pixel, 3, 3, [0, 1, 0], 0).is_err());
    }
}
