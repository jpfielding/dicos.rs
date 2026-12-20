//! Modular noise synthesis after upsampling and before color conversion.
use super::super::invalid;
use super::{noise_grid, JpegXlDecoder};
use crate::{CodecError, GrayImage};

impl JpegXlDecoder {
    // Count displayed frames through this layer, and hidden layers since the
    // last displayed frame. Binary search keeps long animations subquadratic.
    fn noise_seed(&self, index: usize) -> Result<(usize, usize), CodecError> {
        let mut visible = 0;
        let mut end = self.frame_count();
        let mut hidden = index + 1;
        while visible < end {
            let mid = visible + (end - visible) / 2;
            let frame = self.image.frame_by_keyframe(mid).ok_or_else(invalid)?;
            if frame.index() > index {
                end = mid;
            } else {
                visible = mid + 1;
                hidden = index - frame.index();
            }
        }
        Ok((visible, hidden))
    }

    pub(super) fn apply_noise(
        &self,
        index: usize,
        planes: &mut [GrayImage<f32>],
        lut: &[f32; 8],
        pre_transform: bool,
    ) -> Result<(), CodecError> {
        let frame = self.image.frame(index).ok_or_else(invalid)?;
        let header = frame.header();
        let (width, height) = if pre_transform {
            (header.width, header.height)
        } else {
            self.dimensions()
        };
        let [x, rest @ ..] = planes else {
            return Err(invalid());
        };
        if !matches!(rest.len(), 0 | 2)
            || std::iter::once(&*x)
                .chain(rest.iter())
                .any(|p| (p.width(), p.height()) != (width, height))
        {
            return Err(invalid());
        }
        let (visible, hidden) = self.noise_seed(index)?;
        let [red, green, common] = noise_grid::generate(header, visible, hidden)?;
        let metadata = &self.image.image_header().metadata;
        let strength = |value: f32| {
            let t = (3.0 * value).clamp(0.0, 7.0);
            let low = (t as usize).min(6);
            lut[low] + (t - low as f32) * (lut[low + 1] - lut[low])
        };
        for (i, x) in x.data_mut().iter_mut().enumerate() {
            let j = if pre_transform {
                i
            } else {
                let (_, _, col, row) = metadata.apply_orientation(
                    width,
                    height,
                    (i as u32 % width) as i32,
                    (i as u32 / width) as i32,
                    true,
                );
                let u = i64::from(col) - i64::from(header.x0);
                let v = i64::from(row) - i64::from(header.y0);
                if !(0..i64::from(header.width)).contains(&u)
                    || !(0..i64::from(header.height)).contains(&v)
                {
                    continue;
                }
                v as usize * header.width as usize + u as usize
            };
            let shared = common[j] * (127.0 / 128.0);
            // jxl-rs replicates gray into all three Modular lanes and
            // selects lane zero for grayscale output.
            let y = rest.first().map_or(*x, |p| p.data()[i]);
            let r = strength(y + *x) * 0.22 * (shared + red[j] / 128.0);
            let g = strength(y - *x) * 0.22 * (shared + green[j] / 128.0);
            // Modular has no VarDCT correlation map. Y-to-X is zero and Y-to-B is one.
            *x += r - g;
            for plane in &mut *rest {
                plane.data_mut()[i] += r + g;
            }
        }
        Ok(())
    }
}
