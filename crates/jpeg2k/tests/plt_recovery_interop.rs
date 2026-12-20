use jpeg2k::{decode_planar64_with_report, packet_index, DecodeOptions};
use std::{fs, process::Command};

#[test]
fn openjpeg_plt_recovers_the_precinct_after_a_damaged_header() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    // No decomposition, so each of the three packets covers 32 independent columns.
    let pixels: Vec<_> = (0..96 * 32)
        .map(|i| ((i * 37) ^ ((i / 96) * 67)) as u8)
        .collect();
    let dir = std::env::temp_dir().join(format!("dicos_plt_recovery_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut pgm = b"P5\n96 32\n255\n".to_vec();
    pgm.extend(&pixels);
    fs::write(dir.join("source.pgm"), pgm).unwrap();
    let result = Command::new("opj_compress")
        .current_dir(&dir)
        .args([
            "-i",
            "source.pgm",
            "-o",
            "ref.j2k",
            "-n",
            "1",
            "-b",
            "32,32",
            "-c",
            "[32,32]",
            "-PLT",
            "-EPH",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let mut stream = fs::read(dir.join("ref.j2k")).unwrap();
    fs::remove_dir_all(dir).unwrap();

    let strict = DecodeOptions::default();
    assert!(stream.windows(2).any(|w| w == [0xff, 0x58]));
    let (clean, _) = decode_planar64_with_report(&stream, strict).unwrap();
    assert!(clean.components[0]
        .samples
        .iter()
        .copied()
        .eq(pixels.iter().copied().map(u64::from)));
    let packets = packet_index(&stream, strict).unwrap();
    assert_eq!(packets.len(), 3);
    let end = packets[1].header_end;
    assert_eq!(&stream[end - 2..end], &[0xff, 0x92]);
    stream[end - 1] = 0;
    assert!(decode_planar64_with_report(&stream, strict).is_err());

    let mut preview = strict;
    preview.conceal_packet_errors = true;
    let (image, report) = decode_planar64_with_report(&stream, preview).unwrap();
    assert_eq!(report.incomplete_tiles, 1);
    assert_eq!(report.concealed_blocks, 0);
    let samples = &image.components[0].samples;
    assert_eq!(samples.len(), pixels.len());
    for (i, &pixel) in pixels.iter().enumerate() {
        let expected = if (32..64).contains(&(i % 96)) {
            128
        } else {
            pixel
        };
        assert_eq!(samples[i], u64::from(expected), "sample {i}");
    }
}
