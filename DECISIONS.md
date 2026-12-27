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
