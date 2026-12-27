//! Real Canon MAXIFY MB5150 hardware backend for `printmasterd`.
//!
//! Wires IPP 2.0 jobs, live read-only telemetry polling (BJNP + IVEC + eSCL),
//! maintenance (IVEC + BJL), persistent device settings (IVEC + BJL MSI), and
//! eSCL v2.5 scanning to the workspace protocol crates without stubs or faked state.

use printmaster_bjraster3::{
    BjDuplexMode, BjJobOptions, BjMediaType, BjQuality, HalftoneAlgorithm,
    encode_job as encode_bj_job,
};
use printmaster_escl::{
    EsclClient, ScanColorMode, ScanFormat, ScanIntent, ScanRegion, ScanSettings, ScanSource,
    ScannerCapabilities, ScannerStatus, build_scan_settings_xml, validate_scan_settings,
};
use printmaster_ipp_server::{
    IppPrinterEngine, IppPrinterState, JobDispatchRequest, JobDispatchResult, MarkerSupply,
    PrintDispatcher, PrinterRuntimeState,
};
use printmaster_ivec::{
    DeviceSetting, DuplexMode, FeederSource, InkGroup, IvecJobMetadata, MaintenanceCommand,
    MismatchMode, PaperGapMode, PrintColorMode, PrintJobConfig, PrintQuality, PrinterStatus,
    SendDataFormat, SilentModeSetting, WireFrame, build_end_job, build_maintenance_sequence,
    build_mode_shift_enter, build_power_on, build_send_data, build_set_configuration,
    build_set_job_configuration, build_set_page_configuration, build_settings_sequence,
    build_start_job, parse_operation_response, parse_status_response,
};
use printmaster_pwg_raster::{
    DuplexRotationPolicy, MediaType, PaperSize, PwgColorSpace, PwgPageHeader, PwgPrintQuality,
    RasterImage, decode_document, encode_single_page, fit_to_canvas, rotate_180, to_neutral_srgb,
    to_sgray, to_srgb, validate_media_combination,
};
use printmaster_transport::{
    BjnpClient, DeviceId, JobMetadata, PrinterSession, RAW_TCP_PRINT_PORT, RawTcpSession,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Maximum scanned pages retained in daemon RAM for preview/download.
const MAX_STORED_SCAN_PAGES: usize = 32;

/// Wire print protocol used when forwarding IPP jobs to the Canon MB5150.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireProtocol {
    Bjraster3,
    Pwg,
}

impl WireProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bjraster3 => "bjraster3",
            Self::Pwg => "pwg",
        }
    }
}

/// Static configuration for [`CanonBackend`].
#[derive(Debug, Clone)]
pub struct BackendConfig {
    pub printer_ip: Option<Ipv4Addr>,
    pub bjnp_port: u16,
    pub http_port: u16,
    pub timeout: Duration,
    pub protocol: WireProtocol,
    pub halftone: HalftoneAlgorithm,
    pub live_mode: bool,
}

/// Snapshot of live printer + scanner telemetry fetched via read-only probes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub updated_at_unix: u64,
    pub printer_host: Option<String>,
    pub printer_reachable: bool,
    pub printer_error: Option<String>,
    pub device_id: Option<DeviceId>,
    pub printer_status: Option<PrinterStatus>,
    pub scanner_reachable: bool,
    pub scanner_error: Option<String>,
    pub scanner_status: Option<ScannerStatus>,
    pub scanner_capabilities: Option<ScannerCapabilities>,
}

/// Human- and machine-readable wire frame preview returned by maintenance & settings endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireFramePreview {
    pub kind: &'static str,
    pub bytes: usize,
    pub text: String,
    pub hex: Option<String>,
}

