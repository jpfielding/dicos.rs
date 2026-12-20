use crate::Jpeg2kOptions;

impl Jpeg2kOptions {
    /// Cap each code-block dimension at 32 samples, including component
    /// overrides, to fit the HT cleanup encoder's fixed scratch buffers.
    /// Call after setting block sizes. Smaller dimensions are preserved.
    ///
    /// This trades packet overhead for headroom at high precision. It does
    /// not enable HT or relax the 56-bit coefficient magnitude limit after Maxshift.
    pub fn limit_ht_block_sizes(&mut self) {
        // htj2k 0.1.1, coding/encoder.rs: at most 256 quads, even with
        // edge padding. At 7 payload bits/byte, 1024 * 57 MagSgn bits
        // fit in 24030 bytes and 256 * 32 VLC bits (tuple + extended
        // UVLC) fit in 2880 bytes, with room for termination.
        //
        // MEL has at most one event per quad plus one per initial-row
        // pair. Charge each downward state transition's suffix to its
        // matching rise: MEL_EXP[k+1] <= 2^MEL_EXP[k] zero events were
        // needed to rise. Thus <= 2 bits/event amortized, well within
        // 192 bytes even after stuffing and termination.
        self.cb_width_exp = self.cb_width_exp.min(5);
        self.cb_height_exp = self.cb_height_exp.min(5);
        for coding in self.component_styles_mut().flatten() {
            coding.cb_width_exp = coding.cb_width_exp.min(5);
            coding.cb_height_exp = coding.cb_height_exp.min(5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::CodecError, ht};

    #[test]
    fn preserves_smaller_dimensions_and_component_overrides() {
        let mut options = Jpeg2kOptions::default();
        assert_eq!((options.cb_width_exp, options.cb_height_exp), (6, 6));
        let mut coding = options.default_coding();
        coding.cb_width_exp = 4;
        coding.cb_height_exp = 8;
        options.component_coding[1] = Some(coding);
        options
            .set_component_coding(256, Some(options.default_coding()))
            .unwrap();
        options.limit_ht_block_sizes();
        let wide = options.component_style(256).unwrap();
        assert_eq!((wide.cb_width_exp, wide.cb_height_exp), (5, 5));
        assert!(options.component_style(255).is_none());
        assert_eq!((options.cb_width_exp, options.cb_height_exp), (5, 5));
        let coding = options.component_coding[1].as_ref().unwrap();
        assert_eq!((coding.cb_width_exp, coding.cb_height_exp), (4, 5));
        assert!(options.component_coding[0].is_none());
    }

    #[test]
    fn dense_high_precision_cleanup_fits_after_limiting() {
        let mut options = Jpeg2kOptions::default();
        let encode = |options: &Jpeg2kOptions, mb: u32| {
            let w = 1 << options.cb_width_exp;
            let h = 1 << options.cb_height_exp;
            let coeffs = vec![-((1i128 << mb) - 1); w * h];
            ht::encode(&coeffs, w, h, mb, options, false)
        };
        assert!(encode(&options, 44).unwrap().is_some());
        let block = encode(&options, 45).unwrap().unwrap();
        assert_eq!(block.num_passes, 3);
        let input = crate::ebcot::BlockInput {
            concealed_blocks: None,
            ht_mb: Some(45),
            bytes: block.data.into(),
            segments: block.segments,
            planes: block.num_bitplanes,
            roi: 0,
            passes: block.num_passes,
            style: Default::default(),
        };
        let samples = ht::decode(&input, 64, 64, 45, 45, |v, _| v).unwrap();
        assert_eq!(samples, vec![-((1i64 << 45) - 1); 4096]);
        assert!(matches!(
            encode(&options, 46),
            Err(CodecError::HtBlockCapacity(_))
        ));
        assert!(matches!(
            encode(&options, 56),
            Err(CodecError::HtBlockCapacity(_))
        ));
        options.preview_layers = vec![2];
        assert!(matches!(
            encode(&options, 45),
            Err(CodecError::HtBlockCapacity(_))
        ));
        options.preview_layers.clear();
        options.limit_ht_block_sizes();
        assert!(encode(&options, 56).unwrap().is_some());
    }
}
