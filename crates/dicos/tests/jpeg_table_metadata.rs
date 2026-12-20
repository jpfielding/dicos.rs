#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{encode_pair, join_jpeg_tables, split_jpeg_tables},
    transfer::JPEG_BASELINE,
};

#[test]
fn ignores_table_metadata_and_keeps_image_metadata() {
    let frame = encode_pair(&Image::new(3, 4, [3, 2]), 8, 90, JPEG_BASELINE).unwrap();
    let marked = dicos::jpeg_markers::write_marker(&frame, 0xe3, b"image").unwrap();
    let (mut tables, image) = split_jpeg_tables(&marked).unwrap();
    let expected = join_jpeg_tables(&tables, &image).unwrap();
    let end = tables.len() - 2;
    tables.splice(end..end, [255, 254, 0, 4, 255, 217]);
    tables.splice(2..2, [255, 227, 0, 4, 255, 219]);
    assert_eq!(join_jpeg_tables(&tables, &image).unwrap(), expected);
    assert!(join_jpeg_tables(&[255, 216, 255, 224, 0, 2, 255, 217], &image).is_err());
    tables[5] = 1;
    assert!(join_jpeg_tables(&tables, &image).is_err());
}

#[test]
fn fill_bytes_stay_in_image() {
    let frame = encode_pair(&Image::new(3, 4, [3, 2]), 8, 90, JPEG_BASELINE).unwrap();
    let (tables, image) = split_jpeg_tables(&frame).unwrap();
    let mut joined = join_jpeg_tables(&tables, &image).unwrap();
    let start = joined.windows(2).position(|m| m == [255, 219]).unwrap();
    joined.splice(start..start, [255, 255]);
    let mut expected = image;
    expected.splice(start..start, [255, 255]);
    assert_eq!(split_jpeg_tables(&joined).unwrap(), (tables, expected));
}
