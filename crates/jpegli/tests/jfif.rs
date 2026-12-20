#![cfg(feature = "encode")]
use jpegli::{decode, encode, read_jfif_header, write_jfif_header, write_marker, JfifHeader};

fn frame() -> Vec<u8> {
    let mut bytes = Vec::new();
    encode(&[12, 42], 2, 1, &mut bytes).unwrap();
    assert_eq!(
        read_jfif_header(&bytes).unwrap(),
        Some(JfifHeader::default())
    );
    bytes.drain(2..20);
    bytes
}

#[test]
fn update_preserves_thumbnail_and_pixels() {
    let bytes = write_marker(&frame(), 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\x01\x01RGB").unwrap();
    assert_eq!(
        read_jfif_header(&bytes).unwrap(),
        Some(JfifHeader::default())
    );
    let header = JfifHeader {
        version: (1, 2),
        density_unit: 1,
        x_density: 300,
        y_density: 600,
    };
    let updated = write_jfif_header(&bytes, header).unwrap();
    assert_eq!(read_jfif_header(&updated).unwrap(), Some(header));
    assert_eq!(updated[18..], bytes[18..]);
    assert_eq!(decode(&updated, 2, 1).unwrap().0, [12, 42]);
}

#[test]
fn add_before_unrelated_app0_and_reject_invalid_fields() {
    let bytes = write_marker(&frame(), 0xe0, b"other").unwrap();
    let header = JfifHeader::default();
    assert_eq!(read_jfif_header(&bytes).unwrap(), None);
    let updated = write_jfif_header(&bytes, header).unwrap();
    assert_eq!(updated[20..], bytes[2..]);
    assert_eq!(read_jfif_header(&updated).unwrap(), Some(header));
    let duplicate = write_marker(&updated, 0xe0, &updated[6..20]).unwrap();
    let short = write_marker(&bytes, 0xe0, b"JFIF\0").unwrap();
    let mut truncated = updated.clone();
    truncated[18..20].fill(1);
    for invalid in [duplicate, short, truncated] {
        assert!(read_jfif_header(&invalid).is_err());
        assert!(write_jfif_header(&invalid, header).is_err());
    }
    assert!(write_jfif_header(
        &bytes,
        JfifHeader {
            x_density: 0,
            ..header
        }
    )
    .is_err());
    assert!(write_jfif_header(
        &bytes,
        JfifHeader {
            density_unit: 3,
            ..header
        }
    )
    .is_err());
}

#[test]
fn libjpeg_turbo_lossless_density() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let mut child = Command::new("cjpeg")
        .args(["-lossless", "1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"P5\n2 1\n255\nAB")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        read_jfif_header(&output.stdout).unwrap(),
        Some(JfifHeader::default())
    );
    let header = JfifHeader {
        density_unit: 1,
        x_density: 300,
        y_density: 600,
        ..Default::default()
    };
    let updated = write_jfif_header(&output.stdout, header).unwrap();
    let mut child = Command::new("djpeg")
        .arg("-verbose")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&updated).unwrap();
    let decoded = child.wait_with_output().unwrap();
    assert!(decoded.status.success());
    assert!(decoded.stdout.ends_with(b"AB"));
    let log = String::from_utf8_lossy(&decoded.stderr);
    assert!(log.contains("300x600"), "{log}");
}