/// One scanned page stored in daemon memory for Web UI download/preview.
#[derive(Debug, Clone)]
pub struct StoredScanPage {
    pub id: u64,
    pub page_number: u32,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Metadata summary of a stored scanned page (returned in JSON API).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanPageSummary {
    pub id: u64,
    pub page_number: u32,
    pub content_type: String,
    pub bytes: usize,
    pub url: String,
}

/// Request payload for `POST /api/maintenance`.
#[derive(Debug, Clone, Deserialize)]
pub struct MaintenanceRequest {
    pub op: String,
    #[serde(default = "default_ink_group")]
    pub group: String,
    #[serde(default)]
    pub execute: bool,
}

fn default_ink_group() -> String {
    "all".to_string()
}

/// Response payload for `POST /api/maintenance`.
#[derive(Debug, Clone, Serialize)]
pub struct MaintenanceResponse {
    pub dry_run: bool,
    pub executed: bool,
    pub op: String,
    pub group: String,
    pub frames: Vec<WireFramePreview>,
}

/// Request payload for `POST /api/settings`.
#[derive(Debug, Clone, Deserialize)]
pub struct SettingsRequest {
    pub silent_mode: Option<String>,
    pub silent_start: Option<String>,
    pub silent_end: Option<String>,
    pub dry_level: Option<u8>,
    pub paper_gap: Option<String>,
    pub feeder: Option<String>,
    pub auto_power_on: Option<bool>,
    pub auto_power_off: Option<String>,
    pub prevent_double_feed: Option<bool>,
    pub prevent_paper_jam: Option<bool>,
    pub ink_detection: Option<bool>,
    pub paper_size_detection: Option<bool>,
    #[serde(default)]
    pub execute: bool,
}

/// Response payload for `POST /api/settings`.
#[derive(Debug, Clone, Serialize)]
pub struct SettingsResponse {
    pub dry_run: bool,
    pub executed: bool,
    pub settings: Vec<DeviceSetting>,
    pub frames: Vec<WireFramePreview>,
}

/// Request payload for `POST /api/scan`.
#[derive(Debug, Clone, Deserialize)]
pub struct ScanRequest {
    #[serde(default = "default_scan_source")]
    pub source: String,
    #[serde(default = "default_scan_dpi")]
    pub dpi: u32,
    #[serde(default = "default_scan_color")]
    pub color: String,
    #[serde(default = "default_scan_format")]
    pub format: String,
    #[serde(default = "default_scan_region")]
    pub region: String,
    #[serde(default = "default_scan_intent")]
    pub intent: String,
    #[serde(default = "default_scan_compression")]
    pub compression: u32,
    #[serde(default)]
    pub sharpen: u32,
    #[serde(default)]
    pub execute: bool,
}

fn default_scan_source() -> String {
    "platen".to_string()
}
fn default_scan_dpi() -> u32 {
    300
}
fn default_scan_color() -> String {
    "color".to_string()
}
fn default_scan_format() -> String {
    "jpeg".to_string()
}
fn default_scan_region() -> String {
    "a4".to_string()
}
fn default_scan_intent() -> String {
    "document".to_string()
}
fn default_scan_compression() -> u32 {
    1
}

/// Response payload for `POST /api/scan`.
#[derive(Debug, Clone, Serialize)]
pub struct ScanResponse {
    pub dry_run: bool,
    pub executed: bool,
    pub settings: ScanSettings,
    pub request_xml: String,
    pub pages: Vec<ScanPageSummary>,
}

/// Error returned by backend API operations with an appropriate HTTP status code.
#[derive(Debug, Clone)]
pub struct BackendApiError {
    pub status: u16,
    pub message: String,
}

impl BackendApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: msg.into(),
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: 403,
            message: msg.into(),
        }
    }

    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self {
            status: 503,
            message: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: 500,
            message: msg.into(),
        }
    }
}

/// Live Canon MAXIFY MB5150 backend shared across IPP 2.0 and Web UI routes.
pub struct CanonBackend {
    config: BackendConfig,
    telemetry: RwLock<TelemetrySnapshot>,
    scan_pages: RwLock<(u64, VecDeque<StoredScanPage>)>,
}

impl CanonBackend {
    pub fn new(config: BackendConfig) -> Self {
        let initial = TelemetrySnapshot {
            printer_host: config.printer_ip.map(|ip| ip.to_string()),
            ..TelemetrySnapshot::default()
        };
        Self {
            config,
            telemetry: RwLock::new(initial),
            scan_pages: RwLock::new((1, VecDeque::new())),
        }
    }

