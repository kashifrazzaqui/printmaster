# `printmaster-cli` Specification

## Purpose

Provide a fast, safe command-line interface (`printmaster`) built on `printmaster-transport` and `printmaster-ivec` to discover Canon printers (LAN BJNP & USB), inspect full ink/head/status/paper/counter telemetry, query firmware capabilities over CHMP, view or build device settings, and preview or execute maintenance operations.

## Public CLI Contract

Global flags:
- `--host <IP_OR_HOSTNAME>`: target printer IPv4/hostname (auto-discovers via BJNP if omitted).
- `--port <u16>`: BJNP UDP/TCP port (default `8611`).
- `--http-port <u16>`: CHMP HTTP port (default `80`).
- `--timeout <secs>`: network timeout in seconds (default `3`).
- `--json`: emit machine-readable JSON output.

Subcommands:
1. `printmaster discover [--timeout <secs>] [--json]`
   - Active BJNP UDP discovery + USB Canon Printer Class enumeration.
2. `printmaster status [--raw] [--json]`
   - Fetches Device ID (`0x0130`), BJNPe capabilities (`0x0150`/`0x0151`), and IVEC `GetStatusResponse` (`0x0120`), displaying printer state, errors/warnings, ink tank models/levels/auth, loaded tray media, maintenance settings, and DSI counters.
3. `printmaster capabilities [--service print|maintenance|device|all] [--raw] [--json]`
   - Queries IVEC `GetCapability` via CHMP (`/canon/ij/command2/port1`).
4. `printmaster settings [--json]`
   - Displays decoded printer maintenance settings (`MSI`) and current tray registration; supports `settings set ... --dry-run` (or `--execute` to apply over a BJNP IVEC+BJL session).
5. `printmaster maint <operation> [--group all|black|color] [--dry-run | --execute]`
   - Supports `nozzle-check`, `clean`, `deep-clean`, `system-clean`, `agitate`, `auto-align`, `align-check`, `roller-clean`, `platen-clean`, `sheet-clean`, `power-off`.
   - **Safety default:** defaults to dry-run preview (printing exact IVEC + BJL frames that would be sent) unless `--execute` is explicitly supplied.
6. `printmaster print [--test-page [--pages <N>] | <files>...] [--paper-size a4] [--media-type plain] [--mono] [--colorspace srgb|sgray] [--quality auto|normal|best] [--duplex off|long-edge|short-edge] [--copies <N>] [--output <file.pwg>] [--output-wire <file.bin>] [--execute]`
   - Renders the built-in 600 dpi calibration test page or decodes `.png`, `.jpg`/`.jpeg`, `.bmp`, or `.pwg` inputs into verified MB5150 PWG Raster v2 pages wrapped in Canon IVEC (`StartJob`, `SetJobConfiguration`, `SetConfiguration`, per-page `SetPageConfiguration`, `SendData(PWGRaster)`, `EndJob`).
   - **Safety default:** defaults to dry-run (encoding pages and printing exact dimensions, compression ratio, and IVEC XML envelopes without sending packets) unless `--execute` is explicitly supplied. `--output` writes a standard `.pwg` file; `--output-wire` writes the full IVEC + PWG binary wire stream.

## Dependencies
- `anyhow`, `clap`, `image`, `serde`, `serde_json`, `printmaster-transport`, `printmaster-ivec`, `printmaster-pwg-raster`.
