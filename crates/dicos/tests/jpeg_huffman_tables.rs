use dicos::jpeg_markers::{read_huffman_tables, visit_huffman_tables};

fn dht(frame: &mut Vec<u8>, body: &[u8]) {
    frame.extend([255, 196]);
    frame.extend(((body.len() + 2) as u16).to_be_bytes());
    frame.extend(body);
}

fn table(tag: u8, symbol: u8) -> [u8; 18] {
    let mut bytes = [0; 18];
    bytes[0] = tag;
    bytes[1] = 1;
    bytes[17] = symbol;
    bytes
}

#[test]
fn packed_tables_and_later_redefinitions() {
    let mut frame = vec![255, 216];
    dht(
        &mut frame,
        &[table(3, 16), table(19, 240), table(3, 4)].concat(),
    );
    let mut only = frame.clone();
    only.extend([255, 217]);
    let tables = read_huffman_tables(&only).unwrap();
    assert_eq!(tables.dc[3].unwrap().symbols, &[4]);
    assert_eq!(tables.ac[3].unwrap().symbols, &[240]);
    assert_eq!(tables.dc[3].unwrap().counts[0], 1);
    assert!(tables.ac[0].is_none());
    frame.extend([255, 194, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0]);
    frame.extend([255, 218, 0, 8, 1, 1, 48, 0, 0, 0]);
    assert_eq!(read_huffman_tables(&frame).unwrap(), tables);
    frame.extend([255, 0, 196, 255, 208, 0]);
    dht(&mut frame, &table(19, 42));
    frame.extend([255, 218, 0, 8, 1, 1, 3, 1, 63, 0, 0, 255, 217]);
    let mut events = vec![];
    visit_huffman_tables(&frame, |i, t| events.push((i, t.ac, t.slot, t.symbols[0]))).unwrap();
    assert_eq!(
        events,
        [
            (0, false, 3, 16),
            (0, true, 3, 240),
            (0, false, 3, 4),
            (1, true, 3, 42)
        ]
    );
    frame.pop();
    assert!(visit_huffman_tables(&frame, |_, _| {}).is_err());
}

#[test]
fn rejects_invalid_definitions() {
    let mut full = table(0, 0).to_vec();
    full[1] = 2;
    full.push(1);
    let mut excessive = vec![0; 17 + 257];
    excessive[0] = 16;
    excessive[9] = 255;
    excessive[10] = 2;
    for body in [
        vec![],
        vec![0; 17],
        table(4, 0).to_vec(),
        table(32, 0).to_vec(),
        table(0, 17).to_vec(),
        table(0, 0)[..17].to_vec(),
        full,
        excessive,
    ] {
        let mut frame = vec![255, 216];
        dht(&mut frame, &body);
        frame.extend([255, 217]);
        assert!(read_huffman_tables(&frame).is_err());
    }
}
