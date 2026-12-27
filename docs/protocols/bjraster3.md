# Canon BJRaster3 Wire Protocol Specification (MAXIFY MB5150)

> Verified directly from macOS Canon MB5100 series driver binaries (`Raster2CanonIJS`, `BJCommand2`, `cnbao467`, `BJEssential2`, `Resources.plist` model `470`) and plaintext sections 2 & 3 of `cnb_4700.tbl`.

---

## 1. End-to-End Job Framing (IVEC + BJRaster3)

On the MAXIFY MB5150 (`Tag (12, 1001)` feature `0x48 = 1`), `BJRaster3` binary data is carried inside an IVEC `StartJob` / `ModeShift(1)` / `EndJob` envelope over BJNP TCP `8611` (with BJNPe 64 KiB chunks) or USB Bulk OUT:

1. **IVEC `StartJob`** (`servicetype="print"`, `jobID`, `bidi="1"`, optional CDATA metadata).
2. **IVEC `VendorCmd` `ModeShift`** (`<vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>1</vcn:ijmode>`).
3. **BJRaster3 Job Start (`Raster2CanonIJS` `sub_100002f28`):**
   - `1b 5b 4b 02 00 00 0f` — `ESC [ K` enter standard BJRaster3 mode (`00 d1` is only for `CNIJLoyalCustomerPrintMode`).
   - `1b 28 62 01 00 01` — `ESC ( b` enable PackBits raster compression.
4. **Per Page (`p = 1..=N`, `sub_100003738` + `BJCommand2` `_CM3_SetNativeCommand` + `cnbao467`):**
   - `ESC ( d` — raster resolution (`600 × 600 dpi`: `02 58 02 58`).
   - `ESC ( t` — channel bit-depth & drop levels (15 bytes).
   - `ESC ( c` — color/mono flag, media code, and quality code (3 bytes).
   - `ESC ( p` — Format 2 page dimensions & margins (46 bytes, `len = 0x002e`).
   - `ESC ( l` — media load / cassette source & media byte (3 bytes: `38 <media_l> 00`).
   - `ESC ( u` — duplex mode (`00` simplex, `01` auto-duplex).
   - `ESC ( v` — page orientation/mode byte (`00`, emitted whenever `cnb_4700.tbl` `(12, 1001)` key `0x54 == 1`, verified required on MB5150).
   - `ESC ( w` — extended media ID (`0x00..0x2b`, matching IVEC `custom-media-type-canon-*` IDs).
   - `ESC ( s` — page continuation flag (`00` more pages follow, `01` final page).
   - `ESC ( q` — 1-based page counter (`01..=FF`, wrapping `0xFF -> 0x01`).
   - `ESC ( $` — duplex/page marker (`05 00 01 00 00 00 00` simplex; `09 00 01 00 02 00 00 00 00 00 02` duplex).
   - `ESC ( I 01 00 01` — select multi-raster mode 1.
   - `ESC ( J 01 00 10` — select 16 scanlines per `ESC ( F` block.
   - Repeated 16-line raster bands:
     - Optional `ESC ( e 02 00 <skip_hi> <skip_lo>` — skip `1..=32767` blank 16-line bands.
     - Optional `ESC ( L <n> 00 <planes...>` — select plane order (`"CMYK"` or `"K"`; emitted when active plane set changes).
     - Per active plane: `ESC ( F <len_le:u16> <16 PackBits scanlines>`.
   - `ESC ( e 02 00 00 01` — unconditional trailing 1-band advance emitted by `Raster2CanonIJS` (`0x100004a94`) right before Form Feed (required for live MB5150 page ejection).
   - `0x0C` — Form Feed (eject / end of page).
5. **BJRaster3 Job End (`sub_100004b34`):**
   - `1b 28 62 01 00 00` — `ESC ( b` disable PackBits compression.
   - `1b 40` — `ESC @` reset printer state.
6. **IVEC `EndJob`** (`servicetype="print"`, `jobID`).

All `ESC ( <cmd> <len_le:u16> <payload>` headers use a **little-endian `u16`** payload length; numeric values inside payloads (`ESC ( d`, `ESC ( p`, `ESC ( e`) are **big-endian**.

---

## 2. Verified MB5150 Media Codes & Channel Modes

Extracted from `cnb_4700.tbl` `(8, 2001)`, `(12, 1028)`, `cnbao467` (`0xc068`), and `Raster2CanonIJS` (`0x10003cb10`):

| Media Type | PPD ID | `ESC(c)` Media | `ESC(l)` Media | `ESC(w)` Media | Std Color (`ESC(t)`) | Fine Color (`ESC(t)`) | Std Mono (`ESC(t)`) |
|---|---:|---:|---:|---:|---|---|---|
| Plain Paper | `0` | `0x00` | `0x00` | `0x00` | 4ch 2-bit / 3-lvl | 4ch 4-bit / 4-lvl | 1ch K 1-bit / 2-lvl |
| Photo Paper Plus Glossy II | `50` | `0x1d` | `0x23` | `0x03` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Photo Paper Pro Luster | `63` | `0x25` | `0x28` | `0x11` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Photo Paper Plus Semi-gloss | `42` | `0x1a` | `0x1f` | `0x06` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Glossy Photo Paper | `68` | `0x05` | `0x05` | `0x0e` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Matte Photo Paper | `28` | `0x0a` | `0x10` | `0x0f` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| High Resolution Paper | `16` | `0x07` | `0x07` | `0x09` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Envelope | `8` | `0x08` | `0x08` | `0x12` | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl (`0x31`) |
| Ink Jet Hagaki | `27` | `0x0d` | `0x09` | `0x0b` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Hagaki | `7` | `0x08` | `0x09` | `0x0c` | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl (`0x31`) |
| Hagaki K | `54` | `0x05` | `0x05` | `0x0d` | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl | 4ch 4-bit / 4-lvl |
| Ink Jet Hagaki (A) | `70` | `0x08` | `0x09` | `0x24` | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl (`0x31`) |
| Hagaki K (A) | `71` | `0x08` | `0x09` | `0x26` | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl (`0x31`) |
| Hagaki (A) | `72` | `0x08` | `0x09` | `0x28` | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl | 4ch 2-bit / 3-lvl (`0x31`) |
| Label Paper | `80` | `0x27` | `0x2f` | `0x2b` | 4ch 2-bit / 3-lvl | 4ch 4-bit / 4-lvl | 1ch K 1-bit / 2-lvl |

