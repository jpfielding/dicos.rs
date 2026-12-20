use super::super::{jpeg_dimensions, CodecError, Color, DctOptions};
use super::PackedRgb;

impl DctOptions {
    /// Encode packed RGB samples in the requested JPEG color representation.
    ///
    /// Pass (width, height) and a stride in samples, including any padding.
    /// The last stored row needs no trailing padding. Alpha and filler samples
    /// are ignored. Supply straight RGB values even for four-channel layouts.
    /// Samples are used at their numeric value without precision scaling.
    pub fn encode_packed_rgb<T: Copy + Into<u16>>(
        &self,
        samples: &[T],
        dimensions: (u32, u32),
        layout: PackedRgb,
        uid: &str,
        color: Color,
    ) -> Result<Vec<u8>, CodecError> {
        let (width, height) = dimensions;
        jpeg_dimensions(width, height)?;
        let rows = layout.rows(width, height, samples.len())?;
        let channels = layout.format.channels();
        let offsets = layout.format.rgb_offsets();
        let mut rgb = Vec::new();
        rgb.try_reserve_exact(width as usize * height as usize * 3)
            .map_err(|_| CodecError::InvalidData("packed RGB image too large".into()))?;
        for start in rows {
            let row = &samples[start..start + width as usize * channels];
            for pixel in row.chunks_exact(channels) {
                rgb.extend(offsets.map(|i| pixel[i].into()));
            }
        }
        self.encode(&rgb, width, height, uid, Some(color))
    }
}
