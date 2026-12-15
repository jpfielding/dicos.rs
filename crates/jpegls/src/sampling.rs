//! JPEG-LS component geometry. Sampling factors are relative to the
//! largest horizontal and vertical factors in the frame, respectively.
use crate::{CodecError, ColorTransform, InterleaveMode, ScanSpec};

/// Geometry and location of one component in a planar sample buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plane {
    /// Width in stored samples.
    pub width: usize,
    /// Height in stored rows, excluding final MCU padding.
    pub height: usize,
    /// Offset in samples from the start of the image buffer.
    pub offset: usize,
    /// Horizontal and vertical sampling factors from SOF55.
    pub sampling: (u8, u8),
}

impl Plane {
    #[cfg(test)]
    pub(crate) fn mono(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            offset: 0,
            sampling: (1, 1),
        }
    }
    pub(crate) fn end(self) -> usize {
        self.offset + self.width * self.height
    }
}

/// Frame dimensions have already passed the area and predictor-row limits.
pub(crate) fn layout(
    width: usize,
    height: usize,
    factors: &[(u8, u8)],
    transform: ColorTransform,
) -> Result<Vec<Plane>, CodecError> {
    if factors.is_empty()
        || factors
            .iter()
            .any(|&(x, y)| !(1..=4).contains(&x) || !(1..=4).contains(&y))
    {
        return Err(CodecError::InvalidData(
            "sampling factors must be in 1..=4".into(),
        ));
    }
    let (max_x, max_y) = factors
        .iter()
        .fold((1, 1), |(x, y), &(h, v)| (x.max(h), y.max(v)));
    if factors.iter().any(|&f| f != (max_x, max_y)) && transform != ColorTransform::None {
        return Err(CodecError::InvalidData(
            "HP transforms require equal sampling".into(),
        ));
    }
    let mut offset = 0usize;
    factors
        .iter()
        .map(|&(h, v)| {
            let plane = Plane {
                width: (width * usize::from(h)).div_ceil(usize::from(max_x)),
                height: (height * usize::from(v)).div_ceil(usize::from(max_y)),
                offset,
                sampling: (h, v),
            };
            offset = offset
                .checked_add(plane.width * plane.height)
                .ok_or_else(|| CodecError::InvalidData("sample count overflow".into()))?;
            Ok(plane)
        })
        .collect()
}

impl ScanSpec {
    /// Resolve frame indices before the entropy coder touches any sample data.
    pub(crate) fn planes(
        &self,
        planes: &[Plane],
        seen: &mut [bool],
    ) -> Result<Vec<Plane>, CodecError> {
        use InterleaveMode::*;
        if !matches!(
            (self.components.len(), self.interleave_mode),
            (1, Planar) | (2..=4, Line | Sample)
        ) {
            return Err(CodecError::InvalidData(
                "invalid component count for scan layout".into(),
            ));
        }
        let mut order = Vec::with_capacity(self.components.len());
        for &index in &self.components {
            let plane = planes
                .get(index)
                .ok_or_else(|| CodecError::InvalidData("unknown scan component".into()))?;
            if std::mem::replace(&mut seen[index], true) {
                return Err(CodecError::InvalidData("duplicate scan component".into()));
            }
            order.push(*plane);
        }
        // T.87 C.2.3 constrains the dimensions within this scan only.
        if self.interleave_mode == Sample
            && order
                .iter()
                .any(|p| (p.width, p.height) != (order[0].width, order[0].height))
        {
            return Err(CodecError::InvalidData(
                "sample interleave requires equal plane dimensions".into(),
            ));
        }
        if order.iter().map(|p| p.width + 2).sum::<usize>() > 1 << 26 {
            return Err(CodecError::InvalidData(
                "JPEG-LS predictor rows exceed memory limit".into(),
            ));
        }
        Ok(order)
    }
}
