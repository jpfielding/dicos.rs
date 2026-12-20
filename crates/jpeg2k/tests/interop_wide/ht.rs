//! Compare HT cleanup and refinement against an independent decoder.
use jpeg2000_decoder::{decode_codestream, TypedSamples};
use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};

// DC level shift 128. The ±1 coefficients first become significant in
// SigProp, while ±2 and ±3 require opposite low bits in MagRef.
const FINAL: [u64; 6] = [131, 127, 126, 129, 130, 125];
const PREVIEW: [u64; 6] = [131, 128, 125, 128, 131, 125];

fn pixels(pattern: [u64; 6]) -> Vec<u64> {
    pattern.into_iter().cycle().take(7 * 5).collect()
}

fn encode(split: bool) -> Vec<u8> {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.high_throughput = true;
    options.sop = true;
    options.num_decomp_levels = 0;
    if split {
        options.preview_layers = vec![1];
    } else {
        options.ht_single_layer_refinement = true;
    }
    let mut data = Vec::new();
    encode_gray64(&pixels(FINAL), 7, 5, &options, &mut data).unwrap();
    data
}

fn check(data: &[u8], expected: [u64; 6]) {
    let image = decode_codestream(data, &Default::default()).unwrap();
    let [plane] = image.components() else {
        panic!("expected one component")
    };
    assert_eq!((plane.width(), plane.height()), (7, 5));
    let TypedSamples::Unsigned(samples) = plane.samples() else {
        panic!("expected unsigned samples")
    };
    assert_eq!(*samples, pixels(expected));
}

fn packet(data: &[u8], number: u8) -> usize {
    data.windows(6)
        .position(|w| w == [0xff, 0x91, 0, 4, 0, number])
        .unwrap()
        + 6
}

#[test]
fn independent_split_and_combined_refinement() {
    let split = encode(true);
    let combined = encode(false);
    let first = packet(&split, 0);
    let second = packet(&split, 1);
    let only = packet(&combined, 0);
    // One block. Check the pass counts and the same 13-byte cleanup and
    // six-byte refinement segments to detect a cleanup-only fallback.
    assert_eq!(&split[first..first + 3], &[0xc0, 0x56, 0x80]);
    assert_eq!(&split[second..second + 2], &[0xe1, 0x80]);
    assert_eq!(&combined[only..only + 4], &[0xc0, 0x72, 0xd3, 0]);
    assert_eq!(
        &combined[only + 4..only + 17],
        &split[first + 3..second - 6]
    );
    assert_eq!(&combined[only + 17..], &split[second + 2..]);
    check(&split, FINAL);
    check(&combined, FINAL);
}

#[test]
fn independent_cleanup_preview() {
    let mut data = encode(true);
    let mut options = DecodeOptions::default();
    options.high_throughput = true;
    options.max_layers = std::num::NonZeroU16::new(1);
    let image = decode_planar64(&data, options).unwrap();
    assert_eq!(image.components[0].samples, pixels(PREVIEW));

    // jpeg2000-decoder 0.3.2 has no layer selector. Keep the original
    // cleanup packet, substitute an empty second packet and update Psot.
    let sot = data.windows(2).position(|w| w == [0xff, 0x90]).unwrap();
    let second = packet(&data, 1);
    data.truncate(second);
    data.extend([0, 0xff, 0xd9]);
    let psot = (second + 1 - sot) as u32;
    data[sot + 6..sot + 10].copy_from_slice(&psot.to_be_bytes());
    check(&data, PREVIEW);
}

