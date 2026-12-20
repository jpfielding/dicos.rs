//! Run from the repository root with
//! cargo test --locked --manifest-path crates/jpeg2k/tests/interop_wide/Cargo.toml
//!
//! Compare our encoded codestreams directly with Microsoft's independent
//! decoder. Expected samples always come from the input, never our decoder.
use jpeg2000_decoder::{decode_codestream, decode_codestream_reconstructed, TypedSamples};
use jpeg2k::{encode_gray64, encode_rgb64, Jpeg2kOptions};

fn encode_gray(bits: u8, signed: bool, levels: u8, samples: [i64; 8]) -> Vec<u8> {
    let mut options = Jpeg2kOptions::default();
    options.precision = bits;
    options.signed = signed;
    options.num_decomp_levels = levels;
    options.tile_width = 2;
    options.tile_height = 2;

    let words = samples.map(|x| x as u64);
    let mut bytes = Vec::new();
    encode_gray64(&words, 4, 2, &options, &mut bytes).unwrap();
    bytes
}

fn verify_gray(bits: u8, signed: bool, levels: u8, samples: [i64; 8]) {
    let bytes = encode_gray(bits, signed, levels, samples);
    let image = decode_codestream(&bytes, &Default::default()).unwrap();
    let [plane] = image.components() else {
        panic!("expected one component")
    };
    assert_eq!((plane.width(), plane.height()), (4, 2));
    assert_eq!(
        (plane.info().precision, plane.info().signed),
        (bits, signed)
    );
    match plane.samples() {
        TypedSamples::Signed(v) if signed => assert_eq!(v.as_slice(), samples),
        TypedSamples::Unsigned(v) if !signed => assert_eq!(v.as_slice(), samples.map(|x| x as u64)),
        _ => panic!("incorrect output type for {bits} bits, signed={signed}"),
    }
}

#[test]
fn tiled_native_precision() {
    for bits in 32..=38 {
        let half = 1i64 << (bits - 1);
        for signed in [false, true] {
            let mid = if signed { 0 } else { half };
            // A centered -2^37 exceeds the reversible magnitude budget.
            let min = mid - half + i64::from(bits == 38);
            let max = mid + half - 1;
            verify_gray(
                bits,
                signed,
                0,
                [min, min + 1, mid - 1, mid, mid + 1, max - 1, max, mid + 17],
            );
        }
    }
}

fn centered_endpoints(half: i64) -> [i64; 8] {
    let lo = -half;
    let hi = half - 1;
    [lo, lo + 1, hi, hi - 1, lo + 1, lo + 1, hi - 1, hi - 1]
}

#[test]
fn tiled_reversible_endpoints() {
    // jpeg2000-decoder 0.3.2 rejects dynamic ranges over 38 bits.
    // A 5/3 HH subband adds two bits to the component precision.
    verify_endpoints(32..=36);
}

#[test]
#[ignore = "requires a reference decoder accepting 39- and 40-bit reversible HH bands"]
fn native_high_precision_endpoints() {
    verify_endpoints(37..=38);
    verify_spatial_color(37..=38, true);
}

fn verify_endpoints(precisions: std::ops::RangeInclusive<u8>) {
    for bits in precisions {
        let half = 1i64 << (bits - 1);
        for signed in [false, true] {
            let bias = if signed { 0 } else { half };
            verify_gray(bits, signed, 1, centered_endpoints(half).map(|x| x + bias));
        }
    }
}

// Only for reversible, unquantized 5/3 streams. Change Ssiz alone to
// bypass the reference decoder's HH dynamic range limit. The original
// QCD still specifies the coded bit planes. Reading centered i64 samples
// before level shift and clipping also permits testing endpoints outside
// signed 36-bit output. This does not verify native 37/38-bit SIZ handling.
#[test]
fn normalized_reversible_reconstruction() {
    for bits in 37..=38 {
        let half = 1i64 << (bits - 1);
        for signed in [false, true] {
            let bias = if signed { 0 } else { half };
            for span in [1i64 << 35, half] {
                let centered = centered_endpoints(span);
                let mut bytes = encode_gray(bits, signed, 1, centered.map(|x| x + bias));
                // SOC, SIZ marker, Lsiz=41, single component at offset 42.
                assert_eq!(&bytes[..6], &[0xff, 0x4f, 0xff, 0x51, 0, 41]);
                assert_eq!(bytes[42], (bits - 1) | (u8::from(signed) << 7));
                bytes[42] = 0x80 | 35;
                let image = decode_codestream_reconstructed(&bytes, &Default::default()).unwrap();
                let [plane] = image.components() else {
                    panic!("expected one component")
                };
                assert_eq!(plane.fraction_bits(), 0);
                assert_eq!(
                    plane.samples(),
                    centered,
                    "bits={bits}, signed={signed}, span={span}"
                );
            }
        }
    }
}

