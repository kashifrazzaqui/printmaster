# `printmasterd` Specification

## Purpose

Provide a local **IPP 2.0 / IPP Everywhere / AirPrint Printer Application** daemon and companion Web UI for the Canon MAXIFY MB5150. Exposes the full Canon feature set (300/600 dpi, draft/normal/high quality, all 15 Canon media types, auto-duplex, live pigment ink levels, maintenance, device settings, and eSCL v2.5 scanning) without legacy macOS PPD drivers.

## Public CLI & HTTP Contract

CLI flags:
- `--bind <IP>` (default `127.0.0.1`)
- `--port <u16>` (default `6310`)
- `--printer-host <IP_OR_HOST>` (auto-discovers over BJNP if omitted)
- `--bjnp-port <u16>` (default `8611`)
- `--http-port <u16>` (default `80`)
- `--protocol <bjraster3|pwg>` (default `bjraster3`)
- `--halftone <floyd-steinberg|bayer>` (default `floyd-steinberg`)
- `--live` (opt-in flag enabling live hardware transmission for printing, maintenance, settings, and scanning; default is safe dry-run mode)
- `--no-mdns` (disable Bonjour/mDNS-SD `_ipp._tcp` advertisement)
- `--name <STRING>` (printer display name)

HTTP endpoints:
- `POST /ipp/print` (`Content-Type: application/ipp`): RFC 8010/8011 IPP 2.0 server (`Get-Printer-Attributes`, `Validate-Job`, `Create-Job`, `Send-Document`, `Print-Job`, `Get-Job-Attributes`, `Get-Jobs`, `Cancel-Job`).
- `GET /`: companion Web UI dashboard.
- `GET /api/state`: full live printer status, ink markers, trays, settings, DSI counters, scanner status/capabilities, IPP queue, and daemon configuration.
- `POST /api/refresh`: live read-only poll of printer BJNP status + eSCL scanner status/capabilities.
- `GET /api/jobs` / `POST /api/jobs/{id}/cancel`: inspect and cancel IPP print jobs.
- `POST /api/print/test`: render and dispatch a real 600 dpi calibration test page through `IppPrinterEngine`.
- `POST /api/maintenance`: preview or execute Canon IVEC+BJL maintenance operations.
- `POST /api/settings`: preview or apply persistent Canon `MSI` device settings.
- `POST /api/scan` & `GET /api/scan/pages/{id}`: preview eSCL `<scan:ScanSettings>` XML or run a live eSCL scan and download scanned pages.

## Dependencies

- `axum 0.8`, `tokio 1`, `mdns-sd 0.23`, `clap 4`, `image 0.25`, `serde`, `serde_json`, `anyhow`
- Workspace crates: `printmaster-transport`, `printmaster-ivec`, `printmaster-pwg-raster`, `printmaster-bjraster3`, `printmaster-escl`, `printmaster-ipp-server`.
