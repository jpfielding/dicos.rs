use super::{decode_planar64, CodecError, DecodeOptions, PlanarImage};

/// Decode native planes like [super::decode_planar64], using up to `threads`
/// threads including the caller. Zero is invalid. The decoder caps concurrency
/// at available CPUs and the number of tiles. WebAssembly decodes serially.
///
/// Validation applies to the full image before workers start. Each active
/// thread needs scratch space for one tile. Results and errors are consumed
/// in raster order, independently of worker scheduling.
pub fn decode_planar64_parallel(
    data: &[u8],
    mut opts: DecodeOptions,
    threads: usize,
) -> Result<PlanarImage<u64>, CodecError> {
    opts.threads = Some(
        std::num::NonZeroUsize::new(threads)
            .ok_or_else(|| CodecError::InvalidData("zero JPEG 2000 thread count".into()))?,
    );
    decode_planar64(data, opts)
}

// Keep mutable output on the calling thread. At most one tile per worker
// can be outstanding, even when the first tile is slow.
pub(super) fn ordered<T: Send>(
    len: usize,
    threads: usize,
    work: impl Fn(usize) -> Result<T, CodecError> + Sync,
    mut consume: impl FnMut(usize, T) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    if threads == 0 {
        return Err(CodecError::InvalidData(
            "zero JPEG 2000 thread count".into(),
        ));
    }
    #[cfg(not(target_family = "wasm"))]
    if len > 1 && threads > 1 {
        let count = threads
            .min(len)
            .min(std::thread::available_parallelism().map_or(1, usize::from));
        if count > 1 {
            return run_workers(len, count, work, consume);
        }
    }
    for i in 0..len {
        consume(i, work(i)?)?;
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn run_workers<T: Send>(
    len: usize,
    count: usize,
    work: impl Fn(usize) -> Result<T, CodecError> + Sync,
    mut consume: impl FnMut(usize, T) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    use std::{sync::mpsc, thread};
    thread::scope(|scope| {
        let work = &work;
        // Dropping receivers on early return releases senders before joining.
        let mut receivers = Vec::with_capacity(count - 1);
        for start in 1..count {
            let (tx, rx) = mpsc::sync_channel(0);
            receivers.push(rx);
            thread::Builder::new().spawn_scoped(scope, move || {
                for i in (start..len).step_by(count) {
                    if tx.send(work(i)).is_err() {
                        break;
                    }
                }
            })?;
        }
        for i in 0..len {
            let value = match i % count {
                0 => work(i)?,
                worker => receivers[worker - 1].recv().map_err(|_| {
                    CodecError::Io(std::io::Error::other("JPEG 2000 tile worker disconnected"))
                })??,
            };
            consume(i, value)?;
        }
        Ok(())
    })
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn worker_failure_returns_first_raster_error_and_releases_senders() {
        let caller = std::thread::current().id();
        let mut seen = Vec::new();
        let error = run_workers(
            24,
            3,
            |i| match i {
                4 | 5 => Err(CodecError::InvalidData(i.to_string())),
                _ => Ok(std::thread::current().id()),
            },
            |i, worker| {
                assert_eq!(i, seen.len());
                assert_eq!(worker == caller, i % 3 == 0);
                seen.push(worker);
                Ok(())
            },
        )
        .unwrap_err();
        assert!(matches!(error, CodecError::InvalidData(s) if s == "4"));
        assert_eq!(seen.len(), 4);
        assert_ne!(seen[1], seen[2]);
    }

    #[test]
    fn assembly_error_stops_at_failing_tile() {
        let mut seen = Vec::new();
        let error = run_workers(24, 3, Ok, |i, tile| {
            assert_eq!(i, tile);
            seen.push(tile);
            if i == 2 {
                return Err(CodecError::InvalidData("assembly".into()));
            }
            Ok(())
        });
        assert!(error.is_err());
        assert_eq!(seen, [0, 1, 2]);
    }
}
