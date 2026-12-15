//! DICOM Transfer Syntax definitions.
//!
//! A Transfer Syntax specifies the encoding rules for a DICOS dataset:
//! byte order, VR encoding (implicit vs explicit), and pixel data
//! compression.

use std::fmt;

/// A DICOM Transfer Syntax identified by its UID string.
///
/// Transfer syntaxes determine how data elements and pixel data are encoded
/// on disk and over the wire.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TransferSyntax {
    uid: String,
}

impl TransferSyntax {
    /// Creates a new TransferSyntax from a UID string.
    pub fn new(uid: impl Into<String>) -> Self {
        Self { uid: uid.into() }
    }

    /// Returns the UID string for this transfer syntax.
    pub fn uid(&self) -> &str {
        &self.uid
    }

    /// Returns `true` if this transfer syntax uses explicit VR encoding.
    ///
    /// Only Implicit VR Little Endian uses implicit VR; all others are explicit.
    pub fn is_explicit_vr(&self) -> bool {
        self.uid != IMPLICIT_VR_LITTLE_ENDIAN
    }

    /// Returns `true` if this transfer syntax uses little-endian byte order.
    ///
    /// All standard transfer syntaxes are little-endian except the retired
    /// Explicit VR Big Endian.
    pub fn is_little_endian(&self) -> bool {
        self.uid != EXPLICIT_VR_BIG_ENDIAN
    }

    /// Pixel Data Provider URL replaces inline pixels (PS3.5 §8.4).
    pub fn is_jpip(&self) -> bool {
        matches!(
            self.uid(),
            JPIP_REFERENCED
                | JPIP_REFERENCED_DEFLATE
                | JPIP_HTJ2K_REFERENCED
                | JPIP_HTJ2K_REFERENCED_DEFLATE
        )
    }

    /// Whether the entire dataset body is compressed with raw DEFLATE.
    pub fn is_deflated(&self) -> bool {
        dataset_deflated(self.uid())
    }

    /// Returns `true` if pixel data is stored in encapsulated fragments.
    ///
    /// Whole-dataset deflation retains native pixel data.
    pub fn is_encapsulated(&self) -> bool {
        !self.is_jpip()
            && !matches!(
                self.uid.as_str(),
                IMPLICIT_VR_LITTLE_ENDIAN
                    | EXPLICIT_VR_LITTLE_ENDIAN
                    | EXPLICIT_VR_LITTLE_ENDIAN_EXT
                    | EXPLICIT_VR_BIG_ENDIAN
                    | DEFLATED_EXPLICIT_VR
            )
    }

    /// Codestream start for JPEG-family syntaxes that permit multiple fragments.
    pub(crate) fn jpeg_start(&self) -> Option<[u8; 2]> {
        if self.is_jpeg_2000() {
            Some([0xff, 0x4f])
        } else if self.is_jpeg_ls() || self.is_jpeg_lossless() || self.is_jpeg_dct() {
            Some([0xff, 0xd8])
        } else {
            None
        }
    }

    /// Returns `true` if this is a JPEG-LS transfer syntax.
    pub fn is_jpeg_ls(&self) -> bool {
        self.uid == JPEG_LS_LOSSLESS || self.uid == JPEG_LS_NEAR_LOSSLESS
    }

    /// Returns `true` if this is a JPEG Lossless transfer syntax.
    pub fn is_jpeg_lossless(&self) -> bool {
        matches!(
            self.uid(),
            JPEG_LOSSLESS
                | JPEG_LOSSLESS_FIRST_ORDER
                | JPEG_LOSSLESS_ARITHMETIC
                | JPEG_LOSSLESS_HIERARCHICAL
                | JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC
        )
    }

    /// JPEG DCT, including retired arithmetic and progressive processes.
    pub fn is_jpeg_dct(&self) -> bool {
        matches!(
            self.uid(),
            JPEG_BASELINE
                | JPEG_EXTENDED
                | JPEG_EXTENDED_ARITHMETIC
                | JPEG_SPECTRAL_SELECTION
                | JPEG_SPECTRAL_SELECTION_ARITHMETIC
                | JPEG_FULL_PROGRESSION
                | JPEG_FULL_PROGRESSION_ARITHMETIC
                | JPEG_EXTENDED_HIERARCHICAL
                | JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC
                | JPEG_SPECTRAL_SELECTION_HIERARCHICAL
                | JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC
                | JPEG_FULL_PROGRESSION_HIERARCHICAL
                | JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC
        )
    }

