use super::{CodecError, JpegXlPerceptual, LIMIT};

fn check_size(len: usize, other: Option<&[u8]>) -> Result<(), CodecError> {
    if len == 0 || len.saturating_add(other.map_or(0, <[u8]>::len)) > LIMIT {
        return Err(CodecError::InvalidData(
            "JPEG XL metadata packets must be nonempty and total at most 512 MiB".into(),
        ));
    }
    Ok(())
}

#[cfg(feature = "jpeg-xl-compression")]
pub(super) struct MetadataBrotli(pub(super) u8);

#[cfg(feature = "jpeg-xl-compression")]
impl jixel::BrotliCompression for MetadataBrotli {
    fn compress(&self, data: &[u8]) -> Result<Vec<u8>, jixel::EncodeError> {
        use std::io::Read;
        let mut output = Vec::new();
        brotli::CompressorReader::new(data, 4096, self.0.into(), 20)
            .read_to_end(&mut output)
            .map_err(|e| jixel::EncodeError::Brotli(e.to_string()))?;
        Ok(output)
    }
}

impl JpegXlPerceptual {
    /// Compress Exif and XMP in separate Brotli boxes. Effort ranges from
    /// 0 (fastest) to 11 (slowest). Metadata is uncompressed by default.
    #[cfg(feature = "jpeg-xl-compression")]
    pub fn with_brotli_effort(mut self, effort: u8) -> Result<Self, CodecError> {
        if effort > 11 {
            return Err(CodecError::InvalidData(
                "expected JPEG XL Brotli effort 0 through 11".into(),
            ));
        }
        self.config = self
            .config
            .with_brotli_compression(Box::new(MetadataBrotli(effort)));
        Ok(self)
    }

    /// Embed or replace the Exif packet. Supply raw TIFF bytes starting at
    /// the TIFF header, without the JPEG APP1 prefix or JPEG XL offset.
    /// Packets are opaque, nonempty and limited to 512 MiB combined with XMP.
    pub fn with_exif(mut self, tiff: &[u8]) -> Result<Self, CodecError> {
        check_size(tiff.len(), self.config.xmp.as_deref())?;
        self.config = self.config.with_exif(tiff.to_vec());
        Ok(self)
    }

    /// Embed or replace the XMP packet in an XML box.
    /// Packets are opaque, nonempty and limited to 512 MiB combined with Exif.
    pub fn with_xmp(mut self, packet: &[u8]) -> Result<Self, CodecError> {
        check_size(packet.len(), self.config.exif.as_deref())?;
        self.config = self.config.with_xmp(packet.to_vec());
        Ok(self)
    }
}

#[test]
fn packet_budget() {
    assert!(check_size(LIMIT - 1, Some(b"a")).is_ok());
    assert!(check_size(LIMIT, Some(b"a")).is_err());
    assert!(check_size(usize::MAX, Some(b"a")).is_err());
}
