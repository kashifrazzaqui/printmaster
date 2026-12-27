# PrintMaster — Canon MAXIFY MB5150 Research & Architecture

A fast, open-source Rust driver, IPP Everywhere Printer Application, scanner client, and maintenance toolkit for the **Canon MAXIFY MB5150** (MB5100 series), built from direct hardware probing and clean reverse engineering of Canon's wire protocols.

## 1. Verified Live Hardware Baseline

Captured read-only on 2026-12-27 from the live MB5150 on LAN (`000000E46A90.local`, IPv4 `10.0.0.208`, IPv6 `fe80::5203:cfff:fee4:6a90`, MAC `50:03:cf:e4:6a:90`):

### 1.1 IEEE 1284 Device IDs

* **Printer (`BJNP` UDP 8611, `cmd=0x30`, and IPP `printer-device-id`):**
  ```text
  MFG:Canon;
  CMD:BJL,BJRaster3,BSCCe,NCCe,IVEC,IVECPLI,URF;
  SOJ:BJNP2,BJNPe,CHMP;
  MDL:MB5100 series;
  CLS:PRINTER;
  DES:Canon MB5100 series;
  VER:4.011;STA:10;FSI:04;HRI:D;
  MSI:DAT,E2,HFSF,JOFF,K21000700;
  PDR:4;PSE:AHLL23003;
  CID:CA_IVEC1TYPE4_IJP;
  URF:V1.4,CP1,PQ4-5,RS600,SRGB24,W8,OB9,OFU0,DM3,IS1;
  ```
* **Scanner (`BJNP` UDP 8612, `cmd=0x30`):**
  ```text
  MFG:Canon;CMD:MultiPass 2.1,IVEC;MDL:MB5100 series;CLS:IMAGE;
  DES:Canon MB5100 series;SOJ:BJNP2,BJNPe;
  ```

### 1.2 Open Services & Ports

| Service / Port | Protocol | Verified Observations |
|---|---|---|
| TCP `80` / `443` | HTTP / HTTPS (`KS_HTTP/1.0`), eSCL v2.5, Remote UI | Live; `/eSCL/ScannerCapabilities` & `/eSCL/ScannerStatus` return HTTP 200 XML |
| TCP `515` | LPD (`_printer._tcp`) | Open |
| TCP `631` | IPP 1.1 / 2.0 (`_ipp._tcp`, `_ipps._tcp`) | Live; `rp=ipp/print`, `rfo=ipp/faxout`, AirPrint 1.5, Mopria 1.2 |
| TCP `9100` | Raw PDL (`_pdl-datastream._tcp`) | Open |
| UDP `8611` | BJNP / BJNP2 / BJNPe Print (`_canon-bjnp1._tcp`) | Live; responded to discover (`0x01`), device ID (`0x30`), and status (`0x20` → 2,817-byte IVEC XML) |
| UDP `8612` | BJNP / BJNP2 / BJNPe Scan | Live; responded to discover (`0x01`) and device ID (`0x30`) |
| TCP `8611`–`8613` | BJNP TCP | **Closed at idle** (must verify via `canonijnetwork` RE whether BJNP2/BJNPe opens TCP dynamically on session start or routes jobs over TCP 8611 / HTTP / CHMP / 9100) |

### 1.3 Verified Gaps in Native IPP / AirPrint

Live `ipptool` (`Get-Printer-Attributes`, 59,388-byte response) confirmed why generic AirPrint is limited compared to Canon's protocol:

* **Resolution:** IPP advertises `600dpi` only (PPD exposes `300x300dpi` and `600x600dpi`; hardware supports up to 600×1200 dpi).
* **Quality:** IPP advertises `normal` and `high` only — **no `draft`** mode (Canon PPD has 5 levels: Super Fine, Fine, Normal(Fine), Normal, Draft).
* **Media types:** IPP advertises only 4 generic types (`stationery`, `photographic`, `envelope`, `labels`) vs. **15 Canon media types** in the PPD.
* **Color & halftoning:** No grayscale/dither/diffusion/brightness/gamma/color-balance tuning over IPP.
* **Maintenance & device settings:** None over IPP. Meanwhile, live BJNP `0x20` already returned rich IVEC + `BSCCe` telemetry (cartridge models `PGI-2500`, ink levels, printhead ID/type, `DSI` page counters, silent-mode schedule `21:00–07:00`, dry-wait level `2`, paper-abrasion toggle, feeder config).

