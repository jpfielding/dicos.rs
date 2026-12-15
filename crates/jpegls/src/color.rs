//! Reversible HP color transforms signaled by the APP8 "mrfx" extension.
use crate::CodecError;

/// Optional reversible color decorrelation used by some JPEG-LS encoders.
/// These extensions require interleaved lossless RGB with 8 or 16 bits per channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ColorTransform {
    #[default]
    None = 0,
    Hp1 = 1,
    Hp2 = 2,
    Hp3 = 3,
}

impl ColorTransform {
    pub(crate) fn validate(
        self,
        components: usize,
        max: i32,
        near: i32,
        ilv: u8,
    ) -> Result<(), CodecError> {
        if self != Self::None
            && (components != 3 || !matches!(max, 255 | 65535) || near != 0 || ilv == 0)
        {
            return Err(CodecError::Unsupported(
                "HP transform requires interleaved lossless 8/16-bit RGB".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn apply(self, samples: &mut [u16], max: i32, inverse: bool) {
        if self == Self::None {
            return;
        }
        let n = samples.len() / 3;
        let bias = (max + 1) / 2;
        let (a, bc) = samples.split_at_mut(n);
        let (b, c) = bc.split_at_mut(n);
        for ((x, y), z) in a.iter_mut().zip(b).zip(c) {
            let [u, v, w] = [*x, *y, *z].map(i32::from);
            let triplet = match (self, inverse) {
                (Self::None, _) => unreachable!(),
                (Self::Hp1, false) => [u - v + bias, v, w - v + bias],
                (Self::Hp1, true) => [u + v - bias, v, w + v - bias],
                (Self::Hp2, false) => [u - v + bias, v, w - (u + v) / 2 + bias],
                (Self::Hp2, true) => {
                    let red = (u + v - bias) & max;
                    [red, v, w + (red + v) / 2 - bias]
                }
                (Self::Hp3, false) => {
                    let blue = (w - v + bias) & max;
                    let red = (u - v + bias) & max;
                    [v + (red + blue) / 4 - bias / 2, blue, red]
                }
                (Self::Hp3, true) => {
                    let green = u - (v + w) / 4 + bias / 2;
                    [w + green - bias, green, v + green - bias]
                }
            };
            [*x, *y, *z] = triplet.map(|value| (value & max) as u16);
        }
    }
}
