//! AC refinement in progressive Huffman JPEG scans.

// Report a trailing EOB and its correction bits to the scan writer for
// aggregation. Earlier corrections follow their symbol and any new sign bit.
pub(super) fn refine_ac(
    block: &[i32; 64],
    band: &[usize],
    low: u8,
    mut symbol: impl FnMut(u8, i32, &[u8]),
) {
    // Truncate the magnitude toward zero, unlike signed DC shifts.
    let last = band
        .iter()
        .rposition(|&i| (block[i].unsigned_abs() >> low) == 1)
        .map_or(0, |i| i + 1);
    let mut run = 0u8;
    let mut corrections = [0u8; 63];
    let mut count = 0;
    for (k, &i) in band.iter().enumerate() {
        let value = block[i] / (1 << low);
        match value.unsigned_abs() {
            0 => {
                run += 1;
                if run != 16 || k + 1 >= last {
                    continue;
                }
                symbol(0xf0, 0, &corrections[..count]);
            }
            1 => symbol(run << 4 | 1, value, &corrections[..count]),
            _ => {
                corrections[count] = (value & 1) as u8;
                count += 1;
                continue;
            }
        }
        run = 0;
        count = 0;
    }
    if last < band.len() {
        symbol(0, 0, &corrections[..count]);
    }
}

#[cfg(test)]
mod tests {
    use super::super::DctPlane;
    use super::refine_ac;
    use crate::jpeg_markers::Header;
    use oxiarc_jpeg::tables::ZIGZAG_TO_NATURAL;
    #[test]
    fn correction_bits_follow_sign_and_zero_runs() {
        let mut block = [0; 64];
        for (k, v) in [(1, -3), (17, 2), (23, -1), (24, 9), (63, -2)] {
            block[ZIGZAG_TO_NATURAL[k]] = v;
        }
        let mut events = vec![];
        refine_ac(&block, &ZIGZAG_TO_NATURAL[1..], 0, |s, v, b| {
            events.push((s, v, b.to_vec()))
        });
        assert_eq!(
            events,
            [
                (0xf0, 0, vec![1, 0]),
                (0x41, -1, vec![]),
                (0, 0, vec![1, 0])
            ]
        );
    }

    #[test]
    fn correction_after_sixteenth_zero_follows_the_next_symbol() {
        let mut block = [0; 64];
        let band = &ZIGZAG_TO_NATURAL[1..=35];
        block[band[16]] = -3;
        block[band[17]] = 1;
        block[band[34]] = 2;
        let mut events = vec![];
        refine_ac(&block, band, 0, |s, v, bits| {
            events.push((s, v, bits.to_vec()));
        });
        // Only the first group of 16 zeros precedes a newly significant
        // coefficient. The second group and the final correction use EOB.
        assert_eq!(
            events,
            [(0xf0, 0, vec![]), (1, 1, vec![1]), (0, 0, vec![0])]
        );
    }

    #[test]
    fn refinement_is_relative_to_band_and_bit_position() {
        let mut block = [0; 64];
        for (k, v) in [(6, 4), (7, -13), (8, 3), (9, -7), (10, 8), (11, 7)] {
            block[ZIGZAG_TO_NATURAL[k]] = v;
        }
        let mut events = vec![];
        refine_ac(&block, &ZIGZAG_TO_NATURAL[7..=10], 2, |s, v, b| {
            events.push((s, v, b.to_vec()))
        });
        assert_eq!(events, [(0x11, -1, vec![1]), (0, 0, vec![0])]);
    }

    #[test]
    fn spectral_and_refined_preserve_negative_dc_and_ac() {
        use crate::{
            jpeg_extended::{read_coefficients, CoefficientCoding},
            jpeg_markers::Component,
        };
        for precision in [8, 12] {
            let header = Header {
                marker: 0xc2,
                width: 17,
                height: 9,
                precision,
                components: vec![Component {
                    id: 1,
                    horizontal_sampling: 1,
                    vertical_sampling: 1,
                    quantization_table: 0,
                }],
            };
            let mut blocks = vec![[0; 64]; 6];
            for (k, v) in [(0, -9), (1, -3), (17, 2), (23, -1), (24, 9), (63, -2)] {
                blocks[0][ZIGZAG_TO_NATURAL[k]] = v;
            }
            blocks[1][63] = -1;
            blocks[2].fill(1);
            blocks[3].fill(-1);
            blocks[4].fill(-3);
            let planes = [DctPlane {
                id: 1,
                width: 17,
                height: 9,
                quantization: [1; 64],
                blocks,
            }];
            for coding in [CoefficientCoding::Spectral, CoefficientCoding::Progressive] {
                let data = coding.write(&header, &planes).unwrap();
                assert_eq!(read_coefficients(&data).unwrap(), planes);
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    use std::{
                        io::Write,
                        process::{Command, Stdio},
                    };
                    let mut child = Command::new("jpegtran")
                        .arg("-strict")
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&data).unwrap();
                    let output = child.wait_with_output().unwrap();
                    assert!(output.status.success());
                    assert_eq!(read_coefficients(&output.stdout).unwrap(), planes);
                }
            }
        }
    }
}
