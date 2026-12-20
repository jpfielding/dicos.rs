use super::coefficients;
use jpeg2k::{
    encode_component_planes, ComponentTransform, Jpeg2kOptions, LiftingStep, WaveletExtension,
    WaveletKernel, WaveletParameterFormat,
};

// For paired samples the reversible Haar update rounds their mean up.
// An unpaired final even sample uses the preceding pair's difference.
fn haar([a, b, c, d, e]: [i64; 5], levels: u8) -> [i64; 5] {
    let mean = |a: i64, b: i64| (a + b + 1).div_euclid(2);
    let x = mean(a, b);
    let y = mean(c, d);
    let z = e + (d - c + 1).div_euclid(2);
    if levels == 1 {
        [x, y, z, b - a, d - c]
    } else {
        [
            mean(x, y),
            z + (y - x + 1).div_euclid(2),
            y - x,
            b - a,
            d - c,
        ]
    }
}

fn marker(bytes: &[u8], code: u8) -> &[u8] {
    let start = bytes.windows(2).position(|w| w == [0xff, code]).unwrap() + 2;
    let length = u16::from_be_bytes(bytes[start..start + 2].try_into().unwrap()) as usize;
    &bytes[start + 2..start + length]
}

#[test]
fn ht_reversible_haar_with_odd_frame_count() {
    let kernel = WaveletKernel {
        extension: WaveletExtension::Constant,
        first_odd: false,
        scale: None,
        steps: vec![
            LiftingStep {
                offset: 0,
                shift: 0,
                residue: 0,
                taps: vec![-1.],
            },
            LiftingStep {
                offset: 0,
                shift: 1,
                residue: 1,
                taps: vec![1.],
            },
        ],
    };
    let input: [Vec<i64>; 5] = std::array::from_fn(|c| {
        (0..35)
            .map(|i| ((c as i64 * 97 + i * 61 + i * c as i64 * 13) % 503) - 251)
            .collect()
    });
    for levels in [1, 2] {
        let mut opts = Jpeg2kOptions::default();
        opts.high_throughput = true;
        opts.precision = 10;
        opts.signed = true;
        opts.num_decomp_levels = 0;
        opts.wavelet_parameter_format = Some(WaveletParameterFormat::Int8);
        opts.part2_transform = ComponentTransform::CustomWavelet {
            kernel: kernel.clone(),
            levels,
            origin: 0,
        };
        let mut bytes = Vec::new();
        encode_component_planes(input.to_vec(), 7, 5, 1, &opts, &mut bytes).unwrap();
        // ATK: reversible, constant extension, signed byte parameters,
        // kernel 3. Steps carry offset, shift, residue, tap count and tap.
        assert_eq!(
            marker(&bytes, 0x79),
            [0x10, 3, 2, 0, 0, 0, 1, 0xff, 0, 1, 1, 1, 1]
        );
        let mcc = marker(&bytes, 0x75);
        assert_eq!(mcc[mcc.len() - 7], levels);
        assert_eq!(&mcc[mcc.len() - 5..], &[3, 0, 0, 0, 0]);
        let actual = coefficients(&bytes);
        let mut expected = vec![Vec::new(); 5];
        for i in 0..35 {
            let row = haar(input.each_ref().map(|p| p[i]), levels);
            for (plane, value) in expected.iter_mut().zip(row) {
                plane.push(value);
            }
        }
        assert_eq!(actual, expected, "{levels} Haar levels");
    }
}
