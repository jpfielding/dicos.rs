//! DICOS/DICOM file reader.
//!
//! Reads the standard DICOM Part-10 file format:
//!
//! 1. 128-byte preamble (ignored)
//! 2. 4-byte "DICM" magic
//! 3. Group 0002 (File Meta Information) -- always Explicit VR Little Endian
//! 4. Remaining dataset elements using the transfer syntax from (0002,0010)
//!
//! Supports Implicit VR Little Endian, Explicit VR Little and Big Endian,
//! deflated datasets and encapsulated pixel data.

use std::fmt;
use std::io::{self, Read};

use byteorder::{ByteOrder, LittleEndian};

use crate::error::DicosError;
use crate::tag::{self, Tag};
use crate::transfer;
use crate::types::{Dataset, Element, PixelData, Value};
use crate::vr::Vr;

mod file_meta;
pub use file_meta::{parse_dicos, parse_dicos_with_limit};

/// A non-fatal issue detected while parsing.
///
/// Returned by [`parse_with_warnings`] and [`parse_with_warnings_and_limit`].
/// The convenience [`parse`]/[`parse_with_limit`] entry points log each
/// warning via `log::warn!` instead of returning them.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseWarning {
    /// A JPEG-family file used implicit dataset headers despite its explicit transfer syntax.
    ImplicitVrInJpegDataset,
    /// Native pixel data had an odd byte length; the trailing byte was ignored.
    OddPixelDataLength {
        /// The odd byte length of the raw pixel data.
        length: usize,
    },
    /// Native pixel count did not match `rows * columns * frames`.
    PixelCountMismatch {
        /// The number of pixels actually decoded.
        actual: usize,
        /// The number of pixels expected from the image geometry.
        expected: usize,
    },
    /// BitsAllocated (0028,0100) was absent, so the sample width is unknown;
    /// native pixel data was decoded assuming 16-bit samples.
    BitsAllocatedMissing,
}

impl fmt::Display for ParseWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseWarning::ImplicitVrInJpegDataset => {
                f.write_str("JPEG transfer syntax with implicit dataset headers")
            }
            ParseWarning::OddPixelDataLength { length } => write!(
                f,
                "native pixel data has an odd byte length ({length}); trailing byte ignored"
            ),
            ParseWarning::PixelCountMismatch { actual, expected } => write!(
                f,
                "native pixel data size ({actual} pixels) does not match rows*cols*frames*samples \
                 ({expected}); storing as a single frame"
            ),
            ParseWarning::BitsAllocatedMissing => write!(
                f,
                "BitsAllocated (0028,0100) is absent; native pixel data decoded as 16-bit samples"
            ),
        }
    }
}

/// The 4-byte DICOM magic number.
const DICM_MAGIC: &[u8; 4] = b"DICM";

/// Sentinel for undefined length.
const UNDEFINED_LENGTH: u32 = 0xFFFF_FFFF;

/// Default per-element allocation limit (1 GB).
const DEFAULT_MAX_ELEMENT_LENGTH: usize = 1024 * 1024 * 1024;

/// Maximum sequence/item nesting depth.
///
/// Bounds recursion on attacker-controlled nesting so a crafted file with
/// deeply nested sequences cannot overflow the stack. Legitimate DICOS/DICOM
/// files nest only a handful of levels.
pub(crate) const MAX_NESTING_DEPTH: usize = 64;

/// Upper bound on the number of Basic Offset Table entries we will speculatively
/// reserve capacity for. The declared BOT length is attacker-controlled, so we
/// never reserve based on it directly; entries beyond this cap grow the vector
/// on demand as they are actually read (and a bogus count fails fast on the
/// first truncated read).
const BOT_RESERVE_CAP: u32 = 4096;

/// Allocate a buffer of `len` bytes, rejecting sizes above `limit`.
fn checked_alloc(len: u32, limit: usize) -> Result<Vec<u8>, DicosError> {
    let n = len as usize;
    if n > limit {
        return Err(DicosError::LengthExceedsLimit { length: n, limit });
    }
    Ok(vec![0u8; n])
}

/// Parses a DICOS/DICOM file from a reader.
///
/// Text uses Specific Character Set, inherited by sequence items unless
/// overridden. Undecodable values remain available as [`Value::Bytes`].
///
/// Uses a default per-element allocation limit of 1 GB. For custom limits,
/// use [`parse_with_limit`]. Any [`ParseWarning`]s are logged via `log::warn!`;
/// use [`parse_with_warnings`] to receive them instead.
pub fn parse<R: Read>(reader: R) -> Result<Dataset, DicosError> {
    parse_with_limit(reader, DEFAULT_MAX_ELEMENT_LENGTH)
}

/// Parses a DICOS/DICOM file with a custom per-element allocation limit.
///
/// Any single element whose on-disk length exceeds `max_element_bytes` is
/// rejected. This guards against malicious files without restricting
/// legitimate large volumes. Any [`ParseWarning`]s are logged via `log::warn!`.
pub fn parse_with_limit<R: Read>(
    reader: R,
    max_element_bytes: usize,
) -> Result<Dataset, DicosError> {
    Ok(log_warnings(parse_with_warnings_and_limit(
        reader,
        max_element_bytes,
    )?))
}

fn log_warnings((ds, warnings): (Dataset, Vec<ParseWarning>)) -> Dataset {
    for w in &warnings {
        log::warn!("{w}");
    }
    ds
}

/// Parses a DICOS/DICOM file, returning the dataset alongside any
/// [`ParseWarning`]s rather than logging them.
///
/// Uses a default per-element allocation limit of 1 GB. Warnings are not stored
/// on the returned [`Dataset`].
pub fn parse_with_warnings<R: Read>(reader: R) -> Result<(Dataset, Vec<ParseWarning>), DicosError> {
    parse_with_warnings_and_limit(reader, DEFAULT_MAX_ELEMENT_LENGTH)
}

/// Parses a DICOS/DICOM file with a custom per-element allocation limit,
/// returning the dataset alongside any [`ParseWarning`]s.
pub fn parse_with_warnings_and_limit<R: Read>(
    reader: R,
    max_element_bytes: usize,
) -> Result<(Dataset, Vec<ParseWarning>), DicosError> {
    let mut r = DicosReader::new(reader, max_element_bytes);
    r.read_dataset()
}

/// Read one raw dataset starting at the first element, using a known transfer
/// syntax UID. The input must end at the dataset boundary. For Part 10 files
/// use [`parse`]. The returned dataset records the supplied transfer syntax.
///
/// Uses the default 1 GiB per-element limit and logs nonfatal warnings.
pub fn parse_dataset(reader: impl Read, uid: &str) -> Result<Dataset, DicosError> {
    Ok(log_warnings(parse_dataset_with_warnings_and_limit(
        reader,
        uid,
        DEFAULT_MAX_ELEMENT_LENGTH,
    )?))
}

/// Read a raw dataset with a per-element allocation limit and return warnings.
/// The dataset has no preamble, DICM prefix or file meta information.
pub fn parse_dataset_with_warnings_and_limit(
    reader: impl Read,
    uid: &str,
    max_element_bytes: usize,
) -> Result<(Dataset, Vec<ParseWarning>), DicosError> {
    let syntax = transfer::raw_syntax(uid)?;
    let mut ds = Dataset::new();
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
    DicosReader::new(reader, max_element_bytes).read_encoded_body(ds, syntax)
}

/// Low-level DICOS/DICOM reader that tracks transfer syntax state.
struct DicosReader<R> {
    inner: R,
    /// Check wire structure before Dataset insertion normalizes it.
    checked: bool,
    explicit_vr: bool,
    signed_pixels: bool,
    big_endian: bool,
    transfer_syntax_uid: Option<String>,
    /// Tracks whether we are still inside group 0002 (File Meta Information).
    in_meta: bool,
    /// Per-element allocation ceiling in bytes.
    max_element_bytes: usize,
    /// Number of bytes consumed from `inner`, used for truncation offsets.
    bytes_read: u64,
}

impl<R: Read> DicosReader<R> {
    fn new(inner: R, max_element_bytes: usize) -> Self {
        Self {
            inner,
            checked: false,
            big_endian: false,
            signed_pixels: false,
            explicit_vr: true, // Group 0002 is always explicit
            transfer_syntax_uid: None,
            in_meta: true,
            max_element_bytes,
            bytes_read: 0,
        }
    }

