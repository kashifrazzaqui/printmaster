# Decisions

## 2026-12-27 — Target Protocol Scope: Full Canon Stack (IVEC + PWG Raster + BJRaster3 + eSCL)
**Decided by:** User  
**Chosen:** Reverse engineer and implement the full Canon MAXIFY MB5150 stack: BJNP/BJNP2/BJNPe + USB transports, IVEC XML + BJL + BSCCe control/status/maintenance, IVEC + PWG Raster printing, host-side BJRaster3 rendering (`cnbao467`, `BJEssential2`, `BJCommand2`, `cnb_4700.tbl`), and eSCL v2.5 scanning.  
**Alternatives:** (1) Layered IVEC+PWG only; (2) Standard IPP/AirPrint + eSCL with IVEC maintenance only.  
**Why:** Live `ipptool` probing proved the printer's native IPP/AirPrint endpoint omits 300 dpi, draft print quality, 11 of 15 Canon media types, halftoning/color tuning, and all maintenance/device settings. Covering both IVEC+PWG and full BJRaster3 delivers maximum speed, print quality, and feature completeness.  
**Trade-offs:** Higher reverse-engineering effort (especially `BJEssential2` color/halftone pipelines and `cnb_4700.tbl` lookup tables), mitigated by building transport + IVEC + PWG Raster first so printing works early while BJRaster3 is decoded cleanly.  
**Revisit if:** Live testing shows IVEC+PWG exposes every required resolution/quality/media mode at full hardware speed without needing host-side BJRaster3.

---

## 2026-12-27 — Driver Integration Model: Shared Core + IPP Everywhere Printer Application + CLI/Web UI
**Decided by:** User  
**Chosen:** Build modular Rust core libraries wrapped by a local IPP 2.0 / AirPrint Printer Application daemon (`printmasterd`), plus a CLI (`printmaster`) and Web UI for maintenance, device settings, ink/head telemetry, and eSCL scanning.  
**Alternatives:** (1) Traditional macOS CUPS filter + backend + PPD; (2) Both IPP Printer Application and legacy CUPS filter/PPD.  
**Why:** Apple has deprecated traditional PPD-based CUPS drivers on macOS. An IPP Everywhere Printer Application exposes full capabilities (draft/normal/high quality, resolutions, all Canon media types, duplex, ink levels) natively in the macOS Print dialog without deprecated PPDs, and also works seamlessly from iOS, Linux, and Windows.  
**Trade-offs:** Standard macOS Print dialog only shows standard IPP attributes; Canon-specific maintenance, silent-mode schedules, dry-wait tuning, and scanning live in the companion CLI and Web UI.  
**Revisit if:** A critical print option cannot be mapped cleanly to standard IPP/AirPrint attributes and requires a native CUPS PPD/PDE.

---

## 2026-12-27 — Primary Implementation Language: Rust
**Decided by:** User  
**Chosen:** Rust (`rustc 1.93.1` / Cargo workspace with `/libs/*` packages), with Python used only for ad-hoc reverse-engineering probes and capture scripts.  
**Alternatives:** (1) Go; (2) C / C++ with OpenPrinting PAPPL.  
**Why:** High-DPI rasterization, color separation, halftoning, and PackBits/BJRaster3 compression benefit from zero-GC predictable performance and SIMD/parallelism; binary protocol and LUT parsing benefit from Rust's memory safety and strong type system; Cargo workspaces fit the modular `/libs` monorepo layout cleanly.  
**Trade-offs:** We implement or select Rust crates for IPP 2.0 server and mDNS rather than linking OpenPrinting's C PAPPL library directly. External crate candidates will be compared before adding dependencies.  
**Revisit if:** Rust IPP/mDNS crates prove insufficient for Apple AirPrint certification quirks and wrapping PAPPL via FFI becomes clearly cleaner.

---

