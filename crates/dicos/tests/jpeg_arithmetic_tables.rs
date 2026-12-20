use dicos::jpeg_markers::{read_arithmetic_tables, visit_arithmetic_tables, ArithmeticTable::*};

fn dac(frame: &mut Vec<u8>, body: &[u8]) {
    frame.extend([255, 204, 0, body.len() as u8 + 2]);
    frame.extend(body);
}

#[test]
fn arithmetic_redefinitions() {
    let mut frame = vec![255, 216];
    dac(&mut frame, &[3, 0xff, 0x12, 63, 3, 0x72]);
    let mut only = frame.clone();
    only.extend([255, 217]);
    let tables = read_arithmetic_tables(&only).unwrap();
    assert_eq!(tables.dc, [None, None, None, Some((2, 7))]);
    assert_eq!(tables.ac, [None, None, Some(63), None]);
    frame.extend([255, 202, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0]);
    frame.extend([255, 218, 0, 8, 1, 1, 48, 0, 0, 0]);
    assert_eq!(read_arithmetic_tables(&frame).unwrap(), tables);
    frame.extend([255, 0, 204, 255, 208, 0]);
    dac(&mut frame, &[0x12, 0]);
    frame.extend([255, 218, 0, 8, 1, 1, 2, 1, 63, 0, 0, 255, 217]);
    let mut events = vec![];
    visit_arithmetic_tables(&frame, |i, t| events.push((i, t))).unwrap();
    assert_eq!(
        events,
        [
            (
                0,
                Dc {
                    slot: 3,
                    lower: 15,
                    upper: 15
                }
            ),
            (0, Ac { slot: 2, k: 63 }),
            (
                0,
                Dc {
                    slot: 3,
                    lower: 2,
                    upper: 7
                }
            ),
            (1, Ac { slot: 2, k: 0 })
        ]
    );
}

#[test]
fn invalid_definitions() {
    for body in [
        &[][..],
        &[0],
        &[0, 0, 1],
        &[4, 0],
        &[0x14, 5],
        &[0x20, 0],
        &[0, 0x12],
        &[0x10, 64],
    ] {
        let mut frame = vec![255, 216];
        dac(&mut frame, body);
        frame.extend([255, 217]);
        assert!(read_arithmetic_tables(&frame).is_err(), "{body:?}");
    }
}
