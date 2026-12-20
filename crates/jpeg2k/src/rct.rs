//! JPEG 2000 color transforms (ITU-T T.800 Annex G).
//!
//! For single-component (grayscale) images this is the identity transform.

use crate::dwt::Coefficient;

/// Forward RCT: RGB -> YCbCr (reversible).
///
/// `r`, `g`, `b` are modified in place to become Y, Cb, Cr respectively.
#[cfg(any(feature = "encode", test))]
pub fn forward_rct_in_place<T: Coefficient>(r: &mut [T], g: &mut [T], b: &mut [T]) {
    for i in 0..r.len() {
        let ri = r[i].into();
        let gi = g[i].into();
        let bi = b[i].into();
        r[i] = T::from_i64((ri + 2 * gi + bi) >> 2); // Y
        g[i] = T::from_i64(bi - gi); // Cb
        b[i] = T::from_i64(ri - gi); // Cr
    }
}

/// Forward ICT on level-shifted samples, retaining fractions for the 9/7 DWT.
#[cfg(any(feature = "encode", test))]
pub fn forward_ict_in_place(r: &mut [f32], g: &mut [f32], b: &mut [f32]) {
    for ((r, g), b) in r.iter_mut().zip(g).zip(b) {
        let (red, green, blue) = (*r, *g, *b);
        *r = 0.299 * red + 0.587 * green + 0.114 * blue;
        *g = -0.16875 * red - 0.33125 * green + 0.5 * blue;
        *b = 0.5 * red - 0.41869 * green - 0.08131 * blue;
    }
}

/// Inverse RCT: YCbCr -> RGB (reversible).
///
/// `y`, `cb`, `cr` are modified in place to become R, G, B respectively.
pub fn inverse_rct_in_place<T: Coefficient>(y: &mut [T], cb: &mut [T], cr: &mut [T]) {
    for i in 0..y.len() {
        let yi = y[i].into();
        let cbi = cb[i].into();
        let cri = cr[i].into();
        let g = yi.saturating_sub(cbi.saturating_add(cri) >> 2);
        y[i] = T::from_i64(cri.saturating_add(g)); // R
        cb[i] = T::from_i64(g); // G
        cr[i] = T::from_i64(cbi.saturating_add(g)); // B
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rct_roundtrip() {
        let mut r = vec![100, 200, 50, 0, 255];
        let mut g = vec![150, 100, 200, 128, 64];
        let mut b = vec![200, 50, 100, 255, 0];

        let orig_r = r.clone();
        let orig_g = g.clone();
        let orig_b = b.clone();

        forward_rct_in_place(&mut r, &mut g, &mut b);
        inverse_rct_in_place(&mut r, &mut g, &mut b);

        assert_eq!(r, orig_r);
        assert_eq!(g, orig_g);
        assert_eq!(b, orig_b);
    }

    #[test]
    fn rct_identity_grayscale() {
        // For a single-component image the RCT is not applied.
        // This test verifies the logic that the transform is reversible
        // even when all components are equal (grayscale-like).
        let mut r = vec![128; 10];
        let mut g = vec![128; 10];
        let mut b = vec![128; 10];

        forward_rct_in_place(&mut r, &mut g, &mut b);
        // Y = (128 + 256 + 128)/4 = 128, Cb = 0, Cr = 0
        assert!(r.iter().all(|&v| v == 128));
        assert!(g.iter().all(|&v| v == 0));
        assert!(b.iter().all(|&v| v == 0));

        inverse_rct_in_place(&mut r, &mut g, &mut b);
        assert!(r.iter().all(|&v| v == 128));
        assert!(g.iter().all(|&v| v == 128));
        assert!(b.iter().all(|&v| v == 128));
    }
}
