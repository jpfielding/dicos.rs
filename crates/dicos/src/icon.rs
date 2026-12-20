//! Default DICOM icons (PS3.3 C.7.6.1.1.6) and private GEIIS thumbnails.
use crate::{modality::invalid, tag, Dataset, DicosError, Vr};

impl Dataset {
    // GEIIS thumbnails contain a JPEG stream in OB, independent of the
    // enclosing file's syntax. Do not unpack those bytes as native words.
    pub(crate) fn is_geiis_thumbnail(&self) -> bool {
        matches!(self.get_private(0x7fd1, "GEIIS", 0x10), Ok(Some(e)) if e.value.as_u32() == Some(26))
    }

    pub(crate) fn geiis_jpeg(&self) -> Option<&[u8]> {
        let element = self.get(tag::PIXEL_DATA)?;
        let bytes = element.value.as_bytes()?;
        (element.vr == Vr::OB
            && crate::jpeg_header::skip_fill(bytes).starts_with(&[0xff, 0xd8, 0xff])
            && self.is_geiis_thumbnail())
        .then_some(bytes)
    }

    /// Decode a private GEIIS monochrome JPEG Extended thumbnail.
    /// Returns the unsigned JPEG samples before any display transform.
    /// This is independent of the standard [`Self::icon_image`].
    pub fn geiis_icon_frame(&self) -> Result<Option<crate::GrayImage<u16>>, DicosError> {
        let Some(element) = self.get_private(9, "GEIIS", 0x10)? else {
            return Ok(None);
        };
        let key = element.tag;
        let bad = || invalid(key, "invalid GEIIS thumbnail");
        let Some([item]) = self.get_sequence(key) else {
            return Err(bad());
        };
        if item.get_u16(tag::SAMPLES_PER_PIXEL) != Some(1)
            || !matches!(
                item.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some("MONOCHROME1" | "MONOCHROME2")
            )
        {
            return Err(bad());
        }
        let jpeg = crate::jpeg_header::skip_fill(item.geiis_jpeg().ok_or_else(bad)?);
        let uid = crate::transfer::JPEG_EXTENDED;
        let codec = crate::codec_registry::codec_for_transfer_syntax(uid)
            .ok_or_else(|| DicosError::UnsupportedTransferSyntax(uid.into()))?;
        let image = codec.decode(
            jpeg,
            item.columns().ok_or_else(bad)?.into(),
            item.rows().ok_or_else(bad)?.into(),
        )?;
        #[cfg(feature = "jpeg-extended-decode")]
        if image.data().iter().all(|&v| v == 4095) {
            if let Some(recovered) = crate::jpeg_extended::geiis_range_recovery(jpeg) {
                return Ok(Some(recovered));
            }
        }
        Ok(Some(image))
    }

    /// Borrow the optional single icon, checking the default DICOM icon rules.
    /// Call `gray_frame(0)` for monochrome or `rgb_frame(0)` for PALETTE COLOR.
    /// For IOD-specific exceptions use `get_sequence(tag::ICON_IMAGE_SEQUENCE)`.
    pub fn icon_image(&self) -> Result<Option<&Dataset>, DicosError> {
        let Some(element) = self.get(tag::ICON_IMAGE_SEQUENCE) else {
            return Ok(None);
        };
        let (Vr::SQ, Some([icon])) = (element.vr, self.get_sequence(tag::ICON_IMAGE_SEQUENCE))
        else {
            return Err(invalid(tag::ICON_IMAGE_SEQUENCE, "expected one icon item"));
        };
        icon.check_icon(self.transfer_syntax().uid())?;
        Ok(Some(icon))
    }

    /// Install a single-frame monochrome or palette image built with the frame
    /// setters. A native icon works with any parent. An encapsulated icon
    /// must use the parent's transfer syntax. No pixels are transcoded.
    pub fn set_icon_image(&mut self, mut icon: Dataset) -> Result<(), DicosError> {
        let syntax = self.transfer_syntax();
        icon.check_icon(syntax.uid())?;
        icon.remove(tag::TRANSFER_SYNTAX_UID);
        icon.remove(tag::NUMBER_OF_FRAMES);
        if icon
            .pixel_data()
            .is_some_and(crate::PixelData::is_compressed)
        {
            icon.inherited_codec = Some(syntax.uid().into());
        }
        self.put_sequence(tag::ICON_IMAGE_SEQUENCE, vec![icon]);
        Ok(())
    }

    fn check_icon(&self, parent: &str) -> Result<(), DicosError> {
        let bad = || invalid(tag::ICON_IMAGE_SEQUENCE, "invalid icon image layout");
        let pixels = self.pixel_data().ok_or_else(bad)?;
        let allocated = self.bits_allocated().ok_or_else(bad)?;
        let stored = self.get_u16(tag::BITS_STORED).ok_or_else(bad)?;
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        if self.rows().unwrap_or(0) == 0
            || self.columns().unwrap_or(0) == 0
            || self.frame_count_for_groups()? != 1
            || pixels.num_frames() != 1
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(1)
            || !matches!(photo, Some("MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR"))
            || self.contains(tag::PLANAR_CONFIGURATION)
            || self.contains(tag::PIXEL_ASPECT_RATIO)
            || !matches!(allocated, 1 | 8)
            || !matches!(stored, 1 | 8)
            || stored > allocated
            || self.get_u16(tag::HIGH_BIT) != Some(stored - 1)
            || self.pixel_representation() != Some(0)
            || self
                .tags()
                .any(|t| t.is_group_0002() && t != tag::TRANSFER_SYNTAX_UID)
        {
            return Err(bad());
        }
        if pixels.is_compressed()
            && (!self.is_encapsulated() || self.transfer_syntax().uid() != parent)
        {
            return Err(invalid(
                tag::ICON_IMAGE_SEQUENCE,
                "icon codec differs from enclosing transfer syntax",
            ));
        }
        if photo == Some("PALETTE COLOR") {
            if allocated != 8 {
                return Err(bad());
            }
            self.palette()?;
        }
        self.validate_pixel_storage()?;
        crate::native_frame::validate_file_frames(self, pixels.is_compressed())
    }
}
