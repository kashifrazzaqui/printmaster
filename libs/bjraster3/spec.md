# `printmaster-bjraster3` Specification

## Purpose

Provide a fast, clean-room Rust implementation of Canon's native `BJRaster3` host-side print pipeline for the **Canon MAXIFY MB5150** (`MB5100 series`, model `470`), unlocking all 15 Canon media types, 1-bit fast pigment-black monochrome, 2-bit 3-level standard color, 4-bit 4-level fine/photo color, dynamic K-only band switching, customizable halftoning (Floyd-Steinberg error diffusion and 8x8 Bayer ordered dithering), and deterministic encode/decode verification.

## Public API

### Errors (`error`)
- `BjRasterError`: structured error enum (`InvalidDimensions`, `BufferLengthMismatch`, `UnsupportedMediaCombination`, `UnknownMedia`, `InvalidWireCommand`, `UnexpectedEof`, `InvalidPackBits`, `PageCountExceeded`).

### Media, Quality & Page Geometry (`modes`)
- `BjMediaType`: all 15 verified MB5150 Canon media types (`Plain`, `PhotoPlusGlossyII`, `PhotoProLuster`, `PhotoPlusSemiGloss`, `GlossyPhoto`, `MattePhoto`, `HighResPaper`, `Envelope`, `InkJetHagaki`, `Hagaki`, `HagakiK`, `InkJetHagakiA`, `HagakiKA`, `HagakiA`, `Label`), with exact verified `ESC(c)`, `ESC(l)`, and `ESC(w)` codes, duplex capability, and per-media color/ink tuning parameters.
- `BjQuality`: `Standard` (`ESC(c)` `0x02`) and `Fine` (`ESC(c)` `0x03`).
- `BjChannelSpec`: `Mono1Bit` (1ch `K`, 1-bit/2-level), `Cmyk2Bit` (4ch `CMYK`, 2-bit/3-level), `Cmyk4Bit` (4ch `CMYK`, 4-bit/4-level).
- `BjPageGeometry`: exact verified 46-byte `ESC ( p` Format 2 parameters from `cnb_4700.tbl` `(12, 1007 / 1033)` for every supported `PaperSize` (simplex & duplex).
- `BjPageMode`: resolved wire parameters (`ESC(d)`, `ESC(t)`, `ESC(c)`, `ESC(l)`, `ESC(u)`, `ESC(w)`, `ESC(p)`).

### Color Separation & Halftoning (`halftone`)
- `HalftoneAlgorithm`: `FloydSteinberg` (serpentine error diffusion — smooth gradients, zero banding) and `OrderedBayer8x8` (ultra-fast deterministic 8x8 Bayer threshold matrix — crisp text/CAD/draft speed).
- `ColorTuning`: clean-room per-media gamma, GCR/UCR black generation, and total ink limit controls (defaults tailored for pigment CMYK on Plain/Matte/Photo/Glossy).
- `QuantizedPlanes`: bit-packed MSB-first `C, M, Y, K` (or `K`-only) plane buffers at `1`, `2`, or `4` bits per pixel ready for 16-line `ESC ( F` banding.
- `separate_and_halftone(img: &RasterImage, spec: BjChannelSpec, mono: bool, algo: HalftoneAlgorithm, tuning: &ColorTuning) -> Result<QuantizedPlanes, BjRasterError>`

### PackBits & `ESC ( F` Band Codec (`packbits`)
- `BAND_HEIGHT: usize = 16` (`ESC ( J 01 00 10`).
- `encode_bj_packbits_line(row: &[u8], out: &mut Vec<u8>)`: Canon `cnbao467` line format (`0x00` + leading zero runs + PackBits active span + `0x80`, or `0x00 0x80` if blank).
- `decode_bj_packbits_line(data: &[u8], row_bytes: usize) -> Result<(Vec<u8>, usize), BjRasterError>`: exact inverse decoder with overflow protection.

### Wire Stream Encoder & Decoder (`wire`)
- `BjJobOptions { paper_size, media, quality, mono, duplex, halftone, tuning }`
- `encode_job(pages: &[RasterImage], opts: &BjJobOptions) -> Result<Vec<u8>, BjRasterError>`: builds the complete BJRaster3 payload (from `ESC [ K 02 00 00 0f` + `ESC ( b 01` through all pages with `ESC ( d/t/c/p/l/u/w/s/q/$/I/J/L/e/F` + `0x0C` to `ESC ( b 00` + `ESC @`). Designed to be sent directly after IVEC `StartJob` + `ModeShift(1)` and followed by IVEC `EndJob`.
- `DecodedBjCommand`, `DecodedBjPage`, `decode_job(stream: &[u8]) -> Result<Vec<DecodedBjPage>, BjRasterError>`: full parser/verifier that decodes every `ESC` command and reconstructs exact bit-packed CMYK/K raster planes for bit-exact verification.

## Dependencies
- `printmaster-pwg-raster`, `serde`, `thiserror`.
