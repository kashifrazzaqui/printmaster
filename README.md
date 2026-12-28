# PrintMaster

Fast, open-source Rust driver, IPP 2.0 / AirPrint Printer Application, smart eSCL v2.5 duplex scanner with offline OCR, and maintenance toolkit for the **Canon MAXIFY MB5150** (`MB5100 series`).

## Key Features

- **High-Speed 600 dpi Printing (`pwg` + `ivec-jpeg` + native `bjraster3`):**
  - Self-adapting burst-safe TCP `9100` pacing (`TCP_CONNECTION_INFO` on macOS): stays unpaced on lossless links and automatically engages 1-MSS pacing with send-buffer backpressure (`<= 3 MSS`) if a router/NIC drops bursts into legacy no-SACK 100M printer Ethernet ports.
  - Lossless 1:1 white-margin cropping for full-sheet CUPS pages, zero-copy PWG Raster passthrough, native 8-bit `sGray` monochrome streaming (3× smaller than Canon's 24-bit neutral RGB), smart 600 dpi baseline `JPEG` fast path for image-heavy color pages (lossless PWG preserved for text/line-art, mono, and `Best` quality), automatic trailing blank duplex back-page skipping, page-by-page pipelined streaming, and early printer wake-on-`Create-Job`.
  - Clean-room 600×600 dpi native Canon `BJRaster3` engine with Floyd-Steinberg & 8×8 Bayer halftoning across all 15 MB5150 media types (live page-eject verified on FW `4.011`).
- **Smart Flatbed & Single-Pass Duplex ADF Scanning:**
  - Hardware `BackgroundReduction` (eliminates show-through on thin double-sided sheets), adaptive blank-page removal, coarse-to-fine projection-profile auto-deskew, contrast cleanup, lossless `/DCTDecode` PDF 1.4 assembly, and **100% offline macOS Apple Vision OCR** (`searchable PDF`).
- **1-Click Photocopy & Opt-In ADF Auto-Scan:**
  - Scan from flatbed or duplex ADF straight to simplex/duplex print from the CLI or Web UI, plus an opt-in background ADF watcher that saves searchable PDFs to a chosen folder when sheets are loaded.
- **Anti-Clog "Nozzle Guardian" & Native macOS Notifications:**
  - Tracks per-channel (`BK / C / M / Y`) idle days across restarts, warns via UI + macOS Notification Center (low ink, jams/operator calls, job/scan done, dormant channels), and prints a 1-click **3 mm CMYK micro-strip** across 10 reusable slots on a single scrap sheet (never prints automatically).
- **Folded Booklets, Hold/Preview Queue & Ink/Page History (`/metrics`):**
  - Saddle-stitch 2-up duplex folded booklet imposition (`--booklet` & Web UI).
  - Optional **Hold & Preview Before Print** mode pausing incoming IPP jobs with PNG page thumbnails, CMYK ink coverage/cost estimates, and Mono/Booklet overrides before paper feeds.
  - Persistent append-only ink, BSCCe `DSI` counter, and job-cost history (`GET /api/history`) plus Prometheus / Home Assistant exposition (`GET /metrics`).

## Workspace Architecture

| Crate | Path | Purpose |
|---|---|---|
| `printmaster-transport` | `libs/transport` | Raw TCP `9100`, BJNP / BJNP2 / BJNPe (`8611`), CHMP HTTP (`/canon/ij/command2/port1`), and USB Printer Class (`nusb`) |
| `printmaster-ivec` | `libs/ivec` | Canon IVEC XML, BSCCe / SSR telemetry parser, capability parsers, and BJL maintenance / `MSI` settings builders |
| `printmaster-pwg-raster` | `libs/pwg-raster` | PWG Raster v2 zero-copy & parallel PackBits codec, MB5150 media/duplex tables, booklet imposition, ink coverage analyzer, 3 mm nozzle micro-strip, 600 dpi test page |
| `printmaster-bjraster3` | `libs/bjraster3` | Clean-room 600×600 dpi RGB→CMYK/K separation, Floyd-Steinberg & 8×8 Bayer halftoning, and live-verified `BJRaster3` 16-line PackBits wire codec |
| `printmaster-escl` | `libs/escl` | Mopria eSCL v2.5 HTTP client (flatbed up to 1200 dpi + single-pass duplex ADF up to 600 dpi, `BackgroundReduction`, RAII `DELETE` cleanup) |
| `printmaster-scan-pipeline` | `libs/scan-pipeline` | Blank-page detector, auto-deskew, paper-whitening enhancer, offline Apple Vision OCR bridge, and pure-Rust lossless searchable PDF 1.4 writer |
| `printmaster-ipp-server` | `libs/ipp-server` | Pure-Rust RFC 8010/8011 IPP 2.0 / IPP Everywhere server codec, Hold/Preview state machine, and job queue |
| `printmaster-cli` | `apps/printmaster-cli` | `printmaster` CLI (`discover`, `status`, `capabilities`, `settings`, `maint`, `print`, `scan`, `copy`) |
| `printmasterd` | `apps/printmasterd` | Local IPP 2.0 / AirPrint Printer Application daemon, mDNS-SD (`_ipp._tcp`), Companion Web UI, history store, and `/metrics` |

## Protocol Documentation

- [docs/research-and-architecture.md](docs/research-and-architecture.md)
- [docs/protocols/bjnp-and-usb.md](docs/protocols/bjnp-and-usb.md)
- [docs/protocols/ivec-and-status.md](docs/protocols/ivec-and-status.md)
- [docs/protocols/ivec-pwg-raster.md](docs/protocols/ivec-pwg-raster.md)
- [docs/protocols/bjraster3.md](docs/protocols/bjraster3.md)
- [docs/protocols/escl.md](docs/protocols/escl.md)
- [DECISIONS.md](DECISIONS.md)

## Quick Start

### Install via Homebrew (Apple Silicon & Intel Macs)

Native builds work on both **Apple Silicon (`arm64`)** and **Intel (`x86_64`)** Macs (as well as Linux `arm64`/`x86_64`):

```bash
# Option 1: Install prebuilt binaries from the Homebrew tap (after a v* release is published)
brew install kashifrazzaqui/tap/printmaster

# Option 2: Install latest main from source right now via this repo's formula
brew tap kashifrazzaqui/printmaster https://github.com/kashifrazzaqui/printmaster
brew install --HEAD kashifrazzaqui/printmaster/printmaster
```

Then start the background daemon and add the printer in macOS:

```bash
# 1. Start printmasterd in live mode at login (auto-discovers your MB5150 over LAN)
brew services start printmaster

# 2. Register PrintMaster in macOS Printers & Scanners (side-by-side with Canon's queue)
lpadmin -p Canon_MB5150_PrintMaster -E \
  -v ipp://127.0.0.1:6310/ipp/print -m everywhere \
  -D "Canon MAXIFY MB5150 (PrintMaster)"

# 3. Optional: make PrintMaster your default macOS printer
lpoptions -d Canon_MB5150_PrintMaster
```

- **Companion Web UI:** Open `http://127.0.0.1:6310/` for live ink levels, scanning, hold/preview queue, nozzle guardian, and device settings (including **Ink Dry Wait `1–5`** under **Device & Maintenance**).
- **Auto-discovery & custom IP:** `printmasterd` automatically discovers your Canon MB5150 over BJNP and re-discovers it if your Mac changes networks or the printer's IP changes. To pin a specific IP, set `PRINTMASTER_HOST=<IP>` or pass `--printer-host <IP>`.
- **Intel Mac & Vision OCR note:** Printing, scanning, notifications, USB, and `brew services` work natively on Intel Macs. Offline Apple Vision OCR compiles a small cached Swift helper on first OCR scan (`xcode-select --install`); if Xcode Command Line Tools are absent, printing and scanning still work and OCR degrades cleanly.
- **macOS 15+ Local Network Permission:** Allow `printmasterd` when prompted (or toggle it in **System Settings → Privacy & Security → Local Network**).

#### Publishing a Prebuilt Homebrew Release

Tagging a release triggers [.github/workflows/release.yml](.github/workflows/release.yml), which builds `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-gnu`, and `x86_64-unknown-linux-gnu` tarballs, publishes the GitHub Release + `SHA256SUMS.txt`, and updates `kashifrazzaqui/homebrew-tap/Formula/printmaster.rb` automatically when `HOMEBREW_TAP_TOKEN` is configured in this repository's Actions secrets:

```bash
git tag v0.1.0
git push origin v0.1.0
```

### Build from Source (`just`)

All mutating CLI commands (`print`, `copy`, `maint`, `settings set`, `scan run`) and `printmasterd` default to **safe dry-run mode** until you explicitly pass `--execute` (CLI) or `--live` (daemon).

Shortcut recipes are provided in [justfile](justfile) (run `just` to list all):

```bash
# Install optimized release binaries (`printmaster` & `printmasterd`) into ~/.cargo/bin
just install

# Inspect live printer & scanner telemetry
just discover
just status
just scan-status

# Run the IPP 2.0 / AirPrint daemon + Companion Web UI (or `just daemon-live`)
just daemon
just open-ui

# Register the daemon in macOS Printers & Scanners (side-by-side with Canon's queue)
just add-printer

# Run `printmasterd --live` automatically at macOS login via LaunchAgent
just service-install
```

> **macOS 15+ Local Network Permission:** When running `printmasterd` as a background LaunchAgent (`just service-install`), macOS may ask to allow `printmasterd` to find devices on local networks (or toggle it under **System Settings → Privacy & Security → Local Network**). Optional: set `PRINTMASTER_CODESIGN_ID` to a local Apple code-signing identity so approval persists across rebuilds.

Common workflows:

```bash
# Smart duplex ADF scan -> drop blank backs + deskew + offline Apple Vision OCR -> searchable PDF
just scan-ocr out=document.pdf

# 1-Click Photocopy (duplex ADF -> duplex mono output)
just copy source=adf-duplex duplex_out=long-edge copies=1

# Print a folded saddle-stitch 2-up duplex booklet
just booklet page1.png page2.png page3.png page4.png

# Keep nozzles clear with a 3 mm CMYK micro-strip on a reusable scrap sheet
just nozzle-strip

# Adjust persistent Ink Dry Wait on the printer (1 = fastest, 2 = factory default, 5 = longest; also in Web UI -> Device & Maintenance)
printmaster settings set --dry-level 1 --execute

# Scrape Prometheus / Home Assistant metrics
just metrics
```

## Verification

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## License

Licensed under the **MIT Non-Commercial License (MIT-NC)** — see [LICENSE](LICENSE) for full terms.
