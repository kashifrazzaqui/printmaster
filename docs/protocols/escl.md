# Canon MAXIFY MB5150 eSCL v2.5 Scanner Protocol Specification

> Verified live (read-only) against the Canon MAXIFY MB5150 (`MB5100 series`, firmware `4.011`) on `10.0.0.208` (`GET /eSCL/ScannerCapabilities` and `GET /eSCL/ScannerStatus`).

---

## 1. Transport & Base Endpoints

- **Transport:** Plain **HTTP/1.1 on port `80`** (`http://<host>:80/eSCL/...`).
  - Note: HTTPS on port `443` rejects modern TLS 1.2+/1.3 handshakes with `TLS_ALERT_HANDSHAKE_FAILURE` on firmware `4.011`. LAN clients should connect over HTTP port `80` by default.
- **XML Namespaces:**
  - `scan` = `http://schemas.hp.com/imaging/escl/2011/05/03`
  - `pwg` = `http://www.pwg.org/schemas/2010/12/sm`
  - `httpdest` = `http://schemas.hp.com/imaging/httpdestination/2011/10/13` (seen in `ScannerStatus`)

| Method | Path | Purpose | Expected Status |
|---|---|---|---|
| `GET` | `/eSCL/ScannerCapabilities` | Query full scanner geometry, resolutions, formats, ADF features | `200 OK` (`text/xml`) |
| `GET` | `/eSCL/ScannerStatus` | Query scanner state (`Idle`/`Processing`/...) and ADF paper sensor | `200 OK` (`text/xml`) |
| `POST` | `/eSCL/ScanJobs` | Submit `<scan:ScanSettings>` XML to start a scan job | `201 Created` + `Location` header (`409` conflict / `503` busy) |
| `GET` | `<Location>/NextDocument` | Stream next scanned page (`image/jpeg` or `application/pdf`) | `200 OK` (page bytes), `404 Not Found` (no more pages), `503` (warming up / feeding next sheet — retry) |
| `DELETE` | `<Location>` | Cancel or clean up a scan job | `200 OK` or `404 Not Found` (already finished) |

> **Location header note:** eSCL servers may return either an absolute URL (`http://10.0.0.208/eSCL/ScanJobs/1`) or a root-relative path (`/eSCL/ScanJobs/1`) in `Location`. Clients must handle both and normalize trailing slashes before appending `/NextDocument`.

---

## 2. Live-Verified MB5150 `ScannerCapabilities` (eSCL v2.5)

Captured verbatim from `http://10.0.0.208:80/eSCL/ScannerCapabilities` (9,197 bytes):

- **Version:** `2.5`
- **MakeAndModel:** `MB5100 series`
- **SerialNumber:** `80030DD1BCC2`
- **Units:** `escl:ThreeHundredthsOfInches` (`300 units = 1 inch`, independent of scan DPI)

### Input Sources

| Source | XML Container | Max Width (1/300") | Max Height (1/300") | Physical Area | Discrete Resolutions (DPI) | Default DPI | Color Modes | Formats |
|---|---|---:|---:|---|---|---|---|---|
| **Flatbed** | `scan:PlatenInputCaps` | `2550` | `3508` | `8.50" × 11.69"` (A4/Letter) | `75, 100, 150, 200, 300, 600, 1200` | `300` | `RGB24` (default), `Grayscale8` | `image/jpeg` (default), `application/pdf` |
| **ADF Simplex** | `scan:AdfSimplexInputCaps` | `2550` | `4200` | `8.50" × 14.00"` (Legal) | `75, 100, 150, 200, 300, 600` | `300` | `RGB24` (default), `Grayscale8` | `image/jpeg` (default), `application/pdf` |
| **ADF Duplex** | `scan:AdfDuplexInputCaps` | `2550` | `4200` | `8.50" × 14.00"` (Legal) | `75, 100, 150, 200, 300, 600` | `300` | `RGB24` (default), `Grayscale8` | `image/jpeg` (default), `application/pdf` |

- **ADF Hardware:**
  - `FeederCapacity`: `35` sheets
  - `AdfOptions`: `DetectPaperLoaded`, `Duplex` (single-pass dual-CIS duplex)
