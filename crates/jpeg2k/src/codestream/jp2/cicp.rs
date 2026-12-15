//! JPH method 5 (T.814 D.4.3). Reconstruct SDR and HDR color signals.
use super::CodecError;

pub(super) struct Cicp {
    primaries: Option<[[f64; 3]; 3]>,
    transfer: u8,
    matrix: Matrix,
    pub(super) full_range: bool,
}

enum Matrix {
    Rgb,
    Ycgco {
        extra_bits: u8,
    },
    Ycbcr(f64, f64),
    Constant {
        kr: f64,
        kb: f64,
        red: [f64; 2],
        blue: [f64; 2],
    },
    Ydzdx,
    Ictcp,
    IptC2,
}

// H.273 equations 39–44 use the source RGB-to-XYZ Y row. White adaptation
// changes that row, so use the original weights for non-D65 sources.
fn derived_weights(code: u8, primaries: Option<[[f64; 3]; 3]>) -> (f64, f64) {
    match code {
        4 => return (0.298966618124790, 0.114612171742227),
        8 => return (0.253585363433735, 0.068078860869293),
        10 => return (0., 0.),
        11 => return (0.209491677912731, 0.068913067926226),
        _ => {}
    }
    // For D65, multiply the BT.709 Y row by the source-to-BT.709 transform.
    let [r, g, b] = [0.21263900587151, 0.71516867876776, 0.07219231536073];
    let Some(m) = primaries else { return (r, b) };
    let weight = |i: usize| r * m[0][i] + g * m[1][i] + b * m[2][i];
    (weight(0), weight(2))
}

const HLG_A: f64 = 0.17883277;
const HLG_B: f64 = 1. - 4. * HLG_A;

fn curve(transfer: u8) -> (f64, f64, f64) {
    if transfer == 7 {
        (4., 1.111572195921731, 0.022821585529445)
    } else {
        (4.5, 1.099296826809442, 0.018053968510807)
    }
}

// H.273 equations 72–75. Only positive, in-gamut weights are needed.
fn chroma_scales(transfer: u8, k: f64) -> [f64; 2] {
    let encode = |v: f64| match transfer {
        4 => v.powf(1. / 2.2),
        5 => v.powf(1. / 2.8),
        8 => v,
        9 => (1. + v.log10() / 2.).max(0.),
        10 => (1. + v.log10() / 2.5).max(0.),
        13 if v <= 0.0031308 => 12.92 * v,
        13 => 1.055 * v.powf(1. / 2.4) - 0.055,
        16 => {
            let p = v.powf(2610. / 16384.);
            ((3424. / 4096. + 2413. / 128. * p) / (1. + 2392. / 128. * p)).powf(2523. / 32.)
        }
        18 if v <= 1. / 12. => (3. * v).sqrt(),
        18 => HLG_A * ((12. * v - HLG_B) / (4. * HLG_A)).ln() + 0.5,
        17 => (48. * v / 52.37).powf(1. / 2.6),
        _ => {
            let (slope, alpha, beta) = curve(transfer);
            if v < beta {
                slope * v
            } else {
                alpha * v.powf(0.45) - (alpha - 1.)
            }
        }
    };
    [2. * encode(1. - k), 2. * (1. - encode(k))]
}

impl Cicp {
    pub(super) fn new(
        code: u8,
        transfer: u8,
        matrix: u8,
        full_range: bool,
    ) -> Result<Self, CodecError> {
        if !matches!(transfer, 1 | 4..=15 | 17) {
            return Err(CodecError::Unsupported(
                "JPH transfer characteristics".into(),
            ));
        }
        Self::build(code, transfer, matrix, full_range)
    }

    #[cfg(feature = "htj2k")]
    pub(super) fn hdr(
        code: u8,
        transfer: u8,
        matrix: u8,
        full_range: bool,
    ) -> Result<Self, CodecError> {
        let mut color = Self::build(code, transfer, matrix, full_range)?;
        // Compose once per image. Do not clip intermediate BT.709 values.
        const TO_2020: [[f64; 3]; 3] = [
            [0.627403895934699, 0.329283038377884, 0.043313065687417],
            [0.069097289358232, 0.919540395075459, 0.011362315566309],
            [0.01639143887515, 0.088013307877226, 0.895595253247624],
        ];
        color.primaries = match (code, color.primaries) {
            (9, _) => None,
            (_, None) => Some(TO_2020),
            (_, Some(m)) => Some(
                TO_2020.map(|[r, g, b]| [0, 1, 2].map(|i| r * m[0][i] + g * m[1][i] + b * m[2][i])),
            ),
        };
        Ok(color)
    }

