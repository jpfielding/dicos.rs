#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};

#[test]
fn cleanup_with_one_magnitude_plane() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.precision = 2;
    opts.guard_bits = Some(0);
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    let pixels: Vec<_> = [1, 3, 2].into_iter().cycle().take(17 * 13).collect();
    let mut bytes = Vec::new();
    encode_gray64(&pixels, 17, 13, &opts, &mut bytes).unwrap();
    let image = decode_planar64(&bytes, decode).unwrap();
    assert_eq!(image.components[0].samples, pixels);
    if std::env::var_os("DICOS_INTEROP").is_some() {
        use std::{fs, process::Command};
        let dir = std::env::temp_dir().join(format!("ht_one_plane_{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("test.j2k"), bytes).unwrap();
        let status = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "test.j2k", "-o", "samples.raw"])
            .status()
            .unwrap();
        assert!(status.success());
        let result = fs::read(dir.join("samples.raw")).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(result, pixels.iter().map(|&x| x as u8).collect::<Vec<_>>());
    }
}
