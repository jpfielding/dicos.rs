# jpegli interop fixtures

Third-party JPEG Lossless (ITU-T T.81 Annex H, Process 14 SV1) streams produced
by **libjpeg-turbo `cjpeg`** and consumed by `../interop.rs`. They prove our
decoder is byte-interoperable with an independent conformant encoder, and
(env-gated) that `djpeg` accepts our encoder's output.

## Tool versions used to generate these fixtures

- `cjpeg` / `djpeg`: **libjpeg-turbo 3.1.4** (lossless requires **≥ 3.0**).

`cjpeg -lossless` and `-precision N` (2..16) are only available in
libjpeg-turbo 3.0+. Ubuntu's `libjpeg-turbo-progs` is still 2.x on 22.04/24.04
and **lacks** lossless — see `.github/workflows/ci.yml` for how CI obtains a 3.x
binary.

## Source images

Deterministic fixture generation

Use 16 × 16 images. For `g16` take the low 16 bits of 4096x + 63y. For `g8` use 16x + y. Seed `r16` with 0x1234567. Write binary P5 in row order with big-endian 16-bit words or bytes for 8-bit samples. For random pixels multiply the state by 6364136223846793005 and add 1442695040888963407 modulo 2⁶⁴, then take bits 33 through 48 (zero-based).

## Stream generation

```sh
# Predictors (selection value / Ss) 1..7, 16-bit
for psv in 1 2 3 4 5 6 7; do
  cjpeg -precision 16 -lossless $psv -outfile g16_psv$psv.jpg g16.pgm
done

# Point transform Pt=1 (stores (sample >> 1) << 1)
cjpeg -precision 16 -lossless 1,1 -outfile g16_psv1_pt1.jpg g16.pgm

# Restart every MCU row (width=16 MCUs = 1 row)
cjpeg -precision 16 -lossless 1 -restart 16B -outfile g16_restart.jpg g16.pgm

# Random 16-bit, predictor 1 (large diffs / SSSS=16)
cjpeg -precision 16 -lossless 1 -outfile r16_psv1.jpg r16.pgm

# 8-bit precision
cjpeg -precision 8 -lossless 1 -outfile g8_psv1.jpg g8.pgm
```

## What the test asserts

- `decode_cjpeg_fixtures` (always runs): `jpegli::decode(fixture)` equals the
  source PGM samples. For `g16_psv1_pt1.jpg` the expected value is
  `(sample >> 1) << 1` (reduced-domain point transform).
- `encode_roundtrip_via_djpeg` (only when `DICOS_INTEROP` is set and `djpeg` is
  on `PATH`): our encoder output is decoded by `djpeg` back to the source pixels
  across several predictors and a restart interval.
