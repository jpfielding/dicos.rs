use super::coefficients;
use jpeg2k::{encode_component_planes, ComponentTransform, Jpeg2kOptions};

fn encode(planes: Vec<Vec<i64>>, signed: bool, transform: ComponentTransform) -> Vec<u8> {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 1;
    opts.precision = 8;
    opts.signed = signed;
    opts.part2_transform = transform;
    let channels = planes.len() / 3;
    let mut bytes = vec![];
    encode_component_planes(planes, 4, 2, channels, &opts, &mut bytes).unwrap();
    let cod = marker(&bytes, 0x52, 0);
    assert_eq!(cod[4], 2); // dependency transform
    assert_eq!(cod[8] & 0x40, 0x40); // HT blocks
    assert_eq!(marker(&bytes, 0x77, 0), [1, 1]); // single stage, MCC 1
    assert_eq!(
        marker(&bytes, 0x78, 0),
        [0x80, (3 * channels) as u8, if signed { 0x87 } else { 7 }]
    );
    bytes
}

// Walk length-delimited main header markers, without scanning array
// contents for byte pairs that only resemble markers.
fn marker(bytes: &[u8], code: u8, mut skip: usize) -> &[u8] {
    let mut header = &bytes[2..];
    while header[1] != 0x90 {
        assert_eq!(header[0], 0xff);
        let end = 2 + usize::from(u16::from_be_bytes([header[2], header[3]]));
        if header[1] == code {
            if skip == 0 {
                return &header[4..end];
            }
            skip -= 1;
        }
        header = &header[end..];
    }
    panic!("missing FF{code:02X}");
}

#[test]
fn previous_frame_keeps_channels_separate() {
    let input = vec![
        vec![0, 255, 128, 127, 31, 210, 4, 63],
        vec![253, 2, 16, 199, 12, 35, 222, 25],
        vec![255, 0, 32, 211, 65, 177, 42, 20],
        vec![120, 138, 87, 118, 54, 241, 57, 97],
        vec![33, 45, 221, 22, 64, 45, 66, 44],
        vec![0, 255, 20, 24, 13, 57, 92, 88],
    ];
    let bytes = encode(input.clone(), false, ComponentTransform::PreviousFrame);
    // Two independent collections with the same prediction and offset arrays.
    let mcc = marker(&bytes, 0x75, 0);
    assert_eq!(&mcc[..7], &[0, 0, 1, 0, 0, 0, 2]);
    for c in [0u8, 1] {
        let index = 7 + usize::from(c) * 14;
        assert_eq!(
            &mcc[index..index + 14],
            &[0, 0, 3, c, c + 2, c + 4, 0, 3, c, c + 2, c + 4, 1, 1, 2]
        );
    }
    // Packed dependency rows [1,1], [0,1,1] and offsets [128,0,0].
    assert_eq!(
        marker(&bytes, 0x74, 0),
        [0, 0, 0, 2, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1]
    );
    assert_eq!(
        marker(&bytes, 0x74, 1),
        [0, 0, 6, 1, 0, 0, 0, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    let actual = coefficients(&bytes);
    assert_eq!(actual.len(), input.len());
    for (i, plane) in input.iter().enumerate() {
        let expected: Vec<_> = plane
            .iter()
            .enumerate()
            .map(|(p, &x)| x - if i < 2 { 128 } else { input[i - 2][p] })
            .collect();
        assert_eq!(actual[i], expected);
    }
}

#[test]
fn signed_dependency_uses_original_samples_and_rounds_ties_up() {
    let rows = vec![3, 2, -1, 3, 4];
    let input = vec![
        vec![-7, -5, -3, -1, 1, 3, 5, 7],
        vec![1, -1, 3, -3, 5, -5, 7, -7],
        vec![44, -12, 19, 33, 12, 0, -1, 21],
    ];
    let bytes = encode(
        input.clone(),
        true,
        ComponentTransform::ReversibleDependency(rows.clone()),
    );
    assert_eq!(
        marker(&bytes, 0x75, 0),
        [0, 0, 1, 0, 0, 0, 1, 0, 0, 3, 0, 1, 2, 0, 3, 0, 1, 2, 1, 0, 2]
    );
    let array = marker(&bytes, 0x74, 0);
    assert_eq!(&array[..6], &[0, 0, 4, 2, 0, 0]);
    assert_eq!(
        &array[6..],
        rows.iter()
            .flat_map(|n| n.to_be_bytes())
            .collect::<Vec<_>>()
    );
    // floor(3*A/2 + 0.5), floor((-A+3*B)/4 + 0.5), using original B.
    let mut expected = input;
    for (plane, predictions) in expected[1..]
        .iter_mut()
        .zip([[-10, -7, -4, -1, 2, 5, 8, 11], [3, 1, 3, -2, 4, -4, 4, -7]])
    {
        for (sample, prediction) in plane.iter_mut().zip(predictions) {
            *sample -= prediction;
        }
    }
    assert_eq!(coefficients(&bytes), expected);
}
