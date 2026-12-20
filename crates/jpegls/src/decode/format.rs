use super::{Decoder, MappingState};
use crate::{CodecError, EntropyCoding, ScanParameters, ScanSpec};

/// Whether the stream supplies its own mapping tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamFormat {
    Interchange,
    AbbreviatedImageData,
    AbbreviatedTableSpecification,
}

/// Settings in effect at the beginning of one JPEG-LS scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanInfo {
    pub spec: ScanSpec,
    /// Mapping table IDs in scan order. Zero denotes no mapping.
    pub mapping_selectors: Vec<u8>,
    pub parameters: ScanParameters,
    pub coding: EntropyCoding,
}

/// Marker-level information through EOI. Table-only streams have no scans
/// or component identifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamInfo {
    pub format: StreamFormat,
    /// Wire identifiers in frame order, indexed by [ScanSpec::components].
    pub component_ids: Vec<u8>,
    pub scans: Vec<ScanInfo>,
    /// Distinct table IDs referenced before their first definition, in first-use order.
    pub external_mapping_table_ids: Vec<u8>,
}

impl StreamInfo {
    /// Look up a zero-based frame component, independent of wire ID and scan order.
    /// Returns the initial scan settings (including NEAR and interleave mode)
    /// and this component's mapping table ID. Zero means no mapping.
    /// Table-only streams and unknown components return `None`.
    pub fn component_scan(&self, component: usize) -> Option<(&ScanInfo, u8)> {
        self.scans.iter().find_map(|scan| {
            let index = scan.spec.components.iter().position(|&c| c == component)?;
            Some((scan, *scan.mapping_selectors.get(index)?))
        })
    }
}

/// Inspect all scan headers and classify mapping dependencies without
/// decoding samples. Entropy data, restart cadence, mapping indices and
/// mid-scan parameter changes are not validated.
pub fn read_stream_info(data: &[u8]) -> Result<StreamInfo, CodecError> {
    inspect(data, None)
}

/// Visit embedded mapping definitions in wire order without decoding samples.
/// The callback receives the number of preceding scans and one complete table,
/// including unused definitions and replacements. Table-only streams have zero
/// preceding scans. A later marker error may follow successful callbacks.
pub fn visit_mapping_tables(
    data: &[u8],
    mut visit: impl FnMut(usize, crate::MappingTable),
) -> Result<(), CodecError> {
    inspect(data, Some(&mut visit)).map(|_| ())
}

fn inspect(
    data: &[u8],
    mut visit: Option<&mut dyn FnMut(usize, crate::MappingTable)>,
) -> Result<StreamInfo, CodecError> {
    let mut decoder = Decoder::new(data);
    decoder.mappings = Some(MappingState {
        catalog: visit.is_some().then(Vec::new),
        ..Default::default()
    });
    let (frame, mut presets, mut scan) = match decoder.read_headers() {
        Ok(headers) => headers,
        Err(error) => {
            drop(decoder);
            super::standalone_tables(data, |table| {
                if let Some(f) = &mut visit {
                    f(0, table);
                }
            })
            .map_err(|_| error)?;
            return Ok(StreamInfo {
                format: StreamFormat::AbbreviatedTableSpecification,
                component_ids: Vec::new(),
                scans: Vec::new(),
                external_mapping_table_ids: Vec::new(),
            });
        }
    };
    let planes = crate::sampling::layout(
        frame.width,
        frame.height,
        &frame.sampling,
        decoder.transform,
    )?;
    let mut seen = vec![false; frame.components];
    let mut scans = Vec::new();
    let mut external_mapping_table_ids = Vec::new();
    loop {
        presets.validate(frame.precision, scan.near)?;
        decoder
            .transform
            .validate(frame.components, frame.precision, scan.near, scan.ilv as u8)?;
        let spec = scan.spec(&frame)?;
        spec.planes(&planes, &mut seen)?;
        let state = decoder.mappings.as_mut().unwrap();
        if let (Some(f), Some(catalog)) = (&mut visit, &mut state.catalog) {
            for (_, table) in catalog.drain(..) {
                f(scans.len(), table);
            }
        }
        for &id in &scan.selectors {
            if id != 0
                && !state.available.contains_key(&id)
                && !external_mapping_table_ids.contains(&id)
            {
                external_mapping_table_ids.push(id);
            }
        }
        scans.push(ScanInfo {
            spec,
            mapping_selectors: scan.selectors,
            parameters: ScanParameters {
                presets,
                restart_interval_rows: decoder.restart_rows as u32,
            },
            coding: decoder.coding.unwrap_or_default(),
        });
        let end = decoder.scan_end()?;
        decoder.finish_scan(end)?;
        if seen.iter().all(|&v| v) {
            decoder.expect_eoi()?;
            break;
        }
        scan = decoder.next_scan(frame.components, &mut presets)?;
    }
    Ok(StreamInfo {
        format: if external_mapping_table_ids.is_empty() {
            StreamFormat::Interchange
        } else {
            StreamFormat::AbbreviatedImageData
        },
        external_mapping_table_ids,
        component_ids: frame.component_ids,
        scans,
    })
}
