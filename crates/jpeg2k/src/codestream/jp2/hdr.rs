//! BT.2100 HDR presentation for parameterized JPH files.
use super::{
    cicp::Cicp, decode_standard, malformed, split, validated_header, Channels, CodecError,
    DecodeOptions, Header, Sample,
};

/// Display-linear BT.2020 RGB in cd/m², with straight opacity in [0, 1].
/// The samples have not been tone mapped to an SDR display.
#[derive(Debug, Clone, PartialEq)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    /// Absolute top-left coordinate on the reduced reference grid.
    pub origin: (u32, u32),
    /// Row-major RGBA. Missing opacity is 1.
    pub pixels: Vec<[f32; 4]>,
}

/// Render JPH method 5 in linear BT.2020 from the declared source primaries
/// using the reference PQ or HLG display transform. This selects HT decoding
/// automatically. HLG assumes a zero black level and uses
/// [DecodeOptions::hlg_peak_nits]. PQ has a fixed 10,000 cd/m² scale.
/// The sample limit includes four output channels, even without opacity.
pub fn decode_jph_hdr(data: &[u8], mut opts: DecodeOptions) -> Result<HdrImage, CodecError> {
    let file = split(data)?;
    if !file.jph || opts.legacy == crate::LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("expected HDR JPH".into()));
    }
    opts.high_throughput = true;
    let parsed = validated_header::<u64>(data, 0, 0, opts, 0)?;
    let header = Header::parse(file.header.ok_or_else(malformed)?)?;
    let Some([5, _, _, 0, p, 0, transfer @ (16 | 18), 0, matrix, range]) = header.color else {
        return Err(CodecError::Unsupported(
            "expected PQ or HLG JPH color specification".into(),
        ));
    };
    let full = *range == 128;
    let color = Cicp::hdr(*p, *transfer, *matrix, full)?;
    let count = header
        .mapping
        .map_or(parsed.infos.len(), |map| map.len() / 4);
    let order = header.order(3, count)?;
    let channels = Channels::new::<u64>(&parsed.infos, &header, &order, count, !full)?;
    color.check_depths(channels.precision)?;
    let limit = u64::MAX_SAMPLES.min(opts.max_samples.unwrap_or(usize::MAX) as u64);
    if parsed.bounds().area() > limit / 4 {
        return Err(CodecError::InvalidData(
            "HDR output sample limit exceeded".into(),
        ));
    }
    let image = decode_standard::<u64>(&parsed, opts)?;
    let [r, g, b, alpha_max] = channels.precision.map(|bits| (1i64 << bits) - 1);
    let maxima = [r, g, b];
    let display = if *transfer == 16 {
        Display::Pq
    } else {
        let peak = opts.hlg_peak_nits.map_or(1000., |n| f64::from(n.get()));
        // BT.2100-3 Table 5, Note 5f.
        let gamma = if (400.0..=2000.0).contains(&peak) {
            1.2 + 0.42 * (peak / 1000.).log10()
        } else {
            1.2 * 1.111f64.powf((peak / 1000.).log2())
        };
        Display::Hlg { peak, gamma }
    };
    let mut pixels = Vec::with_capacity(image.width as usize * image.height as usize);
    for y in 0..image.height {
        for x in 0..image.width {
            let (values, alpha) = channels.sample(&image, x, y);
            let opacity = alpha
                .filter(|_| order.premultiplied)
                .map(|v| (v, alpha_max));
            if opacity == Some((0, alpha_max)) {
                pixels.push([0.; 4]);
                continue;
            }
            let [r, g, b] = display.render(color.linear_rgb(values, maxima, opacity));
            let a = alpha.map_or(1., |v| v as f64 / alpha_max as f64);
            pixels.push([r as f32, g as f32, b as f32, a as f32]);
        }
    }
    Ok(HdrImage {
        width: image.width,
        height: image.height,
        origin: image.origin,
        pixels,
    })
}

enum Display {
    Pq,
    Hlg { peak: f64, gamma: f64 },
}

impl Display {
    fn render(&self, rgb: [f64; 3]) -> [f64; 3] {
        match *self {
            Self::Pq => rgb.map(|v| v.clamp(0., 1.) * 10000.),
            Self::Hlg { peak, gamma } => {
                // The HLG OOTF applies system gamma to scene luminance.
                let [r, g, b] = rgb.map(|v| v.clamp(0., 1.));
                let y = 0.2627 * r + 0.6780 * g + 0.0593 * b;
                if y == 0. {
                    return [0.; 3];
                }
                let gain = peak * y.powf(gamma - 1.);
                [r * gain, g * gain, b * gain]
            }
        }
    }
}