    /// Returns `true` if this is a JPEG 2000 transfer syntax.
    pub fn is_jpeg_2000(&self) -> bool {
        self.uid == JPEG_2000_LOSSLESS || self.uid == JPEG_2000 || self.is_jpeg_2000_mc()
    }

    /// Part 2 component collections can span multiple logical frames.
    pub fn is_jpeg_2000_mc(&self) -> bool {
        matches!(self.uid(), JPEG_2000_MC_LOSSLESS | JPEG_2000_MC)
    }

    /// JPEG XL, including reversible JPEG recompression.
    pub fn is_jpeg_xl(&self) -> bool {
        matches!(
            self.uid(),
            JPEG_XL_LOSSLESS | JPEG_XL_JPEG_RECOMPRESSION | JPEG_XL
        )
    }

    /// High-Throughput JPEG 2000 (Part 15) uses one fragment per frame.
    pub fn is_htj2k(&self) -> bool {
        matches!(self.uid(), HTJ2K_LOSSLESS | HTJ2K_LOSSLESS_RPCL | HTJ2K)
    }

    /// Returns `true` if this is an RLE transfer syntax.
    pub fn is_rle(&self) -> bool {
        self.uid == RLE_LOSSLESS
    }

    /// Returns a human-readable name for this transfer syntax.
    pub fn name(&self) -> &str {
        match self.uid.as_str() {
            IMPLICIT_VR_LITTLE_ENDIAN => "Implicit VR Little Endian",
            EXPLICIT_VR_LITTLE_ENDIAN => "Explicit VR Little Endian",
            EXPLICIT_VR_LITTLE_ENDIAN_EXT => "Explicit VR Little Endian Extended",
            EXPLICIT_VR_BIG_ENDIAN => "Explicit VR Big Endian (Retired)",
            JPEG_LOSSLESS => "JPEG Lossless (Process 14)",
            JPEG_LOSSLESS_FIRST_ORDER => "JPEG Lossless First-Order (Process 14, SV1)",
            JPEG_LS_LOSSLESS => "JPEG-LS Lossless",
            JPEG_LS_NEAR_LOSSLESS => "JPEG-LS Near-Lossless",
            JPEG_2000_LOSSLESS => "JPEG 2000 Lossless",
            JPEG_2000 => "JPEG 2000",
            JPEG_2000_MC_LOSSLESS => "JPEG 2000 Part 2 Multi-component Lossless",
            JPEG_2000_MC => "JPEG 2000 Part 2 Multi-component",
            JPEG_BASELINE => "JPEG Baseline (Process 1)",
            JPEG_EXTENDED => "JPEG Extended (Process 2 & 4)",
            JPEG_EXTENDED_ARITHMETIC => "JPEG Extended Arithmetic (Process 3 & 5, Retired)",
            JPEG_SPECTRAL_SELECTION => "JPEG Spectral Selection (Process 6 & 8, Retired)",
            JPEG_SPECTRAL_SELECTION_ARITHMETIC => {
                "JPEG Spectral Selection Arithmetic (Process 7 & 9, Retired)"
            }
            JPEG_FULL_PROGRESSION => "JPEG Full Progression (Process 10 & 12, Retired)",
            JPEG_FULL_PROGRESSION_ARITHMETIC => {
                "JPEG Full Progression Arithmetic (Process 11 & 13, Retired)"
            }
            JPEG_LOSSLESS_ARITHMETIC => "JPEG Lossless Arithmetic (Process 15, Retired)",
            JPEG_EXTENDED_HIERARCHICAL => "JPEG Extended Hierarchical (Process 16 & 18, Retired)",
            JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC => {
                "JPEG Extended Hierarchical Arithmetic (Process 17 & 19, Retired)"
            }
            JPEG_SPECTRAL_SELECTION_HIERARCHICAL => {
                "JPEG Spectral Selection Hierarchical (Process 20 & 22, Retired)"
            }
            JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC => {
                "JPEG Spectral Selection Hierarchical Arithmetic (Process 21 & 23, Retired)"
            }
            JPEG_FULL_PROGRESSION_HIERARCHICAL => {
                "JPEG Full Progression Hierarchical (Process 24 & 26, Retired)"
            }
            JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC => {
                "JPEG Full Progression Hierarchical Arithmetic (Process 25 & 27, Retired)"
            }
            JPEG_LOSSLESS_HIERARCHICAL => "JPEG Lossless Hierarchical (Process 28, Retired)",
            JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC => {
                "JPEG Lossless Hierarchical Arithmetic (Process 29, Retired)"
            }
            JPEG_XL_LOSSLESS => "JPEG XL Lossless",
            JPEG_XL_JPEG_RECOMPRESSION => "JPEG XL JPEG Recompression",
            JPEG_XL => "JPEG XL",
            HTJ2K_LOSSLESS => "HTJ2K Lossless",
            HTJ2K_LOSSLESS_RPCL => "HTJ2K Lossless RPCL",
            HTJ2K => "HTJ2K",
            JPIP_REFERENCED => "JPIP Referenced",
            JPIP_REFERENCED_DEFLATE => "JPIP Referenced Deflate",
            JPIP_HTJ2K_REFERENCED => "JPIP HTJ2K Referenced",
            JPIP_HTJ2K_REFERENCED_DEFLATE => "JPIP HTJ2K Referenced Deflate",
            RLE_LOSSLESS => "RLE Lossless",
            ENCAPSULATED_UNCOMPRESSED => "Encapsulated Uncompressed Explicit VR Little Endian",
            DEFLATED_IMAGE_FRAME => "Deflated Image Frame Compression",
            DEFLATED_EXPLICIT_VR => "Deflated Explicit VR Little Endian",
            _ => &self.uid,
        }
    }
}

