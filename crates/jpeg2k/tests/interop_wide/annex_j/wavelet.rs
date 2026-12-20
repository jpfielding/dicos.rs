//! Independent component-domain 5/3 analysis. Spatial inversion and HT
//! entropy decoding are performed by the external decoder in the parent.
use super::coefficients;
use jpeg2k::{encode_component_planes, ComponentTransform, Jpeg2kOptions};

const CHANNELS: usize = 2;
const FRAMES: usize = 13;

// Odd coordinates predict from their even neighbours. At either edge
// whole-sample symmetry duplicates the sole available neighbour.
fn analyze(mut line: Vec<i64>, origin: u32, levels: u8) -> Vec<i64> {
    if levels == 0 {
        return line;
    }
    assert!(line.len() >= 2);
    let even = (origin % 2) as usize;
    let odd = 1 - even;
    let neighbors = |v: &[i64], i: usize| {
        let left = if i == 0 { 1 } else { i - 1 };
        let right = if i + 1 == v.len() { i - 1 } else { i + 1 };
        v[left] + v[right]
    };
    for i in (odd..line.len()).step_by(2) {
        line[i] -= neighbors(&line, i).div_euclid(2);
    }
    for i in (even..line.len()).step_by(2) {
        line[i] += (neighbors(&line, i) + 2).div_euclid(4);
    }
    let lows = line.iter().copied().skip(even).step_by(2).collect();
    let mut output = analyze(lows, origin.div_ceil(2), levels - 1);
    output.extend(line.into_iter().skip(odd).step_by(2));
    output
}

fn check_collection(data: &[u8], levels: u8, origin: u32, signed: bool) {
    let start = data.windows(2).position(|m| m == [0xff, 0x75]).unwrap();
    let mcc = &data[start + 2..];
    // One segment, collection index one, two independent channel groups.
    let mut expected = vec![0, 0, 1, 0, 0, 0, CHANNELS as u8];
    for c in 0..CHANNELS {
        expected.push(3); // wavelet
        for _ in 0..2 {
            expected.extend((FRAMES as u16).to_be_bytes());
            expected.extend((0..FRAMES).map(|f| (f * CHANNELS + c) as u8));
        }
        // Reversible 5/3 kernel 1, offset array 1 only for unsigned data.
        expected.extend([levels, u8::from(!signed), 1]);
        expected.extend(origin.to_be_bytes());
    }
    let len = u16::from_be_bytes([mcc[0], mcc[1]]) as usize;
    assert_eq!(&mcc[2..len], expected);
}

#[test]
fn reversible_component_coefficients() {
    for (levels, origin) in [(1, 0), (1, 1), (2, 3), (3, 5)] {
        for signed in [false, true] {
            let mut options = Jpeg2kOptions::default();
            options.high_throughput = true;
            options.num_decomp_levels = 1;
            options.precision = 10;
            options.signed = signed;
            options.part2_transform = if origin == 0 {
                ComponentTransform::Wavelet
            } else {
                ComponentTransform::MultilevelWavelet { levels, origin }
            };
            let bias = if signed { 0 } else { 512 };
            let planes: Vec<Vec<i64>> = (0..FRAMES * CHANNELS)
                .map(|p| {
                    (0..35)
                        .map(|x| ((p * p * 37 + x * 53 + x * p * 19) % 1024) as i64 - 512 + bias)
                        .collect()
                })
                .collect();
            let mut data = Vec::new();
            encode_component_planes(planes.clone(), 7, 5, CHANNELS, &options, &mut data).unwrap();
            check_collection(&data, levels, origin, signed);
            let actual = coefficients(&data);
            assert_eq!(actual.len(), FRAMES * CHANNELS);
            for c in 0..CHANNELS {
                for x in 0..35 {
                    let input = (0..FRAMES)
                        .map(|f| planes[f * CHANNELS + c][x] - bias)
                        .collect();
                    let expected = analyze(input, origin, levels);
                    for (f, value) in expected.into_iter().enumerate() {
                        assert_eq!(
                            actual[f * CHANNELS + c][x], value,
                            "levels={levels} origin={origin} signed={signed} channel={c} frame={f} sample={x}"
                        );
                    }
                }
            }
        }
    }
}