#[test]
fn independent_whole_blocks_in_three_layers() {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.sop = true;
    options.high_throughput = true;
    options.ht_whole_block_layers = true;
    options.preview_layers = vec![4, 1];
    options.num_decomp_levels = 0;
    options.cb_width_exp = 2;
    options.cb_height_exp = 2;
    let source = [129, 127, 128, 129, 145, 113, 144, 112, 131, 127, 126, 129].repeat(4);
    for coding in [jpeg2k::HtBlockCoding::HtOnly, jpeg2k::HtBlockCoding::Mixed] {
        options.ht_block_coding = coding;
        for refine in [false, true] {
            options.ht_single_layer_refinement = refine;
            let mut data = Vec::new();
            encode_gray64(&source, 12, 4, &options, &mut data).unwrap();
            // The peer has no layer selector. Keep the packet prefix and
            // replace each later packet body with an empty packet header.
            let sot = data.windows(2).position(|w| w == [0xff, 0x90]).unwrap();
            for layers in 1..=3 {
                let mut stream = data.clone();
                if layers < 3 {
                    stream.truncate(packet(&data, layers));
                    stream.push(0);
                    if layers == 1 {
                        stream.extend([0xff, 0x91, 0, 4, 0, 2, 0]);
                    }
                    let psot = (stream.len() - sot) as u32;
                    stream[sot + 6..sot + 10].copy_from_slice(&psot.to_be_bytes());
                    stream.extend([0xff, 0xd9]);
                }
                let image = decode_codestream(&stream, &Default::default()).unwrap();
                let TypedSamples::Unsigned(samples) = image.components()[0].samples() else {
                    panic!("expected unsigned samples")
                };
                let mut expected = source.clone();
                for row in expected.chunks_exact_mut(12) {
                    if layers < 3 {
                        row[..4].fill(128);
                    }
                    if layers < 2 {
                        row[8..].fill(128);
                    }
                }
                assert_eq!(*samples, expected);
            }
        }
    }
}

#[test]
fn independent_whole_blocks_with_part1_component_overrides() {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.sop = true;
    options.high_throughput = true;
    options.ht_whole_block_layers = true;
    options.ht_block_coding = jpeg2k::HtBlockCoding::Part1Components(vec![0, 2]);
    options.multi_component_transform = false;
    options.preview_layers = vec![4, 1];
    options.num_decomp_levels = 0;
    // One block per component. Red (MQ) arrives in layer 1, green (HT)
    // in layer 2 and blue (MQ) in layer 3. All include low bits.
    let source = [
        [145, 131, 129],
        [127, 127, 127],
        [144, 126, 128],
        [112, 129, 129],
    ]
    .repeat(4);
    for refine in [false, true] {
        options.ht_single_layer_refinement = refine;
        let mut data = Vec::new();
        jpeg2k::encode_rgb64(&source, 4, 4, &options, &mut data).unwrap();
        let sot = data.windows(2).position(|w| w == [0xff, 0x90]).unwrap();
        // COD defaults to HT. Only red and blue have MQ overrides.
        let cod = data[..sot]
            .windows(13)
            .find(|w| w[..2] == [0xff, 0x52])
            .unwrap();
        assert_eq!(cod[12] & 0xc0, 0x40);
        let overrides: Vec<_> = data[..sot]
            .windows(10)
            .filter(|w| w[..2] == [0xff, 0x53])
            .map(|w| (w[4], w[9] & 0xc0))
            .collect();
        assert_eq!(overrides, [(0, 0), (2, 0)]);
        for layers in 1..=3 {
            let mut stream = data.clone();
            if layers < 3 {
                // LRCP, one precinct per component and no decomposition.
                stream.truncate(packet(&data, layers * 3) - 6);
                for id in layers * 3..9 {
                    stream.extend([0xff, 0x91, 0, 4, 0, id, 0]);
                }
                let psot = (stream.len() - sot) as u32;
                stream[sot + 6..sot + 10].copy_from_slice(&psot.to_be_bytes());
                stream.extend([0xff, 0xd9]);
            }
            let image = decode_codestream(&stream, &Default::default()).unwrap();
            assert_eq!(image.components().len(), 3);
            for (c, plane) in image.components().iter().enumerate() {
                let TypedSamples::Unsigned(samples) = plane.samples() else {
                    panic!("expected unsigned RGB")
                };
                let expected: Vec<_> = source
                    .iter()
                    .map(|p| if c < usize::from(layers) { p[c] } else { 128 })
                    .collect();
                assert_eq!(
                    *samples, expected,
                    "layers {layers}, channel {c}, refinement {refine}"
                );
            }
        }
    }
}
