//! JPEG XL HDR gain map container bundles.
use super::{jpeg_xl_boxes, with_jpeg_xl_boxes, CodecError, JpegXlBox, LIMIT};

/// Borrowed fields of a version-zero JPEG XL `jhgm` box.
/// Empty color encoding or ICC slices indicate absent fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegXlGainMapBundle<'a> {
    /// ISO 21496-1 metadata, retained verbatim.
    pub metadata: &'a [u8],
    /// Byte-padded JPEG XL color encoding of the alternate rendition.
    pub color_encoding: &'a [u8],
    /// Alternate ICC profile in JPEG XL compressed form.
    pub compressed_icc: &'a [u8],
    /// Raw JPEG XL gain image, without a container.
    pub codestream: &'a [u8],
}

fn malformed() -> CodecError {
    CodecError::InvalidData("invalid JPEG XL gain map bundle".into())
}

impl<'a> JpegXlGainMapBundle<'a> {
    /// Parse a box payload without its length and type. Checks framing and
    /// codestream magic only. The metadata and color fields remain opaque.
    pub fn parse(payload: &'a [u8]) -> Result<Self, CodecError> {
        if payload.len() > LIMIT {
            return Err(malformed());
        }
        let (&version, mut rest) = payload.split_first().ok_or_else(malformed)?;
        if version != 0 {
            return Err(CodecError::Unsupported(format!(
                "JPEG XL gain map version {version}"
            )));
        }
        let mut take = |n| {
            let (field, tail) = rest.split_at_checked(n).ok_or_else(malformed)?;
            rest = tail;
            Ok::<_, CodecError>(field)
        };
        let n = u16::from_be_bytes(take(2)?.try_into().unwrap());
        let metadata = take(n as usize)?;
        let n = take(1)?[0];
        let color_encoding = take(n as usize)?;
        let n = u32::from_be_bytes(take(4)?.try_into().unwrap());
        let compressed_icc = take(n as usize)?;
        if !rest.starts_with(&[0xff, 0x0a]) {
            return Err(malformed());
        }
        Ok(Self {
            metadata,
            color_encoding,
            compressed_icc,
            codestream: rest,
        })
    }

    /// Serialize the box payload, excluding its length and type.
    pub fn to_bytes(&self) -> Result<Vec<u8>, CodecError> {
        let md = u16::try_from(self.metadata.len()).map_err(|_| malformed())?;
        let color = u8::try_from(self.color_encoding.len()).map_err(|_| malformed())?;
        let icc = u32::try_from(self.compressed_icc.len()).map_err(|_| malformed())?;
        let len = (8 + self.metadata.len() + self.color_encoding.len())
            .saturating_add(self.compressed_icc.len())
            .saturating_add(self.codestream.len());
        if len > LIMIT || !self.codestream.starts_with(&[0xff, 0x0a]) {
            return Err(malformed());
        }
        let mut out = Vec::with_capacity(len);
        out.push(0);
        out.extend(md.to_be_bytes());
        out.extend_from_slice(self.metadata);
        out.push(color);
        out.extend_from_slice(self.color_encoding);
        out.extend(icc.to_be_bytes());
        out.extend_from_slice(self.compressed_icc);
        out.extend_from_slice(self.codestream);
        Ok(out)
    }
}

/// Borrow the sole uncompressed gain map, if present. Raw codestreams
/// have no map. For a Brotli-wrapped map, decode the box before parsing.
pub fn jpeg_xl_gain_map(data: &[u8]) -> Result<Option<JpegXlGainMapBundle<'_>>, CodecError> {
    match gain_box(data)? {
        Some(item) if item.kind == *b"brob" => Err(CodecError::Unsupported(
            "compressed JPEG XL gain map cannot be borrowed".into(),
        )),
        Some(item) => JpegXlGainMapBundle::parse(item.payload).map(Some),
        None => Ok(None),
    }
}