#[test]
fn reversible_color() {
    for bits in 32..=38 {
        let mut options = Jpeg2kOptions::default();
        options.precision = bits;
        options.num_decomp_levels = 0;
        options.multi_component_transform = true;
        let mid = 1u64 << (bits - 1);
        let pixels = [
            [mid + 1, mid, 1],
            [mid - 1, mid, mid + 17],
            [2 * mid - 1, mid, mid - 3],
            [1, mid, mid + 1],
        ];
        let mut bytes = Vec::new();
        encode_rgb64(&pixels, 2, 2, &options, &mut bytes).unwrap();
        let image = decode_codestream(&bytes, &Default::default()).unwrap();
        assert_eq!(image.components().len(), 3);
        for (c, plane) in image.components().iter().enumerate() {
            let TypedSamples::Unsigned(v) = plane.samples() else {
                panic!("expected unsigned RGB")
            };
            assert_eq!(v.as_slice(), pixels.map(|p| p[c]));
        }
    }
}

// Two odd-sized tiles with opposite DC offsets. Keep chroma differences
// small enough for both levels of 5/3 lifting at the 37-plane limit.
#[test]
fn tiled_reversible_color_with_spatial_decomposition() {
    verify_spatial_color(32..=36, true);
    verify_spatial_color(37..=38, false);
}

fn verify_spatial_color(precisions: std::ops::RangeInclusive<u8>, native: bool) {
    for bits in precisions {
        let half = 1i64 << (bits - 1);
        let centered: [[i64; 3]; 50] = std::array::from_fn(|i| {
            let base = if i % 10 < 5 { -half } else { half - 1 };
            std::array::from_fn(|c| {
                let delta = ((i * 71 + c * 41 + i * c * 31) % 113) as i64;
                if base < 0 {
                    base + delta
                } else {
                    base - delta
                }
            })
        });
        let pixels = centered.map(|p| p.map(|x| (x + half) as u64));
        for levels in [1, 2] {
            let mut options = Jpeg2kOptions::default();
            options.precision = bits;
            options.num_decomp_levels = levels;
            options.multi_component_transform = true;
            options.tile_width = 5;
            options.tile_height = 5;
            let mut bytes = Vec::new();
            encode_rgb64(&pixels, 10, 5, &options, &mut bytes).unwrap();
            if native {
                let image = decode_codestream(&bytes, &Default::default()).unwrap();
                assert_eq!(image.components().len(), 3);
                for (c, plane) in image.components().iter().enumerate() {
                    let TypedSamples::Unsigned(v) = plane.samples() else {
                        panic!("expected unsigned RGB")
                    };
                    assert_eq!(v.as_slice(), pixels.map(|p| p[c]));
                }
            } else {
                // Same Ssiz workaround as normalized_reversible_reconstruction,
                // applied separately to each RGB channel before clipping.
                assert_eq!(&bytes[..6], &[0xff, 0x4f, 0xff, 0x51, 0, 47]);
                for pos in [42, 45, 48] {
                    assert_eq!(bytes[pos], bits - 1);
                    bytes[pos] = 0x80 | 35;
                }
                let image = decode_codestream_reconstructed(&bytes, &Default::default()).unwrap();
                assert_eq!(image.components().len(), 3);
                for (c, plane) in image.components().iter().enumerate() {
                    assert_eq!(plane.fraction_bits(), 0);
                    assert_eq!(plane.samples(), centered.map(|p| p[c]));
                }
            }
        }
    }
}
