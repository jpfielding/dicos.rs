#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{read_coefficients, CoefficientCoding, DctPlane},
    jpeg_markers::{read_huffman_tables, visit_scans, Component, Header},
};

fn encode(coding: CoefficientCoding, blocks: Vec<[i32; 64]>, restart: u16) -> Vec<u8> {
    let cols = blocks.len().min(256);
    let width = (cols * 8) as u16;
    let height = (blocks.len() / cols * 8) as u16;
    let header = Header {
        marker: 0xc2,
        width,
        height,
        precision: 8,
        components: vec![Component {
            id: 1,
            horizontal_sampling: 1,
            vertical_sampling: 1,
            quantization_table: 0,
        }],
    };
    let planes = [DctPlane {
        id: 1,
        width: width.into(),
        height: height.into(),
        quantization: [1; 64],
        blocks,
    }];
    let data = coding
        .write_with_options(&header, &planes, None, restart)
        .unwrap();
    assert!(read_coefficients(&data).unwrap() == planes);
    data
}

#[test]
fn maximum_eob_run_then_single_block() {
    for coding in [CoefficientCoding::Spectral, CoefficientCoding::Progressive] {
        let data = encode(coding, vec![[0; 64]; 32768], 0);
        // 32767 uses fourteen extra bits. The last block needs its own EOB.
        let mut symbols = read_huffman_tables(&data).unwrap().ac[0]
            .unwrap()
            .symbols
            .to_vec();
        symbols.sort_unstable();
        assert_eq!(symbols, [0, 0xe0]);
        let mut ac_count = 0;
        visit_scans(&data, |scan| {
            if scan.spectral_start != 0 {
                ac_count += 1;
                assert!(scan.entropy.len() <= 5);
            }
        })
        .unwrap();
        assert_eq!(
            ac_count,
            if coding == CoefficientCoding::Spectral {
                1
            } else {
                2
            }
        );
    }
}

#[test]
fn eob_flush_precedes_restart() {
    for coding in [CoefficientCoding::Spectral, CoefficientCoding::Progressive] {
        let data = encode(coding, vec![[0; 64]; 24], 8);
        visit_scans(&data, |scan| {
            if scan.spectral_start != 0 {
                // Code 0, three zero extra bits for run 8, then four pad bits.
                assert_eq!(scan.entropy, [0x0f, 255, 0xd0, 0x0f, 255, 0xd1, 0x0f]);
            }
        })
        .unwrap();
    }
}

#[test]
fn refinement_corrections_cross_run_and_restart_boundaries() {
    let mut blocks = vec![[0; 64]; 256];
    for (i, block) in blocks.iter_mut().enumerate() {
        // More than 1000 pending correction bits between new coefficients.
        for (j, v) in block.iter_mut().enumerate().skip(1) {
            *v = [-2, 3, 2, -3][(i + j) % 4];
        }
        if i % 41 == 40 {
            block[63] = -1;
        }
    }
    for restart in [0, 59] {
        let data = encode(CoefficientCoding::Progressive, blocks.clone(), restart);
        visit_scans(&data, |scan| {
            if scan.spectral_start != 0 && scan.approximation_high != 0 {
                assert!(scan.entropy.len() < 2100);
            }
        })
        .unwrap();
    }
}