- **Supported Intents:** `Document`, `Photo`, `Preview`, `TextAndGraphic`, `Auto`
- **Supported Content Types:** `Photo`, `Text`, `TextAndPhoto`, `Halftone`, `Thru`, `Auto`
- **Color Space:** `sRGB`; **CCD Channel:** `NTSC` (Platen)
- **Tuning Knobs:**
  - `CompressionFactorSupport`: `Min=0`, `Max=2`, `Normal=1`, `Step=1` (`0` = highest quality / lowest compression, `2` = smallest file)
  - `SharpenSupport`: `Min=0`, `Max=1`, `Normal=0`, `Step=1`
  - `SupportedMediaTypes`: `BackgroundReduction`

---

## 3. Live-Verified `ScannerStatus`

Captured verbatim from `http://10.0.0.208:80/eSCL/ScannerStatus` (495 bytes):

```xml
<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerStatus
  xsi:schemaLocation="http://schemas.hp.com/imaging/escl/2011/05/03 eSCL.xsd"
  xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03"
  xmlns:httpdest="http://schemas.hp.com/imaging/httpdestination/2011/10/13"
  xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <pwg:Version>2.5</pwg:Version>
  <pwg:State>Idle</pwg:State>
  <scan:AdfState>ScannerAdfEmpty</scan:AdfState>
</scan:ScannerStatus>
```

Key status fields:
- `pwg:State`: `Idle`, `Processing`, `Testing`, `Stopped`, `Down`
- `scan:AdfState`: `ScannerAdfEmpty`, `ScannerAdfLoaded`, `ScannerAdfJam`, `ScannerAdfDoorOpen`, `ScannerAdfProcessing`, `ScannerAdfNoPaper`, `ScannerAdfMultipickDetected`, etc.
- Optional `scan:Jobs` / `scan:JobInfo` entries (`pwg:JobUri`, `pwg:JobUuid`, `scan:Age`, `pwg:ImagesCompleted`, `pwg:ImagesToTransfer`, `pwg:JobState`, `pwg:JobStateReasons`).

---

## 4. `ScanSettings` Request XML (`POST /eSCL/ScanJobs`)

```xml
<?xml version="1.0" encoding="UTF-8"?>
<scan:ScanSettings
  xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03"
  xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:Version>2.5</pwg:Version>
  <scan:Intent>Document</scan:Intent>
  <pwg:ScanRegions>
    <pwg:ScanRegion>
      <pwg:Height>3508</pwg:Height>
      <pwg:ContentRegionUnits>escl:ThreeHundredthsOfInches</pwg:ContentRegionUnits>
      <pwg:Width>2550</pwg:Width>
      <pwg:XOffset>0</pwg:XOffset>
      <pwg:YOffset>0</pwg:YOffset>
    </pwg:ScanRegion>
  </pwg:ScanRegions>
  <pwg:InputSource>Platen</pwg:InputSource>
  <scan:ColorMode>RGB24</scan:ColorMode>
  <scan:XResolution>300</scan:XResolution>
  <scan:YResolution>300</scan:YResolution>
  <pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat>
  <scan:DocumentFormatExt>image/jpeg</scan:DocumentFormatExt>
  <scan:CompressionFactor>1</scan:CompressionFactor>
  <scan:Sharpen>0</scan:Sharpen>
</scan:ScanSettings>
```

For ADF scans:
- `<pwg:InputSource>Feeder</pwg:InputSource>`
- `<scan:Duplex>true</scan:Duplex>` (or `false` for simplex ADF)
- Max height increases to `4200` (14.0 inches / Legal); max DPI is `600`.

---

## 5. Lifecycle, Backoff, and Safety Invariants

1. **Pre-flight validation:** Check resolution, color mode, format, and scan region bounds against the selected input source (`Platen` vs `AdfSimplex` vs `AdfDuplex`) before posting a job.
2. **`503` warm-up / page-feed retry:** On `GET <Location>/NextDocument`, `503 Service Unavailable` means the scanner is still warming the lamp or pulling the next ADF sheet. Retry with bounded exponential backoff (`250 ms` → `1 s`) up to an explicit per-page deadline.
3. **`404` clean completion:** `404 Not Found` on `GET <Location>/NextDocument` signals all pages have been transferred. (If `0` pages were returned on an ADF job, report an empty feeder / no pages error.)
4. **Mandatory `DELETE` cleanup:** Always send `DELETE <Location>` if a scan fails mid-job, times out, or stops before `404` (and via `Drop` on an active scan session handle) so the scanner never stays stuck in `Processing`.
