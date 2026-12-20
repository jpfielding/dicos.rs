use dicos::jpeg_markers::{read_quantization_tables, visit_quantization_tables, QuantizationTable};
fn stream() -> Vec<u8> {
    let mut bytes = vec![255, 216, 255, 219, 0, 196, 2];
    bytes.extend(1..=64);
    bytes.push(0x12);
    bytes.extend((300..364u16).flat_map(u16::to_be_bytes));
    bytes.extend([255, 217]);
    bytes
}
#[test]
fn standalone() {
    let mut entries: Vec<(usize, QuantizationTable)> = vec![];
    visit_quantization_tables(&stream(), |n, t| entries.push((n, t))).unwrap();
    assert_eq!(entries.len(), 2);
    for ((n, t), (precision, base)) in entries.into_iter().zip([(8, 1), (16, 300)]) {
        assert_eq!((n, t.slot, t.precision), (0, 2, precision));
        assert_eq!((t.values[8], t.values[63]), (base + 2, base + 63));
    }
}
#[test]
fn between_scans() {
    let mut data = stream();
    data.truncate(data.len() - 2);
    data.extend([
        255, 194, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 2, 255, 218, 0, 8, 1, 1, 0, 0, 0, 0,
    ]);
    assert_eq!(read_quantization_tables(&data).unwrap()[2].unwrap()[0], 300);
    data.extend([255, 0, 219, 255, 208, 1, 255, 219, 0, 67, 2]);
    let offset = data.len();
    data.extend([9; 64]);
    data.extend([255, 218, 0, 8, 1, 1, 0, 1, 63, 0, 1, 255, 217]);
    let mut entries = vec![];
    visit_quantization_tables(&data, |n, t| entries.push((n, t.values[0]))).unwrap();
    assert_eq!(entries, [(0, 1), (0, 300), (1, 9)]);
    data[offset] = 0;
    assert!(visit_quantization_tables(&data, |_, _| {}).is_err());
    assert!(read_quantization_tables(&data).is_ok());
}
