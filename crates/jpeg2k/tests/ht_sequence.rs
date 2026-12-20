#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]
use jpeg2k::{
    profile::HtProfile::{Broadcast, Imf},
    ComponentPlane, PlanarImage,
};

fn image() -> PlanarImage {
    PlanarImage {
        width: 64,
        height: 64,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 64,
            height: 64,
            precision: 8,
            signed: false,
            sampling: (1, 1),
            samples: (0..4096)
                .map(|i| ((i * 79 + i / 91) % 256) as u16)
                .collect(),
        }],
    }
}

#[test]
fn fractional_carry_and_retry() {
    assert!(Broadcast.sequence(0, 1).is_err());
    assert!(Imf.sequence(1, 0).is_err());
    let image = image();
    for profile in [Broadcast, Imf] {
        let opts = profile.options(2).unwrap();
        let data = profile.encode(&image, &opts).unwrap();
        let mut seq = profile.sequence(2_000_001, 30000).unwrap();
        assert!(seq.budget(0).is_err());
        assert!(seq.encode(&image, &opts, 1).is_err());
        let mut used = 0;
        let mut elapsed = 0;
        for ticks in [1001, 1001, 2002, 1001] {
            elapsed += u128::from(ticks);
            let limit = 2_000_001 * elapsed / 240_000;
            assert_eq!(seq.budget(ticks).unwrap(), limit - used);
            let frame = seq.encode(&image, &opts, ticks).unwrap();
            assert_eq!(frame.bytes, data);
            used += frame.bytes.len() as u128;
            assert!(used <= limit);
        }
    }
}

#[test]
fn quantization_fits_tight_budget() {
    let image = image();
    let opts = Broadcast.options(2).unwrap();
    let limit = Broadcast.encode(&image, &opts).unwrap().len() * 3 / 4;
    let mut seq = Broadcast.sequence(limit as u64 * 8, 1).unwrap();
    let frame = seq.encode(&image, &opts, 1).unwrap();
    assert!(frame.bytes.len() <= limit);
    assert_eq!(
        seq.budget(1).unwrap(),
        (2 * limit - frame.bytes.len()) as u128
    );
}

#[test]
#[ignore = "requires OpenJPEG opj_decompress"]
fn openjpeg_decodes_rate_controlled_frames() {
    use std::{fs, process::Command};
    let dir = std::env::temp_dir().join(format!("ht_sequence_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for profile in [Broadcast, Imf] {
        let mut source = image();
        let options = profile.options(2).unwrap();
        let size = profile.encode(&source, &options).unwrap().len();
        let limit = size * 3 / 4;
        let mut sequence = profile.sequence(limit as u64 * 8, 1).unwrap();
        let mut used = 0;
        for n in 1..=3 {
            let frame = sequence.encode(&source, &options, 1).unwrap();
            used += frame.bytes.len();
            assert!(used <= n * limit);
            let mut decode = jpeg2k::DecodeOptions::default();
            decode.high_throughput = true;
            let decoded = jpeg2k::decode_planar(&frame.bytes, decode).unwrap();
            fs::write(dir.join("frame.j2k"), &frame.bytes).unwrap();
            let output = Command::new("opj_decompress")
                .current_dir(&dir)
                .args(["-i", "frame.j2k", "-o", "frame.raw"])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let reference = fs::read(dir.join("frame.raw")).unwrap();
            fs::remove_file(dir.join("frame.raw")).unwrap();
            assert_eq!(reference.len(), source.components[0].samples.len());
            assert_eq!(decoded.components[0].samples.len(), reference.len());
            // Allow one code value for irreversible wavelet rounding.
            for (&sample, &expected) in decoded.components[0].samples.iter().zip(&reference) {
                assert!(
                    sample.abs_diff(u16::from(expected)) <= 1,
                    "{profile:?} frame {n}: {sample} vs {expected}"
                );
            }
            source.components[0].samples.rotate_left(37);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