    fn build(code: u8, transfer: u8, matrix: u8, full_range: bool) -> Result<Self, CodecError> {
        // H.273 Table 2. inverse(M_709) * Bradford(source white -> D65)
        // * M_source. For XYZ, M_source is identity and white is E.
        let primaries = match code {
            1 => None,
            4 => Some([
                [1.486156846210088, -0.403554905947804, -0.082601940262284],
                [-0.025101108719820, 0.954024685685251, 0.071076423034569],
                [-0.027224001864048, -0.044095233346428, 1.071319235210476],
            ]),
            5 => Some([
                [1.04404320876283, -0.04404320876284, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.01179337828401, 0.988206621716],
            ]),
            6 | 7 => Some([
                [0.93954206377324, 0.05018135685987, 0.01027657936689],
                [0.01777222314356, 0.9657928624969, 0.01643491435953],
                [-0.00162159994319, -0.00436974965974, 1.00599134960292],
            ]),
            8 => Some([
                [1.346175919281432, -0.339195074799024, -0.006980844482408],
                [-0.047351020497406, 1.066051531437477, -0.018700510940071],
                [-0.021664982206824, -0.061313102148270, 1.082978084355095],
            ]),
            9 => Some([
                [1.66049100210843, -0.58764113878855, -0.07284986331988],
                [-0.12455047452159, 1.13289989712596, -0.00834942260437],
                [-0.01815076335491, -0.10057889800801, 1.11872966136291],
            ]),
            10 => Some([
                [3.146657654135719, -1.666463754510838, -0.480193899624881],
                [-0.995521605780718, 1.955756733809069, 0.039764871971649],
                [0.063594802938789, -0.214563222224681, 1.150968419285892],
            ]),
            11 => Some([
                [1.157516406199759, -0.154962378073858, -0.002554028125901],
                [-0.041500071530686, 1.045567923079699, -0.004067851549013],
                [-0.018050038956254, -0.078578272653029, 1.096628311609283],
            ]),
            12 => Some([
                [1.22494017628056, -0.22494017628056, 0.0],
                [-0.04205695470969, 1.04205695470969, 0.0],
                [-0.01963755459033, -0.07863604555063, 1.09827360014097],
            ]),
            22 => Some([
                [1.0252524585998, -0.0265475336967, 0.0012950750969],
                [0.01939350687456, 0.94802800893504, 0.03257848419041],
                [-0.00176953155449, -0.00144232258112, 1.0032118541356],
            ]),
            _ => return Err(CodecError::Unsupported("JPH color primaries".into())),
        };
        let matrix = match matrix {
            0 => Matrix::Rgb,
            1 => Matrix::Ycbcr(0.2126, 0.0722),
            4 => Matrix::Ycbcr(0.30, 0.11),
            5 | 6 => Matrix::Ycbcr(0.299, 0.114),
            7 => Matrix::Ycbcr(0.212, 0.087),
            8 => Matrix::Ycgco { extra_bits: 0 },
            16 => Matrix::Ycgco { extra_bits: 2 },
            17 => Matrix::Ycgco { extra_bits: 1 },
            9 => Matrix::Ycbcr(0.2627, 0.0593),
            10 | 13 => {
                let (kr, kb) = if matrix == 10 {
                    (0.2627, 0.0593)
                } else {
                    derived_weights(code, primaries)
                };
                Matrix::Constant {
                    kr,
                    kb,
                    red: chroma_scales(transfer, kr),
                    blue: chroma_scales(transfer, kb),
                }
            }
            11 => Matrix::Ydzdx,
            14 if code == 9 && matches!(transfer, 16 | 18) => Matrix::Ictcp,
            15 if code == 9 && transfer == 16 => Matrix::IptC2,
            12 => {
                let (kr, kb) = derived_weights(code, primaries);
                Matrix::Ycbcr(kr, kb)
            }
            _ => return Err(CodecError::Unsupported("JPH matrix coefficients".into())),
        };
        Ok(Self {
            primaries,
            transfer,
            matrix,
            full_range,
        })
    }