impl fmt::Display for TransferSyntax {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name())
    }
}

impl From<&str> for TransferSyntax {
    fn from(uid: &str) -> Self {
        Self::new(uid)
    }
}

impl From<String> for TransferSyntax {
    fn from(uid: String) -> Self {
        Self { uid }
    }
}

// ---------------------------------------------------------------------------
// Transfer Syntax UID constants
// ---------------------------------------------------------------------------

// A raw dataset has no file metadata from which to recover an encoding.
// Only accept transfer syntaxes whose element and pixel layouts are known.
pub(crate) fn raw_syntax(uid: &str) -> Result<TransferSyntax, crate::DicosError> {
    let ts = TransferSyntax::from(uid);
    if matches!(
        uid,
        IMPLICIT_VR_LITTLE_ENDIAN
            | EXPLICIT_VR_LITTLE_ENDIAN
            | EXPLICIT_VR_BIG_ENDIAN
            | DEFLATED_EXPLICIT_VR
    ) || ts.is_jpip()
        || ts.jpeg_start().is_some()
        || single_fragment(uid)
    {
        Ok(ts)
    } else {
        Err(crate::DicosError::UnsupportedTransferSyntax(uid.into()))
    }
}

/// PS3.5 A.4.2, A.4.4, A.4.11, A.4.12 and A.4.13 require exactly one fragment per frame.
pub(crate) fn single_fragment(uid: &str) -> bool {
    matches!(
        uid,
        RLE_LOSSLESS
            | ENCAPSULATED_UNCOMPRESSED
            | DEFLATED_IMAGE_FRAME
            | JPEG_XL_LOSSLESS
            | JPEG_XL_JPEG_RECOMPRESSION
            | JPEG_XL
            | HTJ2K_LOSSLESS
            | HTJ2K_LOSSLESS_RPCL
            | HTJ2K
    )
}

pub(crate) fn dataset_deflated(uid: &str) -> bool {
    matches!(
        uid,
        DEFLATED_EXPLICIT_VR | JPIP_REFERENCED_DEFLATE | JPIP_HTJ2K_REFERENCED_DEFLATE
    )
}

/// JPEG 2000 provider reference (PS3.5 A.6).
pub const JPIP_REFERENCED: &str = "1.2.840.10008.1.2.4.94";
/// JPEG 2000 provider reference with dataset deflation (PS3.5 A.7).
pub const JPIP_REFERENCED_DEFLATE: &str = "1.2.840.10008.1.2.4.95";
/// HTJ2K provider reference (PS3.5 A.11).
pub const JPIP_HTJ2K_REFERENCED: &str = "1.2.840.10008.1.2.4.204";
/// HTJ2K provider reference with dataset deflation (PS3.5 A.12).
pub const JPIP_HTJ2K_REFERENCED_DEFLATE: &str = "1.2.840.10008.1.2.4.205";

