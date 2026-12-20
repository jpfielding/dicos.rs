use super::{invalid, walk, CodecError};

/// One component selector in a classic JPEG scan header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanComponent {
    pub id: u8,
    pub dc_table: u8,
    pub ac_table: u8,
}

/// Borrowed JPEG scan in stream order. Field names follow the DCT process.
#[derive(Clone, Copy, Debug)]
pub struct Scan<'a> {
    /// Active SOF marker code, without its FF prefix.
    pub marker: u8,
    /// MCUs between restarts. Zero disables restarts.
    pub restart_interval: u16,
    /// Ss is the predictor selection for lossless JPEG.
    pub spectral_start: u8,
    pub spectral_end: u8,
    pub approximation_high: u8,
    /// Al is the point transform for lossless JPEG.
    pub approximation_low: u8,
    /// Encoded bytes including stuffing and restart markers.
    pub entropy: &'a [u8],
    selectors: &'a [u8],
}

impl Scan<'_> {
    /// Component identifiers and entropy table selectors in scan order.
    pub fn components(&self) -> impl ExactSizeIterator<Item = ScanComponent> + '_ {
        self.selectors.chunks_exact(2).map(|entry| ScanComponent {
            id: entry[0],
            dc_table: entry[1] >> 4,
            ac_table: entry[1] & 15,
        })
    }
}

/// Inspect each scan without decoding pixels. Checks marker framing through
/// EOI, DRI lengths and SOS component counts. Process-specific parameters
/// and entropy data are not validated. A later error can follow callbacks.
pub fn visit_scans<'a>(frame: &'a [u8], mut visit: impl FnMut(Scan<'a>)) -> Result<(), CodecError> {
    let mut marker = 0;
    let mut restart_interval = 0;
    walk(frame, |seg| {
        match seg.code {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => marker = seg.code,
            0xdd => {
                restart_interval = u16::from_be_bytes(
                    seg.body
                        .try_into()
                        .map_err(|_| invalid("invalid JPEG restart interval length"))?,
                );
            }
            0xda => {
                let &[n, ref selectors @ .., spectral_start, spectral_end, shift] = seg.body else {
                    return Err(invalid("short JPEG scan header"));
                };
                if !(1..=4).contains(&n) || selectors.len() != usize::from(n) * 2 {
                    return Err(invalid("invalid JPEG scan component count"));
                }
                visit(Scan {
                    marker,
                    restart_interval,
                    selectors,
                    spectral_start,
                    spectral_end,
                    approximation_high: shift >> 4,
                    approximation_low: shift & 15,
                    entropy: seg.entropy,
                });
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_boundaries_and_restart_changes() {
        let mut data = vec![255, 216, 255, 194, 0, 11, 8, 0, 1, 0, 1, 1, 7, 17, 0];
        data.extend([
            255, 221, 0, 4, 1, 2, 255, 218, 0, 8, 1, 7, 32, 0, 0, 1, 255, 0, 255, 208, 1,
        ]);
        data.extend([
            255, 221, 0, 4, 0, 0, 255, 218, 0, 8, 1, 7, 3, 1, 63, 16, 9, 255, 217,
        ]);
        let mut scans = vec![];
        visit_scans(&data, |scan| scans.push(scan)).unwrap();
        assert_eq!(scans.len(), 2);
        assert_eq!(scans[0].marker, 0xc2);
        assert_eq!(scans[0].entropy, [255, 0, 255, 208, 1]);
        assert_eq!(scans[0].restart_interval, 258);
        assert_eq!(scans[0].components().next().unwrap().dc_table, 2);
        assert_eq!(
            scans[1].components().next().unwrap(),
            ScanComponent {
                id: 7,
                dc_table: 0,
                ac_table: 3
            }
        );
        assert_eq!(scans[1].restart_interval, 0);
        assert_eq!(scans[1].approximation_high, 1);
        assert_eq!(scans[1].entropy, [9]);
        for (index, value) in [(18, 3), (25, 2), (25, 0)] {
            let mut bad = data.clone();
            bad[index] = value;
            assert!(visit_scans(&bad, |_| {}).is_err());
        }
        assert!(visit_scans(&data[..data.len() - 1], |_| {}).is_err());
    }
}
