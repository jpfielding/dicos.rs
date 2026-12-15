//! HTTP channel management (T.808 C.3, D.2.3 and Annex F).
use super::{invalid, Dataset, DicosError, URL};
use crate::{JpipEnd, JpipStream};
use std::{num::NonZeroU16, ops::Range};

struct Channel {
    endpoint: String,
    id: String,
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

impl Channel {
    fn parse(provider: &str, header: &str) -> Result<Self, DicosError> {
        let bad = || invalid(URL, "invalid or unsupported JPIP-cnew header");
        let mut params = header.split(',').map(str::trim);
        let id = params
            .next()
            .and_then(|v| v.strip_prefix("cid="))
            .filter(|v| token(v))
            .ok_or_else(bad)?;
        let mut path = None;
        let mut transport = false;
        for param in params {
            let (key, value) = param.split_once('=').ok_or_else(bad)?;
            match key {
                "transport" if value == "http" && !transport => transport = true,
                "path" if path.is_none() => {
                    let value = value.strip_prefix('/').unwrap_or(value);
                    if !value.split('/').all(|s| token(s) && s != "." && s != "..") {
                        return Err(bad());
                    }
                    path = Some(value);
                }
                // Do not send a provider-supplied channel ID to another origin.
                _ => return Err(bad()),
            }
        }
        let base = provider.split('?').next().unwrap();
        let endpoint = if let Some(path) = path {
            let (scheme, rest) = base.split_once("://").ok_or_else(bad)?;
            let authority = rest.split('/').next().unwrap();
            format!("{scheme}://{authority}/{path}")
        } else {
            base.to_owned()
        };
        Ok(Self {
            endpoint,
            id: id.into(),
        })
    }
}

/// One sequential JPIP HTTP channel and its response cache. The caller
/// handles HTTP, authentication, redirects, timeouts and wire-size limits.
/// Send each request once and accept its successful response before the next.
/// After transport or response failure, abandon the channel and start fresh
/// because the server's cache model may have advanced.
pub struct JpipSession<'a> {
    dataset: &'a Dataset,
    stream: JpipStream,
    channel: Option<Channel>,
    bodies: Vec<Box<[u8]>>,
    used: usize,
    limit: usize,
}

impl Dataset {
    /// Start a JPIP client with a hard limit on cached response body bytes.
    /// No HTTP requests are made by this library.
    pub fn jpip_session(
        &self,
        stream: JpipStream,
        max_bytes: usize,
    ) -> Result<JpipSession<'_>, DicosError> {
        self.jpip_layout()?;
        if max_bytes == 0 {
            return Err(invalid(URL, "JPIP cache size must be positive"));
        }
        Ok(JpipSession {
            dataset: self,
            stream,
            channel: None,
            bodies: vec![],
            used: 0,
            limit: max_bytes,
        })
    }
}

