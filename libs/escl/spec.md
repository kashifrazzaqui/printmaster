# `printmaster-escl` Specification

## Purpose

Provide a clean, synchronous, memory-bounded Rust client for the Mopria **eSCL v2.5 (AirScan)** scanning protocol verified live against the Canon MAXIFY MB5150 (`MB5100 series`, firmware `4.011`) over LAN HTTP (`port 80`).

## Public API

- **Types (`types.rs`):**
  - `ScanSource`: `Platen`, `AdfSimplex`, `AdfDuplex`
  - `ScanColorMode`: `Rgb24`, `Grayscale8`, `BlackAndWhite1`
  - `ScanFormat`: `Jpeg` (`image/jpeg`), `Pdf` (`application/pdf`)
  - `ScanIntent`: `Document`, `Photo`, `Preview`, `TextAndGraphic`, `Auto`
  - `ScanRegion`: scan area in `ThreeHundredthsOfInches` (`1/300"` units), with presets (`a4`, `letter`, `legal`, `a5`, `photo_4x6`, `photo_5x7`, `from_preset_name`)
  - `ScanSettings`: validated job configuration (`source`, `dpi`, `color_mode`, `format`, `intent`, `region`, `compression_factor`, `sharpen`)
  - `ScannerCapabilities`, `InputSourceCaps`, `DiscreteResolution`, `IntRangeSupport`
  - `ScannerStatus`, `ScanJobInfo`, `ScannedPage`
- **XML Codec (`xml.rs`):**
  - `parse_scanner_capabilities(&str) -> Result<ScannerCapabilities, EsclError>`
  - `parse_scanner_status(&str) -> Result<ScannerStatus, EsclError>`
  - `validate_scan_settings(&ScanSettings, Option<&ScannerCapabilities>) -> Result<(), EsclError>`
  - `build_scan_settings_xml(&ScanSettings) -> Result<String, EsclError>`
- **HTTP Client (`client.rs`):**
  - `EsclClient::new(host)` with `.with_port(u16)`, `.with_timeout(Duration)`, `.with_page_timeout(Duration)`, `.with_max_page_bytes(usize)`, `.with_poll_interval(Duration)`
  - `get_capabilities(&self)`, `get_capabilities_raw(&self)`
  - `get_status(&self)`, `get_status_raw(&self)`
  - `start_job(&self, &ScanSettings) -> Result<ActiveScanJob, EsclError>`
  - `scan_all(&self, &ScanSettings, preflight: bool) -> Result<Vec<ScannedPage>, EsclError>`
  - `ActiveScanJob`: streaming `next_document(&mut self) -> Result<Option<ScannedPage>, EsclError>`, explicit `cancel(self)`, and RAII `Drop` that sends `DELETE <job_url>` if the job was not completed cleanly.

## Lifecycle & Safety Guarantees

1. **Bounded waits:** Every HTTP request uses explicit connect/read/write timeouts; `503 Service Unavailable` page-feed polling enforces a strict per-page deadline.
2. **Bounded memory:** `next_document` caps streamed page payloads at `max_page_bytes` (default `128 MiB`) and returns `EsclError::ResponseTooLarge` rather than truncating silently or OOMing.
3. **No wedged scanner state:** `ActiveScanJob::drop` sends a best-effort `DELETE <Location>` whenever a job errors out or is dropped early before `404 Not Found`.
4. **Location normalization:** Supports absolute URLs, root-relative `/eSCL/ScanJobs/...` paths, and trailing slashes in `POST /eSCL/ScanJobs` `Location` headers.

## Dependencies

- `ureq 3.6` (`default-features = false`), `roxmltree 0.21`, `serde`, `thiserror`.