    /// Reads into `buf`, returning how many bytes were actually read.
    ///
    /// Distinguishes a clean end-of-stream (`Ok(0)` at a boundary) from a short
    /// read; callers decide whether a short read is a truncation.
    fn fill(&mut self, buf: &mut [u8]) -> Result<usize, DicosError> {
        let mut filled = 0;
        while filled < buf.len() {
            match self.inner.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.bytes_read += filled as u64;
                    return Err(DicosError::Io(e));
                }
            }
        }
        self.bytes_read += filled as u64;
        Ok(filled)
    }

    /// Reads exactly `buf.len()` bytes, mapping a short read to `Truncated`.
    fn read_exact_ctx(&mut self, buf: &mut [u8], context: &'static str) -> Result<(), DicosError> {
        let offset = self.bytes_read;
        let n = self.fill(buf)?;
        if n < buf.len() {
            return Err(DicosError::Truncated { offset, context });
        }
        Ok(())
    }

    /// Reads a `u16`, mapping a short read to `Truncated`.
    fn read_u16_ctx(&mut self, context: &'static str) -> Result<u16, DicosError> {
        let mut b = [0u8; 2];
        self.read_exact_ctx(&mut b, context)?;
        Ok(if self.big_endian {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }

    /// Reads a `u32`, mapping a short read to `Truncated`.
    fn read_u32_ctx(&mut self, context: &'static str) -> Result<u32, DicosError> {
        let mut b = [0u8; 4];
        self.read_exact_ctx(&mut b, context)?;
        Ok(if self.big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }

    /// Reads a 4-byte tag at an element boundary.
    ///
    /// Returns `Ok(None)` on a clean EOF (zero bytes available), `Ok(Some(tag))`
    /// for a full tag, and `Err(Truncated)` when only part of a tag is present.
    fn read_boundary_tag(&mut self, context: &'static str) -> Result<Option<Tag>, DicosError> {
        let offset = self.bytes_read;
        let mut buf = [0u8; 4];
        let n = self.fill(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        if n < 4 {
            return Err(DicosError::Truncated { offset, context });
        }
        let group = u16::from_le_bytes([buf[0], buf[1]]);
        let element = u16::from_le_bytes([buf[2], buf[3]]);
        // The first dataset tag is already in the new byte order, while
        // every group 0002 element (even after the UID) stays little endian.
        if self.in_meta && group != 0x0002 {
            self.in_meta = false;
            let uid = self
                .transfer_syntax_uid
                .get_or_insert_with(|| transfer::IMPLICIT_VR_LITTLE_ENDIAN.to_owned());
            self.explicit_vr = uid != transfer::IMPLICIT_VR_LITTLE_ENDIAN;
            self.big_endian = uid == transfer::EXPLICIT_VR_BIG_ENDIAN;
        }
        Ok(Some(if self.big_endian {
            Tag::new(group.swap_bytes(), element.swap_bytes())
        } else {
            Tag::new(group, element)
        }))
    }

    /// Reads a tag that must be present; a clean EOF here is a truncation.
    fn read_tag_required(&mut self, context: &'static str) -> Result<Tag, DicosError> {
        match self.read_boundary_tag(context)? {
            Some(t) => Ok(t),
            None => Err(DicosError::Truncated {
                offset: self.bytes_read,
                context,
            }),
        }
    }

    /// Skips `len` bytes, verifying the full count was consumed.
    fn skip_bytes(&mut self, len: u32) -> Result<(), DicosError> {
        let offset = self.bytes_read;
        let copied = io::copy(&mut (&mut self.inner).take(u64::from(len)), &mut io::sink())?;
        self.bytes_read += copied;
        if copied != u64::from(len) {
            return Err(DicosError::Truncated {
                offset,
                context: "skipped element body",
            });
        }
        Ok(())
    }

    /// Reads elements until a clean EOF or a group-`0xFFFE` delimiter tag.
    ///
    /// Each parsed element is passed to `on_element`. Returns the delimiter tag
    /// that stopped the loop, or `None` on a clean end-of-stream. The delimiter's
    /// trailing length field is left unconsumed for the caller to handle.
    fn parse_elements_until(
        &mut self,
        depth: usize,
        mut on_element: impl FnMut(&mut Self, Element) -> Result<(), DicosError>,
    ) -> Result<Option<Tag>, DicosError> {
        let mut previous = None;
        loop {
            let tag = match self.read_boundary_tag("element tag")? {
                None => return Ok(None),
                Some(t) if t.group == 0xFFFE => return Ok(Some(t)),
                Some(t) => t,
            };
            if self.checked && previous.replace(tag).is_some_and(|prev| prev >= tag) {
                return Err(crate::modality::invalid(
                    tag,
                    "expected strictly increasing tags",
                ));
            }
            let elem = self.read_element_with_tag(tag, depth)?;
            on_element(self, elem)?;
        }
    }

    fn read_deflated_body(&mut self, ds: &mut Dataset) -> Result<(), DicosError> {
        let mut stream = crate::deflate::Inflater::new(&mut self.inner, !self.checked);
        let mut body = DicosReader::new(&mut stream, self.max_element_bytes);
        body.checked = self.checked;
        body.in_meta = false;
        body.read_body(ds)?;
        if ds.pixel_data().is_some_and(PixelData::is_compressed) {
            return Err(DicosError::Validation(
                "invalid deflated dataset structure".into(),
            ));
        }
        stream.check_dataset_trailer()
    }

    fn read_encoded_body(
        &mut self,
        mut ds: Dataset,
        syntax: transfer::TransferSyntax,
    ) -> Result<(Dataset, Vec<ParseWarning>), DicosError> {
        self.in_meta = false;
        self.explicit_vr = syntax.is_explicit_vr();
        self.big_endian = !syntax.is_little_endian();
        self.transfer_syntax_uid = Some(syntax.uid().to_owned());
        if syntax.is_deflated() {
            self.read_deflated_body(&mut ds)?;
        } else {
            self.read_body(&mut ds)?;
        }
        if ds.contains(tag::PIXEL_DATA)
            && syntax.is_encapsulated() != ds.pixel_data().is_some_and(PixelData::is_compressed)
        {
            return Err(DicosError::Validation(
                "pixel storage disagrees with transfer syntax".into(),
            ));
        }
        self.finish_dataset(ds, false)
    }

    fn read_body(&mut self, ds: &mut Dataset) -> Result<(), DicosError> {
        let delimiter = self.parse_elements_until(0, |_, elem| {
            if elem.tag.group == 2 {
                return Err(DicosError::Validation(
                    "file metadata inside dataset body".into(),
                ));
            }
            ds.insert(elem);
            Ok(())
        })?;
        if delimiter.is_some() {
            return Err(DicosError::Validation(
                "unexpected top-level dataset delimiter".into(),
            ));
        }
        Ok(())
    }

    fn read_preamble(&mut self) -> Result<(), DicosError> {
        // 1. Read 128-byte preamble
        let mut preamble = [0u8; 128];
        if self.fill(&mut preamble)? != preamble.len() {
            return Err(DicosError::BadPreamble {
                reason: "preamble too short",
            });
        }

        // 2. Read "DICM" magic
        let mut magic = [0u8; 4];
        if self.fill(&mut magic)? != magic.len() || &magic != DICM_MAGIC {
            return Err(DicosError::BadPreamble {
                reason: "missing DICM magic number",
            });
        }

        Ok(())
    }

    fn read_dataset(&mut self) -> Result<(Dataset, Vec<ParseWarning>), DicosError> {
        let mut ds = Dataset::new();
        self.read_preamble()?;
        // 3. Group 0002 is always Explicit VR Little Endian
        self.explicit_vr = true;
        self.in_meta = true;

        // Raw DEFLATE bytes can resemble a group 0002 tag. Switch at the
        // declared boundary, including any metadata following the UID.
        let mut meta_end = None;
        let mut implicit_jpeg = false;
        loop {
            let deflated = self
                .transfer_syntax_uid
                .as_deref()
                .is_some_and(transfer::dataset_deflated);
            if deflated {
                match meta_end {
                    Some(end) if end == self.bytes_read => {
                        self.read_deflated_body(&mut ds)?;
                        break;
                    }
                    Some(end) if end > self.bytes_read => {}
                    _ => {
                        return Err(DicosError::Validation(
                            "missing or invalid deflated file meta length".into(),
                        ))
                    }
                }
            }
            let was_meta = self.in_meta;
            let key = self.read_boundary_tag("element tag")?;
            if deflated && (!self.in_meta || key.is_none()) {
                return Err(DicosError::Validation(
                    "deflated file meta length exceeds metadata".into(),
                ));
            }
            let Some(key) = key else { break };
            if key.group == 0xfffe {
                break;
            }
            let elem = if was_meta && !self.in_meta && ds.transfer_syntax().jpeg_start().is_some() {
                let elem = self.read_explicit_element(key, 0, true)?;
                implicit_jpeg = !self.explicit_vr;
                elem
            } else {
                self.read_element_with_tag(key, 0)?
            };
            if self.in_meta {
                match key {
                    tag::FILE_META_INFORMATION_GROUP_LENGTH => {
                        meta_end = elem
                            .value
                            .as_u32()
                            .map(|len| self.bytes_read + u64::from(len));
                    }
                    tag::TRANSFER_SYNTAX_UID => {
                        self.transfer_syntax_uid = elem.value.as_str().map(|s| s.trim().to_owned());
                    }
                    _ => {}
                }
            }
            ds.insert(elem);
        }

        // Materialize the inferred default TS so Dataset::transfer_syntax()
        // agrees with the VR mode the reader actually used (issue #8). This only
        // fires when the file carried no TransferSyntaxUID of its own.
        if !ds.contains(tag::TRANSFER_SYNTAX_UID) {
            if let Some(uid) = self.transfer_syntax_uid.clone() {
                ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
            }
        }

        self.finish_dataset(ds, implicit_jpeg)
    }

    fn finish_dataset(
        &self,
        mut ds: Dataset,
        implicit_jpeg: bool,
    ) -> Result<(Dataset, Vec<ParseWarning>), DicosError> {
        if ds.contains(tag::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE) {
            match crate::private::Definitions::read(&ds, false) {
                Ok(defs) => self.resolve_private(&mut ds, &defs, 0, false)?,
                Err(err) if self.checked => return Err(err),
                Err(_) => {} // Ambiguous definitions cannot safely supply VRs.
            }
        }
        let initial = if self.checked {
            crate::charset::Charset::ASCII
        } else {
            crate::charset::Charset::default()
        };
        decode_text(&mut ds, initial, self.checked)?;
        if !self.explicit_vr {
            resolve_pixel_words(&mut ds, false, true);
        }
        let syntax = ds.transfer_syntax();
        if syntax.is_jpip() {
            ds.validate_jpip_reference()?;
        }
        let mut warnings = Vec::new();
        finish_pixels(
            &mut ds,
            &syntax,
            self.max_element_bytes,
            self.checked,
            &mut warnings,
        )?;
        if implicit_jpeg {
            warnings.push(ParseWarning::ImplicitVrInJpegDataset);
        }
        Ok((ds, warnings))
    }

    // Resolve after collecting the whole dataset so an earlier sequence can
    // use the instance dictionary. Reservations still belong to each item.
    fn resolve_private(
        &self,
        ds: &mut Dataset,
        defs: &crate::private::Definitions,
        depth: usize,
        inherited_signed: bool,
    ) -> Result<(), DicosError> {
        let signed = ds
            .pixel_representation()
            .map_or(inherited_signed, |n| n == 1);
        let pending: Vec<_> = ds
            .iter()
            .filter(|e| e.vr == Vr::UN)
            .filter_map(|e| Some((e.tag, defs.vr(ds, e.tag)?)))
            .collect();
        for (key, vr) in pending {
            let elem = ds.get_mut(key).unwrap();
            let Value::Bytes(bytes) = &mut elem.value else {
                continue;
            };
            // In explicit datasets only restore the short VR of oversized
            // UN values. Leave ordinary explicit VRs and unknown data alone.
            if self.explicit_vr && (bytes.len() <= 65534 || vr.is_long_vr()) {
                continue;
            }
            if vr == Vr::SQ {
                let mut reader = self.nested(&[]);
                reader.signed_pixels = signed;
                match reader.read_fixed_sequence(bytes, depth) {
                    Ok(items) => elem.value = Value::Sequence(items),
                    Err(err) if self.checked => return Err(err),
                    Err(_) => continue,
                }
            } else {
                elem.value = parse_value(vr, std::mem::take(bytes));
            }
            elem.vr = vr;
        }
        for e in ds.iter_mut() {
            if let Value::Sequence(items) = &mut e.value {
                for item in items {
                    self.resolve_private(item, defs, depth + 1, signed)?;
                }
            }
        }
        Ok(())
    }

    /// Reads an element after the tag has already been consumed.
    ///
    /// `depth` is the current sequence-nesting level; it is propagated to any
    /// nested sequence parsing and bounded by [`MAX_NESTING_DEPTH`].
    fn read_element_with_tag(&mut self, tag: Tag, depth: usize) -> Result<Element, DicosError> {
        if self.explicit_vr {
            return self.read_explicit_element(tag, depth, false);
        }
        let (vr, vl) = self.read_implicit_vr_header(tag)?;
        self.read_element_value(tag, vr, vl, depth)
    }

    fn read_explicit_element(
        &mut self,
        tag: Tag,
        depth: usize,
        first_jpeg: bool,
    ) -> Result<Element, DicosError> {
        let (vr, vl) = self.read_explicit_vr_header(first_jpeg.then_some(tag))?;
        // PS3.5 6.2.2 Note 2. Only a literal UN can carry an earlier
        // implicit little-endian value. Do not reinterpret future VR codes.
        if vr != Some(Vr::UN) || tag.is_group_0002() {
            return self.read_element_value(tag, vr.unwrap_or(Vr::UN), vl, depth);
        }
        let Some(known) = tag::fixed_vr(tag) else {
            return self.read_element_value(tag, Vr::UN, vl, depth);
        };
        let short_fallback = !known.is_long_vr()
            && vl != UNDEFINED_LENGTH
            && (vl > 65534 || tag == tag::REAL_WORLD_VALUE_LUT_DATA);
        if (self.checked && !short_fallback) || (vl == UNDEFINED_LENGTH && known != Vr::SQ) {
            return self.read_element_value(tag, Vr::UN, vl, depth);
        }
        let big = self.big_endian;
        self.explicit_vr = false;
        self.big_endian = false;
        let result = self.read_element_value(tag, known, vl, depth);
        self.big_endian = big;
        self.explicit_vr = true;
        result
    }

    fn read_element_value(
        &mut self,
        tag: Tag,
        vr: Vr,
        vl: u32,
        depth: usize,
    ) -> Result<Element, DicosError> {
        if self.checked {
            if tag.is_private_creator() && (vr != Vr::LO || !(1..=64).contains(&vl)) {
                return Err(crate::modality::invalid(
                    tag,
                    "invalid private creator VR or length",
                ));
            }
            if vl != UNDEFINED_LENGTH && vl % 2 != 0 {
                return Err(crate::modality::invalid(tag, "odd value length"));
            }
            if vl == UNDEFINED_LENGTH {
                let valid = if tag == tag::PIXEL_DATA {
                    vr == Vr::OB
                } else {
                    matches!(vr, Vr::SQ | Vr::UN)
                };
                if !valid {
                    return Err(crate::modality::invalid(tag, "unexpected undefined length"));
                }
            }
        }
        // LUT descriptors always have unsigned first and third words. Keep
        // all three bit patterns together and preserve SS on the element.
        let value_vr = if tag.is_lut_descriptor() && vr == Vr::SS && vl == 6 {
            Vr::US
        } else {
            vr
        };
        // Presentation LUT indices are always unsigned, including on signed images.
        let inherited = self.signed_pixels;
        if tag == tag::PRESENTATION_LUT_SEQUENCE {
            self.signed_pixels = false;
        }
        let value = self.read_value(tag, value_vr, vl, depth);
        self.signed_pixels = inherited;
        let value = value?;
        if tag == tag::PIXEL_REPRESENTATION {
            self.signed_pixels = matches!(value, Value::U16(1));
        }

        Ok(Element::new(tag, vr, value))
    }

    /// Reads VR + length in Explicit VR mode.
    fn read_explicit_vr_header(
        &mut self,
        first_jpeg_tag: Option<Tag>,
    ) -> Result<(Option<Vr>, u32), DicosError> {
        let mut vr_buf = [0u8; 2];
        self.read_exact_ctx(&mut vr_buf, "explicit VR header")?;
        // Some producers write a JPEG UID but use implicit headers throughout
        // the body. Only recover at the first registered tag, with a small even
        // length that cannot be an explicit VR. Never guess inside a dataset.
        if let Some((_, vr)) = first_jpeg_tag.and_then(tag::dictionary) {
            if vr_buf[1] == 0 && vr_buf[0] % 2 == 0 {
                if self.read_u16_ctx("implicit VR length")? != 0 {
                    return Err(DicosError::Validation(
                        "invalid initial JPEG dataset header".into(),
                    ));
                }
                self.explicit_vr = false;
                return Ok((Some(vr), u32::from(vr_buf[0])));
            }
        }
        let vr = Vr::from_bytes(&vr_buf);

        let vl = if vr.unwrap_or(Vr::UN).is_long_vr() {
            // 2 reserved bytes + 4-byte length
            let mut reserved = [0u8; 2];
            self.read_exact_ctx(&mut reserved, "explicit VR header")?;
            if self.checked && reserved != [0, 0] {
                return Err(DicosError::Validation(
                    "nonzero reserved explicit VR bytes".into(),
                ));
            }
            self.read_u32_ctx("explicit VR length")?
        } else {
            // 2-byte length
            u32::from(self.read_u16_ctx("explicit VR length")?)
        };

        Ok((vr, vl))
    }

    /// Reads length in Implicit VR mode and infers VR from tag.
    fn read_implicit_vr_header(&mut self, tag: Tag) -> Result<(Vr, u32), DicosError> {
        let vl = self.read_u32_ctx("implicit VR length")?;
        // Implicit VR Little Endian cannot encapsulate pixels. Treat unknown
        // undefined-length fields as item sequences, including private SQs.
        // Keep unknown defined-length fields opaque, even if they resemble items.
        let vr = tag
            .implicit_vr(self.signed_pixels)
            .unwrap_or(if vl == UNDEFINED_LENGTH {
                Vr::SQ
            } else {
                Vr::UN
            });
        Ok((vr, vl))
    }

    // Read directly into aligned storage, preserving NaN payloads and
    // avoiding a second volume-sized allocation during conversion.
    fn read_bulk<T: bytemuck::Pod>(&mut self, tag: Tag, vl: u32) -> Result<Vec<T>, DicosError> {
        let length = vl as usize;
        let width = std::mem::size_of::<T>();
        let limit = self.max_element_bytes.min(isize::MAX as usize);
        if length > limit {
            return Err(DicosError::LengthExceedsLimit { length, limit });
        }
        if length == 0 || length % width != 0 {
            return Err(crate::modality::invalid(
                tag,
                "invalid numeric array length",
            ));
        }
        let mut values = vec![T::zeroed(); length / width];
        let bytes = bytemuck::cast_slice_mut(&mut values);
        self.read_exact_ctx(bytes, "numeric array")?;
        if self.big_endian != cfg!(target_endian = "big") {
            for sample in bytes.chunks_exact_mut(width) {
                sample.reverse();
            }
        }
        Ok(values)
    }

    /// Reads the value bytes and parses them according to VR.
    fn read_value(&mut self, tag: Tag, vr: Vr, vl: u32, depth: usize) -> Result<Value, DicosError> {
        if matches!(tag, tag::FLOAT_PIXEL_DATA | tag::DOUBLE_FLOAT_PIXEL_DATA) {
            return match (tag, vr, vl) {
                (_, _, UNDEFINED_LENGTH) => Err(DicosError::Validation(
                    "floating-point pixels require a defined length".into(),
                )),
                (tag::FLOAT_PIXEL_DATA, Vr::OF, _) => self.read_bulk(tag, vl).map(Value::F32s),
                (tag::DOUBLE_FLOAT_PIXEL_DATA, Vr::OD, _) => {
                    self.read_bulk(tag, vl).map(Value::F64s)
                }
                _ => Err(DicosError::Validation(
                    "invalid floating-point pixel VR".into(),
                )),
            };
        }
        if vl == UNDEFINED_LENGTH {
            return self.read_undefined_length_value(tag, vr, depth);
        }

        // Keep singleton bulk values as arrays. Preserve empty fields and
        // incomplete words as bytes in recovery mode.
        if vl != 0 {
            match vr {
                Vr::OF if self.checked || vl % 4 == 0 => {
                    return self.read_bulk(tag, vl).map(Value::F32s)
                }
                Vr::OD if self.checked || vl % 8 == 0 => {
                    return self.read_bulk(tag, vl).map(Value::F64s)
                }
                Vr::OL if self.checked || vl % 4 == 0 => {
                    return self.read_bulk(tag, vl).map(Value::U32s)
                }
                Vr::OV if self.checked || vl % 8 == 0 => {
                    return self.read_bulk(tag, vl).map(Value::U64s)
                }
                _ => {}
            }
        }

        let mut data = checked_alloc(vl, self.max_element_bytes)?;
        self.read_exact_ctx(&mut data, "element value")?;

        if self.checked {
            crate::attributes::check_wire_text(tag, vr, &data)?;
        }
        if self.checked && tag.is_private_creator() && data.contains(&0) {
            return Err(crate::modality::invalid(
                tag,
                "invalid private creator padding",
            ));
        }

        if vr == Vr::LO
            && (tag.is_private_creator() || tag == tag::PRIVATE_CREATOR_REFERENCE)
            && data.is_ascii()
        {
            // Creator names use the default repertoire even under JIS Roman.
            return Ok(text_value(vr, std::str::from_utf8(&data).unwrap()));
        }

        // Some lossless JPEG files give the complete item sequence a
        // defined length. Keep parsing bounded by that value, including
        // the delimiter, so a bad fragment cannot consume the next tag.
        if !self.checked
            && tag == tag::PIXEL_DATA
            && vr == Vr::OB
            && self.transfer_syntax_uid.as_deref() == Some(transfer::JPEG_LOSSLESS_FIRST_ORDER)
            && data.starts_with(&[0xfe, 0xff, 0, 0xe0])
            && data.ends_with(&[0xfe, 0xff, 0xdd, 0xe0, 0, 0, 0, 0])
        {
            let mut nested = self.nested(&data);
            nested.max_element_bytes = data.len();
            let pixels = nested.read_encapsulated_pixel_data()?;
            if !nested.inner.is_empty() {
                return Err(DicosError::Validation(
                    "trailing bytes after pixel data delimiter".into(),
                ));
            }
            return Ok(Value::PixelData(pixels));
        }
        if vr == Vr::SQ {
            return self.read_fixed_sequence(&data, depth).map(Value::Sequence);
        }
        // Normalize numeric words, including opaque OW values.
        if let Some(width) = vr.endian_word_size(tag).filter(|_| self.big_endian) {
            for word in data.chunks_exact_mut(width) {
                word.reverse();
            }
        }
        Ok(parse_value(vr, data))
    }

    /// Handles elements with undefined length: encapsulated pixel data or sequences.
    fn read_undefined_length_value(
        &mut self,
        tag: Tag,
        vr: Vr,
        depth: usize,
    ) -> Result<Value, DicosError> {
        if tag == tag::PIXEL_DATA {
            let pd = self.read_encapsulated_pixel_data()?;
            return Ok(Value::PixelData(pd));
        }

        if vr == Vr::SQ {
            let items = self.read_sequence_items(depth)?;
            return Ok(Value::Sequence(items));
        }

        if vr == Vr::UN {
            // PS3.5 6.2.2: even an explicit big-endian dataset carries
            // undefined-length UN items in implicit VR little endian.
            let (explicit, big) = (self.explicit_vr, self.big_endian);
            self.explicit_vr = false;
            self.big_endian = false;
            let result = self.read_sequence_items(depth);
            self.explicit_vr = explicit;
            self.big_endian = big;
            return result.map(Value::Sequence);
        }

        // Unknown undefined-length element: skip until sequence delimitation
        self.skip_undefined_length(depth, tag::SEQUENCE_DELIMITATION_ITEM)?;
        Ok(Value::Bytes(Vec::new()))
    }

    /// Reads sequence items until the Sequence Delimitation Item tag.
    fn read_sequence_items(&mut self, depth: usize) -> Result<Vec<Dataset>, DicosError> {
        if depth >= MAX_NESTING_DEPTH {
            return Err(DicosError::NestingTooDeep {
                max: MAX_NESTING_DEPTH,
            });
        }

        let mut items = Vec::new();

        loop {
            let item_tag = self.read_tag_required("sequence item")?;
            let item_len = self.read_u32_ctx("sequence item length")?;

            if item_tag == tag::SEQUENCE_DELIMITATION_ITEM {
                if self.checked && item_len != 0 {
                    return Err(crate::modality::invalid(
                        item_tag,
                        "nonzero sequence delimiter length",
                    ));
                }
                break;
            }

            if item_tag != tag::ITEM {
                return Err(DicosError::UnexpectedTag {
                    expected: tag::ITEM,
                    got: item_tag,
                    context: "sequence item",
                });
            }

            let item_ds = if item_len == UNDEFINED_LENGTH {
                self.read_item_undefined_length(depth)?
            } else {
                self.read_item_fixed_length(item_len, depth)?
            };

            items.push(item_ds);
        }

        Ok(items)
    }

    /// Reads a sequence item with undefined length (delimited by Item Delimitation Item).
    fn read_item_undefined_length(&mut self, depth: usize) -> Result<Dataset, DicosError> {
        let inherited_signedness = self.signed_pixels;
        let mut ds = Dataset::new();

        let delimiter = self
            .parse_elements_until(depth + 1, |_, elem| {
                ds.insert(elem);
                Ok(())
            })?
            .ok_or(DicosError::Truncated {
                offset: self.bytes_read,
                context: "sequence item element",
            })?;
        if delimiter != tag::ITEM_DELIMITATION_ITEM {
            return Err(DicosError::UnexpectedTag {
                expected: tag::ITEM_DELIMITATION_ITEM,
                got: delimiter,
                context: "sequence item element",
            });
        }
        let len = self.read_u32_ctx("item delimiter length")?;
        if self.checked && len != 0 {
            return Err(crate::modality::invalid(
                delimiter,
                "nonzero item delimiter length",
            ));
        }

        self.signed_pixels = inherited_signedness;
        Ok(ds)
    }

    /// Reads a sequence item with a known fixed length.
    fn read_item_fixed_length(&mut self, len: u32, depth: usize) -> Result<Dataset, DicosError> {
        let mut buf = checked_alloc(len, self.max_element_bytes)?;
        self.read_exact_ctx(&mut buf, "fixed-length item body")?;

        self.parse_item(&buf, depth)
    }

    /// Items inherit the dataset's byte order and VR mode, with no meta header.
    fn nested<'a>(&self, data: &'a [u8]) -> DicosReader<&'a [u8]> {
        DicosReader {
            inner: data,
            checked: self.checked,
            big_endian: self.big_endian,
            explicit_vr: self.explicit_vr,
            signed_pixels: self.signed_pixels,
            transfer_syntax_uid: None,
            in_meta: false,
            max_element_bytes: self.max_element_bytes,
            bytes_read: 0,
        }
    }

    fn parse_item(&self, data: &[u8], depth: usize) -> Result<Dataset, DicosError> {
        let mut ds = Dataset::new();
        let delimiter = self
            .nested(data)
            .parse_elements_until(depth + 1, |reader, elem| {
                ds.insert(elem);
                // Some Siemens files omit both item headers around the GEIIS
                // JPEG. Only recover a final OB in a bounded, fixed-size item.
                const HEADER: &[u8] = b"\xe0\x7f\x10\x00OB\0\0\xff\xff\xff\xff";
                if !reader.checked
                    && reader.explicit_vr
                    && !reader.big_endian
                    && reader.inner.starts_with(HEADER)
                    && ds.is_geiis_thumbnail()
                {
                    let jpeg = &reader.inner[HEADER.len()..];
                    if crate::jpeg_header::skip_fill(jpeg).starts_with(&[0xff, 0xd8, 0xff])
                        && jpeg.ends_with(&[0xff, 0xd9])
                    {
                        ds.insert(Element::new(
                            tag::PIXEL_DATA,
                            Vr::OB,
                            Value::Bytes(jpeg.to_vec()),
                        ));
                        reader.bytes_read += reader.inner.len() as u64;
                        reader.inner = &[];
                    }
                }
                Ok(())
            })?;
        if self.checked && delimiter.is_some() {
            return Err(crate::modality::invalid(
                tag::ITEM,
                "delimiter in fixed-length item",
            ));
        }
        Ok(ds)
    }

    fn read_fixed_sequence(&self, data: &[u8], depth: usize) -> Result<Vec<Dataset>, DicosError> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        if depth >= MAX_NESTING_DEPTH {
            return Err(DicosError::NestingTooDeep {
                max: MAX_NESTING_DEPTH,
            });
        }

        let mut cursor = self.nested(data);
        let mut items = Vec::new();
        while let Some(item_tag) = cursor.read_boundary_tag("fixed-length SQ item")? {
            if item_tag == tag::SEQUENCE_DELIMITATION_ITEM {
                if self.checked {
                    return Err(crate::modality::invalid(
                        item_tag,
                        "delimiter in fixed-length sequence",
                    ));
                }
                let _len = cursor.read_u32_ctx("fixed-length SQ item length")?;
                break;
            }

            if item_tag != tag::ITEM {
                return Err(DicosError::UnexpectedTag {
                    expected: tag::ITEM,
                    got: item_tag,
                    context: "fixed-length SQ item",
                });
            }

            let item_len = cursor.read_u32_ctx("fixed-length SQ item length")?;

            if item_len == UNDEFINED_LENGTH {
                // The item's delimiter must occur inside the bounded SQ value.
                items.push(cursor.read_item_undefined_length(depth)?);
                continue;
            }

            if item_len as usize > cursor.inner.len() {
                return Err(DicosError::LengthExceedsBuffer {
                    length: item_len as usize,
                    remaining: cursor.inner.len(),
                });
            }
            let (item_bytes, rest) = cursor.inner.split_at(item_len as usize);
            cursor.inner = rest;
            cursor.bytes_read += u64::from(item_len);

            items.push(self.parse_item(item_bytes, depth)?);
        }
        Ok(items)
    }

    /// Reads encapsulated pixel data (Basic Offset Table + compressed frames).
    fn read_encapsulated_pixel_data(&mut self) -> Result<PixelData, DicosError> {
        let mut offsets = Vec::new();

        // Read Basic Offset Table item
        let bot_tag = self.read_tag_required("basic offset table")?;
        if bot_tag != tag::ITEM {
            return Err(DicosError::UnexpectedTag {
                expected: tag::ITEM,
                got: bot_tag,
                context: "basic offset table",
            });
        }

        let bot_len = self.read_u32_ctx("basic offset table length")?;
        if bot_len % 4 != 0 {
            return Err(DicosError::Validation(
                "invalid Basic Offset Table length".into(),
            ));
        }
        if bot_len > 0 {
            let num_offsets = bot_len / 4;
            // Never reserve based on the attacker-controlled BOT length: a value
            // like 0xFFFFFFFC would request ~1 billion entries before a single
            // byte is validated. Cap the speculative reservation; each entry is
            // read via read_u32_ctx, so a bogus count fails fast (Truncated) on
            // the first missing entry with no giant upfront allocation.
            offsets.reserve(num_offsets.min(BOT_RESERVE_CAP) as usize);
            for _ in 0..num_offsets {
                offsets.push(self.read_u32_ctx("basic offset table entry")?);
            }
        }

        // Read fragment items until the Sequence Delimitation Item. Track each
        // fragment's byte offset relative to the first fragment's Item Tag,
        // which is what BOT entries reference (DICOM PS3.5 A.4).
        let mut frames: Vec<Vec<u8>> = Vec::new();
        let mut running_offset = 0u64;
        loop {
            let item_tag = self.read_tag_required("encapsulated pixel data")?;

            if item_tag == tag::SEQUENCE_DELIMITATION_ITEM {
                let len = self.read_u32_ctx("pixel data delimiter length")?;
                if self.checked && len != 0 {
                    return Err(crate::modality::invalid(
                        item_tag,
                        "nonzero pixel delimiter length",
                    ));
                }
                break;
            }

            if item_tag != tag::ITEM {
                return Err(DicosError::UnexpectedTag {
                    expected: tag::ITEM,
                    got: item_tag,
                    context: "encapsulated pixel data",
                });
            }

            let item_len = self.read_u32_ctx("encapsulated frame length")?;
            if self.checked && (item_len < 2 || item_len % 2 != 0) {
                return Err(crate::modality::invalid(
                    item_tag,
                    "invalid pixel fragment length",
                ));
            }
            let starts_frame = offsets.is_empty()
                || offsets.get(frames.len()).copied().map(u64::from) == Some(running_offset);
            if self
                .transfer_syntax_uid
                .as_deref()
                .is_some_and(transfer::single_fragment)
                && (item_len == 0 || item_len % 2 != 0 || !starts_frame)
            {
                return Err(DicosError::Validation(
                    "expected one even-length fragment per frame for this transfer syntax".into(),
                ));
            }
            let mut frame_data = checked_alloc(item_len, self.max_element_bytes)?;
            self.read_exact_ctx(&mut frame_data, "encapsulated frame")?;

            // Without offsets, keep fragments separate until the dataset
            // supplies NumberOfFrames and the transfer syntax.
            if starts_frame {
                frames.push(frame_data);
            } else if let Some(frame) = frames.last_mut() {
                append_fragment(frame, &frame_data, self.max_element_bytes)?;
            } else {
                return Err(DicosError::Validation(
                    "first frame offset must be zero".into(),
                ));
            }
            running_offset += 8 + u64::from(item_len);
        }
        if !offsets.is_empty() && offsets.len() != frames.len() {
            return Err(DicosError::Validation(
                "frame offset does not point to a fragment item".into(),
            ));
        }
        Ok(PixelData::encapsulated(frames, offsets))
    }

    /// Each nested item and sequence must consume its own delimiter.
    fn skip_undefined_length(&mut self, depth: usize, delimiter: Tag) -> Result<(), DicosError> {
        if depth >= MAX_NESTING_DEPTH {
            return Err(DicosError::NestingTooDeep {
                max: MAX_NESTING_DEPTH,
            });
        }

        loop {
            let item_tag = self.read_tag_required("skipped sequence")?;

            if item_tag.group == 0xFFFE {
                let len = self.read_u32_ctx("skipped item length")?;

                if item_tag == delimiter {
                    return Ok(());
                }

                if item_tag != tag::ITEM {
                    return Err(DicosError::Validation(
                        "unexpected delimiter in skipped sequence".into(),
                    ));
                }

                // Item start
                if len == UNDEFINED_LENGTH {
                    // Nested undefined length
                    self.skip_undefined_length(depth + 1, tag::ITEM_DELIMITATION_ITEM)?;
                } else if len > 0 {
                    self.skip_bytes(len)?;
                }
                continue;
            }

            // Regular element within the sequence -- skip it, reusing the shared
            // VR-header readers rather than reimplementing the header parse.
            let vl = if self.explicit_vr {
                self.read_explicit_vr_header(None)?.1
            } else {
                self.read_implicit_vr_header(item_tag)?.1
            };

            if vl == UNDEFINED_LENGTH {
                self.skip_undefined_length(depth + 1, tag::SEQUENCE_DELIMITATION_ITEM)?;
            } else if vl > 0 {
                self.skip_bytes(vl)?;
            }
        }
    }
}

