//! Resolution / band / precinct / code-block geometry (ITU-T T.800 B.5–B.7).
//!
//! Resolution and subband bounds are absolute. Code-block rectangles and
//! Mallat placements are relative to their band and tile respectively.
//! Rounding both ends independently preserves the wavelet phase of each tile.

// BandKind is exactly the four DWT sub-bands already modelled by
// `markers::Subband` (LL/HL/LH/HH), so we reuse that type rather than defining a
// parallel enum.
pub use crate::markers::Subband as BandKind;

// PPx = PPy default precinct exponent (T.800 A.6.1 default: 2^15 precincts).
const PP_DEFAULT: u8 = 0xff;

// ---------------------------------------------------------------------------
// Rect
// ---------------------------------------------------------------------------

/// Half-open rectangle `[x0, x1) × [y0, y1)` in tile-component / band space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    pub fn origin(w: u32, h: u32) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: w,
            y1: h,
        }
    }
    /// T.800 B.2 and B.3: round each absolute endpoint independently.
    pub fn sampled(self, step: (u8, u8)) -> Self {
        let (dx, dy) = (u32::from(step.0), u32::from(step.1));
        Self {
            x0: self.x0.div_ceil(dx),
            x1: self.x1.div_ceil(dx),
            y0: self.y0.div_ceil(dy),
            y1: self.y1.div_ceil(dy),
        }
    }

    pub fn reduced(self, shift: u32) -> Self {
        Self {
            x0: ceil_shift(self.x0, shift),
            y0: ceil_shift(self.y0, shift),
            x1: ceil_shift(self.x1, shift),
            y1: ceil_shift(self.y1, shift),
        }
    }
    pub fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    /// Width `x1 - x0` (saturating; an inverted rect reads as empty).
    pub fn width(&self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    /// Height `y1 - y0` (saturating).
    pub fn height(&self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    /// Number of samples covered.
    #[allow(dead_code)] // used by geometry/packet tests and invariant checks
    pub fn area(&self) -> u64 {
        self.width() as u64 * self.height() as u64
    }

    /// `true` when the rect covers no samples.
    #[allow(dead_code)] // used by geometry/packet tests
    pub fn is_empty(&self) -> bool {
        self.width() == 0 || self.height() == 0
    }
}

// ---------------------------------------------------------------------------
// Bands / resolutions / tile
// ---------------------------------------------------------------------------

/// Position of a band inside the level's packed (Mallat) tile buffer.
///
/// Distinct from the band's own coordinate origin (which is `(0, 0)` in
/// band-native space): this is the physical top-left offset within the full
/// tile buffer produced by the multi-level DWT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MallatPlacement {
    pub x_off: u32,
    pub y_off: u32,
}

/// A single code-block within a band (band-native coordinates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockGeom {
    /// Clipped code-block rectangle in band-native space.
    pub rect: Rect,
}

/// One DWT sub-band of a resolution level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Band {
    pub kind: BandKind,
    /// Absolute subband rectangle.
    pub rect: Rect,
    /// Log2 nominal gain: 0 (LL), 1 (HL), 1 (LH), 2 (HH). (T.800 E.1 / Table F.3)
    pub gain_log2: u8,
    /// Where this band sits in the packed Mallat tile buffer.
    pub placement: MallatPlacement,
    /// Code-blocks partitioning the band (raster order, clipped, non-empty).
    pub cbs: Vec<CodeBlockGeom>,
    /// Number of code-block columns (0 if the band is empty).
    pub cb_grid_w: u32,
    /// Number of code-block rows (0 if the band is empty).
    pub cb_grid_h: u32,
}

/// A resolution's precinct grid. Materialize blocks only for active packets.
pub struct PrecinctGrid {
    pub r: u8,
    rect: Rect,
    columns: u32,
    pub count: u32,
    px: u32,
    py: u32,
    xcb: u32,
    ycb: u32,
}

/// `⌈v / 2^k⌉` for unsigned `v` (widening to avoid `1 << 32` overflow).
fn ceil_shift(v: u32, k: u32) -> u32 {
    if k == 0 {
        return v;
    }
    let d = 1u64 << k;
    (((v as u64) + d - 1) >> k) as u32
}

fn gain_log2(kind: BandKind) -> u8 {
    match kind {
        BandKind::LL => 0,
        BandKind::HL | BandKind::LH => 1,
        BandKind::HH => 2,
    }
}

