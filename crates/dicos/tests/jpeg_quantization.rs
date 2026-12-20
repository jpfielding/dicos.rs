use dicos::jpeg_markers::read_quantization_tables;

fn dqt(stream: &mut Vec<u8>, body: &[u8]) {
    stream.extend([255, 219]);
    stream.extend(((body.len() + 2) as u16).to_be_bytes());
    stream.extend(body);
}

#[test]
fn mixed_tables_and_redefinitions_stop_at_first_scan() {
    let mut jpeg = vec![255, 255, 216];
    dqt(&mut jpeg, &[&[0][..], &[9; 64]].concat());
    let mut values = vec![0];
    values.extend(1..=64);
    values.push(0x13);
    for n in 1u16..=64 {
        values.extend((0x100 + n).to_be_bytes());
    }
    dqt(&mut jpeg, &values);
    let mut abbreviated = jpeg.clone();
    abbreviated.extend([255, 217]);
    jpeg.extend([
        255, 193, 0, 11, 12, 0, 1, 0, 1, 1, 1, 17, 3, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0,
    ]);
    dqt(&mut jpeg, &[]);
    let tables = read_quantization_tables(&jpeg).unwrap();
    assert_eq!(tables, read_quantization_tables(&abbreviated).unwrap());
    assert_eq!(&tables[0].unwrap()[..8], &[1, 2, 6, 7, 15, 16, 28, 29]);
    assert_eq!(
        &tables[3].unwrap()[56..],
        &[292, 293, 305, 306, 314, 315, 319, 320]
    );
    assert_eq!(tables[1..3], [None, None]);
}

#[test]
fn reject_invalid_quantization_segments() {
    for (tag, len, value) in [
        (0, 0, 1),
        (0, 64, 0),
        (0, 63, 1),
        (0, 65, 1),
        (4, 64, 1),
        (0x14, 128, 1),
        (0x20, 64, 1),
        (0x10, 127, 1),
        (0x10, 128, 0),
    ] {
        let mut jpeg = vec![255, 216];
        let mut body = vec![tag];
        body.extend(vec![value; len]);
        dqt(&mut jpeg, &body);
        jpeg.extend([255, 217]);
        assert!(read_quantization_tables(&jpeg).is_err());
    }
    assert!(read_quantization_tables(&[255, 216, 255, 219, 0, 2, 255, 217]).is_err());
}