## 2026-12-27 — Reverse-Engineering Toolchain: REA 7.2.0 + Kuna 1.1000 + Ghidra 12.2 + tshark 5.0.1
**Decided by:** User  
**Chosen:** Use `rea-agents` 7.2.0 CLI backed by both Kuna 1.1000 (fast primary headless Rust decompiler on thin `arm64` Mach-O slices) and Ghidra 12.2 with OpenJDK 25 (deep type/struct fallback, using thin `x86_64` slices when avoiding Ghidra's AArch64 switch bug `#10154`), plus `tshark` 5.0.1 (built-in `bjnp` dissector). All staged Canon binaries, LUTs, and packet captures stay under gitignored `.re/`.  
**Alternatives:** (1) Kuna only; (2) Ghidra only; (3) Hopper Disassembler (commercial/demo GUI).  
**Why:** Combining Kuna and Ghidra gives instant interactive iteration on Canon's compact (71 KB–691 KB) Mach-O binaries while retaining Ghidra's full type recovery and cross-checking when needed, with zero licensing/GUI friction.  
**Trade-offs:** Kuna requires thin Mach-O slices (handled automatically by extracting both `arm64` and `x86_64` slices into `.re/targets/`).  
**Revisit if:** Heavy Objective-C runtime analysis in `CanonIJPrinterUtility` or `CanonIJPDE` makes Hopper noticeably faster than Kuna + Ghidra + `otool -ov`.

---

## 2026-12-27 — Phase 1 Rust Core Dependencies & Sync Transport Model
**Decided by:** Agent  
**Chosen:**
1. **Sync I/O in `libs/transport`** (`std::net` with explicit timeouts + `nusb` blocking wait) rather than coupling core protocol crates to `tokio`.
2. **USB:** `nusb 0.2` (`Apache-2.0 OR MIT`) over `rusb 0.9` (`MIT`, C `libusb` wrapper).
3. **Network interfaces:** `if-addrs 0.16` (`MIT OR BSD-3-Clause`) over `network-interface 2.0` (`MIT OR Apache-2.0`).
4. **XML parsing:** `roxmltree 0.21` (`MIT OR Apache-2.0`) for namespace-aware IVEC response parsing plus a small tested escaping builder for IVEC requests, over `quick-xml 0.43` (`MIT`).
5. **CLI & Errors & JSON:** `clap 4` (`derive`), `thiserror 2` (libraries), `anyhow 1` (CLI binary), `serde 1` + `serde_json 1` (`--json` output).

**Alternatives:** `tokio`-everywhere async transport; `rusb` (C `libusb`); `network-interface`; `quick-xml` streaming reader/writer; `lexopt` / `argh` minimal CLI parsers.  
**Why:**
- Physical printers allow one exclusive job/maintenance session at a time, so synchronous sockets and USB transfers with explicit bounded deadlines keep `libs/transport` simple, deterministic, and runtime-independent (`printmasterd` will offload blocking sessions via `spawn_blocking`).
- `nusb` is pure Rust, actively maintained (updated Dec 2026), and speaks macOS IOKit / Linux usbfs / Windows WinUSB directly without C `libusb` build/linking issues.
- `if-addrs` is widely deployed (43M+ downloads) and directly returns IPv4 broadcast addresses needed for BJNP subnet discovery.
- `roxmltree` handles nested XML namespaces (`ivec:`, `vcn:`, `cijn:`), attributes (`physicalinputbin`), and CDATA blocks (`BSCCe`) ergonomically in zero-unsafe Rust for 1–12 KiB documents.
- `clap` + `thiserror` + `serde_json` are standard, actively maintained dual-licensed ecosystem crates.

**Trade-offs:**
- `nusb` is `0.2.x` (pre-1.0), so minor API updates may occur compared to `rusb`'s static `libusb` C bindings.
- Sync I/O uses one OS thread per active session or discovery sweep rather than multiplexing onto an async reactor.
- Using `roxmltree` + manual escaping means switching to `quick-xml` if we ever need streaming multi-megabyte XML parsing.
- `clap` adds compile time compared to `lexopt`.

**Revisit if:** `nusb` hits macOS IOKit Printer Class driver-seize quirks (requiring `libusb` detach behavior), or Phase 4/5 needs native async streaming inside `libs/transport`.

---

## 2026-12-27 — Phase 2 Image Decoding Dependency & Pure Core `libs/pwg-raster`
**Decided by:** Agent  
**Chosen:**
1. Keep `libs/pwg-raster` free of image-format decoders (only `serde` + `thiserror`), implementing PWG Raster v2 header/PackBits encode+decode, MB5150 media tables, aspect-fit scaling, 180° duplex rotation, RGB→sGray conversion, and synthetic 600 dpi test page generation in pure Rust.
2. Add `image 0.25` (`MIT OR Apache-2.0`, `default-features = false, features = ["png", "jpeg", "bmp"]`) in `apps/printmaster-cli` for decoding user-supplied image files before handing raw RGB8 buffers to `libs/pwg-raster`.

**Alternatives:**
- Direct format crates (`png 0.18` `MIT OR Apache-2.0` + `zune-jpeg 0.5` `MIT OR Apache-2.0 OR Zlib` + custom BMP parser + custom Lanczos/Catmull-Rom resizer).
- Putting `image` directly inside `libs/pwg-raster` as a mandatory dependency.

**Why:**
- Keeping `libs/pwg-raster` dependency-minimal makes it clean and fast to compile for both the CLI and the Phase 5 IPP Everywhere server (`printmasterd`), which receives PWG Raster streams directly from macOS/CUPS without needing PNG/JPEG decoding.
- In `apps/printmaster-cli`, `image 0.25` with selective features (`png`, `jpeg`, `bmp`) is pure Rust, mature (315M+ downloads, actively maintained in 2026), uses `zune-jpeg` under the hood for fast JPEG decoding, handles RGBA alpha compositing and ICC/color-type normalization uniformly, and avoids maintaining separate glue code per image format.

**Trade-offs:**
- `image 0.25` pulls in `png`, `zune-jpeg`, and `flate2` into the CLI binary and adds modest compile time compared to supporting only raw `.pwg` input.
- High-quality downscaling/upscaling in `libs/pwg-raster` uses our own tested bilinear/area filter so scaling stays deterministic and available without the `image` crate.

**Revisit if:** `printmaster print` later adds direct PDF rendering (e.g., via `pdfium-render` or `hayro`) or needs CMYK TIFF/WebP support.

---

## 2026-12-27 — Phase 4 eSCL HTTP Client Dependency (`ureq 3.6`)
**Decided by:** Agent  
**Chosen:** Use `ureq 3.6` (`MIT OR Apache-2.0`, `default-features = false` — pure-Rust sync HTTP/1.1 without TLS/async overhead) inside `libs/escl` alongside the workspace's existing `roxmltree 0.21` for XML parsing.  
**Alternatives:** (1) `reqwest 0.13` (`MIT OR Apache-2.0`, `blocking` feature); (2) Extending our custom `std::net` HTTP/1.1 code from `libs/transport/src/chmp.rs`.  
**Why:**
- Live probing of `10.0.0.208` verified that Canon MB5150 firmware `4.011` serves eSCL v2.5 directly over plain HTTP port `80` (`ScannerCapabilities` 9,197 B, `ScannerStatus` 495 B) while rejecting modern TLS handshakes on port `443`.
- `ureq 3.6` with `default-features = false` matches our synchronous transport architecture (`DECISIONS.md` Phase 1), forbids `unsafe`, avoids pulling `tokio` + `hyper` + `aws-lc-rs`, supports streaming `Read` responses (essential for multi-megabyte 1200 dpi scans), handles RFC 9112 chunked/content-length framing, headers (`Location`, `Content-Type`), and non-2xx inspection (`404`/`409`/`503`) cleanly, and has an optional `rustls` feature if future printer models require HTTPS.
- `reqwest` pulls in an entire async runtime (`tokio`/`hyper`/`tower`) even in blocking mode.
- Hand-rolling a second HTTP/1.1 client for eSCL would duplicate redirect/status/chunked/streaming logic when `ureq` solves it cleanly with minimal dependencies.

**Trade-offs:**
- Adds `ureq` (and its lightweight `http` / `ureq-proto` crates) to `Cargo.lock`.
- HTTPS support is off by default (`default-features = false`) because the MB5150 rejects modern TLS on port `443`; enabling TLS later requires turning on `ureq/rustls` (or `native-tls` for legacy servers).

**Revisit if:** Another Canon model requires HTTPS eSCL with legacy TLS ciphers, or Phase 5 consolidates all HTTP clients behind one shared transport.

---

## 2026-12-27 — Phase 5 IPP 2.0 Server, HTTP Server (`axum`), and mDNS-SD (`mdns-sd`)
**Decided by:** Agent  
**Chosen:**
1. **IPP 2.0 binary codec & printer engine (`libs/ipp-server`):** Pure-Rust RFC 8010/8011 implementation inside our workspace (`serde` + `thiserror` only) supporting full `1setOf` multi-value attributes, `resolution`, `rangeOfInteger`, and nested `begCollection`/`memberAttrName`/`endCollection` (required for IPP Everywhere / AirPrint `media-col-default` / `media-col-ready` / `media-col-database`).
2. **HTTP Server (`apps/printmasterd`):** `axum 0.8` (`MIT`) + `tokio 1` (`MIT`, minimal `rt-multi-thread`, `macros`, `net`, `signal` features).
3. **mDNS-SD / Bonjour (`apps/printmasterd`):** `mdns-sd 0.23` (`Apache-2.0 OR MIT`, `default-features = false` pure Rust) advertising `_ipp._tcp` (with `_universal._sub._ipp._tcp` AirPrint subtype) and optional `--no-mdns` flag for isolated testing.

**Alternatives:**
- `ipp 8.0` (`MIT/Apache-2.0`) or `ipp-printer-app 0.10` for IPP server framing.
- `tiny_http 0.12` (`MIT OR Apache-2.0`) for synchronous HTTP serving.
- `zeroconf 0.18` (C Bonjour/Avahi FFI bindings) for mDNS advertisement.

**Why:**
- `ipp 8.0` is primarily an IPP client library; implementing RFC 8010/8011 directly in `libs/ipp-server` is compact (~700 lines), zero-unsafe, gives exact control over IPP Everywhere / AirPrint collection attributes and status codes, and is verified live against Apple's `/usr/bin/ipptool`.
- `axum 0.8` + `tokio 1` cleanly serves chunked `application/ipp` print uploads alongside our companion REST JSON API and static Web UI, while isolating blocking BJNP/CHMP/eSCL hardware I/O in `tokio::task::spawn_blocking`.
- `mdns-sd 0.23` is pure Rust, dual-licensed `Apache-2.0 OR MIT`, supports DNS-SD subtypes and TXT records directly, and avoids C/FFI Bonjour SDK build issues (`zeroconf` lacks clear license metadata and requires C bindings).

**Trade-offs:**
- `axum` + `tokio` increases `printmasterd` compile time relative to `tiny_http`, though all core protocol libraries (`/libs/*`) remain runtime-independent and fast to compile.
- Maintaining our own RFC 8010 codec means we own edge-case compatibility (mitigated by strict round-trip unit tests and real `ipptool` validation).

**Revisit if:** macOS AirPrint requires TLS/IPPS (`_ipps._tcp`) with a locally trusted certificate or `dns-sd` native daemon registration on systems where UDP 5353 port sharing is restricted.

---


## 2026-12-27 — Raw TCP 9100 Primary Print Transport & IVEC+PWG Default in `printmasterd`
**Decided by:** Agent  
**Chosen:**
1. Add `RawTcpSession` (TCP port `9100`) to `libs/transport` and use it as the primary LAN print stream transport for `printmasterd` and `printmaster print`, falling back to `BjnpSession` (now capped at 16 KiB with adaptive step-down to 4 KiB on `accepted == 0` and 120s write timeout) when port `9100` is unreachable.
2. Default `printmasterd` and `justfile` to `--protocol pwg` (IVEC + PWG Raster v2), keeping `--protocol bjraster3` selectable.

**Alternatives:** Keep BJNP `8611` as the sole LAN print transport; keep `bjraster3` as default while debugging its remaining page-eject sequence.  
**Why:** Live hardware diagnostics against the Canon MAXIFY MB5150 (`10.0.0.208`, FW `4.011`) proved that: (a) BJNP `0x0151` advertises `65536` bytes, but `0x0121` permanently returns `bytes_accepted = 0` on 65,536-byte frames and stalls on a 160 KiB receive FIFO; (b) Raw TCP port `9100` accepts the identical IVEC + PWG Raster stream at full speed (370 KiB transferred in 3.37s, cleanly transitioning `DJS=LD -> PR -> EJ -> idle`) and physically printed `graph-paper-big.pdf` on the first run; (c) IVEC + PWG Raster uses the printer's factory pigment color calibration and duplex engine reliably today while `BJRaster3` page-trigger tuning is finalized separately.  
**Trade-offs:** Raw TCP `9100` is unidirectional (live status/ink telemetry continues out-of-band via BJNP UDP `0x0120` and eSCL HTTP `80`); maintenance/BJL commands still run over BJNP/CHMP.  
**Revisit if:** Another Canon MAXIFY model disables TCP port `9100` (handled automatically by the BJNP fallback) or `BJRaster3` live hardware page output is verified and benchmarked faster than IVEC+PWG.

---


## 2026-12-27 — Lossless Performance Fast Paths: Zero-Copy PWG, 8-Bit `sGray`, Raw `JPEG`, and Pipelined Streaming
**Decided by:** User  
**Chosen:**
1. Enable zero-copy PWG Raster passthrough (`split_pwg_pages` + `reframe_raw_pwg_page`) whenever incoming CUPS PWG geometry, color space, and rotation already match target MB5150 dimensions; fall back to zero-clone owned transforms (`into_fitted`, `into_sgray`, `into_srgb`, `into_rotated_180`) and multi-core `std::thread::scope` PackBits/scaling when transformation is required.
2. Emit native 8-bit `sGray` (`cupsColorSpace = 18`) for monochrome IVEC `SendData(PWGRaster)` jobs in `printmasterd` (live-verified on MB5150 FW `4.011`: `6,430 B`, `DJS=LD -> PR -> EJ -> idle` in 7s, 3× less RAM and wire bandwidth than Canon `tocnpwg`'s forced 24-bit neutral sRGB).
3. Pass baseline simplex color `image/jpeg` payloads directly via IVEC `SendData(JPEG)` (live-verified on MB5150 FW `4.011`: `12,252 B`, `DJS=PR -> EJ -> idle` in 3s), falling back cleanly to PWG Raster for progressive JPEGs, monochrome, duplex, or payloads > 12 MiB.
4. Stream multi-page jobs page-by-page over TCP `9100` with a bounded 2-page channel (`stream_ivec_pages`) so page `N+1` encodes while page `N` transmits, and fire asynchronous `PowerOn(ModeA)` on IPP `Create-Job` if the printer is asleep.

**Alternatives:** Keep full-document decode/clone/re-encode buffering; add `rayon` crate for parallelism; always send 24-bit neutral `sRGB` matching `tocnpwg`.  
**Why:** Live hardware verification on FW `4.011` confirmed native `sGray` and baseline `JPEG` acceptance; `std::thread::scope` gives multi-core scaling with zero new crate dependencies and bit-for-bit identical PackBits output.  
**Trade-offs:** Progressive JPEGs or JPEGs needing monochrome/duplex rotation still decode through the fast owned PWG path; `sGray` is validated on MB5150 FW `4.011` (older Canon models could require an override flag if ever targeted).  
**Revisit if:** Future Canon firmware rejects `sGray` or `SendData(JPEG)` on specific specialty photo paper types.

---


## 2026-12-27 — Smart Scan Pipeline (`libs/scan-pipeline`): Pure-Rust Lossless PDF + Native macOS Vision OCR
**Decided by:** User  
**Chosen:** Build `libs/scan-pipeline` with zero new external crates (reusing workspace `image 0.25`, `serde`, `serde_json`, `thiserror`), implementing blank-page detection, coarse-to-fine projection-profile auto-deskew, contrast cleanup, pure-Rust PDF 1.4 lossless `/DCTDecode` JPEG assembly with invisible selectable text layer (`3 Tr`), and offline macOS Apple Vision OCR (`VNRecognizeTextRequest`) via a cached compiled Swift helper (`~/Library/Caches/PrintMaster/vision-ocr-v1`) with bounded timeouts and graceful degradation.  
**Alternatives:** (1) `lopdf` / `printpdf` + Tesseract (`leptess` / `tesseract` CLI) / OCRmyPDF (Python); (2) `pdf-writer` (`MIT OR Apache-2.0`) + CoreGraphics Objective-C FFI bindings.  
**Why:** Pulling raw scanner JPEGs over eSCL lets us embed unmodified pages verbatim into `/DCTDecode` PDF XObjects with zero generation loss, and Apple's built-in Vision framework runs fast offline OCR on Apple Silicon with zero Homebrew/Tesseract/Python dependencies. Writing our minimal PDF 1.4 writer (~200 lines) avoids heavy font/PDF-editing crates while guaranteeing clean xref tables and accurate Vision bounding-box text alignment.  
**Trade-offs:** Standard PDF Type 1 `/Helvetica` `/WinAnsiEncoding` handles ASCII and Latin-1 searchable text cleanly; non-Latin scripts (CJK/Arabic) would later require embedding a CID/TrueType font or UTF-16BE ToUnicode CMap. Non-macOS hosts degrade gracefully (`OcrStatus::Unavailable`) while still producing merged blank-filtered PDFs.  
**Revisit if:** Full Unicode (CJK/Cyrillic/Arabic) searchable PDF text layers or Linux/Windows offline OCR backends are needed.

---

## 2026-12-27 — Phase 4: Hold/Preview Queue, Booklet Imposition, History JSONL/Metrics, and Cassette Registration Scope
**Decided by:** Agent  
**Chosen:**
1. Implement saddle-stitch folded booklet imposition (`libs/pwg-raster/src/booklet.rs`), subsampled CMYK ink coverage & cost estimation (`libs/pwg-raster/src/coverage.rs`), Hold/Preview-Before-Print queue (`libs/ipp-server` + `apps/printmasterd`), and append-only `history.jsonl` + Prometheus `GET /metrics` (`apps/printmasterd/src/history.rs`) with zero new external crates.
2. Expose live Cassette 1 (`inputbin_p1`) size/type readback, verified tray/sensor controls (`SETPPFEEDER`, `PSDETECTION`, `PREVENTWFEED`, `PREVENTPAPERJAM`), and a direct link to the printer's Remote UI (`http://<printer_ip>/`), rather than implementing an unverified cassette-write RPC.

**Alternatives:** (1) Add `base64` / `prometheus-client` / `sqlite` crates; (2) guess or stub an unverified IVEC `SetBinInfo` write RPC for Cassette 1.  
**Why:** Static inspection of Canon's macOS binaries (`CanonIJPrinterUtility`, `CIJPrinterUtility`, `Command2CanonIJ`, `Raster2CanonIJS`), Linux driver (`libcnbpcnclapicom2.so.5.0.0`), IPP `operations-supported`, and live CHMP probes on FW `4.011` confirmed that:
- Canon's desktop `PaperAllocation` (`_IJUtilsSetPaperAllocationSettingsWithDeviceURI`) only writes to local macOS `CFPreferences`.
- `CLSS_MakeCommand_SetConfigurationDevice` only supports `<vcn:selfPLIagreement>` (verified live: `SetConfiguration(device)` returns `OK` for `selfPLIagreement` and `204 No Content` / no-op for `currentpapersize` or `bininfo`).
- IPP on port `631` does not advertise `Set-Printer-Attributes`, and Canon's Remote UI has `g_password_enable=1`.
Refusing to stub an unverified write control upholds our strict hardware-verification and no-fake-controls invariant. Append-only JSONL (`history.jsonl`) is human-inspectable, crash-safe for single-daemon writes, and avoids SQLite dependency bloat.  
**Trade-offs:** Changing the cassette's registered paper size/type still happens on the MB5150's front LCD or authenticated Remote UI; PrintMaster reads back the live cassette state automatically and exposes all verified tray/sensor BJL controls.  
**Revisit if:** A real wire capture of Canon's mobile app (`Canon PRINT`) reveals the exact IVEC/HTTP write sequence behind `<vcn:bininfo_settable/>`.

---

## 2026-12-27 — Phase 5: Native `BJRaster3` Live Page-Eject Verified on MB5150 FW `4.011`
**Decided by:** Agent  
**Chosen:** Add `ESC ( v 01 00 00` (between `ESC ( u` and `ESC ( w`, triggered by `cnb_4700.tbl` `(12, 1001)` key `0x54 == 1`) and unconditional trailing `ESC ( e 02 00 00 01` right before Form Feed (`0x0C`) in `libs/bjraster3/src/wire.rs`, matching `Raster2CanonIJS` (`0x100003998` and `0x100004a94`) byte-for-byte. Keep IVEC+PWG as default in `printmasterd` while exposing native `BJRaster3` cleanly via `--protocol bjraster3` and the Web UI test panel.  
**Alternatives:** Switch `printmasterd` default from `pwg` to `bjraster3`; drop `bjraster3` live printing.  
**Why:** Live hardware verification on `10.0.0.208:9100` confirmed that adding `ESC ( v 01 00 00` and trailing `ESC ( e 02 00 00 01` causes our native 600 dpi 1-bit `BJRaster3` stream to load (`DJS=LD`), print (`PID phase=2 -> 3`, `active_page=1`), eject (`DJS=EJ`), and return cleanly to `idle` in 6.1s. Keeping `pwg` as the default preserves factory color calibration and zero-copy CUPS passthrough, while `bjraster3` unlocks direct 600 dpi host-side halftoning (Floyd-Steinberg / Bayer) and 1-bit pigment-K control on demand.  
**Trade-offs:** Host-side `BJRaster3` uses our analytical pigment CMYK separation (`ColorTuning`) rather than Canon's proprietary encrypted 3D ICC LUTs, so photo color accuracy remains slightly better on IVEC+PWG whereas sharp mono/custom halftoning shines on `BJRaster3`.  
**Revisit if:** Open-source ICC/CMYK profiling for PGI-2500 pigment inks makes `BJRaster3` photo output match or beat factory IVEC+PWG calibration.

---

## 2026-12-28 — Self-Adapting Burst-Safe TCP Pacing, 1:1 White-Margin Crop, and 600 dpi Color JPEG Fast Path
**Decided by:** User  
**Chosen:**
1. Add self-adapting 1-MSS TCP pacing (`PacingController` backed by macOS `TCP_CONNECTION_INFO`) in `libs/transport/src/raw_tcp.rs`: stays unpaced at full line rate when retransmits are `0` (with a 32 KiB send-buffer ceiling so pre-detection backlog stays tiny), and immediately engages 1-MSS (`<= 1460 B`) pacing (`3.0 ms` initial, adaptive `2.5..5.0 ms`) with `sb <= 3 * MSS` backpressure once a retransmit occurs.
2. Add lossless 1:1 white-margin cropping (`try_crop_white_margins`) to `fit_to_canvas` / `into_fitted` in `libs/pwg-raster/src/transform.rs` so full-sheet macOS CUPS PWG pages (`4960x7015`) with white hardware margins crop cleanly to `4800x6826`/`4800x6779` without bilinear blurring.
3. Add a smart 600 dpi IVEC `SendData(JPEG)` (`q=90`, baseline `SOF0`) fast path in `apps/printmasterd/src/backend.rs` for image/screenshot-heavy color PWG jobs (`>= 1.5 MB/page` avg or `>= 2.5 MB` peak, `Normal`/`Draft` quality), reusing the verified PWG duplex rotation policy while keeping lossless PWG for text/line-art, monochrome `sGray`, and explicit `Best`/`High` (`quality == 5`) jobs.

**Alternatives:** (1) Drop resolution to 300 dpi JPEG; (2) Keep pure lossless PWG for all color pages (~75–90s for 3-page duplex with TCP pacing); (3) Unconditionally pace all TCP sockets to 3 ms (would slow down healthy gigabit/USB links).  
**Why:** Live kernel `TCP_CONNECTION_INFO` profiling and a packet capture on Orbi Satellite-1 (`br-lan`, `10.0.0.167`) proved that 0% of packets drop on Wi-Fi, while 60% of back-to-back 1514 B frames arriving `< 0.40 ms` apart drop between the 2.5G `eth1` port and the Canon MB5150's 100M no-SACK TCP stack, trapping every unpaced driver (Canon official: 3m 46s, AirPrint: 61 KiB/s, PrintMaster PWG: 5m 29s) in a 31% retransmit / 230 ms RTO loop. Live testing confirmed 1-MSS `3.0 ms` `sb <= 4380` pacing cuts loss from 31% to 0.9% (`46 -> 342–478 KiB/s`) and prints full crisp 600 dpi color Page 1 (`2.38 MB` JPEG) in `15.06s` total.  
**Trade-offs:** Image-heavy color pages at `Normal` quality use visually transparent `q=90` baseline JPEG instead of lossless PackBits (users wanting strict lossless color can select `Best`/`High` quality in the Print dialog). Self-adapting telemetry relies on `TCP_CONNECTION_INFO` on macOS (non-macOS platforms fall back cleanly to unpaced TCP until `TCP_INFO` support is added).  
**Revisit if:** Linux/Windows builds also encounter 2.5G-to-100M no-SACK printer burst loss (add `TCP_INFO` `getsockopt` on Linux) or Canon firmware adds TCP SACK.

---
