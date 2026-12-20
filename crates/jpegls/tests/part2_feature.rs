#![cfg(feature = "encode")]
use jpegls::{decode_image, encode_image, EncodeOptions, PlanarEncoder};

#[test]
fn part2_controls_both_writers_and_sof57_decoding() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let mut baseline = vec![];
    encode_image(&[7], 1, 1, 1, &opts, &mut baseline).unwrap();
    assert_eq!(decode_image(&baseline).unwrap().samples, [7]);

    opts.arithmetic = true;
    let mut data = vec![];
    let mut incremental = vec![];
    #[cfg(feature = "part2")]
    {
        encode_image(&[7], 1, 1, 1, &opts, &mut data).unwrap();
        let mut writer = PlanarEncoder::new(1, 1, 1, &opts, &mut incremental).unwrap();
        writer.encode_plane(&[7]).unwrap();
        writer.finish().unwrap();
        assert_eq!(data, incremental);
        assert_eq!(decode_image(&data).unwrap().samples, [7]);
    }
    #[cfg(not(feature = "part2"))]
    {
        use jpegls::CodecError::Unsupported;
        assert!(matches!(
            encode_image(&[7], 1, 1, 1, &opts, &mut data),
            Err(Unsupported(_))
        ));
        assert!(matches!(
            PlanarEncoder::new(1, 1, 1, &opts, &mut incremental),
            Err(Unsupported(_))
        ));
        assert!(data.is_empty() && incremental.is_empty());
        let sof = baseline.windows(2).position(|m| m == [0xff, 0xf7]).unwrap();
        baseline[sof + 1] = 0xf9;
        assert!(matches!(decode_image(&baseline), Err(Unsupported(_))));
    }
}

#[test]
fn extended_second_scan_with_external_table() {
    use jpegls::EntropyCoding::{ExtendedGolomb, Golomb};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.external_mapping_selectors = vec![0, 7];
    opts.scan_coding = vec![Golomb, ExtendedGolomb];
    let mut bytes = Vec::new();
    // SOF57 with a baseline first scan, then LSE 5 and an external selector.
    let stream = [
        255, 216, 255, 249, 0, 14, 8, 0, 1, 0, 2, 2, 1, 17, 0, 2, 17, 0, 255, 218, 0, 8, 1, 1, 0,
        0, 0, 0, 90, 255, 248, 0, 4, 5, 1, 255, 218, 0, 8, 1, 2, 7, 0, 0, 0, 45, 255, 217,
    ];
    let result = encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut bytes);
    #[cfg(feature = "part2")]
    {
        result.unwrap();
        assert_eq!(bytes, stream);
        assert_eq!(
            jpegls::decode_indices(&stream).unwrap().selectors(),
            &[0, 7]
        );
    }
    #[cfg(not(feature = "part2"))]
    {
        use jpegls::CodecError::Unsupported;
        assert!(matches!(result, Err(Unsupported(_))));
        assert!(bytes.is_empty());
        assert!(matches!(
            PlanarEncoder::new(2, 1, 2, &opts, &mut bytes),
            Err(Unsupported(_))
        ));
        assert!(bytes.is_empty());
        assert!(matches!(
            jpegls::read_stream_info(&stream),
            Err(Unsupported(_))
        ));
        assert!(matches!(
            jpegls::decode_indices(&stream),
            Err(Unsupported(_))
        ));
        assert!(matches!(
            jpegls::join_mapping_tables(&stream, &[]),
            Err(Unsupported(_))
        ));
    }
    // Substituting the baseline SOF must not authorize a late extension.
    let mut invalid = stream;
    invalid[3] = 0xf7;
    assert!(jpegls::decode_indices(&invalid).is_err());
}