/// JPEG XL lossless.
pub const JPEG_XL_LOSSLESS: &str = "1.2.840.10008.1.2.4.110";
/// JPEG XL with reversible JPEG transcoding.
pub const JPEG_XL_JPEG_RECOMPRESSION: &str = "1.2.840.10008.1.2.4.111";
/// JPEG XL with any compression method.
pub const JPEG_XL: &str = "1.2.840.10008.1.2.4.112";

/// Implicit VR Little Endian (default DICOM transfer syntax).
pub const IMPLICIT_VR_LITTLE_ENDIAN: &str = "1.2.840.10008.1.2";
/// Encapsulated Uncompressed Explicit VR Little Endian (PS3.5 A.4.11).
pub const ENCAPSULATED_UNCOMPRESSED: &str = "1.2.840.10008.1.2.1.98";
/// Explicit VR Little Endian.
pub const EXPLICIT_VR_LITTLE_ENDIAN: &str = "1.2.840.10008.1.2.1";
/// Explicit VR Little Endian Extended (>4 GB support).
pub const EXPLICIT_VR_LITTLE_ENDIAN_EXT: &str = "1.2.840.10008.1.2.1.64";
/// Explicit VR Big Endian (Retired).
pub const EXPLICIT_VR_BIG_ENDIAN: &str = "1.2.840.10008.1.2.2";

/// JPEG Lossless, Non-Hierarchical (Process 14).
pub const JPEG_LOSSLESS: &str = "1.2.840.10008.1.2.4.57";
/// JPEG Lossless, Non-Hierarchical, First-Order (Process 14, SV1).
pub const JPEG_LOSSLESS_FIRST_ORDER: &str = "1.2.840.10008.1.2.4.70";

/// JPEG-LS Lossless.
pub const JPEG_LS_LOSSLESS: &str = "1.2.840.10008.1.2.4.80";
/// JPEG-LS Near-Lossless.
pub const JPEG_LS_NEAR_LOSSLESS: &str = "1.2.840.10008.1.2.4.81";

/// JPEG 2000 Lossless Only.
pub const JPEG_2000_LOSSLESS: &str = "1.2.840.10008.1.2.4.90";
/// JPEG 2000 (lossless or lossy).
pub const JPEG_2000: &str = "1.2.840.10008.1.2.4.91";
/// JPEG 2000 Part 2 multi-component transformation, lossless only.
pub const JPEG_2000_MC_LOSSLESS: &str = "1.2.840.10008.1.2.4.92";
/// JPEG 2000 Part 2 multi-component transformation.
pub const JPEG_2000_MC: &str = "1.2.840.10008.1.2.4.93";

/// High-Throughput JPEG 2000, lossless only.
pub const HTJ2K_LOSSLESS: &str = "1.2.840.10008.1.2.4.201";
/// High-Throughput JPEG 2000, lossless progressive rendering.
pub const HTJ2K_LOSSLESS_RPCL: &str = "1.2.840.10008.1.2.4.202";
/// High-Throughput JPEG 2000, lossless or lossy.
pub const HTJ2K: &str = "1.2.840.10008.1.2.4.203";

/// JPEG Baseline (Process 1).
pub const JPEG_BASELINE: &str = "1.2.840.10008.1.2.4.50";
/// JPEG Extended (Process 2 & 4).
pub const JPEG_EXTENDED: &str = "1.2.840.10008.1.2.4.51";

/// JPEG Extended Arithmetic (Process 3 & 5, retired).
pub const JPEG_EXTENDED_ARITHMETIC: &str = "1.2.840.10008.1.2.4.52";
/// JPEG Spectral Selection (Process 6 & 8, retired).
pub const JPEG_SPECTRAL_SELECTION: &str = "1.2.840.10008.1.2.4.53";
/// JPEG Spectral Selection Arithmetic (Process 7 & 9, retired).
pub const JPEG_SPECTRAL_SELECTION_ARITHMETIC: &str = "1.2.840.10008.1.2.4.54";
/// JPEG Full Progression (Process 10 & 12, retired).
pub const JPEG_FULL_PROGRESSION: &str = "1.2.840.10008.1.2.4.55";
/// JPEG Full Progression Arithmetic (Process 11 & 13, retired).
pub const JPEG_FULL_PROGRESSION_ARITHMETIC: &str = "1.2.840.10008.1.2.4.56";
/// JPEG Lossless Arithmetic (Process 15, retired).
pub const JPEG_LOSSLESS_ARITHMETIC: &str = "1.2.840.10008.1.2.4.58";

