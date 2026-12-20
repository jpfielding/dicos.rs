#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_rgb64, encode_rgb64, error::CodecError, DecodeOptions, Jpeg2kOptions, RegionOfInterest,
};

#[test]
fn rgb_retry_preserves_explicit_component_dimensions() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 27;
    opts.num_decomp_levels = 0;
    opts.high_throughput = true;
    opts.regions_of_interest.push(RegionOfInterest {
        x: 0..64,
        y: 0..128,
        component: None,
    });
    let mut style = opts.default_coding();
    style.cb_width_exp = 4;
    style.cb_height_exp = 7;
    opts.component_coding[1] = Some(style);
    let pixels = vec![[0; 3]; 64 * 128];
    let encode = |opts: &Jpeg2kOptions| {
        let mut bytes = Vec::new();
        encode_rgb64(&pixels, 64, 128, opts, &mut bytes).unwrap();
        bytes
    };
    let automatic = encode(&opts);
    opts.cb_width_exp = 5;
    opts.cb_height_exp = 5;
    assert_eq!(automatic, encode(&opts));

    // A caller-selected rectangular block that overflows must not be silently resized.
    opts.cb_height_exp = 7;
    let rejects = |options: &Jpeg2kOptions| {
        let mut output = Vec::new();
        let result = encode_rgb64(&pixels, 64, 128, options, &mut output);
        assert!(
            matches!(result, Err(CodecError::HtBlockCapacity(_))),
            "{result:?}"
        );
        assert!(output.is_empty());
    };

    // Reducing the shift would change the requested preview bit planes.
    opts.preview_layers = vec![27];
    rejects(&opts);
    // A cutoff inside the added zero planes preserves all ROI samples.
    for whole in [false, true] {
        opts.ht_whole_block_layers = whole;
        opts.preview_layers = vec![7, 2];
        let stream = encode(&opts);
        let rgn = stream.windows(2).position(|m| m == [255, 94]).unwrap();
        assert_eq!(stream[rgn + 6], 7);
        for layers in 1..=3 {
            let mut decode = DecodeOptions::default();
            decode.high_throughput = true;
            decode.max_layers = std::num::NonZeroU16::new(layers);
            assert_eq!(decode_rgb64(&stream, 64, 128, decode).unwrap(), pixels);
        }
    }
    opts.ht_whole_block_layers = false;
    opts.preview_layers.clear();

    // The right block is background. Its DC magnitude requires 27 bits.
    opts.regions_of_interest[0].x = 0..32;
    rejects(&opts);

    // With no background, the selected coefficients can use a smaller shift.
    opts.regions_of_interest[0].x = 0..64;
    let mut samples = pixels;
    for (i, sample) in samples.iter_mut().enumerate().step_by(31) {
        *sample = [i as u64, 1 << 20, 7];
    }
    let mut stream = Vec::new();
    encode_rgb64(&samples, 64, 128, &opts, &mut stream).unwrap();
    let cod = stream.windows(2).position(|m| m == [0xff, 0x52]).unwrap();
    assert_eq!(&stream[cod + 10..cod + 12], &[3, 5]);
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    assert_eq!(decode_rgb64(&stream, 64, 128, decode).unwrap(), samples);
}

#[test]
fn rectangular_shift_includes_background_only_tiles() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.precision = 27;
    opts.signed = true;
    opts.cb_width_exp = 7;
    opts.cb_height_exp = 5;
    opts.tile_width = 128;
    opts.tile_height = 32;
    opts.regions_of_interest.push(RegionOfInterest {
        x: 0..128,
        y: 0..32,
        component: None,
    });
    let mut samples = vec![1 << 25; 128 * 32];
    samples.extend(vec![(-513i64) as u64; 128 * 32]);
    let mut streams = Vec::new();
    for threads in [1, 2] {
        opts.threads = std::num::NonZeroUsize::new(threads);
        let mut stream = Vec::new();
        jpeg2k::encode_gray64(&samples, 128, 64, &opts, &mut stream).unwrap();
        let rgn = stream.windows(2).position(|m| m == [255, 94]).unwrap();
        assert_eq!(stream[rgn + 6], 10);
        let mut decode = DecodeOptions::default();
        decode.high_throughput = true;
        assert_eq!(
            jpeg2k::decode_planar64(&stream, decode).unwrap().components[0].samples,
            samples
        );
        streams.push(stream);
    }
    assert_eq!(streams[0], streams[1]);
}

#[test]
fn rectangular_retry_balances_preview_and_later_tile_background() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 27;
    opts.num_decomp_levels = 0;
    opts.high_throughput = true;
    opts.cb_width_exp = 5;
    opts.cb_height_exp = 7;
    opts.tile_width = 32;
    opts.tile_height = 128;
    opts.preview_layers = vec![7, 2];
    opts.regions_of_interest.push(RegionOfInterest {
        x: 0..32,
        y: 0..128,
        component: None,
    });
    // The first tile overflows. The last background coefficient in
    // the second tile crosses the seven-bit preview threshold at 128.
    for (magnitude, shift) in [(63, 7), (127, 7), (128, 8)] {
        let mut pixels = vec![1 << 26; 64 * 128];
        for row in pixels.chunks_exact_mut(64) {
            row[..32].fill(1);
        }
        *pixels.last_mut().unwrap() += magnitude;
        let mut stream = Vec::new();
        jpeg2k::encode_gray64(&pixels, 64, 128, &opts, &mut stream).unwrap();
        let rgn = stream.windows(2).position(|m| m == [255, 94]).unwrap();
        assert_eq!(stream[rgn + 6], shift);
        for layers in [1, 3] {
            let mut decode = DecodeOptions::default();
            decode.high_throughput = true;
            decode.max_layers = std::num::NonZeroU16::new(layers);
            let image = jpeg2k::decode_planar64(&stream, decode).unwrap();
            let samples = &image.components[0].samples;
            assert!(samples.chunks_exact(64).all(|row| row[..32] == [1; 32]));
            if layers == 3 {
                assert_eq!(samples, &pixels);
            }
        }
    }
}
