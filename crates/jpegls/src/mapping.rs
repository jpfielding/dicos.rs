//! T.87 C.2.4.1.2 and C.2.4.1.3 mapping tables. Entries are opaque byte strings.
use crate::{CodecError, SampledImage};
use std::{collections::BTreeMap, io::Write, sync::Arc};

const MAX_PAYLOAD: usize = u16::MAX as usize - 5;

/// A JPEG-LS lookup table. Clones share the entry bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingTable {
    id: u8,
    width: u8,
    bytes: Arc<Vec<u8>>,
}

impl MappingTable {
    /// Entries are packed in index order. Both ID and entry width must be nonzero.
    pub fn new(id: u8, entry_size: u8, bytes: Vec<u8>) -> Result<Self, CodecError> {
        let width = usize::from(entry_size);
        if id == 0
            || width == 0
            || bytes.is_empty()
            || bytes.len() % width != 0
            || bytes.len() / width > 65536
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS mapping table".into(),
            ));
        }
        Ok(Self {
            id,
            width: entry_size,
            bytes: Arc::new(bytes),
        })
    }

    /// Table identifier used by the scan selector.
    pub fn id(&self) -> u8 {
        self.id
    }
    /// Number of bytes per entry.
    pub fn entry_size(&self) -> u8 {
        self.width
    }
    /// All entries in wire order, without marker headers.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Look up a reconstructed index without assuming a color space or byte order.
    pub fn entry(&self, index: u16) -> Option<&[u8]> {
        let width = usize::from(self.width);
        let offset = usize::from(index) * width;
        self.bytes.get(offset..offset + width)
    }

    pub(crate) fn validate(&self, max_val: i32) -> Result<(), CodecError> {
        if self.bytes.len() != (max_val as usize + 1) * usize::from(self.width) {
            return Err(CodecError::InvalidData(format!(
                "mapping table {} requires MAXVAL + 1 entries",
                self.id
            )));
        }
        Ok(())
    }

    fn segment_capacity(&self) -> usize {
        let width = usize::from(self.width);
        MAX_PAYLOAD / width * width
    }

    #[cfg(feature = "encode")]
    pub(crate) fn encoded_len(&self) -> usize {
        // Each segment carries a marker, length, type, table ID and entry width.
        self.bytes.len() + 7 * self.bytes.len().div_ceil(self.segment_capacity())
    }

    pub(crate) fn write(&self, w: &mut dyn Write) -> Result<(), CodecError> {
        let limit = self.segment_capacity();
        for (n, chunk) in self.bytes.chunks(limit).enumerate() {
            w.write_all(&[0xff, 0xf8])?;
            w.write_all(&((chunk.len() + 5) as u16).to_be_bytes())?;
            w.write_all(&[if n == 0 { 2 } else { 3 }, self.id, self.width])?;
            w.write_all(chunk)?;
        }
        Ok(())
    }
}

/// Native planes and their selected tables, both in frame component order.
/// A component without a table contains ordinary samples.
#[derive(Debug)]
pub struct MappedImage {
    /// Reconstructed indices or unmapped samples.
    pub(crate) image: SampledImage,
    /// One selector per plane, resolved at the start of that plane's scan.
    pub(crate) tables: Vec<Option<MappingTable>>,
}

impl MappedImage {
    /// Native planes of reconstructed indices and unmapped samples.
    pub fn image(&self) -> &SampledImage {
        &self.image
    }

    /// Selected tables in frame component order.
    pub fn tables(&self) -> &[Option<MappingTable>] {
        &self.tables
    }

    /// Take ownership of the planes and tables.
    pub fn into_parts(self) -> (SampledImage, Vec<Option<MappingTable>>) {
        (self.image, self.tables)
    }

    /// Iterate over a mapped plane in row order without allocating expanded pixels.
    /// Returns None for an unknown or unmapped component.
    pub fn entries(&self, component: usize) -> Option<impl ExactSizeIterator<Item = &[u8]>> {
        let table = self.tables.get(component)?.as_ref()?;
        let plane = self.image.planes.get(component)?;
        let samples = self.image.samples.get(plane.offset..plane.end())?;
        Some(
            samples
                .iter()
                .map(|&index| table.entry(index).expect("validated index")),
        )
    }
}

pub(crate) fn unique<'a>(
    tables: impl Iterator<Item = &'a MappingTable>,
) -> Result<BTreeMap<u8, &'a MappingTable>, CodecError> {
    let mut result = BTreeMap::new();
    for table in tables {
        if result
            .insert(table.id, table)
            .is_some_and(|previous| previous != table)
        {
            return Err(CodecError::InvalidData(
                "conflicting JPEG-LS mapping table IDs".into(),
            ));
        }
    }
    Ok(result)
}

/// Write a standalone abbreviated table stream (T.87 C.4).
#[cfg(feature = "encode")]
pub fn encode_mapping_tables(tables: &[MappingTable], w: &mut dyn Write) -> Result<(), CodecError> {
    encode_mapping_tables_with_metadata(tables, &[], w)
}

/// Write APP and COM segments after SOI in a standalone table stream.
/// Validate all segments and table definitions before writing any bytes.
#[cfg(feature = "encode")]
pub fn encode_mapping_tables_with_metadata(
    tables: &[MappingTable],
    segments: &[crate::MetadataSegment<'_>],
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    for &segment in segments {
        segment.encoder_parts()?;
    }
    let tables = unique(tables.iter())?;
    if tables.is_empty() {
        return Err(CodecError::InvalidData("empty JPEG-LS table stream".into()));
    }
    w.write_all(&[0xff, 0xd8])?;
    for &segment in segments {
        let (header, bytes) = segment.encoder_parts()?;
        w.write_all(&header)?;
        w.write_all(bytes)?;
    }
    for table in tables.values() {
        table.write(w)?;
    }
    w.write_all(&[0xff, 0xd9])?;
    Ok(())
}