/// JPEG Extended Hierarchical (Process 16 & 18, retired).
pub const JPEG_EXTENDED_HIERARCHICAL: &str = "1.2.840.10008.1.2.4.59";
/// JPEG Extended Hierarchical Arithmetic (Process 17 & 19, retired).
pub const JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC: &str = "1.2.840.10008.1.2.4.60";
/// JPEG Spectral Selection Hierarchical (Process 20 & 22, retired).
pub const JPEG_SPECTRAL_SELECTION_HIERARCHICAL: &str = "1.2.840.10008.1.2.4.61";
/// JPEG Spectral Selection Hierarchical Arithmetic (Process 21 & 23, retired).
pub const JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC: &str = "1.2.840.10008.1.2.4.62";
/// JPEG Full Progression Hierarchical (Process 24 & 26, retired).
pub const JPEG_FULL_PROGRESSION_HIERARCHICAL: &str = "1.2.840.10008.1.2.4.63";
/// JPEG Full Progression Hierarchical Arithmetic (Process 25 & 27, retired).
pub const JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC: &str = "1.2.840.10008.1.2.4.64";
/// JPEG Lossless Hierarchical (Process 28, retired).
pub const JPEG_LOSSLESS_HIERARCHICAL: &str = "1.2.840.10008.1.2.4.65";
/// JPEG Lossless Hierarchical Arithmetic (Process 29, retired).
pub const JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC: &str = "1.2.840.10008.1.2.4.66";

/// RLE Lossless.
pub const RLE_LOSSLESS: &str = "1.2.840.10008.1.2.5";
/// Deflated Image Frame Compression, one raw DEFLATE stream per frame.
pub const DEFLATED_IMAGE_FRAME: &str = "1.2.840.10008.1.2.8.1";