/// Partition a band into code-blocks on the `2^xcb_eff × 2^ycb_eff` grid
/// anchored at the global subband origin. Returns `(blocks, grid_w, grid_h)`.
fn build_code_blocks(band: &Rect, xcb_eff: u32, ycb_eff: u32) -> (Vec<CodeBlockGeom>, u32, u32) {
    let w = band.width();
    let h = band.height();
    if w == 0 || h == 0 {
        return (Vec::new(), 0, 0);
    }

    let cbw = 1u32 << xcb_eff;
    let cbh = 1u32 << ycb_eff;
    let dx = band.x0 % cbw;
    let dy = band.y0 % cbh;
    let grid_w = ceil_shift(w + dx, xcb_eff);
    let grid_h = ceil_shift(h + dy, ycb_eff);

    let mut cbs = Vec::with_capacity((grid_w as usize) * (grid_h as usize));
    for row in 0..grid_h {
        let by0 = (row * cbh).saturating_sub(dy);
        let by1 = ((row + 1) * cbh - dy).min(h);

        for col in 0..grid_w {
            let bx0 = (col * cbw).saturating_sub(dx);
            let bx1 = ((col + 1) * cbw - dx).min(w);
            cbs.push(CodeBlockGeom {
                rect: Rect {
                    x0: bx0,
                    y0: by0,
                    x1: bx1,
                    y1: by1,
                },
            });
        }
    }
    (cbs, grid_w, grid_h)
}

pub fn tile_geometry(tile: Rect, cod: &crate::markers::CodMarker) -> Vec<PrecinctGrid> {
    (0..=cod.decomp_levels)
        .map(|r| {
            let rect = tile.reduced(u32::from(cod.decomp_levels - r));
            let packed = cod
                .precinct_sizes
                .get(r as usize)
                .copied()
                .unwrap_or(PP_DEFAULT);
            let px = u32::from(packed & 15);
            let py = u32::from(packed >> 4);
            let columns = ceil_shift(rect.x1, px) - (rect.x0 >> px);
            let rows = ceil_shift(rect.y1, py) - (rect.y0 >> py);
            // Each nonempty precinct covers at least one sample of this resolution.
            let count = if rect.is_empty() { 0 } else { columns * rows };
            let detail = u32::from(r != 0);
            PrecinctGrid {
                r,
                rect,
                columns,
                count,
                px,
                py,
                xcb: u32::from(cod.cb_width_exp + 2).min(px - detail),
                ycb: u32::from(cod.cb_height_exp + 2).min(py - detail),
            }
        })
        .collect()
}

impl PrecinctGrid {
    /// A partially clipped precinct starts at the tile origin. A first
    /// precinct aligned after subsampling starts at its own grid position.
    pub fn position(&self, index: u32, levels: u8, tile: Rect, step: (u8, u8)) -> (u64, u64) {
        let scale = levels - self.r;
        let axis = |i: u32, base: u32, exp: u32, start: u32, spacing: u8| {
            if i == 0 && base % (1 << exp) != 0 {
                u64::from(start)
            } else {
                (u64::from(((base >> exp) + i) << exp) << scale) * u64::from(spacing)
            }
        };
        (
            axis(index / self.columns, self.rect.y0, self.py, tile.y0, step.1),
            axis(index % self.columns, self.rect.x0, self.px, tile.x0, step.0),
        )
    }