    pub fn config(&self) -> &BackendConfig {
        &self.config
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        self.telemetry.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn list_scan_pages(&self) -> Vec<ScanPageSummary> {
        self.scan_pages
            .read()
            .map(|guard| {
                guard
                    .1
                    .iter()
                    .rev()
                    .map(|p| ScanPageSummary {
                        id: p.id,
                        page_number: p.page_number,
                        content_type: p.content_type.clone(),
                        bytes: p.bytes.len(),
                        url: format!("/api/scan/pages/{}", p.id),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get_scan_page(&self, id: u64) -> Option<StoredScanPage> {
        self.scan_pages
            .read()
            .ok()?
            .1
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    pub fn clear_scan_pages(&self) -> usize {
        let Ok(mut guard) = self.scan_pages.write() else {
            return 0;
        };
        let n = guard.1.len();
        guard.1.clear();
        n
    }

    /// Poll live read-only BJNP printer status and eSCL scanner status/capabilities,
    /// isolating failures per subsystem so one offline service never blanks the other.
    pub fn refresh_telemetry(&self, engine: &IppPrinterEngine) -> TelemetrySnapshot {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let Some(ip) = self.config.printer_ip else {
            let snap = TelemetrySnapshot {
                updated_at_unix: now,
                printer_host: None,
                printer_reachable: false,
                printer_error: Some(
                    "No printer IP configured or discovered (start with --printer-host <IP>)"
                        .to_string(),
                ),
                scanner_reachable: false,
                scanner_error: Some("No printer IP configured".to_string()),
                ..TelemetrySnapshot::default()
            };
            if let Ok(mut g) = self.telemetry.write() {
                *g = snap.clone();
            }
            return snap;
        };

        // 1. Printer telemetry via BJNP (0x0130 Device ID + 0x0120 IVEC status).
        let bjnp = BjnpClient::with_port(ip, self.config.bjnp_port).with_timeout(self.config.timeout);
        let (printer_reachable, printer_error, device_id, printer_status) =
            match (bjnp.get_device_id(), bjnp.get_status_raw()) {
                (Ok(dev_id), Ok(raw_xml)) => {
                    match parse_status_response(&String::from_utf8_lossy(&raw_xml)) {
                        Ok(st) => (true, None, Some(dev_id), Some(st)),
                        Err(e) => (
                            true,
                            Some(format!("IVEC status XML parse error: {e}")),
                            Some(dev_id),
                            None,
                        ),
                    }
                }
                (Err(e), _) | (_, Err(e)) => (false, Some(e.to_string()), None, None),
            };

        // 2. Scanner telemetry via eSCL v2.5 HTTP.
        let escl = EsclClient::new(ip.to_string())
            .with_port(self.config.http_port)
            .with_timeout(self.config.timeout);
        let (scanner_reachable, scanner_error, scanner_status, scanner_capabilities) =
            match (escl.get_status(), escl.get_capabilities()) {
                (Ok(st), Ok(caps)) => (true, None, Some(st), Some(caps)),
                (Ok(st), Err(e)) => (
                    true,
                    Some(format!("eSCL capabilities error: {e}")),
                    Some(st),
                    None,
                ),
                (Err(e), _) => (false, Some(e.to_string()), None, None),
            };

        // 3. Reflect live ink markers, loaded tray, and printer state into IPP 2.0 engine!
        if let Some(ref st) = printer_status {
            let rt = map_printer_status_to_ipp(st);
            engine.update_runtime_state(rt);
        }

        let snap = TelemetrySnapshot {
            updated_at_unix: now,
            printer_host: Some(ip.to_string()),
            printer_reachable,
            printer_error,
            device_id,
            printer_status,
            scanner_reachable,
            scanner_error,
            scanner_status,
            scanner_capabilities,
        };
        if let Ok(mut g) = self.telemetry.write() {
            *g = snap.clone();
        }
        snap
    }

    /// Preview or execute a Canon IVEC + BJL maintenance operation.
    pub fn handle_maintenance(
        &self,
        req: &MaintenanceRequest,
    ) -> Result<MaintenanceResponse, BackendApiError> {
        let group = parse_ink_group(&req.group)?;
        let cmd = parse_maint_op(&req.op, group)?;
        let meta = daemon_ivec_meta(&format!("PrintMaster Maintenance: {}", req.op));
        let frames = build_maintenance_sequence("00000001", true, Some(&meta), &cmd)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        let previews = frames_to_previews(&frames);
        if !req.execute {
            return Ok(MaintenanceResponse {
                dry_run: true,
                executed: false,
                op: req.op.clone(),
                group: req.group.clone(),
                frames: previews,
            });
        }

        if !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to send hardware commands)",
            ));
        }

        let ip = self.config.printer_ip.ok_or_else(|| {
            BackendApiError::unavailable("no printer IP configured for live maintenance")
        })?;

        if matches!(cmd, MaintenanceCommand::PowerOff) {
            let xml = match &frames[0] {
                WireFrame::IvecXml(x) => x.as_str(),
                _ => return Err(BackendApiError::internal("missing PowerOff XML frame")),
            };
            self.send_ivec_bjl(ip, &meta, None, Some(xml))
                .map_err(BackendApiError::unavailable)?;
        } else {
            let bjl = frames
                .iter()
                .find_map(|f| match f {
                    WireFrame::BjlBytes(b) => Some(b.as_slice()),
                    _ => None,
                })
                .ok_or_else(|| BackendApiError::internal("missing BJL payload"))?;
            self.send_ivec_bjl(ip, &meta, Some(bjl), None)
                .map_err(BackendApiError::unavailable)?;
        }

        Ok(MaintenanceResponse {
            dry_run: false,
            executed: true,
            op: req.op.clone(),
            group: req.group.clone(),
            frames: previews,
        })
    }

    /// Preview or apply persistent Canon IVEC + BJL `MSI` device settings.
    pub fn handle_settings(
        &self,
        req: &SettingsRequest,
    ) -> Result<SettingsResponse, BackendApiError> {
        let settings = collect_device_settings(req)?;
        let meta = daemon_ivec_meta("PrintMaster Device Settings");
        let frames = build_settings_sequence("00000001", true, Some(&meta), &settings)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let previews = frames_to_previews(&frames);

        if !req.execute {
            return Ok(SettingsResponse {
                dry_run: true,
                executed: false,
                settings,
                frames: previews,
            });
        }

        if !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to apply hardware settings)",
            ));
        }

        let ip = self.config.printer_ip.ok_or_else(|| {
            BackendApiError::unavailable("no printer IP configured for live settings")
        })?;
        let bjl = frames
            .iter()
            .find_map(|f| match f {
                WireFrame::BjlBytes(b) => Some(b.as_slice()),
                _ => None,
            })
            .ok_or_else(|| BackendApiError::internal("missing BJL settings payload"))?;
        self.send_ivec_bjl(ip, &meta, Some(bjl), None)
            .map_err(BackendApiError::unavailable)?;

