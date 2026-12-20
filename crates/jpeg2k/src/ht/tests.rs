use crate::{encode_gray64, Jpeg2kOptions};

fn split_options() -> Jpeg2kOptions {
    Jpeg2kOptions {
        high_throughput: true,
        preview_layers: vec![1],
        ..Default::default()
    }
}

/// OpenJPEG 2.5.4 expects both HT segments in a single packet. Reuse
/// the same coded passes as the two-layer writer with one packet header.
#[test]
fn openjpeg_reads_refinement() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ht-refinement-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let (width, height) = (31, 23);
    let mut opts = Jpeg2kOptions {
        high_throughput: true,
        precision: 8,
        num_decomp_levels: 0,
        ..Default::default()
    };

    for causal in [false, true] {
        opts.code_block_style.vertical_causal = causal;
        let samples: Vec<u64> = (0..width * height)
            .map(|i| match i % 7 {
                0 => 129,
                1 => 127,
                2 => 128,
                _ => (i * 37 % 123).into(),
            })
            .collect();
        let mut stream = Vec::new();
        encode_gray64(&samples, width, height, &opts, &mut stream).unwrap();
        let coeffs: Vec<_> = samples.iter().map(|&v| i128::from(v) - 128).collect();
        let block = super::encode(
            &coeffs,
            width as usize,
            height as usize,
            9,
            &split_options(),
            causal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(block.num_passes, 3);
        assert!(matches!(block.segments.as_slice(), [(1, _), (2, n)] if *n > 0));
        let marker = |code| stream.windows(2).position(|s| s == [255, code]).unwrap();
        let (sot, sod) = (marker(0x90), marker(0x93));
        stream.truncate(sod + 2);
        let geometry = crate::geometry::build_geometry(width, height, 0, 6, 6);
        crate::packet::write_packet(
            &mut [crate::packet::PrecinctState::new(1, 1)],
            &geometry.resolutions[0].bands,
            &[&[Some(block)]],
            &[9],
            crate::packet::Layer {
                index: 0,
                previews: &[],
                eph: false,
            },
            None,
            &mut stream,
        )
        .unwrap();
        let length = (stream.len() - sot) as u32;
        stream[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
        stream.extend([255, 217]);
        std::fs::write(dir.join("input.j2k"), stream).unwrap();
        let output = std::process::Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "input.j2k", "-o", "decoded.pgx"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let pgx = std::fs::read(dir.join("decoded_0.pgx")).unwrap();
        let bytes = pgx.strip_prefix(b"PG ML + 8 31 23\n").unwrap();
        assert!(
            bytes.iter().copied().eq(samples.iter().map(|&v| v as u8)),
            "{output:?}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn isolated_low_bits_require_cleanup() {
    // A vertical-causal scan cannot see the significant first sample of
    // the next stripe. The previous stripe's -1 then needs a new cleanup.
    let coeffs = [0, 0, 0, -1, 3];
    for causal in [true, false] {
        let block = super::encode(&coeffs, 1, 5, 9, &split_options(), causal)
            .unwrap()
            .unwrap();
        if causal {
            assert!(matches!(
                block.segments.as_slice(),
                [(1, _), (2, 0), (1, _)]
            ));
        } else {
            // SigProp codes a one and a negative sign. MagRef codes a one.
            assert_eq!(&block.data[block.plane_ends[0]..], &[3, 1]);
        }
    }
}

#[test]
fn stuffing_and_pass_counts() {
    // Seven ones in the first reverse byte consume a stuff bit.
    let dense = super::encode(&[3; 15], 15, 1, 9, &split_options(), false)
        .unwrap()
        .unwrap();
    assert_eq!(dense.num_passes, 3);
    assert_eq!(&dense.data[dense.plane_ends[0]..], &[255, 127]);
    // Eight consecutive forward bits equal to one require a zero MSB
    // in the following byte. Sign bits follow each four-column group.
    let propagated = super::encode(&[3, -1, -1, -1, -1], 1, 5, 9, &split_options(), false)
        .unwrap()
        .unwrap();
    assert_eq!(&propagated.data[propagated.plane_ends[0]..], &[255, 0, 1]);
    // A block containing only unit magnitudes has no preview contribution.
    let units = super::encode(&[1, -1], 1, 2, 9, &split_options(), false)
        .unwrap()
        .unwrap();
    assert_eq!(units.num_passes, 1);
}
