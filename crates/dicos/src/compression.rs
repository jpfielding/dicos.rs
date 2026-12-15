//! Lossy image compression history (PS3.3 C.7.6.1.1.5).
use crate::{
    attributes::{text_parts, valid_text},
    modality::invalid,
    tag::{
        LOSSY_IMAGE_COMPRESSION as FLAG, LOSSY_IMAGE_COMPRESSION_METHOD as METHODS,
        LOSSY_IMAGE_COMPRESSION_RATIO as RATIOS,
    },
    Dataset, DicosError, Vr,
};

/// One recorded compression step. Either companion attribute may be absent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LossyCompressionStep<'a> {
    /// A defined term or a vendor-specific CS value.
    pub method: Option<&'a str>,
    /// Approximate uncompressed size divided by compressed size.
    pub ratio: Option<f64>,
}

impl Dataset {
    /// Whether metadata reports lossy compression at any point, including
    /// before a lossless rewrite. Returns None when no history is recorded.
    /// This does not inspect the current pixel stream.
    pub fn has_lossy_compression(&self) -> Result<Option<bool>, DicosError> {
        self.visit_lossy_steps(|_, _, _| {})
    }

    /// Read recorded methods and ratios in order, retaining empty positions.
    /// An image with only a lossy flag has no individually documented steps.
    pub fn lossy_compression_steps(&self) -> Result<Vec<LossyCompressionStep<'_>>, DicosError> {
        let mut steps = Vec::new();
        self.visit_lossy_steps(|step, _, _| steps.push(step))?;
        Ok(steps)
    }

    pub(crate) fn visit_lossy_steps<'a>(
        &'a self,
        mut visit: impl FnMut(LossyCompressionStep<'a>, &'a str, &'a str),
    ) -> Result<Option<bool>, DicosError> {
        let mut flags = text_parts(self, FLAG, Vr::CS)?;
        let mut lossy = match flags.next().map(|v| v.trim_matches(' ')) {
            None | Some("") => None,
            Some("00") => Some(false),
            Some("01") => Some(true),
            _ => return Err(invalid(FLAG, "expected 00 or 01")),
        };
        if flags.next().is_some() {
            return Err(invalid(FLAG, "expected a single compression flag"));
        }

        let mut methods = text_parts(self, METHODS, Vr::CS)?.peekable();
        let mut ratios = text_parts(self, RATIOS, Vr::DS)?.peekable();
        let paired = methods.peek().is_some() && ratios.peek().is_some();
        loop {
            let (method, ratio) = match (methods.next(), ratios.next()) {
                (None, None) => break,
                (Some(m), Some(r)) => (m, r),
                _ if paired => {
                    return Err(invalid(
                        RATIOS,
                        "compression method and ratio counts differ",
                    ))
                }
                (Some(m), None) => (m, ""),
                (None, Some(r)) => ("", r),
            };
            if lossy == Some(false) {
                return Err(invalid(
                    FLAG,
                    "00 contradicts recorded lossy compression steps",
                ));
            }
            lossy = Some(true);
            if !valid_text(Vr::CS, method) {
                return Err(invalid(METHODS, "invalid lossy compression method"));
            }
            let name = method.trim_matches(' ');
            let number = if ratio.is_empty() {
                None
            } else {
                let value = ratio
                    .trim_matches(' ')
                    .parse::<f64>()
                    .ok()
                    .filter(|x| x.is_finite() && *x > 0.0 && valid_text(Vr::DS, ratio))
                    .ok_or_else(|| {
                        invalid(RATIOS, "expected a finite positive compression ratio")
                    })?;
                Some(value)
            };
            visit(
                LossyCompressionStep {
                    method: (!name.is_empty()).then_some(name),
                    ratio: number,
                },
                method,
                ratio,
            );
        }
        Ok(lossy)
    }
}