        Ok(SettingsResponse {
            dry_run: false,
            executed: true,
            settings,
            frames: previews,
        })
    }

    /// Preview eSCL `<scan:ScanSettings>` XML or execute a live eSCL scan and store resulting pages.
    pub fn handle_scan(&self, req: &ScanRequest) -> Result<ScanResponse, BackendApiError> {
        let source =
            ScanSource::from_name(&req.source).map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let color_mode = ScanColorMode::from_name(&req.color)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let format =
            ScanFormat::from_name(&req.format).map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let intent =
            ScanIntent::from_name(&req.intent).map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let max_b = ScanRegion::mb5150_max(source);
        let region = ScanRegion::from_name(&req.region, max_b.width, max_b.height)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        let settings = ScanSettings {
            version: "2.5".to_string(),
            source,
            dpi: req.dpi,
            color_mode,
            format,
            intent: Some(intent),
            region,
            compression_factor: Some(req.compression),
            sharpen: Some(req.sharpen),
            include_document_format_ext: true,
        };

        let cached_caps = self.telemetry().scanner_capabilities;
        validate_scan_settings(&settings, cached_caps.as_ref())
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let request_xml = build_scan_settings_xml(&settings)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        if !req.execute {
            return Ok(ScanResponse {
                dry_run: true,
                executed: false,
                settings,
                request_xml,
                pages: vec![],
            });
        }

        if !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to execute physical scans)",
            ));
        }

        let ip = self.config.printer_ip.ok_or_else(|| {
            BackendApiError::unavailable("no scanner IP configured for live scanning")
        })?;
        let escl = EsclClient::new(ip.to_string())
            .with_port(self.config.http_port)
            .with_timeout(self.config.timeout);

        let scanned = escl
            .scan_all(&settings, true)
            .map_err(|e| BackendApiError::unavailable(e.to_string()))?;

        let mut summaries = Vec::with_capacity(scanned.len());
        if let Ok(mut guard) = self.scan_pages.write() {
            for p in scanned {
                let id = guard.0;
                guard.0 += 1;
                let summary = ScanPageSummary {
                    id,
                    page_number: p.page_number,
                    content_type: p.content_type.clone(),
                    bytes: p.bytes.len(),
                    url: format!("/api/scan/pages/{id}"),
                };
                guard.1.push_back(StoredScanPage {
                    id,
                    page_number: p.page_number,
                    content_type: p.content_type,
                    bytes: p.bytes,
                });
                while guard.1.len() > MAX_STORED_SCAN_PAGES {
                    guard.1.pop_front();
                }
                summaries.push(summary);
            }
        }

        Ok(ScanResponse {
            dry_run: false,
            executed: true,
            settings,
            request_xml,
            pages: summaries,
        })
    }

    fn send_ivec_bjl(
        &self,
        ip: Ipv4Addr,
        meta: &IvecJobMetadata,
        bjl: Option<&[u8]>,
        direct_xml: Option<&str>,
    ) -> Result<(), String> {
        let client = BjnpClient::with_port(ip, self.config.bjnp_port).with_timeout(self.config.timeout);
        let dev_id = client.get_device_id().map_err(|e| e.to_string())?;
        let job_meta = JobMetadata {
            host: meta.computer_name.clone(),
            user: meta.user_name.clone(),
            title: meta.job_name.clone(),
        };
        let mut session = client
            .open_session(&job_meta, Duration::from_secs(15))
            .map_err(|e| e.to_string())?;
        if dev_id.is_sleeping() {
            session
                .write_data(build_power_on("ModeA").as_bytes())
                .map_err(|e| e.to_string())?;
        }
        if let Some(xml) = direct_xml {
            session
                .write_data(xml.as_bytes())
                .map_err(|e| e.to_string())?;
            session.close_session().map_err(|e| e.to_string())?;
            return Ok(());
        }
        let bjl_bytes = bjl.ok_or_else(|| "missing BJL payload".to_string())?;
        session
            .write_data(build_start_job("00000001", true, Some(meta)).as_bytes())
            .map_err(|e| e.to_string())?;
        let mut active_job_id = "00000001".to_string();
        if let Ok(raw) = session.read_status() {
            if let Ok(resp) = parse_operation_response(&String::from_utf8_lossy(&raw)) {
                if resp.operation == "StartJobResponse" {
                    resp.ensure_ok().map_err(|e| e.to_string())?;
                    if let Some(id) = resp.job_id {
                        active_job_id = id;
                    }
                }
            }
        }
        session
            .write_data(build_mode_shift_enter(&active_job_id).as_bytes())
            .map_err(|e| e.to_string())?;
        session.write_data(bjl_bytes).map_err(|e| e.to_string())?;
        session
            .write_data(build_end_job(&active_job_id).as_bytes())
            .map_err(|e| e.to_string())?;
        session.close_session().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn dispatch_with_protocol(
        &self,
        req: &JobDispatchRequest,
        protocol: WireProtocol,
        halftone: HalftoneAlgorithm,
        allow_live: bool,
    ) -> Result<JobDispatchResult, String> {
        let (base_pages, incoming_pwg_duplex) =
            decode_incoming_document(&req.ticket.document_format, &req.document_data)?;
        let copies = req.ticket.copies.clamp(1, 99) as usize;
        let mut pages = Vec::with_capacity(base_pages.len() * copies);
        for _ in 0..copies {
            pages.extend(base_pages.iter().cloned());
        }
        let page_count = pages.len() as u32;
        let paper_size = PaperSize::from_name(&req.ticket.media).map_err(|e| e.to_string())?;
        let mono = matches!(
            req.ticket.color_mode.to_ascii_lowercase().as_str(),
            "monochrome" | "auto-monochrome" | "process-monochrome" | "bi-level"
        );
        let meta = IvecJobMetadata {
            job_name: req.ticket.job_name.clone(),
            user_name: req.ticket.user_name.clone(),
            computer_name: "printmasterd".to_string(),
            job_description: format!("ipp-job-{}", req.job_id),
        };

        let live_send = allow_live && self.config.live_mode;

        match protocol {
            WireProtocol::Bjraster3 => {
                let media =
                    BjMediaType::from_name(&req.ticket.media_type).map_err(|e| e.to_string())?;
                let quality = if req.ticket.print_quality >= 5 {
                    BjQuality::Fine
                } else {
                    BjQuality::Standard
                };
                let duplex = match req.ticket.sides.as_str() {
                    "two-sided-long-edge" => BjDuplexMode::LongEdge,
                    "two-sided-short-edge" => BjDuplexMode::ShortEdge,
                    _ => BjDuplexMode::Off,
                };
                let opts = BjJobOptions::new(paper_size, media, quality, mono, duplex, halftone);
                let encoded = encode_bj_job(&pages, &opts).map_err(|e| e.to_string())?;
                let wire_bytes = encoded.bytes.len();

                if live_send {
                    let ip = self.config.printer_ip.ok_or_else(|| {
                        "live printing enabled but no printer IP is configured".to_string()
                    })?;
                    self.send_bjraster3_live(ip, &meta, &encoded.bytes)?;
                }

                Ok(JobDispatchResult {
                    pages_printed: page_count,
                    wire_protocol: WireProtocol::Bjraster3.as_str().to_string(),
                    wire_bytes,
                    dry_run: !live_send,
                })
            }
            WireProtocol::Pwg => {
                let media_type =
                    MediaType::from_name(&req.ticket.media_type).map_err(|e| e.to_string())?;
                let duplex = match req.ticket.sides.as_str() {
                    "two-sided-long-edge" => DuplexMode::LongEdge,
                    "two-sided-short-edge" => DuplexMode::ShortEdge,
                    _ => DuplexMode::Off,
                };
                let (canvas_w, canvas_h) =
                    validate_media_combination(paper_size, media_type, duplex.is_enabled())
                        .map_err(|e| e.to_string())?;
                // When CUPS already formatted incoming PWG Raster with `*cupsBackSide: Rotated`,
                // back-side pages are already rotated 180 deg; avoid double-rotating them.
                let rotation = match duplex {
                    DuplexMode::LongEdge if !incoming_pwg_duplex => {
                        DuplexRotationPolicy::CanonIvecOddPages180
                    }
                    DuplexMode::Off | DuplexMode::ShortEdge | DuplexMode::LongEdge => {
                        DuplexRotationPolicy::None
                    }
                };
                let quality_pwg = match req.ticket.print_quality {
                    3 => PwgPrintQuality::Draft,
                    5 => PwgPrintQuality::High,
                    _ => PwgPrintQuality::Normal,
                };
                let quality_ivec = match req.ticket.print_quality {
                    5 => PrintQuality::Best,
                    _ => PrintQuality::Normal,
                };
                let header = PwgPageHeader::for_mb5150(
                    paper_size,
                    media_type,
                    PwgColorSpace::Srgb,
                    quality_pwg,
                    duplex.is_enabled(),
                    matches!(duplex, DuplexMode::ShortEdge),
                )
                .map_err(|e| e.to_string())?;

                let mut encoded_pages = Vec::with_capacity(pages.len());
                let mut total_bytes = 0usize;
                for (idx, src) in pages.into_iter().enumerate() {
                    let pnum = (idx + 1) as u32;
                    let fitted = fit_to_canvas(&src, canvas_w, canvas_h).map_err(|e| e.to_string())?;
                    let colored = if mono {
                        to_neutral_srgb(&fitted)
                    } else {
                        to_srgb(&fitted)
                    };
                    let oriented = if rotation.should_rotate_page(pnum) {
                        rotate_180(&colored)
                    } else {
                        colored
                    };
                    let pwg = encode_single_page(&header, &oriented.pixels)
                        .map_err(|e| e.to_string())?;
                    total_bytes += pwg.len();
                    encoded_pages.push(pwg);
                }

                if live_send {
                    let ip = self.config.printer_ip.ok_or_else(|| {
                        "live printing enabled but no printer IP is configured".to_string()
                    })?;
                    let ivec_cfg = PrintJobConfig {
                        paper_size: paper_size.pwg_name().to_string(),
                        paper_type: media_type.pwg_name().to_string(),
                        borderless: false,
                        color_mode: if mono {
                            PrintColorMode::Monochrome
                        } else {
                            PrintColorMode::Color
                        },
                        duplex,
                        quality: Some(quality_ivec),
                    };
                    self.send_pwg_live(ip, &meta, &ivec_cfg, &encoded_pages)?;
                }

                Ok(JobDispatchResult {
                    pages_printed: page_count,
                    wire_protocol: WireProtocol::Pwg.as_str().to_string(),
                    wire_bytes: total_bytes,
                    dry_run: !live_send,
                })
            }
        }
    }

    /// Open a live LAN print session: prefers Raw TCP port 9100 (verified live on MB5150
    /// without BJNP 64 KiB chunk deadlocks), falling back cleanly to BJNP if 9100 is unavailable.
    fn open_print_session(
        &self,
        ip: Ipv4Addr,
        meta: &IvecJobMetadata,
    ) -> Result<(Box<dyn PrinterSession>, bool), String> {
        let client =
            BjnpClient::with_port(ip, self.config.bjnp_port).with_timeout(self.config.timeout);
        let is_sleeping = client
            .get_device_id()
            .map(|d| d.is_sleeping())
            .unwrap_or(false);

        if let Ok(raw) = RawTcpSession::connect(ip, RAW_TCP_PRINT_PORT, self.config.timeout) {
            return Ok((Box::new(raw), is_sleeping));
        }

        let job_meta = JobMetadata {
            host: meta.computer_name.clone(),
            user: meta.user_name.clone(),
            title: meta.job_name.clone(),
        };
        let session = client
            .open_session(&job_meta, Duration::from_secs(20))
            .map_err(|e| e.to_string())?;
        Ok((Box::new(session), is_sleeping))
    }

    fn send_bjraster3_live(
        &self,
        ip: Ipv4Addr,
        meta: &IvecJobMetadata,
        bj_bytes: &[u8],
    ) -> Result<(), String> {
        let (mut session, is_sleeping) = self.open_print_session(ip, meta)?;
        if is_sleeping {
            session
                .write_data(build_power_on("ModeA").as_bytes())
                .map_err(|e| e.to_string())?;
        }
        session
            .write_data(build_start_job("00000001", true, Some(meta)).as_bytes())
            .map_err(|e| e.to_string())?;
        let mut active_job_id = "00000001".to_string();
        if let Ok(raw) = session.read_status() {
            if let Ok(resp) = parse_operation_response(&String::from_utf8_lossy(&raw)) {
                if resp.operation == "StartJobResponse" {
                    resp.ensure_ok().map_err(|e| e.to_string())?;
                    if let Some(id) = resp.job_id {
                        active_job_id = id;
                    }
                }
            }
        }
        session
            .write_data(build_mode_shift_enter(&active_job_id).as_bytes())
            .map_err(|e| e.to_string())?;
        if let Err(e) = session.write_data(bj_bytes) {
            // Roll back ModeShift(1) cleanly so the printer is never left stuck in BJRaster3 mode.
            let _ = session.write_data(&[0x1b, b'(', b'b', 0x01, 0x00, 0x00, 0x1b, b'@']);
            let _ = session.write_data(build_end_job(&active_job_id).as_bytes());
            let _ = session.close();
            return Err(e.to_string());
        }
        session
            .write_data(build_end_job(&active_job_id).as_bytes())
            .map_err(|e| e.to_string())?;
        session.close().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn send_pwg_live(
        &self,
        ip: Ipv4Addr,
        meta: &IvecJobMetadata,
        ivec_cfg: &PrintJobConfig,
        pages: &[Vec<u8>],
    ) -> Result<(), String> {
        let (mut session, is_sleeping) = self.open_print_session(ip, meta)?;
        if is_sleeping {
            session
                .write_data(build_power_on("ModeA").as_bytes())
                .map_err(|e| e.to_string())?;
        }
        session
            .write_data(build_start_job("00000001", true, Some(meta)).as_bytes())
            .map_err(|e| e.to_string())?;
        let mut active_job_id = "00000001".to_string();
        if let Ok(raw) = session.read_status() {
            if let Ok(resp) = parse_operation_response(&String::from_utf8_lossy(&raw)) {
                if resp.operation == "StartJobResponse" {
                    resp.ensure_ok().map_err(|e| e.to_string())?;
                    if let Some(id) = resp.job_id {
                        active_job_id = id;
                    }
                }
            }
        }
        let sjc = build_set_job_configuration(&active_job_id, MismatchMode::None, None)
            .map_err(|e| e.to_string())?;
        session.write_data(sjc.as_bytes()).map_err(|e| e.to_string())?;
        let cfg = build_set_configuration(&active_job_id, ivec_cfg).map_err(|e| e.to_string())?;
        session.write_data(cfg.as_bytes()).map_err(|e| e.to_string())?;
        for (idx, pwg) in pages.iter().enumerate() {
            let has_next = idx + 1 < pages.len();
            session
                .write_data(build_set_page_configuration(&active_job_id, has_next).as_bytes())
                .map_err(|e| e.to_string())?;
            let hdr = build_send_data(&active_job_id, SendDataFormat::PwgRaster, pwg.len())
                .map_err(|e| e.to_string())?;
            session.write_data(hdr.as_bytes()).map_err(|e| e.to_string())?;
            session.write_data(pwg).map_err(|e| e.to_string())?;
        }
        session
            .write_data(build_end_job(&active_job_id).as_bytes())
            .map_err(|e| e.to_string())?;
        session.close().map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl PrintDispatcher for CanonBackend {
    fn dispatch(&self, req: JobDispatchRequest) -> Result<JobDispatchResult, String> {
        // Honour explicit override tags embedded by `POST /api/print/test` if present,
        // otherwise use daemon defaults.
        let (proto, halftone, allow_live) = if let Some(rest) = req.ticket.user_name.strip_prefix("pm-test:") {
            let mut parts = rest.split(':');
            let p = match parts.next() {
                Some("pwg") => WireProtocol::Pwg,
                _ => WireProtocol::Bjraster3,
            };
            let h = match parts.next() {
                Some("bayer") => HalftoneAlgorithm::OrderedBayer8x8,
                _ => HalftoneAlgorithm::FloydSteinberg,
            };
            let exec = parts.next() == Some("live");
            (p, h, exec)
        } else {
            (self.config.protocol, self.config.halftone, true)
        };
        self.dispatch_with_protocol(&req, proto, halftone, allow_live)
    }
}

fn decode_incoming_document(format: &str, data: &[u8]) -> Result<(Vec<RasterImage>, bool), String> {
    if data.is_empty() {
        return Err("document payload is empty".to_string());
    }
    if format.eq_ignore_ascii_case("image/pwg-raster") || data.starts_with(b"RaS2") {
        let pages = decode_document(data).map_err(|e| format!("invalid PWG Raster document: {e}"))?;
        let incoming_duplex = pages.iter().any(|p| p.header.duplex);
        let mut out = Vec::with_capacity(pages.len());
        for p in pages {
            let img = RasterImage::new(
                p.header.width,
                p.header.height,
                p.header.color_space,
                p.pixels,
            )
            .map_err(|e| e.to_string())?;
            out.push(img);
        }
        return Ok((out, incoming_duplex));
    }

    let dyn_img =
        image::load_from_memory(data).map_err(|e| format!("failed to decode {format} image: {e}"))?;
    let rgba = dyn_img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        if a == 255 {
            rgb.extend_from_slice(&[r, g, b]);
        } else {
            let a_u = a as u32;
            let inv = 255 - a_u;
            let blend = |c: u8| -> u8 { ((c as u32 * a_u + 255 * inv + 127) / 255) as u8 };
            rgb.extend_from_slice(&[blend(r), blend(g), blend(b)]);
        }
    }
    let img = RasterImage::new(w, h, PwgColorSpace::Srgb, rgb).map_err(|e| e.to_string())?;
    let _ = to_sgray; // keep import clean when sgray conversion is needed
    Ok((vec![img], false))
}

fn map_printer_status_to_ipp(st: &PrinterStatus) -> PrinterRuntimeState {
    let mut rt = PrinterRuntimeState::default();

    // State + state reasons
    let status_lower = st.status.as_deref().unwrap_or("idle").to_ascii_lowercase();
    if status_lower.contains("error") || status_lower.contains("stopped") {
        rt.state = IppPrinterState::Stopped;
        rt.state_reasons = vec!["other-error".to_string()];
    } else if status_lower.contains("print") || status_lower.contains("process") {
        rt.state = IppPrinterState::Processing;
        rt.state_reasons = vec!["moving-to-paused".to_string()];
    } else {
        rt.state = IppPrinterState::Idle;
        rt.state_reasons = vec!["none".to_string()];
    }

    if let Some(ref b) = st.bscce {
        if !b.active_operator_calls().is_empty() {
            rt.state = IppPrinterState::Stopped;
            rt.state_reasons = vec!["media-needed".to_string()];
        } else if !b.active_warnings().is_empty() {
            rt.state_reasons = vec!["marker-supply-low-warning".to_string()];
        }
    }

    // Loaded cassette media
    if let Some(tray) = st.trays.first() {
        if let Some(ref sz) = tray.paper_size {
            rt.media_ready = sz.clone();
        }
        if let Some(ref ty) = tray.paper_type {
            rt.media_type_ready = ty.clone();
        }
    }

    // Live pigment ink markers
    if !st.markers.is_empty() {
        rt.markers = st
            .markers
            .iter()
            .map(|m| {
                let (name, color_hex) = match m.color.to_ascii_uppercase().as_str() {
                    "BK" | "K" | "PGBK" => ("Black (PGI-2500)", "#111111"),
                    "C" => ("Cyan (PGI-2500)", "#00AEEF"),
                    "M" => ("Magenta (PGI-2500)", "#EC008C"),
                    "Y" => ("Yellow (PGI-2500)", "#FFF200"),
                    _ => (m.color.as_str(), "#666666"),
                };
                MarkerSupply {
                    name: name.to_string(),
                    color_hex: color_hex.to_string(),
                    supply_type: "ink-cartridge".to_string(),
                    level: m.level.map(i32::from).unwrap_or(-2),
                    low_level: 15,
                    high_level: 100,
                }
            })
            .collect();
    }

    rt
}

fn parse_ink_group(s: &str) -> Result<InkGroup, BackendApiError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "all" => Ok(InkGroup::All),
        "black" | "bk" => Ok(InkGroup::Black),
        "color" | "cmy" => Ok(InkGroup::Color),
        other => Err(BackendApiError::bad_request(format!(
            "invalid ink group {other:?} (expected all, black, or color)"
        ))),
    }
}

