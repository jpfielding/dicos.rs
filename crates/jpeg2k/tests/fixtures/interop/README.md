# jpeg2k interop fixtures

Third-party JPEG 2000 codestreams (ITU-T T.800 Part 1, lossless) produced by
**OpenJPEG `opj_compress`** and consumed by `../interop.rs`.

## OpenJPEG-conformant (both directions pass)

These fixtures round-trip against OpenJPEG in both directions: we decode
`opj_compress` streams to the exact source pixels, and `opj_decompress` exactly
reproduces our encoder's output. Reaching this required fixing two
self-consistent conformance defects (our own round-trip masked both):

1. **MQ arithmetic coder** — was using the `C += A` interval convention (MPS
   sub-interval at the base) rather than the normative T.800 Annex C / OpenJPEG
   `C += Qe` convention (LPS at the base). Non-interoperable codewords; symptom
   was every coefficient decoding to 0 (samples ≈ 2^15).
2. **Forward 2-D 5/3 DWT** — transformed rows before columns; the reference
   transforms columns before rows, and the floor-rounded lifting makes the pass
   order visible in the integer coefficients (off-by-one).

Byte-diffing our 0-level (`num_decomp_levels = 0`) encoding against
`opj_compress -n 1` isolated defect 1 (SIZ/COD/QCD markers and packet-header
prefix were already byte-identical; only the MQ coefficient bytes diverged);
defect 2 surfaced once the entropy layer was conformant and any DWT level was
present.

## Tool versions

- `opj_compress` / `opj_decompress`: **OpenJPEG 2.5.4** (Ubuntu package
  `libopenjp2-tools`).

## Source images

Deterministic fixture generation

For the 64 × 64 gradient XOR floor(65535x / 64) with 3y. For the 61 × 47 image take the low 16 bits of 997x + 131y. Seed the 32 × 32 random image with 0xABCDEF12. Write binary P5 in row order with big-endian 16-bit words or bytes for 8-bit samples. For random pixels multiply the state by 6364136223846793005 and add 1442695040888963407 modulo 2⁶⁴, then take bits 33 through 48 (zero-based).

All PGMs are true 16-bit (maxval 65535). `opj_compress` writes `Ssiz = 0x0F`
(16-bit unsigned), which is exactly the single-component precision our decoder's
support matrix requires.

## Stream generation

```sh
# Default = reversible 5/3, lossless, single tile, LRCP, 1 layer.
opj_compress -i gradient-64x64.pgm -o gradient-64x64.j2k
opj_compress -i odd-61x47.pgm      -o odd-61x47.j2k
opj_compress -i random-32x32.pgm   -o random-32x32.j2k

# Non-default 32x32 code-blocks.
opj_compress -i random-32x32.pgm   -o random-32x32-cb32.j2k -b 32,32
```

Each was verified to round-trip losslessly through `opj_decompress` at
generation time.