    pub(super) fn check_depths(&self, [y, cg, co, _]: [u8; 4]) -> Result<(), CodecError> {
        if let Matrix::Ycgco { extra_bits } = self.matrix {
            // H.273 equations 23–25 apply to RGB before range expansion.
            if cg != co || y <= extra_bits || (!self.full_range && y - extra_bits < 8) {
                return Err(CodecError::InvalidData(
                    "invalid YCgCo channel depths".into(),
                ));
            }
        }
        Ok(())
    }

    // Invert H.273 Table 3 before changing primaries.
    fn linear(&self, v: f64) -> f64 {
        // Extended gamut signals can be negative or above unity after
        // range expansion or YCbCr inversion. Clip after changing primaries.
        // BT.1361 compresses the negative branch by a factor of four.
        let (v, scale) = match self.transfer {
            12 if v < 0. => (-4. * v, -0.25),
            11 | 12 => (v.abs(), v.signum()),
            13 if !matches!(self.matrix, Matrix::Rgb) => (v.abs(), v.signum()),
            _ => (v.clamp(0., 1.), 1.),
        };
        let linear = match self.transfer {
            4 => v.powf(2.2),
            5 => v.powf(2.8),
            8 => v,
            // Several intensities encode as zero. Use the upper endpoint
            // of that interval, as in Colour Science's H.273 inverse OETF.
            9 => 10f64.powf(2. * (v - 1.)),
            10 => 10f64.powf(2.5 * (v - 1.)),
            13 if v <= 0.04045 => v / 12.92,
            13 => ((v + 0.055) / 1.055).powf(2.4),
            // BT.2100 Tables 4 and 5. PQ is relative to 10,000 cd/m².
            16 => {
                let p = v.powf(32. / 2523.);
                let y = (p - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * p);
                y.powf(16384. / 2610.)
            }
            18 if v <= 0.5 => v * v / 3.,
            18 => (4. * HLG_A * ((v - 0.5) / HLG_A).exp() + HLG_B) / 12.,
            17 => v.powf(2.6) * (52.37 / 48.),
            _ => {
                let (slope, alpha, beta) = curve(self.transfer);
                if v < slope * beta {
                    v / slope
                } else {
                    ((v + alpha - 1.) / alpha).powf(1. / 0.45)
                }
            }
        };
        scale * linear
    }

    // Table 7 defines separate opponent matrices for PQ and HLG.
    fn ictcp_to_lms(&self, [i, ct, cp]: [f64; 3]) -> [f64; 3] {
        let (difference, s) = match self.transfer {
            16 => (
                0.00860903703793 * ct + 0.11102962500303 * cp,
                0.56003133571068 * ct - 0.32062717498732 * cp,
            ),
            _ => (
                0.01571858010873 * ct + 0.20958106811641 * cp,
                1.02127107984223 * ct - 0.60527449099243 * cp,
            ),
        };
        [i + difference, i - difference, i + s]
    }

    pub(super) fn render(
        &self,
        values: [i64; 3],
        maxima: [i64; 3],
        max: i64,
        opacity: Option<(i64, i64)>,
    ) -> [i64; 3] {
        if self.primaries.is_none()
            && self.transfer == 13
            && !matches!(self.matrix, Matrix::Constant { .. })
        {
            return self
                .signals(values, maxima, opacity)
                .map(|v| (v.clamp(0., 1.) * max as f64).round() as i64);
        }
        self.linear_rgb(values, maxima, opacity)
            .map(|v| super::srgb(v, max))
    }