    /// Clip in resolution coordinates before splitting into low and high bands.
    /// Low samples have even coordinates, high samples have odd coordinates.
    fn placements(
        &self,
        index: u32,
    ) -> impl Iterator<Item = (BandKind, Rect, MallatPlacement)> + '_ {
        let left = ((self.rect.x0 >> self.px) + index % self.columns) << self.px;
        let top = ((self.rect.y0 >> self.py) + index / self.columns) << self.py;
        let region = Rect {
            x0: left.max(self.rect.x0),
            y0: top.max(self.rect.y0),
            x1: left.saturating_add(1 << self.px).min(self.rect.x1),
            y1: top.saturating_add(1 << self.py).min(self.rect.y1),
        };
        let kinds: &[_] = if self.r == 0 {
            &[BandKind::LL]
        } else {
            &[BandKind::HL, BandKind::LH, BandKind::HH]
        };
        kinds.iter().map(move |&kind| {
            let axis = |start: u32, end: u32, a: u32, b: u32, high: bool| {
                if self.r == 0 {
                    return (a, b, a - start);
                }
                let split = |v: u32| if high { v / 2 } else { v.div_ceil(2) };
                let low = if high {
                    end.div_ceil(2) - start.div_ceil(2)
                } else {
                    0
                };
                (split(a), split(b), low + (split(a) - split(start)))
            };
            let (x0, x1, x_off) = axis(
                self.rect.x0,
                self.rect.x1,
                region.x0,
                region.x1,
                matches!(kind, BandKind::HL | BandKind::HH),
            );
            let (y0, y1, y_off) = axis(
                self.rect.y0,
                self.rect.y1,
                region.y0,
                region.y1,
                matches!(kind, BandKind::LH | BandKind::HH),
            );
            let rect = Rect { x0, x1, y0, y1 };
            (kind, rect, MallatPlacement { x_off, y_off })
        })
    }

    /// Test the synthesis mask without constructing code-block grids.
    pub fn contributes(&self, index: u32, mask: &[bool], stride: usize) -> bool {
        self.placements(index).any(|(_, rect, pos)| {
            (0..rect.height() as usize).any(|y| {
                let start = (y + pos.y_off as usize) * stride + pos.x_off as usize;
                mask[start..start + rect.width() as usize].contains(&true)
            })
        })
    }

    pub fn bands(&self, index: u32) -> Vec<Band> {
        self.placements(index)
            .map(|(kind, rect, placement)| {
                let (cbs, cb_grid_w, cb_grid_h) = build_code_blocks(&rect, self.xcb, self.ycb);
                Band {
                    kind,
                    rect,
                    gain_log2: gain_log2(kind),
                    placement,
                    cbs,
                    cb_grid_w,
                    cb_grid_h,
                }
            })
            .collect()
    }
}

#[cfg(test)]
pub struct Resolution {
    pub r: u8,
    pub rect: Rect,
    pub bands: Vec<Band>,
}
#[cfg(test)]
pub struct TileGeometry {
    pub resolutions: Vec<Resolution>,
}
#[cfg(test)]
pub fn build_geometry(w: u32, h: u32, levels: u8, xcb: u8, ycb: u8) -> TileGeometry {
    let cod = crate::markers::build_cod(levels, xcb, ycb);
    let resolutions = tile_geometry(Rect::origin(w, h), &cod)
        .into_iter()
        .map(|grid| {
            assert_eq!(grid.count, 1);
            Resolution {
                r: grid.r,
                rect: grid.rect,
                bands: grid.bands(0),
            }
        })
        .collect();
    TileGeometry { resolutions }
}

// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn band(res: &Resolution, kind: BandKind) -> &Band {
        res.bands
            .iter()
            .find(|b| b.kind == kind)
            .expect("band present")
    }

    fn dims(rect: &Rect) -> (u32, u32) {
        (rect.width(), rect.height())
    }

    // (a) 64×64, NL=5, xcb=ycb=6 -----------------------------------------

    #[test]
    fn res_rects_64x64_5levels() {
        let g = build_geometry(64, 64, 5, 6, 6);
        let expected = [2u32, 4, 8, 16, 32, 64];
        assert_eq!(g.resolutions.len(), 6);
        for (r, &e) in expected.iter().enumerate() {
            assert_eq!(dims(&g.resolutions[r].rect), (e, e), "res {r}");
        }
    }

    #[test]
    fn bands_64x64_5levels() {
        let g = build_geometry(64, 64, 5, 6, 6);

        // r=0: LL_5 = 2×2.
        assert_eq!(dims(&band(&g.resolutions[0], BandKind::LL).rect), (2, 2));

        // For each r>=1 the three detail bands. With square power-of-two-ish
        // dims, HL/LH/HH all equal the previous resolution rect dims.
        assert_eq!(g.resolutions.len(), 6);
        for (r, res) in g.resolutions.iter().enumerate().skip(1) {
            let prev = ceil_shift(64, (5 - r) as u32 + 1); // = ⌈64/2^(NL-r+1)⌉
            let region = ceil_shift(64, (5 - r) as u32); // = res dim
            let detail = region - prev;
            assert_eq!(
                dims(&band(res, BandKind::HL).rect),
                (detail, prev),
                "HL r{r}"
            );
            assert_eq!(
                dims(&band(res, BandKind::LH).rect),
                (prev, detail),
                "LH r{r}"
            );
            assert_eq!(
                dims(&band(res, BandKind::HH).rect),
                (detail, detail),
                "HH r{r}"
            );
        }
    }

    #[test]
    fn single_codeblock_until_dims_exceed_block() {
        // xcb=ycb=6 → 64×64 blocks. No band here exceeds 64 in either dim, so
        // every non-empty band is a single code-block.
        let g = build_geometry(64, 64, 5, 6, 6);
        for res in &g.resolutions {
            for b in &res.bands {
                if b.rect.is_empty() {
                    continue;
                }
                assert_eq!(b.cbs.len(), 1, "{:?} r{}", b.kind, res.r);
                assert_eq!((b.cb_grid_w, b.cb_grid_h), (1, 1));
                assert_eq!(b.cbs[0].rect, b.rect);
            }
        }

        // 200-wide tile, NL=1: HL band is 100 wide → 2 columns of 64.
        let g2 = build_geometry(200, 64, 1, 6, 6);
        let hl = band(&g2.resolutions[1], BandKind::HL);
        assert_eq!(hl.rect.width(), 100);
        assert_eq!(hl.cb_grid_w, 2);
        assert_eq!(hl.cbs[0].rect.width(), 64);
        assert_eq!(hl.cbs[1].rect.width(), 36); // clipped remainder
    }

    // (b) 13×7, NL=2 — hand-computed band dims -----------------------------

    #[test]
    fn bands_13x7_2levels() {
        let g = build_geometry(13, 7, 2, 6, 6);
        assert_eq!(g.resolutions.len(), 3);

        // Resolution rects: r0=⌈13/4⌉×⌈7/4⌉=4×2, r1=⌈13/2⌉×⌈7/2⌉=7×4, r2=13×7.
        assert_eq!(dims(&g.resolutions[0].rect), (4, 2));
        assert_eq!(dims(&g.resolutions[1].rect), (7, 4));
        assert_eq!(dims(&g.resolutions[2].rect), (13, 7));

        // r=0: LL_2 = 4×2.
        assert_eq!(dims(&band(&g.resolutions[0], BandKind::LL).rect), (4, 2));

        // r=1 (n=2): HL2=3×2, LH2=4×2, HH2=3×2.
        let r1 = &g.resolutions[1];
        assert_eq!(dims(&band(r1, BandKind::HL).rect), (3, 2));
        assert_eq!(dims(&band(r1, BandKind::LH).rect), (4, 2));
        assert_eq!(dims(&band(r1, BandKind::HH).rect), (3, 2));

        // r=2 (n=1): HL1=6×4, LH1=7×3, HH1=6×3.
        let r2 = &g.resolutions[2];
        assert_eq!(dims(&band(r2, BandKind::HL).rect), (6, 4));
        assert_eq!(dims(&band(r2, BandKind::LH).rect), (7, 3));
        assert_eq!(dims(&band(r2, BandKind::HH).rect), (6, 3));

        // Mallat placements at r=2: LL1 = ⌈13/2⌉×⌈7/2⌉ = 7×4.
        assert_eq!(
            band(r2, BandKind::HL).placement,
            MallatPlacement { x_off: 7, y_off: 0 }
        );
        assert_eq!(
            band(r2, BandKind::LH).placement,
            MallatPlacement { x_off: 0, y_off: 4 }
        );
        assert_eq!(
            band(r2, BandKind::HH).placement,
            MallatPlacement { x_off: 7, y_off: 4 }
        );
    }

    // (c) tiling invariants ------------------------------------------------

    fn check_invariants(tile_w: u32, tile_h: u32, nl: u8, xcb: u8, ycb: u8) {
        let g = build_geometry(tile_w, tile_h, nl, xcb, ycb);

        // Resolution area recurrence: band areas + previous resolution area ==
        // this resolution's area (a full DWT level tiles the region exactly).
        for r in 1..g.resolutions.len() {
            let res = &g.resolutions[r];
            let prev_area = g.resolutions[r - 1].rect.area();
            let band_area: u64 = res.bands.iter().map(|b| b.rect.area()).sum();
            assert_eq!(
                band_area + prev_area,
                res.rect.area(),
                "resolution area mismatch at r={r} ({tile_w}x{tile_h} NL={nl})"
            );
        }

        // Code-blocks tile each band exactly: total area matches, count equals
        // the grid product, every block non-empty and within band bounds.
        for res in &g.resolutions {
            for b in &res.bands {
                if b.rect.is_empty() {
                    assert!(b.cbs.is_empty(), "empty band with code-blocks");
                    assert_eq!((b.cb_grid_w, b.cb_grid_h), (0, 0));
                    continue;
                }
                assert_eq!(
                    b.cbs.len() as u32,
                    b.cb_grid_w * b.cb_grid_h,
                    "cb count != grid product"
                );
                let mut area = 0u64;
                for cb in &b.cbs {
                    assert!(!cb.rect.is_empty(), "empty code-block");
                    assert!(
                        cb.rect.x1 <= b.rect.width() && cb.rect.y1 <= b.rect.height(),
                        "code-block escapes band"
                    );
                    area += cb.rect.area();
                }
                assert_eq!(area, b.rect.area(), "code-blocks do not tile band");
            }
        }
    }

    #[test]
    fn invariants_various() {
        for &(w, h, nl) in &[
            (64u32, 64u32, 5u8),
            (13, 7, 2),
            (13, 11, 3),
            (200, 137, 4),
            (1, 1, 0),
            (255, 3, 5),
            (68, 68, 5),
        ] {
            check_invariants(w, h, nl, 6, 6);
        }
    }

    // (d) degenerate tiles never panic; expected empties -------------------

    #[test]
    fn degenerate_1_by_n() {
        let g = build_geometry(1, 16, 4, 6, 6);
        // r=1 (n=4): HL/HH have zero width → empty; LH may be non-empty.
        let r1 = &g.resolutions[1];
        assert!(band(r1, BandKind::HL).rect.is_empty());
        assert!(band(r1, BandKind::HH).rect.is_empty());
        // Empty bands carry no code-blocks.
        for res in &g.resolutions {
            for b in &res.bands {
                if b.rect.is_empty() {
                    assert!(b.cbs.is_empty());
                }
            }
        }
        check_invariants(1, 16, 4, 6, 6);
    }

    #[test]
    fn degenerate_n_by_1() {
        let g = build_geometry(16, 1, 4, 6, 6);
        let r1 = &g.resolutions[1];
        assert!(band(r1, BandKind::LH).rect.is_empty());
        assert!(band(r1, BandKind::HH).rect.is_empty());
        check_invariants(16, 1, 4, 6, 6);
    }

    #[test]
    fn degenerate_1x1() {
        let g = build_geometry(1, 1, 3, 6, 6);
        // Every detail band collapses to empty; LL is 1×1.
        assert_eq!(dims(&band(&g.resolutions[0], BandKind::LL).rect), (1, 1));
        for res in g.resolutions.iter().skip(1) {
            for b in &res.bands {
                assert!(b.rect.is_empty(), "{:?} r{} not empty", b.kind, res.r);
            }
        }
        check_invariants(1, 1, 3, 6, 6);
    }

    #[test]
    fn zero_levels_is_single_ll() {
        let g = build_geometry(37, 29, 0, 6, 6);
        assert_eq!(g.resolutions.len(), 1);
        let ll = band(&g.resolutions[0], BandKind::LL);
        assert_eq!(dims(&ll.rect), (37, 29)); // whole tile, untransformed
        check_invariants(37, 29, 0, 6, 6);
    }

    // (e) code-block exponent extremes ------------------------------------

    #[test]
    fn cb_exponent_extremes() {
        // xcb=ycb=2 → 4×4 blocks (smallest legal). Many blocks; must still tile.
        check_invariants(64, 64, 3, 2, 2);
        let g = build_geometry(64, 64, 1, 2, 2);
        let hl = band(&g.resolutions[1], BandKind::HL);
        // HL at r=1: width=ceil(64/1)-ceil(64/2)=32, 4-wide blocks → 8 columns.
        assert_eq!(hl.cb_grid_w, 8);
        assert_eq!(hl.cb_grid_h, 8);
        assert_eq!(hl.cbs.len(), 64);

        // xcb=ycb=10 → 1024×1024 blocks; every band is a single block.
        let g2 = build_geometry(64, 64, 5, 10, 10);
        for res in &g2.resolutions {
            for b in &res.bands {
                if !b.rect.is_empty() {
                    assert_eq!(b.cbs.len(), 1);
                }
            }
        }
        check_invariants(200, 200, 4, 10, 10);
    }

    #[test]
    fn precincts_cover_clipped_odd_tile_once() {
        let mut cod = crate::markers::build_cod(3, 4, 4);
        cod.precinct_sizes = vec![0x11, 0x32, 0x23, 0x44];
        let tile = Rect {
            x0: 13,
            y0: 7,
            x1: 84,
            y1: 60,
        };
        let mut hits = vec![0; tile.area() as usize];
        for grid in tile_geometry(tile, &cod) {
            for p in 0..grid.count {
                for b in grid.bands(p) {
                    for cb in b.cbs {
                        for y in cb.rect.y0..cb.rect.y1 {
                            for x in cb.rect.x0..cb.rect.x1 {
                                let i =
                                    (y + b.placement.y_off) * tile.width() + x + b.placement.x_off;
                                hits[i as usize] += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(hits.iter().all(|&n| n == 1));
    }
}
