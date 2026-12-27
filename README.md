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

All mutating CLI commands (`print`, `maint`, `settings set`, `scan run`) and `printmasterd` default to **safe dry-run mode** so nothing prints or mutates printer state until you explicitly pass `--execute` (CLI) or `--live` (daemon).

Shortcut recipes are provided in [justfile](justfile) (run `just` to list all):

```bash
# Install release binaries (`printmaster` & `printmasterd`) into ~/.cargo/bin
just install

# Inspect live printer & scanner telemetry
just discover
just status
just scan-status

# Run the IPP 2.0 / AirPrint daemon + Web UI (safe dry-run, or `just daemon-live` for live hardware)
just daemon
just open-ui

# Register the daemon as a native macOS IPP Everywhere printer (while daemon is running)
just add-printer

# Optional: run `printmasterd --live` automatically at macOS login via LaunchAgent
just service-install
```

Override defaults inline or via environment variables (`PRINTMASTER_HOST`, `PRINTMASTER_PORT`, `PRINTMASTER_PROTOCOL`):

```bash
just host=10.0.0.208 test-print-dry
just host=10.0.0.208 test-print
just host=10.0.0.208 scan-adf out=contract.pdf dpi=300
```

## Verification

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