### 1.4 Live eSCL v2.5 Scanning Capabilities

Verified directly from `GET /eSCL/ScannerCapabilities`:

* **Flatbed (`Platen`):** 75, 100, 150, 200, 300, 600, 1200 dpi; `RGB24` / `Grayscale8`; `image/jpeg` / `application/pdf`; max 2550×3508 (at 300 dpi units).
* **Single-Pass Duplex ADF (`AdfSimplexInputCaps` + `AdfDuplexInputCaps`):** 75, 100, 150, 200, 300, 600 dpi; `DetectPaperLoaded`; `Duplex`; 35-sheet reported feeder capacity in eSCL XML.
* **Controls:** Compression factor (`0..2`), `BackgroundReduction`, `SharpenSupport` (`0..1`).

---

## 2. Local Reverse-Engineering Setup & Staged Targets

### 2.1 Verified Toolchain

* **REA (`rea-agents` 7.2.0):** Configured at `~/.config/rea/rea.json` with both providers passing `rea doctor --json`:
  * **Kuna `1.1000`** (`~/.local/bin/kuna`, Apache-2.0) — fast primary decompiler on thin `arm64` Mach-O slices.
  * **Ghidra `12.2`** (`/opt/homebrew/opt/ghidra/libexec`, OpenJDK `25.0.5.1`) — secondary deep decompiler for complex struct/type recovery (use thin `x86_64` slices when avoiding Ghidra AArch64 switch bug `#10154`).
* **Packet analysis:** `tshark 5.0.1` (includes built-in `bjnp` dissector) + `tcpdump`.
* **Build toolchain:** Rust `1.93.1` / Cargo `1.93.1`, Clang, Python 3.

### 2.2 Staged Canon Driver Targets (gitignored under `.re/`)

All 18 Mach-O binaries from `/Library/Printers/Canon/BJPrinter/` are sliced into thin `arm64` and `x86_64` copies under `.re/targets/{arm64,x86_64}/`, alongside `.re/data/`:

| Target | Thin `arm64` Size | Investigation Priority & Role |
|---|---:|---|
| `canonijnetwork` | 95 KB | **P1:** BJNP / BJNP2 / BJNPe discovery, session handshake, job transport (answers why TCP 8611 is closed at idle) |
| `CIJUSBClassDriver2` / `3` | 71 KB each | **P1:** USB bulk/control framing, IEEE 1284 Device ID, IVEC/BJL readback |
| `Command2CanonIJ` | 350 KB | **P1:** IVEC XML maintenance & settings commands (cleaning, deep/system/roller/platen clean, nozzle check, power, silent mode, dry wait) |
| `BJStatus2` | 327 KB | **P1:** `BSCCe` status string parser (`BST`, `CIR`, `DSI`, `MSI`, `TNI`, errors, ink alerts) |
| `Raster2CanonIJS` | 314 KB | **P2:** Top-level CUPS raster filter orchestration (IVEC `StartJob`/`ModeShift`/`EndJob`, BJL hooks, calls into `BJEssential2` & `cnbao467`) |
| `cnbao467` | 87 KB | **P2:** CFPlugIn (`_BJOutputPlugInFactory`, ~87 functions) emitting `BJRaster3` wire stream |
| `BJCommand2` | 124 KB | **P2:** `_CommandComp2` command compression and `cnb_4700.tbl` table parser |
| `BJEssential2` | 692 KB | **P3:** 16-bit RGB → CMYK color balance, color separation, and halftoning (`_BJESProduce`, `_BJESRegisterHTEntity`) |
| `CIJPrinterMaintenance` / `CIJPrinterUtility` | 163 KB / 314 KB | **P3:** Maintenance flows, alignment, ink-level & page-count diagnostics |
| `cnb_4700.tbl` & `cnbaname.tbl` | 403 KB / 32 KB | **P2–P3:** Model 470 (MB5100) print-mode, resolution, media, and LUT database |

### 2.3 Open-Source Prior Art References

* **`endlessm/cnijfilter2`** (GPLv2 wrapper): Confirms `tocnpwg` + `tocanonij` wraps standard PWG Raster in IVEC XML (`StartJob` → `SetConfiguration` → per-page `SetPageConfiguration` + `SendData` → `EndJob`) for `canonmb5100`.
* **`cups-bjnp`** (`bitwiseworks/cups-bjnp-os2` + Wireshark `packet-bjnp.c`): Classic BJNP v1 framing reference.
* **`taktekhq/canon-ij-maint`** (MIT): Verified IVEC XML maintenance payloads (`Cleaning`, `TestPrint`).
* **Gutenprint** (`print-canon.c`, `canon-printers.h`): Open-source `BJRaster3` / Canon raster reference.