fn parse_maint_op(s: &str, group: InkGroup) -> Result<MaintenanceCommand, BackendApiError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "nozzle-check" | "nozzle_check" => Ok(MaintenanceCommand::NozzleCheck),
        "clean" => Ok(MaintenanceCommand::Cleaning(group)),
        "deep-clean" | "deep_clean" => Ok(MaintenanceCommand::DeepCleaning(group)),
        "system-clean" | "system_clean" => Ok(MaintenanceCommand::SystemCleaning),
        "agitate" | "ink-agitation" => Ok(MaintenanceCommand::InkAgitation),
        "auto-align" | "auto_align" => Ok(MaintenanceCommand::AutoHeadAlignment),
        "manual-align-1" => Ok(MaintenanceCommand::ManualHeadAlignment1),
        "manual-align-2" => Ok(MaintenanceCommand::ManualHeadAlignment2),
        "align-check" | "align_check" => Ok(MaintenanceCommand::HeadAlignmentCheck),
        "roller-clean" | "roller_clean" => Ok(MaintenanceCommand::RollerCleaning),
        "platen-clean" | "platen_clean" => Ok(MaintenanceCommand::PlatenCleaning),
        "sheet-clean" | "sheet_clean" => Ok(MaintenanceCommand::SheetCleaning),
        "power-off" | "power_off" => Ok(MaintenanceCommand::PowerOff),
        other => Err(BackendApiError::bad_request(format!(
            "unknown maintenance operation {other:?}"
        ))),
    }
}