### `ESC ( t` (15 bytes)
- **4ch 2-bit / 3-level:** `80 80 01 02 00 03 02 00 03 02 00 03 02 00 03`
- **4ch 4-bit / 4-level:** `80 80 01 04 00 04 04 00 04 04 00 04 04 00 04`
- **1ch K 1-bit / 2-level:** `80 00 01 01 00 02 00 00 00 00 00 00 00 00 00`

### `ESC ( c` (3 bytes)
- Byte 0: `0x30` (color) or `0x31` (monochrome / pigment-K emphasis; photo/matte/highres remain `0x30`).
- Byte 1: `ESC(c)` media code from the table above.
- Byte 2: `0x02` (Standard / Normal) or `0x03` (Fine / High).

---

## 3. `ESC ( p` Format 2 Page Geometry (46 Bytes, Big-Endian)

Verified from `BJCommand2` `_CM3_SetNativeCommand` (`0xa090..0xa208`) and `_SetMarginAndEscP_Format2` (`0x70f4`):

| Offset | Type | Field | A4 Simplex | A4 Duplex | Letter Simplex | Letter Duplex |
|---:|---|---|---:|---:|---:|---:|
| `0..2` | `u16` BE | `page_length_60dpi` | `683` | `678` | `642` | `637` |
| `2..4` | `u16` BE | `top_margin_60dpi` | `0` | `0` | `0` | `0` |
| `4..6` | `u16` BE | `page_width_60dpi` | `480` | `480` | `480` | `480` |
| `6..8` | `u16` BE | `left_margin_60dpi` | `0` | `0` | `7` | `7` |
| `8..12` | `u32` BE | `extended_flags` | `0` | `0` | `0` | `0` |
| `12..14` | `u16` BE | `area_unit_dpi` | `600` | `600` | `600` | `600` |
| `14..18` | `u32` BE | `area_left_px` | `80` | `80` | `151` | `151` |
| `18..22` | `u32` BE | `area_top_px` | `70` | `118` | `70` | `118` |
| `22..26` | `u32` BE | `area_width_px` | `4800` | `4800` | `4800` | `4800` |
| `26..30` | `u32` BE | `area_height_px` | `6827` | `6780` | `6412` | `6364` |
| `30..34` | `u32` BE | `reserved_right` | `0` | `0` | `0` | `0` |
| `34..38` | `u32` BE | `reserved_bottom` | `0` | `0` | `0` | `0` |
| `38..42` | `u32` BE | `paper_width_px` | `4961` | `4961` | `5100` | `5100` |
| `42..46` | `u32` BE | `paper_height_px` | `7016` | `7016` | `6600` | `6600` |

---

## 4. `ESC ( F` Multi-Raster Band & PackBits Format (`cnbao467`)

Verified from `cnbao467` (`sub_45dc`, `sub_4630`, `sub_5308`, `sub_5938`, `sub_5a70`, `sub_6a98`):

- Every MB5150 mode sets `pack_flag = 1` (MSB-first direct bit-packing — base-3 trit packing `sub_47b0` is **not** used on the MB5150):
  - **1-bit (2 levels `{0, 1}`):** 8 pixels/byte MSB-first (`(p0 << 7) | ... | p7`).
  - **2-bit (3 levels `{0, 1, 2}`):** 4 pixels/byte MSB-first (`(p0 << 6) | (p1 << 4) | (p2 << 2) | p3`).
  - **4-bit (4 levels `{0, 1, 2, 3}`):** 2 pixels/byte MSB-first (`(p0 << 4) | p1`).
- Raster lines are grouped into **16-line bands** (`ESC ( J 01 00 10`).
- Within each band:
  - If all active planes are zero, increment the skipped-band counter instead of emitting `ESC ( F`.
  - Before emitting a non-empty band, flush any accumulated skipped bands as `ESC ( e 02 00 <skip_hi> <skip_lo>` (max `0x7fff` per command).
  - In CMYK mode, if only plane `K` has ink in the band, `cnbao467` switches plane order to `ESC ( L 01 00 K` and emits only the `K` block; when any of `C`, `M`, `Y` has ink, it switches to `ESC ( L 04 00 C M Y K` and emits all 4 blocks in `C, M, Y, K` order.
- Each `ESC ( F <len_le:u16> <payload>` holds exactly **16 scanlines** for one color plane:
  - **Blank scanline:** 2 bytes: `0x00, 0x80`.
  - **Non-blank scanline:** `0x00` + TIFF/Canon PackBits encoding of leading zero bytes (`first_nz` bytes) + PackBits encoding of bytes `[first_nz..=last_nz]` + `0x80` (PackBits end-of-line marker; trailing zeros after `last_nz` are omitted).
  - **PackBits tokens (`sub_45dc` & `sub_4630`):**
    - `0x00..=0x7F` (`n = byte + 1`, `1..=128`): copy next `n` literal bytes.
    - `0x81..=0xFF` (`n = 257 - byte`, `2..=128`): repeat next 1 byte `n` times.
    - `0x80`: end of scanline.
