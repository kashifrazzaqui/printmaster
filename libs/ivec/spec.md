# `printmaster-ivec` Specification

## Purpose

Provide pure, transport-agnostic builders and parsers for Canon MAXIFY/PIXMA IVEC XML, BSCCe status telemetry, SSR frames, and BJL maintenance/settings commands.

## Public API

### Errors
- `IvecError`: structured error enum (`XmlParse`, `MissingElement`, `InvalidBscce`, `InvalidParameter`, `CommandRejected`).

### IVEC XML Request Builders (`xml`)
- `build_get_status(service: ServiceType) -> String`
- `build_get_capability(service: ServiceType) -> String`
- `build_power_on(mode: &str) -> String` (default `"ModeA"`)
- `build_power_off() -> String`
- `build_start_job(job_id: &str, bidi: bool, meta: Option<&IvecJobMetadata>) -> String` (CDATA-safe escaping of `]]>`)
- `build_set_job_configuration(job_id: &str, mismatch_mode: MismatchMode, datetime_yyyymmddhhmmss: Option<&str>) -> Result<String, IvecError>`
- `build_set_configuration(job_id: &str, cfg: &PrintJobConfig) -> Result<String, IvecError>`
- `build_set_page_configuration(job_id: &str, has_next_page: bool) -> String` (`VendorCmd`, `SetPageConfiguration`, `vcn:nextpage`)
- `build_send_data(job_id: &str, format: SendDataFormat, data_size: usize) -> Result<String, IvecError>`
- `build_end_job(job_id: &str) -> String`
- `build_cancel_job(service: ServiceType, job_id: &str) -> String`
- `build_mode_shift_enter(job_id: &str) -> String` (`VendorCmd`, `ModeShift`, `ijmode=1`)
- `build_mode_shift_control() -> String` (`VendorCmd`, `ModeShift`, `ijmode=2`)

### IVEC XML Response Parsers (`status`, `capability`)
- `parse_operation_response(xml: &str) -> Result<OperationResponse, IvecError>`: extracts `operation`, `response`, `response_detail`, optional `job_id`.
- `parse_status_response(xml: &str) -> Result<PrinterStatus, IvecError>`: parses `GetStatusResponse` including high-level status, support code, `BSCCe` telemetry, tray paper registration (`physicalinputbin`, size, type, dimensions), ink markers (`model`, `color`, `level`, `icon`, `tca`, `order`), `hri`, `pdr`, `vcn:msi`, and active `jobinfo`.
- `parse_print_capability(xml: &str) -> Result<PrintCapability, IvecError>`: parses `GetCapabilityResponse(servicetype="print")` (formats, cigar memory/width info, 27 paper sizes with printarea/margins/duplex, paper types with color/duplex/borderless flags, input bins, print qualities).
- `parse_maintenance_capability(xml: &str) -> Result<MaintenanceCapability, IvecError>`: parses `GetCapabilityResponse(servicetype="maintenance")`.
- `parse_device_capability(xml: &str) -> Result<DeviceCapability, IvecError>`: parses `GetCapabilityResponse(servicetype="device")`.

### BSCCe Parser (`bscce`)
- `parse_bscce(raw: &str) -> Result<BscceStatus, IvecError>`: parses every MB5100 BSCCe key (`BST`, `PID`, `CHD`, `LVR`, `MID`, `CTK`, `CIR`, `DJS`, `DBS`, `DWS`, `DOC`, `DSC`, `FSI`, `HRI`, `MSI`, `PDR`, `HRC`, `TCA`, `DSI`, `TNI`) plus preserves unknown keys in `extra: BTreeMap<String, String>`.
- Helper predicates matching Canon `BJStatus2`: `is_idle()`, `is_busy()`, `is_bjl_job_done()`, `decode_busy_status()`, `decode_operator_call()`, `decode_service_call()`.
- `build_ssr_command(keys: &[&str]) -> Vec<u8>` and `build_ssr_reset_command() -> Vec<u8>` (`ESC [ K` binary framing).

### BJL Maintenance & Settings Builder (`bjl`)
- `MaintenanceCommand` enum: `Cleaning(InkGroup)`, `DeepCleaning(InkGroup)`, `SystemCleaning`, `InkAgitation`, `NozzleCheck`, `AutoHeadAlignment`, `ManualHeadAlignmentPattern1`, `ManualHeadAlignmentPattern2`, `HeadAlignmentCheck`, `RollerCleaning`, `PlatenCleaning`, `SheetCleaning`, `SetHeadAlignment(Vec<AlignmentEntry>)`.
- `DeviceSetting` enum: `SilentMode(SilentModeSetting)`, `SilentSchedule { start_hhmm, end_hhmm }`, `DryLevel(u8)`, `PaperGap(PaperGapMode)`, `AutoPowerOn(bool)`, `AutoPowerOff(Option<u16>)`, `PlainPaperFeeder(FeederSource)`, `PaperSizeDetection(bool)`, `MediaDetection(bool)`, `PaperEdgeDetection(bool)`, `InkDetection(bool)`, `PreventDoubleFeed(bool)`, `PreventPaperJam(bool)`.
- `build_bjl_envelope(lines: &[String]) -> Result<Vec<u8>, IvecError>` (validates printable ASCII / rejects control-char injection; wraps with `ESC @`, `ESC [ K 02 00 00 1f BJLSTART\n`, `CONTROLMODE=COMMON\n`, lines, `BJLEND\n`).
- `build_maintenance_sequence(job_id: &str, cmd: &MaintenanceCommand)` / `build_setting_sequence(...)`: produces the ordered IVEC + BJL frames for dry-run inspection or session execution.

## Dependencies
- `roxmltree`, `serde`, `thiserror`.