fn collect_device_settings(req: &SettingsRequest) -> Result<Vec<DeviceSetting>, BackendApiError> {
    let mut out = Vec::new();
    if let Some(ref sm) = req.silent_mode {
        let mode = match sm.trim().to_ascii_lowercase().as_str() {
            "off" => SilentModeSetting::Off,
            "on" => SilentModeSetting::On,
            "scheduled" => SilentModeSetting::Scheduled,
            other => {
                return Err(BackendApiError::bad_request(format!(
                    "invalid silent_mode {other:?} (expected off, on, or scheduled)"
                )));
            }
        };
        out.push(DeviceSetting::SilentMode(mode));
    }
    match (
        req.silent_start.as_deref().filter(|s| !s.trim().is_empty()),
        req.silent_end.as_deref().filter(|s| !s.trim().is_empty()),
    ) {
        (Some(st), Some(en)) => out.push(DeviceSetting::SilentSchedule {
            start_hhmm: st.trim().to_string(),
            end_hhmm: en.trim().to_string(),
        }),
        (Some(_), None) | (None, Some(_)) => {
            return Err(BackendApiError::bad_request(
                "silent_start and silent_end must both be supplied (HHMM)",
            ));
        }
        (None, None) => {}
    }
    if let Some(dry) = req.dry_level {
        out.push(DeviceSetting::DryLevel(dry));
    }
    if let Some(ref gap) = req.paper_gap {
        let g = match gap.trim().to_ascii_lowercase().as_str() {
            "auto" => PaperGapMode::Auto,
            "wide" => PaperGapMode::Wide,
            other => {
                return Err(BackendApiError::bad_request(format!(
                    "invalid paper_gap {other:?} (expected auto or wide)"
                )));
            }
        };
        out.push(DeviceSetting::PaperGap(g));
    }
    if let Some(ref f) = req.feeder {
        let feeder = match f.trim().to_ascii_lowercase().as_str() {
            "asf" => FeederSource::Asf,
            "fsf" => FeederSource::Fsf,
            other => {
                return Err(BackendApiError::bad_request(format!(
                    "invalid feeder {other:?} (expected asf or fsf)"
                )));
            }
        };
        out.push(DeviceSetting::PlainPaperFeeder(feeder));
    }
    if let Some(v) = req.auto_power_on {
        out.push(DeviceSetting::AutoPowerOn(v));
    }
    if let Some(ref apo) = req.auto_power_off {
        let trimmed = apo.trim();
        if !trimmed.is_empty() {
            if trimmed.eq_ignore_ascii_case("off") || trimmed.eq_ignore_ascii_case("disable") {
                out.push(DeviceSetting::AutoPowerOff(None));
            } else {
                let mins: u16 = trimmed.parse().map_err(|_| {
                    BackendApiError::bad_request(format!(
                        "invalid auto_power_off {trimmed:?} (expected off, 15, 30, 60, 120, or 240)"
                    ))
                })?;
                out.push(DeviceSetting::AutoPowerOff(Some(mins)));
            }
        }
    }
    if let Some(v) = req.prevent_double_feed {
        out.push(DeviceSetting::PreventDoubleFeed(v));
    }
    if let Some(v) = req.prevent_paper_jam {
        out.push(DeviceSetting::PreventPaperJam(v));
    }
    if let Some(v) = req.ink_detection {
        out.push(DeviceSetting::InkDetection(v));
    }
    if let Some(v) = req.paper_size_detection {
        out.push(DeviceSetting::PaperSizeDetection(v));
    }
    if out.is_empty() {
        return Err(BackendApiError::bad_request(
            "select at least one setting to preview or apply",
        ));
    }
    Ok(out)
}

fn frames_to_previews(frames: &[WireFrame]) -> Vec<WireFramePreview> {
    frames
        .iter()
        .map(|f| match f {
            WireFrame::IvecXml(xml) => WireFramePreview {
                kind: "ivec_xml",
                bytes: xml.len(),
                text: xml.clone(),
                hex: None,
            },
            WireFrame::BjlBytes(b) => WireFramePreview {
                kind: "bjl_bytes",
                bytes: b.len(),
                text: escape_ascii_preview(b),
                hex: Some(
                    b.iter()
                        .map(|x| format!("{x:02x}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
            },
        })
        .collect()
}

fn escape_ascii_preview(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(b as char),
            other => out.push_str(&format!("\\x{other:02x}")),
        }
    }
    out
}

fn daemon_ivec_meta(title: &str) -> IvecJobMetadata {
    IvecJobMetadata {
        job_name: title.to_string(),
        user_name: "printmasterd".to_string(),
        computer_name: "localhost".to_string(),
        job_description: "printmasterd-webui".to_string(),
    }
}