// A sequence or scalar may precede the local Pixel Representation.
// Revisit only ambiguous US/SS words, leaving mixed LUT descriptors as
// unsigned bit patterns and applying the specialized VOI rules afterwards.
fn resolve_pixel_words(ds: &mut Dataset, inherited: bool, image: bool) {
    let signed = if image {
        ds.pixel_representation() == Some(1)
    } else {
        inherited
    };
    let vr = if signed { Vr::SS } else { Vr::US };
    for e in ds.iter_mut() {
        if let Value::Sequence(items) = &mut e.value {
            for item in items {
                let nested = item.defines_pixel_context();
                resolve_pixel_words(
                    item,
                    signed && e.tag != tag::PRESENTATION_LUT_SEQUENCE,
                    nested,
                );
            }
        } else if matches!(e.vr, Vr::US | Vr::SS) && e.vr != vr && e.tag.is_pixel_word() {
            e.vr = vr;
            match e.value {
                Value::U16(v) => e.value = Value::I16(v as i16),
                Value::I16(v) => e.value = Value::U16(v as u16),
                _ => {}
            }
        }
    }
    if image {
        crate::voi::resolve_implicit_descriptors(ds);
        crate::real_world::resolve_implicit_bounds(ds);
    }
}

// Resolve inherited declarations after all elements and items are available.
fn decode_text(
    ds: &mut Dataset,
    inherited: crate::charset::Charset,
    checked: bool,
) -> Result<(), DicosError> {
    let charset = inherited.for_dataset(ds);
    for elem in ds.iter_mut() {
        match &mut elem.value {
            Value::Sequence(items) => {
                for item in items {
                    decode_text(item, charset, checked)?;
                }
            }
            Value::Bytes(bytes) if crate::charset::applies(elem.vr) => {
                let encoding = charset.for_tag(elem.tag);
                if let Some(text) = encoding.decode(elem.vr, bytes, checked) {
                    elem.value = text_value(elem.vr, &text);
                } else if checked {
                    return Err(crate::modality::invalid(
                        elem.tag,
                        "invalid encoded text for Specific Character Set",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn text_value(vr: Vr, s: &str) -> Value {
    let trimmed = s.trim_end_matches(['\0', ' ']);
    if !matches!(vr, Vr::LT | Vr::ST | Vr::UT | Vr::UR) && trimmed.contains('\\') {
        let values = trimmed.split('\\').map(ToOwned::to_owned).collect();
        Value::Strings(values)
    } else {
        Value::Str(trimmed.to_string())
    }
}

fn parse_value(vr: Vr, data: Vec<u8>) -> Value {
    match vr {
        vr if vr.is_string() => {
            // Wait for the enclosing dataset's declaration before decoding
            // code extensions, non-ASCII bytes and JIS Roman overlines or yen signs.
            if crate::charset::applies(vr)
                && (!data.is_ascii()
                    || data.contains(&0x1b)
                    || data.contains(&b'~')
                    || (crate::charset::single_text(vr) && data.contains(&b'\\')))
            {
                Value::Bytes(data)
            } else if let Ok(s) = std::str::from_utf8(&data) {
                text_value(vr, s)
            } else {
                Value::Bytes(data)
            }
        }

        Vr::US if data.len() == 2 => Value::U16(LittleEndian::read_u16(&data)),
        Vr::US if !data.is_empty() && data.len() % 2 == 0 => {
            Value::U16s(data.chunks_exact(2).map(LittleEndian::read_u16).collect())
        }

        Vr::SV if data.len() == 8 => Value::I64(LittleEndian::read_i64(&data)),
        Vr::UV if data.len() == 8 => Value::U64(LittleEndian::read_u64(&data)),
        Vr::SV if !data.is_empty() && data.len() % 8 == 0 => {
            Value::I64s(data.chunks_exact(8).map(LittleEndian::read_i64).collect())
        }
        Vr::UV | Vr::OV if !data.is_empty() && data.len() % 8 == 0 => {
            Value::U64s(data.chunks_exact(8).map(LittleEndian::read_u64).collect())
        }
        Vr::AT if !data.is_empty() && data.len() % 4 == 0 => Value::Tags(
            data.chunks_exact(4)
                .map(|pair| {
                    Tag::new(
                        LittleEndian::read_u16(pair),
                        LittleEndian::read_u16(&pair[2..]),
                    )
                })
                .collect(),
        ),
        Vr::UL if data.len() == 4 => Value::U32(LittleEndian::read_u32(&data)),
        Vr::UL | Vr::OL if !data.is_empty() && data.len() % 4 == 0 => {
            Value::U32s(data.chunks_exact(4).map(LittleEndian::read_u32).collect())
        }
        Vr::SS if data.len() == 2 => Value::I16(LittleEndian::read_i16(&data)),
        Vr::SS if !data.is_empty() && data.len() % 2 == 0 => {
            Value::I16s(data.chunks_exact(2).map(LittleEndian::read_i16).collect())
        }
        Vr::SL if data.len() == 4 => Value::I32(LittleEndian::read_i32(&data)),
        Vr::SL if !data.is_empty() && data.len() % 4 == 0 => {
            Value::I32s(data.chunks_exact(4).map(LittleEndian::read_i32).collect())
        }

        Vr::FL if data.len() == 4 => Value::F32(LittleEndian::read_f32(&data)),
        Vr::FL | Vr::OF if !data.is_empty() && data.len() % 4 == 0 => {
            Value::F32s(data.chunks_exact(4).map(LittleEndian::read_f32).collect())
        }

        Vr::FD if data.len() == 8 => Value::F64(LittleEndian::read_f64(&data)),
        Vr::FD | Vr::OD if !data.is_empty() && data.len() % 8 == 0 => {
            Value::F64s(data.chunks_exact(8).map(LittleEndian::read_f64).collect())
        }

        _ => Value::Bytes(data),
    }
}

// PS3.5 A.4 permits native icons even when the main image is compressed.
// Resolve each item's own layout and offsets after all its tags are known.
fn finish_pixels(
    ds: &mut Dataset,
    syntax: &transfer::TransferSyntax,
    limit: usize,
    checked: bool,
    warnings: &mut Vec<ParseWarning>,
) -> Result<(), DicosError> {
    ds.validate_pixel_storage()?;
    if ds.contains(tag::PIXEL_DATA)
        || ds.contains(tag::EXTENDED_OFFSET_TABLE)
        || ds.contains(tag::EXTENDED_OFFSET_TABLE_LENGTHS)
        || ds.contains(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH)
    {
        resolve_frame_boundaries(ds, limit)?;
        resolve_encapsulated_length(ds)?;
        if ds.transfer_syntax().uid() == transfer::ENCAPSULATED_UNCOMPRESSED {
            crate::native_frame::remove_item_padding(ds)?;
        }
        if matches!(ds.bits_allocated(), Some(1 | 24 | 40 | 48 | 56 | 64)) {
            unpack_packed_frames(ds, limit)?;
        }
        if ds.geiis_jpeg().is_none() {
            if checked {
                crate::native_frame::validate_pixel_vr(ds)?;
            }
            warnings.extend(normalize_native_pixel_data(ds, !syntax.is_little_endian()));
        }
    }
    for elem in ds.iter_mut() {
        if let Value::Sequence(items) = &mut elem.value {
            for item in items {
                if item.pixel_data().is_some_and(PixelData::is_compressed) {
                    item.inherited_codec = Some(syntax.uid().into());
                }
                finish_pixels(item, syntax, limit, checked, warnings)?;
            }
        }
    }
    Ok(())
}

fn append_fragment(frame: &mut Vec<u8>, fragment: &[u8], limit: usize) -> Result<(), DicosError> {
    let length = frame.len().saturating_add(fragment.len());
    if length > limit {
        return Err(DicosError::LengthExceedsLimit { length, limit });
    }
    frame.extend_from_slice(fragment);
    Ok(())
}

// PS3.3 C.7.6.3.1.8. Each entry addresses exactly one item. Its
// offset includes earlier item headers and pads, its length excludes both.
fn resolve_extended_offsets(ds: &mut Dataset, count: usize) -> Result<(), DicosError> {
    let invalid =
        || DicosError::Validation("invalid Extended Offset Table or frame lengths".into());
    let table = |key| match ds.get(key) {
        Some(Element {
            vr: Vr::OV,
            value: Value::U64s(v),
            ..
        }) if count > 0 && v.len() == count => Ok(v.as_slice()),
        _ => Err(invalid()),
    };
    let offsets = table(tag::EXTENDED_OFFSET_TABLE)?;
    let lengths = table(tag::EXTENDED_OFFSET_TABLE_LENGTHS)?;
    let Some(PixelData::Encapsulated {
        frames,
        offsets: basic,
    }) = ds.pixel_data()
    else {
        return Err(invalid());
    };
    if !ds.transfer_syntax().is_encapsulated() || !basic.is_empty() || frames.len() != count {
        return Err(invalid());
    }
    let mut next = 0u64;
    let mut padded = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let len = lengths[i];
        if offsets[i] != next || len == 0 || len.checked_add(len % 2) != Some(frame.len() as u64) {
            return Err(invalid());
        }
        if len % 2 != 0 {
            padded.push(i);
        }
        next = next
            .checked_add(8 + frame.len() as u64)
            .ok_or_else(invalid)?;
    }
    if let Some(Element {
        value: Value::PixelData(PixelData::Encapsulated { frames, .. }),
        ..
    }) = ds.get_mut(tag::PIXEL_DATA)
    {
        for i in padded {
            frames[i].pop();
        }
    }
    Ok(())
}

// PS3.3 C.7.6.16. An EOT already identifies every unpadded length.
// Otherwise only the final fragment's pad is distinguishable.
fn resolve_encapsulated_length(ds: &mut Dataset) -> Result<(), DicosError> {
    let Some(elem) = ds.get(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH) else {
        return Ok(());
    };
    let invalid =
        || DicosError::Validation("invalid Encapsulated Pixel Data Value Total Length".into());
    let (Vr::UV, Value::U64(length)) = (elem.vr, &elem.value) else {
        return Err(invalid());
    };
    let actual = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_value_length)
        .ok_or_else(invalid)?;
    if *length == actual {
        return Ok(());
    }
    if ds.contains(tag::EXTENDED_OFFSET_TABLE)
        || length % 2 != 1
        || length.checked_add(1) != Some(actual)
    {
        return Err(invalid());
    }
    if let Some(Element {
        value: Value::PixelData(PixelData::Encapsulated { frames, .. }),
        ..
    }) = ds.get_mut(tag::PIXEL_DATA)
    {
        frames.last_mut().and_then(Vec::pop).ok_or_else(invalid)?;
    }
    Ok(())
}

// A JPEG APP/COM segment or JPEG 2000 marker segment may contain arbitrary
// bytes, including a complete embedded image. Only inspect candidate item
// boundaries, resuming at the next marker after any segment spanning items.
#[derive(Default)]
struct MarkerScan {
    pos: usize,
    in_packets: bool,
}

impl MarkerScan {
    fn ends_frame(&mut self, frame: &[u8], j2k: bool) -> bool {
        let end = match frame {
            [.., 0xff, 0xd9] => frame.len(),
            [.., 0xff, 0xd9, 0 | 0xff] => frame.len() - 1,
            _ => return false,
        };
        while self.pos < end - 1 {
            let Some(skip) = frame[self.pos..end].iter().position(|&b| b == 0xff) else {
                return false;
            };
            self.pos += skip + 1;
            let marker = frame[self.pos];
            if marker == 0xff {
                continue; // fill byte
            }
            self.pos += 1;
            if marker == 0xd9 {
                return self.pos == end;
            }
            if j2k {
                match marker {
                    0x90 => self.in_packets = false, // SOT
                    0x93 | 0xd3 => {
                        // SOD, including legacy encoders
                        self.in_packets = true;
                        continue;
                    }
                    0x30..=0x3f | 0x4f | 0x92 => continue,
                    0..=0x8f if self.in_packets => continue,
                    _ => {}
                }
            } else if matches!(marker, 0..=0x7f | 0xd0..=0xd8) {
                // Stuffed bytes (including JPEG-LS bit stuffing), TEM, RST, SOI.
                continue;
            }
            let Some(length) = frame[self.pos..].first_chunk::<2>() else {
                self.pos -= 2;
                return false;
            };
            self.pos += usize::from(u16::from_be_bytes(*length));
        }
        false
    }
}

/// With an empty Basic Offset Table, a single frame owns every fragment.
/// For multiple JPEG-family frames, require an end marker at the fragment
/// boundary followed by the next codestream start. Never split inside an item.
fn resolve_frame_boundaries(ds: &mut Dataset, limit: usize) -> Result<(), DicosError> {
    let declared = ds
        .get(tag::NUMBER_OF_FRAMES)
        .map(|e| e.value.as_u32().unwrap_or(0) as usize);
    let count = declared.unwrap_or(1);
    if ds.contains(tag::EXTENDED_OFFSET_TABLE) || ds.contains(tag::EXTENDED_OFFSET_TABLE_LENGTHS) {
        return resolve_extended_offsets(ds, count);
    }
    let ts = ds.transfer_syntax();
    if transfer::single_fragment(ts.uid())
        && ds.contains(tag::PIXEL_DATA)
        && !ds
            .pixel_data()
            .is_some_and(|pd| pd.is_compressed() && pd.num_frames() == count)
    {
        return Err(DicosError::Validation(
            "expected one fragment per frame for this transfer syntax".into(),
        ));
    }
    let Some(Element {
        value: Value::PixelData(PixelData::Encapsulated { frames, offsets }),
        ..
    }) = ds.get_mut(tag::PIXEL_DATA)
    else {
        return Ok(());
    };
    let ambiguous = || {
        DicosError::Validation(format!(
            "cannot resolve encapsulated pixel data into {count} frames"
        ))
    };
    if count == 0 || frames.is_empty() {
        return Err(ambiguous());
    }
    let collections = ts.is_jpeg_2000_mc();
    if !offsets.is_empty() {
        if declared.is_some() && (frames.len() > count || (!collections && frames.len() != count)) {
            return Err(ambiguous());
        }
        return Ok(());
    }
    if !collections && frames.len() == count {
        return Ok(());
    }
    if !collections && frames.len() < count {
        return Err(ambiguous());
    }
    let mut fragments = std::mem::take(frames).into_iter();
    let mut frame = fragments.next().ok_or_else(ambiguous)?;
    if count == 1 && !collections {
        for fragment in fragments {
            append_fragment(&mut frame, &fragment, limit)?;
        }
        frames.push(frame);
        return Ok(());
    }
    let start = ts.jpeg_start().ok_or_else(ambiguous)?;
    let mut scan = MarkerScan::default();
    let j2k = ts.is_jpeg_2000();
    for fragment in fragments {
        // A JPEG fill run before SOI can occupy entire items. Verify the
        // complete marker after assembly, preserving the original bytes.
        let candidate = if j2k {
            fragment.starts_with(&start)
        } else {
            fragment.first() == Some(&0xff)
        };
        if candidate && scan.ends_frame(&frame, j2k) {
            frames.push(frame);
            frame = fragment;
            scan = MarkerScan::default();
        } else {
            append_fragment(&mut frame, &fragment, limit)?;
        }
    }
    if !scan.ends_frame(&frame, j2k) {
        return Err(ambiguous());
    }
    frames.push(frame);
    if frames.len() > count
        || (!collections && frames.len() != count)
        || frames.iter().any(|frame| {
            let data = if j2k {
                frame.as_slice()
            } else {
                crate::jpeg_header::skip_fill(frame)
            };
            !data.starts_with(&start)
        })
    {
        return Err(ambiguous());
    }
    Ok(())
}

// YBR_FULL_422 declares three channels but stores Y1, Y2, Cb, Cr per pair.
fn stored_samples_per_pixel(ds: &Dataset) -> usize {
    match ds.get_string(tag::PHOTOMETRIC_INTERPRETATION) {
        Some("YBR_FULL_422") => 2,
        _ => usize::from(ds.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or(1)),
    }
}

/// Native packed frames run continuously through word boundaries.
/// Only the complete Pixel Data element is padded to an even length.
fn unpack_packed_frames(ds: &mut Dataset, limit: usize) -> Result<(), DicosError> {
    let width = usize::from(ds.bits_allocated().unwrap_or(0) / 8);
    let n = usize::from(ds.rows().unwrap_or(0)) * usize::from(ds.columns().unwrap_or(0));
    let count = ds.number_of_frames() as usize;
    let channels = stored_samples_per_pixel(ds);
    let Some(Element {
        vr,
        value: Value::Bytes(raw),
        ..
    }) = ds.get_mut(tag::PIXEL_DATA)
    else {
        return Ok(());
    };
    let vr = *vr;
    let invalid = || DicosError::Validation("invalid packed pixel dimensions or length".into());
    let n = n.checked_mul(channels).ok_or_else(invalid)?;
    let total = n.checked_mul(count).ok_or_else(invalid)?;
    let size = if width > 0 {
        total
            .checked_mul(width)
            .and_then(|v| v.checked_add(v % 2))
            .ok_or_else(invalid)?
    } else {
        total.div_ceil(16) * 2
    };
    if total == 0 || raw.len() != size {
        return Err(invalid());
    }
    let length = total
        .saturating_mul(width.max(1).next_multiple_of(2))
        .saturating_add(count.saturating_mul(std::mem::size_of::<Vec<u16>>()));
    if length > limit {
        return Err(DicosError::LengthExceedsLimit { length, limit });
    }
    let frames = if width > 0 {
        raw[..total * width]
            .chunks_exact(n * width)
            .map(|bytes| crate::native_frame::unpack_cells(bytes, width))
            .collect()
    } else {
        (0..count)
            .map(|i| {
                (i * n..(i + 1) * n)
                    .map(|bit| u16::from((raw[bit / 8] >> (bit % 8)) & 1))
                    .collect()
            })
            .collect()
    };
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        vr,
        Value::PixelData(PixelData::native(frames)),
    ));
    Ok(())
}

/// Normalizes raw OW/OB pixel data bytes to PixelData::Native after parsing.
///
/// The reader stores fixed-length (7FE0,0010) as Value::Bytes. This converts
/// them to PixelData::Native so Dataset::pixel_data() works for all datasets.
fn normalize_native_pixel_data(ds: &mut Dataset, big_endian: bool) -> Vec<ParseWarning> {
    let mut warnings = Vec::new();

    let rows = ds.rows().unwrap_or(0) as usize;
    let cols = ds.columns().unwrap_or(0) as usize;
    let num_frames = ds.number_of_frames() as usize;
    let bits_allocated = ds.bits_allocated();

    if rows == 0 || cols == 0 {
        return warnings;
    }

    let samples = stored_samples_per_pixel(ds).max(1);
    // Native storage is a sequence of 16-bit words. A 32-bit sample spans
    // two words, least significant first, including in big endian OW.
    let words = if bits_allocated == Some(32) { 2 } else { 1 };
    let frame_pixels = (rows * cols).saturating_mul(samples).saturating_mul(words);
    let big_endian = bits_allocated == Some(32) && big_endian;

    let Some(elem) = ds.get_mut(tag::PIXEL_DATA) else {
        return warnings;
    };
    let Value::Bytes(raw) = &elem.value else {
        return warnings;
    };

    // Preserve the 16-bit fallback when BitsAllocated is missing.
    if bits_allocated.is_none() {
        warnings.push(ParseWarning::BitsAllocatedMissing);
    }
    let width = if bits_allocated == Some(8) { 1 } else { 2 };
    if raw.len() % (width * words) != 0 {
        warnings.push(ParseWarning::OddPixelDataLength { length: raw.len() });
    }
    let expected = frame_pixels.saturating_mul(num_frames.max(1));
    let mut actual = raw.len() / width;
    // An odd number of 8-bit samples gets one pad byte for even Value Length.
    if width == 1 && expected % 2 == 1 && actual.checked_sub(1) == Some(expected) {
        actual -= 1;
    }

    // Decode straight into the final frame buffers. Preserve a single frame
    // on mismatch so callers can inspect all complete samples.
    let decode = |bytes: &[u8]| -> Vec<u16> {
        if width == 1 {
            bytes.iter().copied().map(u16::from).collect()
        } else if big_endian && elem.vr == Vr::OB {
            bytes
                .chunks_exact(4)
                .flat_map(|b| {
                    [
                        u16::from_be_bytes([b[2], b[3]]),
                        u16::from_be_bytes([b[0], b[1]]),
                    ]
                })
                .collect()
        } else {
            bytes.chunks_exact(2).map(LittleEndian::read_u16).collect()
        }
    };
    let samples = &raw[..actual * width];
    let frames = if actual != expected {
        warnings.push(ParseWarning::PixelCountMismatch { actual, expected });
        vec![decode(samples)]
    } else {
        samples
            .chunks_exact(frame_pixels * width)
            .map(decode)
            .collect()
    };

    elem.vr = Vr::OW;
    elem.value = Value::PixelData(PixelData::native(frames));

    warnings
}

#[cfg(test)]
pub(crate) mod test_util;

#[cfg(test)]
mod tests;
