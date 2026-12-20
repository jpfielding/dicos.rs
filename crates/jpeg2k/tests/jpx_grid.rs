#![cfg(feature = "encode")]
use jpeg2k::{encode_gray64, encode_jpx, Jpeg2kOptions, JpxFile, JpxLayer, JpxSource};

fn gray(samples: &[u64]) -> Vec<u8> {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    let mut data = vec![];
    encode_gray64(samples, samples.len() as u32, 1, &opts, &mut data).unwrap();
    data
}

#[test]
fn register_four_streams_with_fractional_shift_and_unequal_samples() {
    let red = gray(&[255, 0]);
    let green = gray(&[0, 255, 0]);
    let blue = gray(&[255]);
    let alpha = gray(&[255, 255, 128, 0]);
    let source = |codestream, x, offset| JpxSource {
        codestream,
        step: (x, 2),
        offset: (offset, 0),
    };
    let sources = [
        source(&red, 2, 1),
        source(&green, 2, 0),
        source(&blue, 6, 0),
        source(&alpha, 2, 0),
    ];
    let mut out = vec![];
    encode_jpx(
        &[JpxLayer::registered((2, 2), &sources)],
        3,
        1,
        None,
        &mut out,
    )
    .unwrap();
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(file.layer_dimensions(0, out.len()).unwrap(), (3, 1));
    assert_eq!(
        file.decode_layer_rgba_f32(0, out.len(), Default::default())
            .unwrap(),
        [[1., 0., 1., 1.], [1.; 4], [0., 0., 1., 128. / 255.]]
    );
}

#[test]
fn reject_invalid_grid_and_channel_count_before_writing() {
    let data = gray(&[0]);
    let source = JpxSource {
        codestream: &data,
        step: (1, 1),
        offset: (0, 0),
    };
    for (grid, sources) in [
        ((1, 0), vec![source]),
        ((1, 1), vec![]),
        ((1, 1), vec![source; 5]),
        (
            (1, 1),
            vec![JpxSource {
                step: (0, 1),
                ..source
            }],
        ),
        (
            (2, 1),
            vec![JpxSource {
                offset: (2, 0),
                ..source
            }],
        ),
    ] {
        let mut out = vec![];
        assert!(encode_jpx(
            &[JpxLayer::registered(grid, &sources)],
            1,
            1,
            None,
            &mut out
        )
        .is_err());
        assert!(out.is_empty());
    }
}