impl JpipSession<'_> {
    /// Build a full-resolution GET URL for a zero-based frame.
    pub fn frame_url(&self, index: usize) -> Result<String, DicosError> {
        let w = u32::from(self.dataset.columns().unwrap());
        let h = u32::from(self.dataset.rows().unwrap());
        self.window_url(index, (w, h), 0..w, 0..h, None)
    }

    /// Request a half-open region on the given rendition grid. The server
    /// may adjust the view. Check JPIP-fsiz, JPIP-roff and JPIP-rsiz before
    /// selecting the reduction and region to decode.
    pub fn window_url(
        &self,
        index: usize,
        size: (u32, u32),
        x: Range<u32>,
        y: Range<u32>,
        layers: Option<NonZeroU16>,
    ) -> Result<String, DicosError> {
        let (w, h) = size;
        if x.is_empty() || y.is_empty() || x.end > w || y.end > h {
            return Err(invalid(URL, "invalid JPIP request window"));
        }
        let frame = self.dataset.jpip_frame_url(index)?;
        let mut url = if let Some(channel) = &self.channel {
            format!(
                "{}?cid={}&stream={}",
                channel.endpoint,
                channel.id,
                index + 1
            )
        } else {
            let (base, query) = frame.split_once('?').unwrap();
            let mut url = format!("{base}?");
            for field in query.split('&') {
                let name = field.split('=').next().unwrap();
                if name.contains('%') {
                    return Err(invalid(URL, "encoded JPIP request field name"));
                }
                if !matches!(
                    name,
                    "fsiz"
                        | "roff"
                        | "rsiz"
                        | "layers"
                        | "type"
                        | "cid"
                        | "cnew"
                        | "cclose"
                        | "model"
                        | "need"
                        | "tpmodel"
                        | "tpneed"
                        | "qid"
                        | "len"
                        | "quality"
                        | "comps"
                        | "context"
                ) {
                    url.push_str(field);
                    url.push('&');
                }
            }
            url.push_str("cnew=http");
            url
        };
        let kind = self.stream.media_type().strip_prefix("image/").unwrap();
        url.push_str(&format!(
            "&type={kind}&fsiz={w},{h}&roff={},{}&rsiz={},{}",
            x.start,
            y.start,
            x.end - x.start,
            y.end - y.start
        ));
        if let Some(n) = layers {
            url.push_str(&format!("&layers={n}"));
        }
        Ok(url)
    }

    /// Accept the Content-Type, optional JPIP-cnew value and dechunked
    /// body from a successful HTTP response. A server that declines the
    /// channel is stateless, so its next response replaces the old cache.
    /// A session-limit EOR retires the channel but keeps its data decodable.
    pub fn accept_response(
        &mut self,
        content_type: &str,
        cnew: Option<&str>,
        body: Vec<u8>,
    ) -> Result<JpipEnd, DicosError> {
        if !content_type
            .split(';')
            .next()
            .unwrap()
            .trim()
            .eq_ignore_ascii_case(self.stream.media_type())
        {
            return Err(invalid(URL, "unexpected JPIP response media type"));
        }
        let opening = self.channel.is_none();
        if !opening && cnew.is_some() {
            return Err(invalid(URL, "unsolicited JPIP channel"));
        }
        let used = if opening { 0 } else { self.used };
        if body.first() != Some(&0) && body.len() > self.limit - used {
            return Err(invalid(URL, "JPIP cache limit exceeded"));
        }
        let end = self
            .stream
            .validate_response(&body)
            .map_err(crate::color::backend("JPIP"))?;
        if opening {
            let provider = self.dataset.jpip_provider_url()?;
            self.channel = cnew.map(|h| Channel::parse(provider, h)).transpose()?;
            self.bodies.clear();
        }
        if end == JpipEnd::SessionLimit {
            self.channel = None;
        }
        self.used = used;
        // EOR-only responses carry no cacheable data-bins.
        if body[0] != 0 {
            self.used += body.len();
            self.bodies.push(body.into_boxed_slice());
        }
        Ok(end)
    }

    /// Cached response bodies from the current channel, in arrival order.
    /// Pass these to the dataset's preview or window decoder.
    pub fn responses(&self) -> Vec<&[u8]> {
        self.bodies.iter().map(AsRef::as_ref).collect()
    }

    /// Decode a cached full frame using the wire CSn, independent of the
    /// one-based stream selector in the outgoing request.
    pub fn decode_frame(&self, csn: u64) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.decode_preview(csn, 0, None)
    }

    /// Decode a cached frame with a resolution reduction and quality layer
    /// limit. JPP and JPT can use contiguous prefixes of the required bins.
    pub fn decode_preview(
        &self,
        csn: u64,
        reduce: u8,
        max_layers: Option<NonZeroU16>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        let responses = self.responses();
        match self.stream {
            JpipStream::Jpp => self
                .dataset
                .decode_jpp_preview(csn, &responses, reduce, max_layers),
            JpipStream::Jpt => self
                .dataset
                .decode_jpt_preview(csn, &responses, reduce, max_layers),
        }
    }

    /// Decode a half-open region relative to the reduced image's top-left
    /// corner. See [Dataset::decode_jpp_window] and [Dataset::decode_jpt_window]
    /// for the required data-bins.
    pub fn decode_window(
        &self,
        csn: u64,
        reduce: u8,
        max_layers: Option<NonZeroU16>,
        x: Range<u32>,
        y: Range<u32>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        let responses = self.responses();
        match self.stream {
            JpipStream::Jpp => self
                .dataset
                .decode_jpp_window(csn, &responses, reduce, max_layers, x, y),
            JpipStream::Jpt => self
                .dataset
                .decode_jpt_window(csn, &responses, reduce, max_layers, x, y),
        }
    }

    /// Decode cached multi-tile PPM without a tile-part length table.
    /// Supply one zero-based tile index per tile-part in original codestream
    /// order for this CSn, including tiles outside the requested window.
    /// Use a trusted index from the same target. A plausible wrong order can
    /// corrupt pixels. Coordinates follow [Self::decode_window]. Pass `None`
    /// for a full frame or preview.
    pub fn decode_with_order(
        &self,
        csn: u64,
        reduce: u8,
        max_layers: Option<NonZeroU16>,
        window: Option<(Range<u32>, Range<u32>)>,
        order: &[u16],
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        let responses = self.responses();
        self.dataset.jpip_image(&[], reduce, max_layers, |_, opts| {
            self.stream
                .decode_with_order(csn, &responses, opts, window, order)
        })
    }

    /// Consume the session and return the final GET URL to send, if the
    /// server allocated a channel that has not expired.
    pub fn close_url(self) -> Option<String> {
        self.channel
            .map(|c| format!("{}?cclose={}", c.endpoint, c.id))
    }
}