    pub(super) fn linear_rgb(
        &self,
        values: [i64; 3],
        maxima: [i64; 3],
        opacity: Option<(i64, i64)>,
    ) -> [f64; 3] {
        let linear = self
            .signals(values, maxima, opacity)
            .map(|v| self.linear(v));
        let rgb = match self.matrix {
            Matrix::Constant { kr, kb, .. } => {
                let [r, y, b] = linear;
                [r, (y - kr * r - kb * b) / (1. - kr - kb), b]
            }
            Matrix::Ictcp => {
                // Inverse of the linear RGB-to-LMS matrix in Table 7.
                let [l, m, s] = linear;
                [
                    3.43660669433308 * l - 2.50645211865627 * m + 0.06984542432319 * s,
                    -0.79132955559893 * l + 1.98360045179229 * m - 0.19227089619336 * s,
                    -0.02594989969059 * l - 0.09891371471173 * m + 1.12486361440232 * s,
                ]
            }
            Matrix::IptC2 => {
                // Inverse of H.273 equations 17–19, after PQ linearization.
                let [l, m, s] = linear;
                [
                    3.237466242435389 * l - 2.324205800020635 * m + 0.086739557585246 * s,
                    -0.718875469353514 * l + 1.877899954242238 * m - 0.159024484888723 * s,
                    -0.003403513926958 * l - 0.070985933974241 * m + 1.074389447901199 * s,
                ]
            }
            _ => linear,
        };
        if let Some(matrix) = self.primaries {
            matrix.map(|row| row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2])
        } else {
            rgb
        }
    }

    fn signals(&self, values: [i64; 3], maxima: [i64; 3], opacity: Option<(i64, i64)>) -> [f64; 3] {
        let signal = |chroma| {
            expand(
                super::normalize(values, maxima, opacity),
                maxima,
                self.full_range,
                chroma,
            )
        };
        match self.matrix {
            // Return R', Y', B' so green can be recovered after linearization.
            Matrix::Constant { red, blue, .. } => {
                let [y, cb, cr] = signal(true);
                [
                    y + cr * red[usize::from(cr > 0.)],
                    y,
                    y + cb * blue[usize::from(cb > 0.)],
                ]
            }
            Matrix::Ictcp => self.ictcp_to_lms(signal(true)),
            Matrix::IptC2 => {
                // Inverse of H.273 equations 85–87 in nonlinear LMS.
                let [i, p, t] = signal(true);
                [
                    i + 0.097557887568694 * p + 0.205382929589843 * t,
                    i - 0.113883622095607 * p + 0.133378283636558 * t,
                    i + 0.032611650189128 * p - 0.676696179591273 * t,
                ]
            }
            Matrix::Ycgco { extra_bits } => {
                // YCgCo operates on integer RGB codes, including the
                // limited-range pedestal. Undo it before expanding RGB.
                let codes = if opacity.is_some() {
                    [0, 1, 2].map(|i| super::scale(values[i], maxima[i], maxima[i], opacity))
                } else {
                    values
                };
                let peak = maxima[0] >> extra_bits;
                let rgb = ycgco(codes, maxima, extra_bits, peak);
                expand(
                    rgb.map(|v| v as f64 / peak as f64),
                    [peak; 3],
                    self.full_range,
                    false,
                )
            }
            Matrix::Rgb => signal(false),
            Matrix::Ycbcr(kr, kb) => ycbcr(signal(true), kr, kb),
            Matrix::Ydzdx => {
                let [y, cb, cr] = signal(true);
                [2. * cr + 0.991902 * y, y, (2. * cb + y) / 0.986566]
            }
        }
    }
}

// H.273 equations 54–57 and 62–65. Arithmetic shifts round negative
// differences down, which is essential for exact reversible reconstruction.
fn ycgco([y, cg, co]: [i64; 3], maxima: [i64; 3], extra_bits: u8, peak: i64) -> [i64; 3] {
    let center = (maxima[1] + 1) / 2;
    let (cg, co) = (cg - center, co - center);
    if extra_bits == 0 && maxima[0] == maxima[1] {
        let t = y - cg;
        [t + co, y + cg, t - co].map(|v| v.clamp(0, peak))
    } else {
        let t = y - (cg >> 1);
        let b = (t - (co >> 1)).clamp(0, peak);
        [(b + co).clamp(0, peak), (t + cg).clamp(0, peak), b]
    }
}

fn expand(values: [f64; 3], maxima: [i64; 3], full_range: bool, has_chroma: bool) -> [f64; 3] {
    // Undo the code-value offsets at each channel's own precision.
    // Full-range chroma is centered on 2^(bits-1), not half of MaxVal.
    [0, 1, 2].map(|i| {
        let chroma = i > 0 && has_chroma;
        let peak = maxima[i] as f64;
        let scale = (peak + 1.) / 256.;
        let code = values[i] * peak;
        if full_range {
            if chroma {
                (code - 128. * scale) / peak
            } else {
                values[i]
            }
        } else if chroma {
            (code / scale - 128.) / 224.
        } else {
            (code / scale - 16.) / 219.
        }
    })
}

fn ycbcr([a, b, c]: [f64; 3], kr: f64, kb: f64) -> [f64; 3] {
    let r = a + 2. * (1. - kr) * c;
    let blue = a + 2. * (1. - kb) * b;
    [r, (a - kr * r - kb * blue) / (1. - kr - kb), blue]
}
