# Canon IVEC + PWG Raster Print Protocol Specification (MAXIFY MB5150)

> Verified directly from live MB5150 CHMP `GetCapabilityResponse(servicetype="print")` (firmware `4.011`), live IPP `get-printer-attributes`, `endlessm/cnijfilter2` (`tocnpwg/src/main.c`, `tocanonij/src/main.c`, `ppd/canonmb5100.ppd`, decompiled `libcnbpcnclapicom2.so.5.0.0`), and macOS SDK `/usr/include/cups/raster.h` (`offsetof` verification).

---

## 1. IVEC Print Job Wire Sequence

An IVEC + PWG Raster print job streams over an open BJNP TCP `8611` session (with BJNPe 64 KiB chunks) or USB Bulk OUT pipe in this exact sequence:

1. **`StartJob`** (`servicetype="print"`, `jobID="00000001"`, `bidi="1"`, optional CDATA metadata).
   - If the printer returns `StartJobResponse` with a printer-assigned `<ivec:jobID>`, use that `jobID` in all subsequent XML frames.
2. **Optional `SetJobConfiguration`** (`mismatch_mode` = `none` or `auto`, optional `datetime` `YYYYMMDDHHMMSS`):
   ```xml
   <?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>SetJobConfiguration</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>{job_id}</ivec:jobID><ivec:mismatch_mode>none</ivec:mismatch_mode></ivec:param_set></ivec:contents></cmd>
   ```
3. **`SetConfiguration`** (`servicetype="print"`):
   ```xml
   <?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>SetConfiguration</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>{job_id}</ivec:jobID><ivec:papersize>{papersize}</ivec:papersize><ivec:papertype>{papertype}</ivec:papertype><ivec:borderlessprint>OFF</ivec:borderlessprint><ivec:printcolormode>{color|monochrome}</ivec:printcolormode><ivec:duplexprint>{ON|OFF}</ivec:duplexprint>[<ivec:stapleside>{longside|shortside}</ivec:stapleside>][<ivec:printquality>{auto|normal|best}</ivec:printquality>]</ivec:param_set></ivec:contents></cmd>
   ```
   - `<ivec:stapleside>` is included only when `<ivec:duplexprint>ON</ivec:duplexprint>`.
   - On the MB5150, `borderlessprint` is `OFF` for all IVEC media types, and `duplexprint=ON` is supported only for `papertype="stationery"` on `iso_a4_210x297mm` and `na_letter_8.5x11in`.
4. **Per Page (`p = 1..=N`):**
   - **`VendorCmd` `SetPageConfiguration`** (`vcn:nextpage` is `ON` when `p < N`, `OFF` on the final page):
     ```xml
     <?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/" xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>{job_id}</ivec:jobID><vcn:ijoperation>SetPageConfiguration</vcn:ijoperation><vcn:nextpage>{ON|OFF}</vcn:nextpage></ivec:param_set></ivec:contents></cmd>
     ```
   - **`SendData`** (`ivec:format` = `PWGRaster`, `JPEG`, or `JPEGPAGE`; `ivec:datasize` = exact byte length of the immediately following payload):
     ```xml
     <?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>SendData</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>{job_id}</ivec:jobID><ivec:format>PWGRaster</ivec:format><ivec:datasize>{byte_len}</ivec:datasize></ivec:param_set></ivec:contents></cmd>
     ```
   - **Raw 1-page PWG Raster v2 payload** (`datasize` bytes).
5. **`EndJob`** (`servicetype="print"`, `jobID`).

---

## 2. MB5150 Media Types & Printable Dimensions (600 dpi)

### 2.1 Verified Media Types (from `ivec-capability-print.xml` + `libcnbpcnclapicom2` `0x21c870`)

| Wire `papertype` Token | Human Media Name | Duplex |
|---|---|---|
| `stationery` | Plain Paper | Yes (`A4`, `Letter`) |
| `custom-media-type-canon-3` | Photo Paper Plus Glossy II | No |
| `custom-media-type-canon-6` | Photo Paper Plus Semi-gloss | No |
| `custom-media-type-canon-9` | High Resolution Paper | No |
| `custom-media-type-canon-11` | Ink Jet Hagaki | No |
| `custom-media-type-canon-12` | Hagaki | No |
| `custom-media-type-canon-14` | Glossy Photo Paper | No |
| `custom-media-type-canon-15` | Matte Photo Paper | No |
| `custom-media-type-canon-17` | Photo Paper Pro Luster | No |
| `custom-media-type-canon-18` | Envelope | No |
| `custom-media-type-canon-43` | Label Paper | No |
| `photographic` | Photo Paper | No |

### 2.2 Common MB5150 Paper Sizes (600 dpi Printable Pixels & Margins in 0.01 mm)