pub(super) fn gain_box(data: &[u8]) -> Result<Option<JpegXlBox<'_>>, CodecError> {
    let mut result = None;
    for item in jpeg_xl_boxes(data) {
        let item = item?;
        let compressed = item.kind == *b"brob" && item.payload.starts_with(b"jhgm");
        if (compressed || item.kind == *b"jhgm") && result.replace(item).is_some() {
            return Err(CodecError::InvalidData("duplicate JPEG XL gain map".into()));
        }
    }
    Ok(result)
}

/// Attach a gain map without re-encoding the base image. Rejects existing maps.
pub fn with_jpeg_xl_gain_map(
    data: &[u8],
    bundle: &JpegXlGainMapBundle<'_>,
) -> Result<Vec<u8>, CodecError> {
    if jpeg_xl_gain_map(data)?.is_some() {
        return Err(CodecError::InvalidData("duplicate JPEG XL gain map".into()));
    }
    with_jpeg_xl_boxes(
        data,
        &[JpegXlBox {
            kind: *b"jhgm",
            payload: &bundle.to_bytes()?,
        }],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_boundaries() {
        let wire = [0, 0, 2, 1, 2, 1, 3, 0, 0, 0, 2, 4, 5, 255, 10];
        let bundle = JpegXlGainMapBundle::parse(&wire).unwrap();
        assert_eq!(bundle.metadata, &[1, 2]);
        assert_eq!(bundle.color_encoding, &[3]);
        assert_eq!(bundle.compressed_icc, &[4, 5]);
        assert_eq!(bundle.codestream, &[255, 10]);
        assert_eq!(bundle.to_bytes().unwrap(), wire);
        for i in 0..wire.len() {
            assert!(JpegXlGainMapBundle::parse(&wire[..i]).is_err());
        }
        for i in [0, 1, 5, 7, 13] {
            let mut broken = wire;
            broken[i] ^= 0x80;
            assert!(JpegXlGainMapBundle::parse(&broken).is_err());
        }
        assert!(JpegXlGainMapBundle {
            metadata: &[0; 65536],
            ..bundle
        }
        .to_bytes()
        .is_err());
        assert!(JpegXlGainMapBundle {
            color_encoding: &[0; 256],
            ..bundle
        }
        .to_bytes()
        .is_err());
        assert!(JpegXlGainMapBundle {
            codestream: &[1, 2],
            ..bundle
        }
        .to_bytes()
        .is_err());
    }

    #[cfg(feature = "jpeg-xl")]
    #[test]
    fn attach_once() {
        let raw = crate::encode_jpeg_xl_gray(&crate::GrayImage::new(5, 3, 32u16), 8).unwrap();
        assert!(jpeg_xl_gain_map(&raw).unwrap().is_none());
        let map = JpegXlGainMapBundle {
            metadata: b"opaque",
            color_encoding: &[],
            compressed_icc: &[],
            codestream: &raw,
        };
        let attached = with_jpeg_xl_gain_map(&raw, &map).unwrap();
        assert_eq!(jpeg_xl_gain_map(&attached).unwrap(), Some(map));
        assert!(with_jpeg_xl_gain_map(&attached, &map).is_err());
        let item = JpegXlBox {
            kind: *b"jhgm",
            payload: &map.to_bytes().unwrap(),
        };
        let duplicate = with_jpeg_xl_boxes(&raw, &[item, item]).unwrap();
        assert!(jpeg_xl_gain_map(&duplicate).is_err());
        #[cfg(feature = "jpeg-xl-compression")]
        {
            let boxed = crate::with_jpeg_xl_compressed_boxes(&raw, &[item]).unwrap();
            assert!(jpeg_xl_gain_map(&boxed).is_err());
            assert!(with_jpeg_xl_gain_map(&boxed, &map).is_err());
            let compressed = jpeg_xl_boxes(&boxed)
                .map(Result::unwrap)
                .find(|item| item.kind == *b"brob")
                .unwrap();
            let (kind, payload) = compressed.decoded(item.payload.len()).unwrap();
            assert_eq!(kind, *b"jhgm");
            assert_eq!(JpegXlGainMapBundle::parse(&payload).unwrap(), map);
        }
    }
}
