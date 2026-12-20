//! Row storage for both entropy decoders. Prediction always sees whole rows.
use super::Region;
use crate::Plane;

pub(super) struct Window {
    source: usize,
    pub(super) left: usize,
    pub(super) top: usize,
    pub plane: Plane,
}

pub(super) fn windows(planes: &[Plane], region: Region) -> Vec<Window> {
    let (mx, my) = planes.iter().fold((1, 1), |(x, y), p| {
        (x.max(p.sampling.0), y.max(p.sampling.1))
    });
    // Project both endpoints on the original reference grid. Starting a new
    // sampling grid at the crop origin would shift fractional components.
    let axis = |start: u32, len: u32, factor: u8, max: u8| {
        let native = |x: u32| x as usize * usize::from(factor) / usize::from(max);
        let first = native(start);
        (first, native(start + len - 1) - first + 1)
    };
    let mut offset = 0;
    planes
        .iter()
        .map(|p| {
            let (left, width) = axis(region.x, region.width, p.sampling.0, mx);
            let (top, height) = axis(region.y, region.height, p.sampling.1, my);
            let plane = Plane {
                width,
                height,
                offset,
                sampling: p.sampling,
            };
            offset = plane.end();
            Window {
                source: p.offset,
                left,
                top,
                plane,
            }
        })
        .collect()
}

// Different sampling factors can round to equal plane dimensions but
// map the same reference pixel to different native positions. Inverse
// lifting needs every participating residual at each of these positions.
pub(super) fn align_lifting(
    windows: &mut [Window],
    planes: &[Plane],
    ids: &[u8],
    lifting: &crate::LiftingTransform,
) -> Result<bool, crate::CodecError> {
    let mut selected = Vec::with_capacity(lifting.steps.len());
    let mut left = usize::MAX;
    let mut top = usize::MAX;
    let mut right = 0;
    let mut bottom = 0;
    let mut dimensions = None;
    for step in &lifting.steps {
        let index = ids
            .iter()
            .position(|&id| id == step.component)
            .ok_or_else(|| crate::CodecError::InvalidData("unknown lifted component".into()))?;
        let shape = (planes[index].width, planes[index].height);
        if dimensions
            .replace(shape)
            .is_some_and(|previous| previous != shape)
        {
            return Err(crate::CodecError::InvalidData(
                "unequal lifted plane sizes".into(),
            ));
        }
        let w = &windows[index];
        left = left.min(w.left);
        top = top.min(w.top);
        right = right.max(w.left + w.plane.width);
        bottom = bottom.max(w.top + w.plane.height);
        selected.push(index);
    }
    let mut changed = false;
    for i in selected {
        let w = &mut windows[i];
        changed |= w.plane.width != right - left || w.plane.height != bottom - top;
        w.left = left;
        w.top = top;
        w.plane.width = right - left;
        w.plane.height = bottom - top;
    }
    if changed {
        let mut offset = 0;
        for w in windows {
            w.plane.offset = offset;
            offset = w.plane.end();
        }
    }
    Ok(changed)
}

pub(crate) struct ScanOutput<'a> {
    pub(super) samples: &'a mut [u16],
    pub(super) windows: &'a [Window],
    pub(super) peaks: Option<&'a mut [u16]>,
}

impl ScanOutput<'_> {
    pub(crate) fn write_row(&mut self, offset: usize, row: &[i32]) {
        let (start, values) = if self.windows.is_empty() {
            (offset, row)
        } else {
            let i = self.windows.partition_point(|p| p.source <= offset) - 1;
            // The effective NEAR may change mid-scan. Validate the maximum
            // after the scan, including samples outside the requested crop.
            if let Some(peaks) = self.peaks.as_deref_mut() {
                let peak = &mut peaks[i];
                *peak = row.iter().fold(*peak, |a, &b| a.max(b as u16));
            }
            let window = &self.windows[i];
            let y = (offset - window.source) / row.len();
            let p = window.plane;
            if y < window.top || y >= window.top + p.height {
                return;
            }
            (
                p.offset + (y - window.top) * p.width,
                &row[window.left..window.left + p.width],
            )
        };
        for (dst, &value) in self.samples[start..start + values.len()]
            .iter_mut()
            .zip(values)
        {
            *dst = value as u16;
        }
    }
}
