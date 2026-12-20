#![cfg(feature = "encode")]
use jpeg2k::{
    encode, encode_jpx, error::CodecError, externalize_jpx, Jpeg2kOptions, JpxFile, JpxFragment,
    JpxFragmentStorage, JpxFrame, JpxLayer,
};
use std::{io, time::Duration};

fn fixture() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 0;
    let streams = [51, 102, 204].map(|gray| {
        let mut stream = Vec::new();
        encode(&[gray], 1, 1, &options, &mut stream).unwrap();
        stream
    });
    let mut layers = streams.each_ref().map(|stream| JpxLayer::new(stream));
    layers[0].duration = Some(Duration::from_millis(10));
    layers[1].duration = Some(Duration::from_millis(20));
    layers[1].persist = false;
    layers[2].offset = (1, 0);
    layers[2].duration = None;
    let mut inline = Vec::new();
    encode_jpx(&layers, 2, 1, None, &mut inline).unwrap();

    let mut resource = Vec::new();
    let parts = streams.each_ref().map(|stream| {
        let offset = resource.len() as u64;
        resource.extend_from_slice(stream);
        [JpxFragment {
            url: "pixels",
            offset,
            length: stream.len() as u32,
        }]
    });
    let index = externalize_jpx(
        &inline,
        &[&parts[0], &parts[1], &parts[2]],
        JpxFragmentStorage::Local,
    )
    .unwrap();
    (inline, index, resource)
}

fn compare<S: std::fmt::Debug + PartialEq>(
    expected: impl Iterator<Item = Result<JpxFrame<S>, CodecError>>,
    mut actual: impl Iterator<Item = Result<JpxFrame<S>, CodecError>>,
) {
    let mut frames = Vec::new();
    for frame in expected {
        let frame = frame.unwrap();
        let got = actual.next().unwrap().unwrap();
        assert_eq!(got.start, frame.start);
        assert_eq!(got.duration, frame.duration);
        assert_eq!(got.pixels, frame.pixels);
        frames.push(got.pixels);
    }
    assert_eq!(frames.len(), 3);
    assert_ne!(frames[0][0], frames[1][0]);
    assert_eq!(frames[0][0], frames[2][0]);
    assert_ne!(frames[0][1], frames[2][1]);
    assert!(actual.next().is_none());
    assert!(actual.next().is_none());
}

#[test]
fn ranged_animation_restores_the_persistent_background() {
    let (inline, index, resource) = fixture();
    let packed = JpxFile::parse(&inline).unwrap();
    let ranged = JpxFile::parse(&index).unwrap();
    let mut read = |name: &str, offset: u64, dst: &mut [u8]| {
        assert_eq!(name, "pixels");
        let start = offset as usize;
        dst.copy_from_slice(&resource[start..start + dst.len()]);
        Ok(())
    };
    let limit = resource.len();
    compare(
        packed
            .animation(limit, 3, Default::default())
            .unwrap()
            .unwrap(),
        ranged
            .animation(limit, 3, Default::default())
            .unwrap()
            .unwrap()
            .with_ranges(&mut read),
    );
    compare(
        packed
            .animation_f32(limit, 3, Default::default())
            .unwrap()
            .unwrap(),
        ranged
            .animation_f32(limit, 3, Default::default())
            .unwrap()
            .unwrap()
            .with_ranges(read),
    );
}

#[test]
fn failed_read_stops_playback_before_the_next_draw() {
    let (_, index, resource) = fixture();
    let ranged = JpxFile::parse(&index).unwrap();
    let mut reads = 0;
    {
        let mut frames = ranged
            .animation(resource.len(), 3, Default::default())
            .unwrap()
            .unwrap()
            .with_ranges(|_, offset, dst| {
                reads += 1;
                if offset != 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                dst.copy_from_slice(&resource[..dst.len()]);
                Ok(())
            });
        assert_eq!(
            frames.next().unwrap().unwrap().pixels[0],
            [13107, 13107, 13107, u16::MAX]
        );
        assert!(
            matches!(frames.next(), Some(Err(CodecError::Io(e))) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
        assert!(frames.next().is_none());
        assert!(frames.next().is_none());
    }
    assert_eq!(reads, 2);
}
