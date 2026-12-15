//! Record successive compression steps in PS3.3 C.7.6.1.1.5 order.
use crate::{tag, Dataset, DicosError, Element, PixelData, Tag, Value, Vr};

fn append(key: Tag, vr: Vr, mut values: Vec<String>, next: String) -> Result<Element, DicosError> {
    values.push(next);
    let len = values.iter().map(|s| s.len() as u64).sum::<u64>() + values.len() as u64 - 1;
    if len >= u64::from(u32::MAX) {
        return Err(DicosError::Validation(format!(
            "compression history exceeds maximum value length at {key}"
        )));
    }
    let value = if values.len() == 1 {
        Value::Str(values.remove(0))
    } else {
        Value::Strings(values)
    };
    Ok(Element::new(key, vr, value))
}

impl Dataset {
    /// Called after all codestreams have been encoded, before installing pixels.
    pub(crate) fn record_lossy(
        &mut self,
        method: &str,
        samples: usize,
        bits: u16,
        pd: &PixelData,
    ) -> Result<(), DicosError> {
        let frames = pd
            .encapsulated_frames()
            .ok_or_else(|| DicosError::Validation("expected encoded frames".into()))?;
        self.record_lossy_collection(method, samples, frames.len(), bits, frames)
    }

    pub(crate) fn record_lossy_collection(
        &mut self,
        method: &str,
        samples: usize,
        frame_count: usize,
        bits: u16,
        streams: &[Vec<u8>],
    ) -> Result<(), DicosError> {
        let bytes = streams.iter().map(Vec::len).sum::<usize>();
        if bytes == 0 {
            return Err(DicosError::Validation("missing encoded frame data".into()));
        }
        // Measure all input samples at their allocated width. Exclude item
        // headers, offsets and padding from the sum of codestream lengths.
        let raw = samples as f64 * f64::from(bits.div_ceil(8)) * frame_count as f64;
        let ratio = format!("{:.9E}", raw / bytes as f64);
        // Preserve the original DS spelling and empty positions on append.
        let mut methods = Vec::new();
        let mut ratios = Vec::new();
        self.visit_lossy_steps(|_, method, ratio| {
            methods.push(method.to_owned());
            ratios.push(ratio.to_owned());
        })?;
        let methods = append(
            tag::LOSSY_IMAGE_COMPRESSION_METHOD,
            Vr::CS,
            methods,
            method.to_owned(),
        )?;
        let ratios = append(tag::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::DS, ratios, ratio)?;
        self.insert(methods);
        self.insert(ratios);
        self.put_string(tag::LOSSY_IMAGE_COMPRESSION, Vr::CS, "01");
        Ok(())
    }
}
