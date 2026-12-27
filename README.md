# PrintMaster

Fast, open-source Rust driver, IPP 2.0 / AirPrint Printer Application, eSCL v2.5 scanner client, and maintenance toolkit for the **Canon MAXIFY MB5150** (`MB5100 series`).

## Workspace Architecture

| Crate | Path | Purpose |
|---|---|---|
| `printmaster-transport` | `libs/transport` | BJNP / BJNP2 / BJNPe (UDP + TCP `8611`), CHMP HTTP (`/canon/ij/command2/port1`), and USB Printer Class (`nusb`) |
| `printmaster-ivec` | `libs/ivec` | Canon IVEC XML, BSCCe / SSR telemetry parser, capability parsers, and BJL maintenance / `MSI` settings builders |
| `printmaster-pwg-raster` | `libs/pwg-raster` | PWG Raster v2 encoder/decoder, MB5150 media/duplex tables, bilinear scaling, 180° duplex rotation, 600 dpi calibration test page |
| `printmaster-bjraster3` | `libs/bjraster3` | Clean-room 600×600 dpi RGB→CMYK/K separation, GCR/UCR ink limiting, Floyd-Steinberg & 8×8 Bayer halftoning, and native Canon `BJRaster3` 16-line PackBits wire codec (all 15 MB5150 media types) |
| `printmaster-escl` | `libs/escl` | Mopria eSCL v2.5 HTTP client (flatbed up to 1200 dpi + 35-sheet single-pass duplex ADF up to 600 dpi, JPEG & PDF, RAII `DELETE` cleanup) |
| `printmaster-ipp-server` | `libs/ipp-server` | Pure-Rust RFC 8010/8011 IPP 2.0 / IPP Everywhere server codec and job state machine |
| `printmaster-cli` | `apps/printmaster-cli` | `printmaster` CLI (`discover`, `status`, `capabilities`, `settings`, `maint`, `print`, `scan`) |
| `printmasterd` | `apps/printmasterd` | Local IPP 2.0 / AirPrint Printer Application daemon, mDNS-SD (`_ipp._tcp`) advertiser, and companion Web UI |

## Protocol Documentation

- [docs/research-and-architecture.md](docs/research-and-architecture.md)
- [docs/protocols/bjnp-and-usb.md](docs/protocols/bjnp-and-usb.md)
- [docs/protocols/ivec-and-status.md](docs/protocols/ivec-and-status.md)
- [docs/protocols/ivec-pwg-raster.md](docs/protocols/ivec-pwg-raster.md)
- [docs/protocols/bjraster3.md](docs/protocols/bjraster3.md)
- [docs/protocols/escl.md](docs/protocols/escl.md)
- [DECISIONS.md](DECISIONS.md)

## Quick Start

All mutating operations (`print`, `maint`, `settings set`, `scan run`, and `printmasterd`) default to **safe dry-run mode** so nothing prints or mutates printer state until you explicitly pass `--execute` (CLI) or `--live` (daemon).

```bash
# Discover Canon printers on LAN (BJNP) and USB
cargo run -p printmaster-cli -- discover

# Read live ink levels, loaded trays, settings, and counters
cargo run -p printmaster-cli -- --host 10.0.0.208 status

# Preview a 600 dpi monochrome BJRaster3 test page (add --execute to print)
cargo run -p printmaster-cli -- --host 10.0.0.208 print --protocol bjraster3 --test-page --mono

# Inspect scanner status and capabilities over eSCL v2.5
cargo run -p printmaster-cli -- --host 10.0.0.208 scan status
cargo run -p printmaster-cli -- --host 10.0.0.208 scan capabilities

# Start local IPP 2.0 / AirPrint daemon + Web UI (safe dry-run by default; add --live to enable live hardware actions)
cargo run -p printmasterd -- --printer-host 10.0.0.208 --port 6310
# Open http://127.0.0.1:6310/ in your browser or add ipp://127.0.0.1:6310/ipp/print in macOS Printers & Scanners
```

## Verification

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
