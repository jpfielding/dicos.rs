use super::{CodecError, Image, JpegXlDecoder, JpegXlRegion};

/// Alpha association for rendered RGB values. Alpha itself is unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JpegXlAlphaMode {
    /// Preserve the association declared by the first alpha channel.
    #[default]
    AsEncoded,
    Premultiplied,
    Straight,
}

impl JpegXlDecoder {
    /// Enable or disable spot-color compositing in RGBA output. Planar output
    /// always retains the separate inks. Grayscale does not composite spots.
    pub fn set_render_spot_colors(&mut self, enabled: bool) -> &mut Self {
        self.image.set_render_spot_color(enabled);
        self
    }

    /// Render a display frame with the requested output alpha association.
    /// Conversion follows color conversion, animation blending and spot rendering.
    pub fn rgba_frame_with_alpha(
        &self,
        index: usize,
        mode: JpegXlAlphaMode,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        let mut image = self.rgba_frame(index)?;
        mode.convert(&mut image, self.alpha_associated());
        Ok(image)
    }

    /// As [Self::rgba_frame_with_alpha] for an oriented display rectangle.
    pub fn rgba_region_with_alpha(
        &mut self,
        index: usize,
        region: JpegXlRegion,
        mode: JpegXlAlphaMode,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        let mut image = self.rgba_region(index, region)?;
        mode.convert(&mut image, self.alpha_associated());
        Ok(image)
    }
}

impl JpegXlAlphaMode {
    pub(in crate::jxl) fn conversion(self, associated: Option<bool>) -> Option<fn(f32) -> f32> {
        // Match libjxl's lower bound when removing premultiplication.
        const SMALL_ALPHA: f32 = 1.0 / (1u32 << 26) as f32;
        match (associated, self) {
            (Some(false), Self::Premultiplied) => Some(|a| a),
            (Some(true), Self::Straight) => Some(|a| a.max(SMALL_ALPHA).recip()),
            _ => None,
        }
    }

    pub(in crate::jxl) fn convert(self, image: &mut Image<[f32; 4]>, associated: Option<bool>) {
        let Some(scale) = self.conversion(associated) else {
            return;
        };
        for pixel in image.data_mut() {
            let factor = scale(pixel[3]);
            for c in &mut pixel[..3] {
                *c *= factor;
            }
        }
    }
}