| Wire `papersize` Token | Page Size (pt) | Simplex Pixels (`W×H`) | Duplex Pixels (`W×H`) | Simplex Margins (`T,L,B,R` 0.01mm) |
|---|---:|---:|---:|---|
| `iso_a4_210x297mm` | `595×842` | `4800×6826` | `4800×6779` | `300, 340, 500, 340` |
| `na_letter_8.5x11in` | `612×792` | `4800×6411` | `4800×6363` | `300, 640, 500, 630` |
| `na_legal_8.5x14in` | `612×1008` | `4800×8211` | — | `300, 640, 500, 630` |
| `iso_a5_148x210mm` | `420×595` | `3335×4771` | — | `300, 340, 500, 340` |
| `iso_a6_105x148mm` | `298×420` | `2319×3307` | — | `300, 340, 500, 340` |
| `jis_b5_182x257mm` | `516×729` | `4138×5881` | — | `300, 340, 500, 340` |
| `na_index-4x6_4x6in` | `288×432` | `2239×3411` | — | `300, 340, 500, 340` |
| `na_5x7_5x7in` | `360×504` | `2839×4011` | — | `300, 340, 500, 340` |
| `na_number-10_4.125x9.5in` | `297×684` | `2210×5100` | — | `1270, 560, 1270, 560` |
| `iso_dl_110x220mm` | `312×624` | `2333×4596` | — | `1270, 560, 1270, 560` |

---

## 3. PWG Raster v2 Binary Format (PWG 5102.4 + Canon `tocnpwg`)

Each IVEC `SendData(PWGRaster)` payload is a complete standalone 1-page PWG Raster v2 stream:

### 3.1 File Sync Word (4 Bytes)
Big-endian `0x52615332` (`b"RaS2"`).

### 3.2 Page Header (1,796 Bytes, Big-Endian)

Verified via C `offsetof(cups_page_header2_t, ...)` against macOS SDK `cups/raster.h`:

| Byte Offset | Size | Field | Value for MB5150 |
|---:|---:|---|---|
| `0` | 64 | `MediaClass` | `"PwgRaster\0..."` |
| `64` | 64 | `MediaColor` | ASCII or zeros |
| `128` | 64 | `MediaType` | ASCII or zeros |
| `192` | 64 | `OutputType` | ASCII or zeros |
| `268` | 4 | `CutMedia` | `0` |
| `272` | 4 | `Duplex` | `0` (simplex) or `1` (duplex) |
| `276` | 8 | `HWResolution[2]` | `[600, 600]` (`u32` BE × 2) |
| `284` | 16 | `ImagingBoundingBox[4]` | `[left, bottom, right, top]` in points (`u32` BE × 4) |
| `340` | 4 | `NumCopies` | `1` |
| `344` | 4 | `Orientation` | `0` |
| `352` | 8 | `PageSize[2]` | `[width_pt, height_pt]` (`u32` BE × 2) |
| `368` | 4 | `Tumble` | `0` (long-edge) or `1` (short-edge) |
| `372` | 4 | `cupsWidth` | Printable pixel width (e.g. `4800`) |
| `376` | 4 | `cupsHeight` | Printable pixel height (e.g. `6826`) |
| `384` | 4 | `cupsBitsPerColor` | `8` |
| `388` | 4 | `cupsBitsPerPixel` | `24` (`sRGB`) or `8` (`sGray`) |
| `392` | 4 | `cupsBytesPerLine` | `cupsWidth * cupsNumColors` |
| `396` | 4 | `cupsColorOrder` | `0` (`CUPS_ORDER_CHUNKED`) |
| `400` | 4 | `cupsColorSpace` | `19` (`sRGB`) or `18` (`sGray` / `CUPS_CSPACE_SW`) |
| `420` | 4 | `cupsNumColors` | `3` (`sRGB`) or `1` (`sGray`) |
| `452` | 64 | `cupsInteger[16]` | `[0]=TotalPageCount(1)`, `[1]=CrossFeedTransform(1)`, `[2]=FeedTransform(1)`, `[3..7]=ImageBox(px)`, `[7]=0x00ffffff`, `[8]=PrintQuality(0\|3\|4\|5)` |
| `1668` | 64 | `cupsRenderingIntent` | Optional ASCII (`perceptual`, etc.) |
| `1732` | 64 | `cupsPageSizeName` | Optional ASCII (`iso_a4_210x297mm`, etc.) |

### 3.3 Modified PackBits Scanline Compression

For every group of `1..=256` consecutive identical scanlines:
1. Emit 1 byte: `row_repeat_count - 1` (`0x00` = 1 row, `0xFF` = 256 rows).
2. Encode the scanline pixel-by-pixel (`bpp` = 3 bytes for `sRGB`, 1 byte for `sGray`):
   - **Repeating pixel run** (`count` in `2..=128`, or a single trailing pixel `count == 1`): emit `(count - 1) as u8` (`0x00..=0x7F`), followed by 1 pixel (`bpp` bytes).
   - **Literal non-repeating pixel run** (`count` in `2..=128`): emit `(257 - count) as u8` (`0x81..=0xFF`), followed by `count * bpp` raw pixel bytes.

### 3.4 Duplex Orientation

- Live MB5150 IPP advertises `pwg-raster-document-sheet-back = rotated`.
- In Canon's `tocnpwg` IVEC pipeline, `longside` duplex (`DuplexNoTumble`) rotates odd pages (`1, 3, ...`) by 180° (horizontal pixel mirror + vertical row reversal) and leaves `shortside` duplex (`DuplexTumble`) unrotated. Note: standard IPP PWG Raster rotates even (back) pages by 180° for `rotated` long-edge duplex; both produce the same relative 180° flip between front and back, with `tocnpwg`'s convention matching Canon's cassette exit orientation.
