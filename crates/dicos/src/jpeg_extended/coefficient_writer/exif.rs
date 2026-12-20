//! Update only inline dimensions in the primary image's Exif IFD.
pub(super) fn resize(body: &mut [u8], width: u16, height: u16) -> Option<()> {
    let tiff = body.get_mut(6..)?;
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |b: &[u8]| {
        let bytes = [b[0], b[1]];
        if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    };
    let long = |b: &[u8]| {
        let bytes = [b[0], b[1], b[2], b[3]];
        if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };
    let directory = |offset: usize| {
        if offset < 8 {
            return None;
        }
        let count = short(tiff.get(offset..)?.get(..2)?) as usize;
        let range = offset + 2..offset + 2 + 12 * count;
        tiff.get(..range.end + 4)?;
        Some(range)
    };
    let primary = directory(long(tiff.get(4..8)?) as usize)?;
    let pointer = tiff[primary.clone()]
        .chunks_exact(12)
        .find(|e| short(e) == 0x8769)?;
    if short(&pointer[2..]) != 4 || long(&pointer[4..]) != 1 {
        return None;
    }
    let exif = directory(long(&pointer[8..]) as usize)?;
    if exif.start - 2 < primary.end + 4 && primary.start - 2 < exif.end + 4 {
        return None;
    }
    for entry in tiff[exif].chunks_exact_mut(12) {
        let value = match short(entry) {
            0xa002 => width,
            0xa003 => height,
            _ => continue,
        };
        if long(&entry[4..]) != 1 {
            continue;
        }
        match short(&entry[2..]) {
            3 => entry[8..10].copy_from_slice(&if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }),
            4 => entry[8..12].copy_from_slice(&if little {
                u32::from(value).to_le_bytes()
            } else {
                u32::from(value).to_be_bytes()
            }),
            _ => continue,
        }
    }
    Some(())
}