/// Deflated Explicit VR Little Endian.
pub const DEFLATED_EXPLICIT_VR: &str = "1.2.840.10008.1.2.1.99";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_vr_little_endian_properties() {
        let ts = TransferSyntax::new(IMPLICIT_VR_LITTLE_ENDIAN);
        assert!(!ts.is_explicit_vr());
        assert!(ts.is_little_endian());
        assert!(!ts.is_encapsulated());
        assert!(!ts.is_jpeg_ls());
        assert!(!ts.is_jpeg_lossless());
        assert!(!ts.is_jpeg_2000());
        assert!(!ts.is_rle());
        assert_eq!(ts.name(), "Implicit VR Little Endian");
    }

    #[test]
    fn explicit_vr_little_endian_properties() {
        let ts = TransferSyntax::new(EXPLICIT_VR_LITTLE_ENDIAN);
        assert!(ts.is_explicit_vr());
        assert!(ts.is_little_endian());
        assert!(!ts.is_encapsulated());
        assert_eq!(ts.name(), "Explicit VR Little Endian");
    }

    #[test]
    fn explicit_vr_big_endian_properties() {
        let ts = TransferSyntax::new(EXPLICIT_VR_BIG_ENDIAN);
        assert!(ts.is_explicit_vr());
        assert!(!ts.is_little_endian());
        assert!(!ts.is_encapsulated());
        assert_eq!(ts.name(), "Explicit VR Big Endian (Retired)");
    }

    #[test]
    fn jpeg_ls_lossless_properties() {
        let ts = TransferSyntax::new(JPEG_LS_LOSSLESS);
        assert!(ts.is_explicit_vr());
        assert!(ts.is_little_endian());
        assert!(ts.is_encapsulated());
        assert!(ts.is_jpeg_ls());
        assert!(!ts.is_jpeg_lossless());
        assert!(!ts.is_jpeg_2000());
        assert!(!ts.is_rle());
        assert_eq!(ts.name(), "JPEG-LS Lossless");
    }

    #[test]
    fn jpeg_ls_near_lossless_properties() {
        let ts = TransferSyntax::new(JPEG_LS_NEAR_LOSSLESS);
        assert!(ts.is_jpeg_ls());
        assert!(ts.is_encapsulated());
        assert_eq!(ts.name(), "JPEG-LS Near-Lossless");
    }

    #[test]
    fn jpeg_lossless_properties() {
        let ts = TransferSyntax::new(JPEG_LOSSLESS_FIRST_ORDER);
        assert!(ts.is_jpeg_lossless());
        assert!(ts.is_encapsulated());
        assert!(!ts.is_jpeg_ls());
        assert_eq!(ts.name(), "JPEG Lossless First-Order (Process 14, SV1)");
    }

    #[test]
    fn jpeg_2000_lossless_properties() {
        let ts = TransferSyntax::new(JPEG_2000_LOSSLESS);
        assert!(ts.is_jpeg_2000());
        assert!(ts.is_encapsulated());
        assert!(!ts.is_jpeg_ls());
        assert!(!ts.is_jpeg_lossless());
        assert_eq!(ts.name(), "JPEG 2000 Lossless");
    }

    #[test]
    fn jpeg_2000_properties() {
        let ts = TransferSyntax::new(JPEG_2000);
        assert!(ts.is_jpeg_2000());
        assert!(ts.is_encapsulated());
    }

    #[test]
    fn rle_lossless_properties() {
        let ts = TransferSyntax::new(RLE_LOSSLESS);
        assert!(ts.is_rle());
        assert!(ts.is_encapsulated());
        assert!(!ts.is_jpeg_ls());
        assert!(!ts.is_jpeg_2000());
        assert_eq!(ts.name(), "RLE Lossless");
    }

    #[test]
    fn deflated_explicit_vr_properties() {
        let ts = TransferSyntax::new(DEFLATED_EXPLICIT_VR);
        assert!(ts.is_explicit_vr());
        assert!(ts.is_little_endian());
        assert!(!ts.is_encapsulated());
        assert_eq!(ts.name(), "Deflated Explicit VR Little Endian");
    }

    #[test]
    fn extended_little_endian_properties() {
        let ts = TransferSyntax::new(EXPLICIT_VR_LITTLE_ENDIAN_EXT);
        assert!(ts.is_explicit_vr());
        assert!(ts.is_little_endian());
        assert!(!ts.is_encapsulated());
        assert_eq!(ts.name(), "Explicit VR Little Endian Extended");
    }

    #[test]
    fn unknown_transfer_syntax_name() {
        let ts = TransferSyntax::new("1.2.3.4.5.999");
        assert_eq!(ts.name(), "1.2.3.4.5.999");
        assert_eq!(ts.uid(), "1.2.3.4.5.999");
    }

    #[test]
    fn from_str() {
        let ts: TransferSyntax = EXPLICIT_VR_LITTLE_ENDIAN.into();
        assert_eq!(ts.uid(), EXPLICIT_VR_LITTLE_ENDIAN);
    }

    #[test]
    fn display() {
        let ts = TransferSyntax::new(RLE_LOSSLESS);
        assert_eq!(format!("{ts}"), "RLE Lossless");
    }

    #[test]
    fn all_compressed_syntaxes_are_encapsulated() {
        let compressed = [
            JPEG_LOSSLESS,
            JPEG_LOSSLESS_FIRST_ORDER,
            JPEG_LS_LOSSLESS,
            JPEG_LS_NEAR_LOSSLESS,
            JPEG_2000_LOSSLESS,
            JPEG_2000,
            JPEG_BASELINE,
            JPEG_EXTENDED,
            RLE_LOSSLESS,
        ];
        for uid in &compressed {
            let ts = TransferSyntax::new(*uid);
            assert!(ts.is_encapsulated(), "{uid} should be encapsulated");
        }
    }

    #[test]
    fn native_syntaxes_are_not_encapsulated() {
        let native = [
            DEFLATED_EXPLICIT_VR,
            IMPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_LITTLE_ENDIAN_EXT,
            EXPLICIT_VR_BIG_ENDIAN,
        ];
        for uid in &native {
            let ts = TransferSyntax::new(*uid);
            assert!(!ts.is_encapsulated(), "{uid} should NOT be encapsulated");
        }
    }
}
