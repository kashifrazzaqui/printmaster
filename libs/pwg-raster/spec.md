# `printmaster-pwg-raster` Specification

## Purpose

Provide a pure-Rust, dependency-minimal PWG Raster v2 (`PWG 5102.4` / Canon `tocnpwg`) binary encoder and lossless decoder, verified Canon MAXIFY MB5150 paper-size and media-type catalog, image fit/scale/rotate/grayscale transforms, and a deterministic 600 dpi synthetic calibration test page renderer.

This crate serves both directions of the PrintMaster architecture:
- **Encoding** pages into standalone 1-page PWG Raster v2 (`RaS2`) streams for Canon IVEC `SendData(format="PWGRaster")` printing (Phase 2).
- **Decoding** incoming multi-page PWG Raster v2 streams from macOS/iOS/Linux IPP Everywhere clients in the local Printer Application daemon (Phase 5).

## Public API

### Errors (`error`)
- `PwgError`: structured error enum (`InvalidMagic`, `TruncatedHeader`, `InvalidHeader`, `InvalidDimensions`, `BufferLengthMismatch`, `UnsupportedColorSpace`, `UnexpectedEof`, `InvalidPackBits`, `UnsupportedMediaCombination`, `UnknownPaperSize`, `UnknownMediaType`).

### Media & Paper Catalog (`media`)
- `PaperSize`: verified MB5150 paper sizes (including `A4`, `Letter`, `Legal`, `A5`, `A6`, `B5`, `Photo4x6`, `Photo5x7`, `Photo8x10`, `PhotoL`, `Photo2L`, `Hagaki`, `Executive`, `EnvelopeNo10`, `EnvelopeDl`, plus `from_name(&str)` supporting short CLI aliases and PWG wire names).
  - Exact 600 dpi simplex printable pixels (`printable_pixels_simplex()`), duplex printable pixels (`printable_pixels_duplex()`), page size in PostScript points (`page_size_points()`), simplex/duplex margins in `0.01 mm`, and IVEC wire token (`pwg_name()`).
- `MediaType`: all 12 verified MB5150 IVEC media types (`Plain`, `PhotoPaper`, `PhotoPlusGlossyII`, `PhotoPlusSemiGloss`, `HighResPaper`, `InkJetHagaki`, `Hagaki`, `GlossyPhoto`, `MattePhoto`, `PhotoProLuster`, `Envelope`, `Label`), with `pwg_name()`, `display_name()`, `supports_duplex()`, and `from_name(&str)`.
- `validate_media_combination(size: PaperSize, media: MediaType, duplex: bool) -> Result<(u32, u32), PwgError>`: enforces verified MB5150 hardware constraints (duplex allowed only on `Plain` + `A4`/`Letter`) and returns the exact 600 dpi `(width, height)` printable canvas size.

### PWG Raster v2 Header (`header`)
- `PWG_SYNC_MAGIC: [u8; 4] = *b"RaS2"`
- `PWG_HEADER_LEN: usize = 1796`
- `PwgColorSpace`: `Srgb = 19` (3 channels, 24 bpp), `Sgray = 18` (1 channel, 8 bpp).
- `PwgPrintQuality`: `Default = 0`, `Draft = 3`, `Normal = 4`, `High = 5`.
- `PwgPageHeader`: full big-endian PWG 5102.4 header matching macOS SDK `cups_page_header2_t` `offsetof()` layout:
  - `encode() -> Result<[u8; 1796], PwgError>`
  - `decode(buf: &[u8]) -> Result<Self, PwgError>`
  - `for_mb5150(size, media, color_space, quality, duplex, tumble) -> Result<Self, PwgError>`

### Modified PackBits Codec & Document Framing (`packbits`)
- `PwgPage { header: PwgPageHeader, pixels: Vec<u8> }`
- `encode_packbits_plane(pixels: &[u8], width: u32, height: u32, bpp: usize, out: &mut Vec<u8>) -> Result<(), PwgError>`
- `decode_packbits_plane(data: &[u8], width: u32, height: u32, bpp: usize) -> Result<(Vec<u8>, usize), PwgError>`
- `encode_single_page(header: &PwgPageHeader, pixels: &[u8]) -> Result<Vec<u8>, PwgError>`: emits `RaS2` + 1,796-byte header + PackBits compressed scanlines.
- `encode_document(pages: &[(&PwgPageHeader, &[u8])]) -> Result<Vec<u8>, PwgError>`: emits `RaS2` + N sequential PWG pages.
- `decode_document(stream: &[u8]) -> Result<Vec<PwgPage>, PwgError>`: parses `RaS2` + 1..N PWG pages losslessly (rejecting trailing garbage or malformed runs).

### Raster Image Transforms (`transform`)
- `RasterImage { width: u32, height: u32, color_space: PwgColorSpace, pixels: Vec<u8> }`
- `fit_to_canvas(src: &RasterImage, dst_w: u32, dst_h: u32) -> Result<RasterImage, PwgError>`: aspect-preserving fit centered on a white background using bilinear resampling (exact copy when already matching dimensions).
- `rotate_180(img: &RasterImage) -> RasterImage`: exact 180° rotation (reverses row order and horizontal pixel order) for duplex back/odd sides.
- `to_sgray(img: &RasterImage) -> RasterImage`: BT.709 luminance conversion (`sRGB` → `sGray`).
- `to_neutral_srgb(img: &RasterImage) -> RasterImage`: converts pixels to neutral grayscale encoded in 3-channel `sRGB` (matching Canon `tocnpwg` monochrome convention).
- `DuplexRotationPolicy`: `None`, `CanonIvecOddPages180` (matches `tocnpwg` long-edge duplex), `StandardIppEvenPages180` (matches PWG `rotated` sheet-back).

### Synthetic 600 DPI Test Page (`test_page`)
- `render_test_page(width: u32, height: u32, color_space: PwgColorSpace, page_number: u32, total_pages: u32) -> RasterImage`: renders a crisp calibration page with outer margin frame, 10 mm and 1 inch tick rulers, corner orientation markers, CMYK/RGB solid + stepped color bars, 16-step grayscale ramp, fine resolution grid, and diagonal hairlines (no font files required; compresses tightly with PackBits).

## Dependencies
- `serde`, `thiserror`.
