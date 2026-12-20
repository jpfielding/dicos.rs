#![cfg(feature = "encode")]
use jpeg2k::{decode_rgb, profile::Profile::*};

#[test]
fn profile_markers_and_roundtrip() {
    let pixels: Vec<_> = (0..4096u16).map(|x| [x, 4095 - x, x / 2]).collect();
    for (p, id) in [
        (Cinema2K24, 3u16),
        (Cinema2K48, 3),
        (Cinema4K24, 4),
        (Imf2K { reversible: false }, 1024),
        (Imf4K { reversible: false }, 1280),
        (Imf8K { reversible: false }, 1536),
        (Imf2K { reversible: true }, 1792),
        (Imf4K { reversible: true }, 2048),
        (Imf8K { reversible: true }, 2304),
    ] {
        let bytes = p.encode(&pixels, 64, 64).unwrap();
        assert_eq!(bytes[6..8], id.to_be_bytes());
        assert_eq!(
            &bytes[51..71],
            &[
                255,
                82,
                0,
                18,
                1,
                4,
                0,
                1,
                1,
                5,
                3,
                3,
                0,
                u8::from(id >= 1792),
                119,
                136,
                136,
                136,
                136,
                136
            ]
        );
        assert_eq!(
            bytes.windows(2).filter(|m| *m == [255, 144]).count(),
            if id == 4 { 6 } else { 3 }
        );
        assert!(bytes.windows(2).any(|m| m == [255, 85]));
        assert_eq!(bytes.windows(2).any(|m| m == [255, 95]), id == 4);
        let decoded = decode_rgb(&bytes, 64, 64, Default::default()).unwrap();
        if id >= 1792 {
            assert_eq!(decoded, pixels);
        }
    }
}

#[test]
fn rejects_invalid_frames() {
    assert!(Cinema2K24
        .encode(&vec![[0; 3]; 2049 * 32], 2049, 32)
        .is_err());
    assert!(Cinema4K24.encode(&[[4096; 3]; 1024], 32, 32).is_err());
    assert!(Cinema2K48.encode(&[[0; 3]; 1024], 16, 64).is_err());
}

#[test]
fn openjpeg_decodes_profile_frames() {
    use std::{fs, process::Command};
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_profiles_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let pixels: Vec<_> = (0u16..4096).map(|i| [i, 4095 - i, i / 2]).collect();
    for profile in [
        Cinema2K24,
        Cinema2K48,
        Cinema4K24,
        Imf2K { reversible: false },
        Imf4K { reversible: false },
        Imf8K { reversible: false },
        Imf2K { reversible: true },
        Imf4K { reversible: true },
        Imf8K { reversible: true },
    ] {
        let data = match profile {
            Cinema2K24 | Cinema2K48 | Cinema4K24 => profile.encode(&pixels, 64, 64),
            _ => profile.encode_imf(&pixels, 64, 64, 4, 2, 24),
        }
        .unwrap();
        let rust = decode_rgb(&data, 64, 64, Default::default()).unwrap();
        fs::write(dir.join("frame.j2k"), data).unwrap();
        let output = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "frame.j2k", "-o", "frame.pgx"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{profile:?} {output:?}");
        for c in 0..3 {
            let path = dir.join(format!("frame_{c}.pgx"));
            let bytes = fs::read(&path).unwrap();
            fs::remove_file(path).unwrap();
            let raw = bytes.strip_prefix(b"PG ML + 12 64 64\n").unwrap();
            assert_eq!(raw.len(), pixels.len() * 2);
            let max = raw
                .chunks_exact(2)
                .zip(&rust)
                .map(|(b, p)| u16::from_be_bytes([b[0], b[1]]).abs_diff(p[c]))
                .max()
                .unwrap();
            let reversible = matches!(
                profile,
                Imf2K { reversible: true }
                    | Imf4K { reversible: true }
                    | Imf8K { reversible: true }
            );
            assert!(
                max <= if reversible { 0 } else { 2 },
                "{profile:?} channel {c} error {max}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
