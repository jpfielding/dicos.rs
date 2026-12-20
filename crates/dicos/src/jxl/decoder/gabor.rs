//! JPEG XL's normalized 3×3 Gabor-like restoration filter.
use super::*;

pub(super) fn apply(planes: &mut [Image<f32>], weights: [[f32; 2]; 3]) -> Result<(), CodecError> {
    if planes.len() != 3 {
        return Err(super::super::invalid());
    }
    let width = planes[0].width() as usize;
    let height = planes[0].height() as usize;
    if width == 0
        || height == 0
        || planes
            .iter()
            .any(|p| p.width() as usize != width || p.height() as usize != height)
    {
        return Err(super::super::invalid());
    }
    let sums = weights.map(|[side, diagonal]| 1. + 4. * (side + diagonal));
    if sums
        .iter()
        .any(|s| !s.is_finite() || s.abs() < f32::EPSILON)
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL Gabor weights".into(),
        ));
    }
    if width == 1 && height == 1 {
        return Ok(());
    }
    // Save the original row before overwriting it. At a boundary, the
    // nearest sample is its own reflected neighbor, even on singleton axes.
    let mut above = vec![0.; width];
    let mut filtered = vec![0.; width];
    for ((plane, [side, diagonal]), sum) in planes.iter_mut().zip(weights).zip(sums) {
        if side == 0. && diagonal == 0. {
            continue;
        }
        let scale = sum.recip();
        let data = plane.data_mut();
        above.copy_from_slice(&data[..width]);
        for y in 0..height {
            let start = y * width;
            let row = &data[start..start + width];
            let below = data.get(start + width..start + 2 * width).unwrap_or(row);
            for x in 0..width {
                let left = x.saturating_sub(1);
                let right = (x + 1).min(width - 1);
                let cross = above[x] + below[x] + row[left] + row[right];
                let corners = above[left] + above[right] + below[left] + below[right];
                filtered[x] = (row[x] + side * cross + diagonal * corners) * scale;
            }
            above.copy_from_slice(row);
            data[start..start + width].copy_from_slice(&filtered);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_weights_and_reflected_corner() {
        let image = Image::from_data(3, 3, vec![1., 0., 0., 0., 0., 0., 0., 0., 0.]).unwrap();
        let mut planes = vec![image.clone(); 3];
        apply(&mut planes, [[1., 0.], [0., 1.], [0., 0.]]).unwrap();
        assert_eq!(planes[0].data(), &[0.6, 0.2, 0., 0.2, 0., 0., 0., 0., 0.]);
        assert_eq!(planes[1].data(), &[0.4, 0.2, 0., 0.2, 0.2, 0., 0., 0., 0.]);
        assert_eq!(planes[2], image);
    }

    #[test]
    fn singleton_axes_preserve_normalization() {
        for (w, h) in [(1, 3), (3, 1)] {
            let mut planes = vec![Image::from_data(w, h, vec![0., 1., 0.]).unwrap(); 3];
            apply(&mut planes, [[0.25, 0.]; 3]).unwrap();
            assert_eq!(planes[0].data(), &[0.125, 0.75, 0.125]);
        }
        let mut one = vec![Image::new(1, 1, 17.); 3];
        apply(&mut one, [[-0.125, 0.25]; 3]).unwrap();
        assert_eq!(one[0].data(), &[17.]);
    }

    #[test]
    fn invalid_kernel_cannot_partially_filter() {
        let mut planes = vec![Image::from_data(2, 1, vec![0., 1.]).unwrap(); 3];
        let original = planes.clone();
        for invalid in [-0.25, f32::INFINITY, f32::NAN] {
            assert!(apply(&mut planes, [[1., 1.], [0., 0.], [invalid, 0.]]).is_err());
            assert_eq!(planes, original);
        }
    }
}