---

## 3. Target Rust Monorepo Architecture

```text
printmaster/
├── Cargo.toml                  # Cargo workspace (initialized in Phase 1)
├── DECISIONS.md                # Append-only architecture decision log
├── docs/
│   ├── research-and-architecture.md
│   └── protocols/              # Verified reverse-engineered wire specs (with REA evidence links)
│       ├── bjnp.md
│       ├── usb.md
│       ├── ivec-bjl.md
│       ├── pwg-ivec.md
│       └── bjraster3.md
├── libs/
│   ├── transport/              # Shared PrinterTransport trait + BJNP/BJNPe/CHMP + USB implementations
│   ├── ivec/                   # IVEC XML, BJL, BSCCe status/telemetry, maintenance & device settings
│   ├── pwg-raster/             # High-speed PWG Raster & Apple URF encoder/decoder + IVEC print pipeline
│   ├── bjraster3/              # Native BJRaster3 command encoder, compression, halftoning & media/mode tables
│   ├── escl/                   # eSCL v2.5 HTTP/XML scanner client (flatbed + single-pass duplex ADF)
│   └── ipp-server/             # IPP 2.0 / AirPrint / IPP Everywhere Printer Application + mDNS advertiser
└── apps/
    ├── printmasterd/           # Local Printer Application daemon + Web UI (status, maintenance, settings, scan)
    └── printmaster-cli/        # CLI for discovery, live status, printing, scanning, maintenance & wire debug
```

---

## 4. Phased Reverse-Engineering & Implementation Roadmap

1. **Phase 1 — Transport & Live Telemetry (`libs/transport`, `libs/ivec`):**
   * Reverse engineer `canonijnetwork` and `CIJUSBClassDriver2`/`3` with REA to document exact BJNP2/BJNPe/CHMP/USB framing, job submission port/handshake, and bidirectional readback.
   * Reverse engineer `BJStatus2` and `Command2CanonIJ` to decode every `BSCCe` field (`DSI` counters, ink/head codes, error codes), `GetCapability` XML, maintenance commands, and device settings (`MSI`).
   * Build `libs/transport` + `libs/ivec` + initial `printmaster-cli` (`discover`, `status`, `capabilities`, `maint`, `settings`) and verify read-only against the live MB5150.
2. **Phase 2 — Fast IVEC + PWG Raster Printing (`libs/pwg-raster`):**
   * Query live IVEC `GetCapability` from the MB5150 and verify every `SetConfiguration` / `SetPageConfiguration` / `SendData` parameter (media types, qualities, resolutions, duplex, grayscale).
   * Implement streaming, zero-copy PWG Raster encoding and IVEC print-job submission over both LAN and USB, verified end-to-end on real hardware.
3. **Phase 3 — Full `BJRaster3` Host-Raster Pipeline (`libs/bjraster3`):**
   * Reverse engineer `Raster2CanonIJS`, `cnbao467`, `BJCommand2`, `BJEssential2`, and `cnb_4700.tbl` with REA (Kuna + Ghidra) plus golden wire captures from Canon's local filter invoked offline.
   * Document exact `BJRaster3` packet headers, `ESC (` commands, compression, and mode parameters; implement a fast, parallel Rust color-separation + halftoning + `BJRaster3` encoder with byte-level golden tests.
4. **Phase 4 — eSCL Scanning (`libs/escl`):**
   * Implement flatbed + single-pass duplex ADF scanning over eSCL v2.5 (with USB fallback via `MultiPass 2.1`/IVEC if connected over USB), JPEG/PDF output, paper detection, and CLI/Web UI integration.
5. **Phase 5 — IPP Everywhere Printer Application & Web UI (`libs/ipp-server`, `apps/printmasterd`):**
   * Expose all MB5150 capabilities (draft/normal/high, 300/600/600×1200 modes, all 15 media types, duplex, live ink levels & alerts) as a fast local AirPrint / IPP Everywhere printer advertised via Bonjour/mDNS.
   * Ship a lightweight local Web UI for ink/page-counter telemetry, maintenance, silent-mode/dry-wait settings, and one-click duplex ADF scanning.
