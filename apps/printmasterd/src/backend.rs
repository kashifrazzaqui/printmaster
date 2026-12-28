//! Real Canon MAXIFY MB5150 hardware backend for `printmasterd`.
//!
//! Wires IPP 2.0 jobs, live read-only telemetry polling (BJNP + IVEC + eSCL),
//! maintenance (IVEC + BJL), persistent device settings (IVEC + BJL MSI), and
//! eSCL v2.5 scanning to the workspace protocol crates without stubs or faked state.

use crate::history::{HistoryAnalytics, HistoryStore};
use crate::notify::MacNotifier;
use crate::state::{
    AdfAutoScanConfig, NotificationConfig, NozzleGuardianStatus, PersistentDaemonState,
    now_unix_secs,
};
use printmaster_bjraster3::{
    BjDuplexMode, BjJobOptions, BjMediaType, BjQuality, HalftoneAlgorithm,
    encode_job as encode_bj_job,
};
use printmaster_escl::{
    EsclClient, ScanColorMode, ScanContentType, ScanFormat, ScanIntent, ScanRegion, ScanSettings,
    ScanSource, ScannerCapabilities, ScannerStatus, build_scan_settings_xml,
    validate_scan_settings,
};
use printmaster_ipp_server::{
    IppJobRecord, IppJobState, IppPrinterEngine, IppPrinterState, JobDispatchRequest,
    JobDispatchResult, JobTicket, MarkerSupply, PrintDispatcher, PrinterRuntimeState,
    status as ipp_status,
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
    DuplexRotationPolicy, InkCoverageEstimate, MediaType, NOZZLE_STRIP_SLOTS, PaperSize,
    PwgColorSpace, PwgPageHeader, PwgPrintQuality, RasterImage, aggregate_job_coverage,
    decode_packbits_plane, encode_single_page, estimate_page_ink_coverage, impose_booklet,
    into_fitted, into_rotated_180, into_sgray, into_srgb, is_packbits_plane_all_white,
    reframe_raw_pwg_page, render_nozzle_micro_strip, split_pwg_pages, validate_media_combination,
};
use printmaster_scan_pipeline::{
    OcrStatus, RawScanPage, ScanPipelineOptions, process_scanned_pages,
};
use printmaster_transport::{
    BjnpClient, DeviceId, JobMetadata, PrinterSession, RAW_TCP_PRINT_PORT, RawTcpSession,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum scanned pages retained in daemon RAM for preview/download.
const MAX_STORED_SCAN_PAGES: usize = 32;
/// Maximum combined PDF scan bundles retained in daemon RAM for download.
const MAX_STORED_SCAN_DOCS: usize = 16;
/// Maximum paused Hold-Mode print jobs retained in RAM simultaneously.
const MAX_HELD_JOBS: usize = 16;
/// Maximum thumbnail width in pixels for held-job visual preview.
const MAX_THUMBNAIL_WIDTH_PX: u32 = 320;
/// Maximum raw JPEG size eligible for direct IVEC `SendData(JPEG)` passthrough (MB5150 advertises 12 MiB).
const MAX_JPEG_PASSTHROUGH_BYTES: usize = 12 * 1024 * 1024;
/// Average per-page PackBits size above which color PWG Raster jobs switch to full-resolution
/// 600 dpi baseline JPEG (`q=90`) to avoid ~9 MB/page lossless wire bloat on screenshot/photo PDFs.
const PWG_COLOR_JPEG_AVG_THRESHOLD_BYTES: usize = 1_500_000;
/// Single-page PackBits peak threshold triggering the 600 dpi color JPEG fast path.
const PWG_COLOR_JPEG_PEAK_THRESHOLD_BYTES: usize = 2_500_000;
/// Baseline JPEG quality for the 600 dpi color fast path (verified crisp on MB5150 FW 4.011).
const COLOR_JPEG_FASTPATH_QUALITY: u8 = 90;
/// Minimum interval between asynchronous early-wake probes triggered by `Create-Job`.
const EARLY_WAKE_COOLDOWN: Duration = Duration::from_secs(15);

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
    pub auto_discover: bool,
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
    #[serde(default)]
    pub skew_deg: f32,
    #[serde(default)]
    pub deskewed: bool,
    #[serde(default)]
    pub ocr_chars: usize,
}

/// Combined multi-page PDF document produced by the smart scan pipeline.
#[derive(Debug, Clone)]
pub struct StoredScanDocument {
    pub id: u64,
    pub created_at_unix: u64,
    pub filename: String,
    pub page_count: usize,
    pub dropped_blank_pages: Vec<u32>,
    pub ocr_status: OcrStatus,
    pub ocr_text: String,
    pub bytes: Vec<u8>,
}

/// JSON summary of a stored merged PDF scan document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanDocumentSummary {
    pub id: u64,
    pub created_at_unix: u64,
    pub filename: String,
    pub page_count: usize,
    pub dropped_blank_pages: Vec<u32>,
    pub ocr_status: OcrStatus,
    pub ocr_chars: usize,
    pub ocr_preview: String,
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
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default = "default_scan_compression")]
    pub compression: u32,
    #[serde(default)]
    pub sharpen: u32,
    #[serde(default)]
    pub background_reduction: bool,
    #[serde(default)]
    pub drop_blank: bool,
    #[serde(default)]
    pub deskew: bool,
    #[serde(default)]
    pub enhance_contrast: bool,
    #[serde(default)]
    pub ocr: bool,
    #[serde(default)]
    pub merge_pdf: bool,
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
    pub dropped_blank_pages: Vec<u32>,
    pub ocr_status: OcrStatus,
    pub ocr_preview: String,
    pub document: Option<ScanDocumentSummary>,
}

/// Request payload for `POST /api/copy` (1-click Photocopy).
#[derive(Debug, Clone, Deserialize)]
pub struct CopyRequest {
    #[serde(default = "default_scan_source")]
    pub source: String,
    #[serde(default = "default_scan_dpi")]
    pub dpi: u32,
    #[serde(default)]
    pub mono: bool,
    #[serde(default = "default_copy_duplex")]
    pub duplex_out: String,
    #[serde(default = "default_copy_paper")]
    pub paper_size: String,
    #[serde(default = "default_copy_count")]
    pub copies: u32,
    #[serde(default = "default_copy_quality")]
    pub quality: String,
    #[serde(default = "default_true_flag")]
    pub background_reduction: bool,
    #[serde(default)]
    pub drop_blank: bool,
    #[serde(default = "default_true_flag")]
    pub deskew: bool,
    #[serde(default = "default_true_flag")]
    pub enhance_contrast: bool,
    #[serde(default)]
    pub execute: bool,
}

fn default_copy_duplex() -> String {
    "off".to_string()
}
fn default_copy_paper() -> String {
    "a4".to_string()
}
fn default_copy_count() -> u32 {
    1
}
fn default_copy_quality() -> String {
    "standard".to_string()
}
fn default_true_flag() -> bool {
    true
}

/// Response payload for `POST /api/copy`.
#[derive(Debug, Clone, Serialize)]
pub struct CopyResponse {
    pub dry_run: bool,
    pub executed: bool,
    pub scan_settings: ScanSettings,
    pub scan_xml: String,
    pub paper_size: String,
    pub mono: bool,
    pub duplex_out: String,
    pub copies: u32,
    pub pages_scanned: usize,
    pub dropped_blank_pages: Vec<u32>,
    pub pages_printed: usize,
    pub wire_bytes: usize,
}

/// Request payload for `POST /api/nozzle-guardian/strip`.
#[derive(Debug, Clone, Deserialize)]
pub struct NozzleStripRequest {
    pub slot: Option<u8>,
    #[serde(default = "default_copy_paper")]
    pub paper_size: String,
    #[serde(default)]
    pub execute: bool,
}

/// Response payload for `POST /api/nozzle-guardian/strip`.
#[derive(Debug, Clone, Serialize)]
pub struct NozzleStripResponse {
    pub dry_run: bool,
    pub executed: bool,
    pub slot_used: u8,
    pub next_slot: u8,
    pub wire_bytes: usize,
    pub status: NozzleGuardianStatus,
}

/// Request payload for `POST /api/nozzle-guardian/config`.
#[derive(Debug, Clone, Deserialize)]
pub struct NozzleConfigRequest {
    pub dormant_threshold_days: Option<u32>,
    pub next_strip_slot: Option<u8>,
}

/// Request payload for `POST /api/automations`.
#[derive(Debug, Clone, Deserialize)]
pub struct AutomationsUpdateRequest {
    pub adf_auto_scan: Option<AdfAutoScanConfig>,
    pub notifications: Option<NotificationConfig>,
    pub hold_mode: Option<bool>,
}

/// Stored preview + original payload for a paused Hold-Mode IPP job.
#[derive(Debug, Clone)]
struct StoredHeldJob {
    job_id: i32,
    ticket: JobTicket,
    document_data: Vec<u8>,
    created_at_unix: u64,
    thumbnails_png: Vec<Vec<u8>>,
    coverage: InkCoverageEstimate,
}

/// JSON preview returned by `GET /api/jobs/{id}/preview`.
#[derive(Debug, Clone, Serialize)]
pub struct HeldJobPreview {
    pub job_id: i32,
    pub created_at_unix: u64,
    pub ticket: JobTicket,
    pub page_count: usize,
    pub booklet_sheets_if_folded: usize,
    pub coverage: InkCoverageEstimate,
    pub thumbnails: Vec<String>,
}

/// Request payload for `POST /api/jobs/{id}/release`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReleaseJobRequest {
    pub mono: Option<bool>,
    #[serde(default)]
    pub booklet: bool,
    pub copies: Option<u32>,
    /// Defaults to the daemon's `live_mode` when omitted; setting `true` in dry-run mode returns 403.
    pub execute: Option<bool>,
}

/// Request payload for `POST /api/print/file` (direct image/PWG upload + folded booklet builder).
#[derive(Debug, Clone, Deserialize)]
pub struct FilePrintRequest {
    #[serde(default = "default_upload_name")]
    pub filename: String,
    #[serde(default = "default_upload_ct")]
    pub content_type: String,
    /// One or more base64-encoded files (PNG, JPEG, BMP, or PWG Raster); multiple files concatenate as pages.
    #[serde(default)]
    pub files_base64: Vec<String>,
    /// Single-file convenience alias for `files_base64`.
    pub data_base64: Option<String>,
    #[serde(default = "default_copy_paper")]
    pub paper_size: String,
    #[serde(default = "default_plain_media")]
    pub media_type: String,
    #[serde(default = "default_copy_quality")]
    pub quality: String,
    #[serde(default)]
    pub mono: bool,
    #[serde(default = "default_copy_duplex")]
    pub duplex: String,
    #[serde(default)]
    pub booklet: bool,
    #[serde(default = "default_copy_count")]
    pub copies: u32,
    #[serde(default)]
    pub execute: bool,
}

fn default_upload_name() -> String {
    "Uploaded Document".to_string()
}
fn default_upload_ct() -> String {
    "image/png".to_string()
}
fn default_plain_media() -> String {
    "plain".to_string()
}

/// Response payload for `POST /api/print/file`.
#[derive(Debug, Clone, Serialize)]
pub struct FilePrintResponse {
    pub dry_run: bool,
    pub executed: bool,
    pub filename: String,
    pub source_pages: usize,
    pub printed_sides: usize,
    pub booklet: bool,
    pub booklet_sheets: usize,
    pub mono: bool,
    pub wire_protocol: String,
    pub wire_bytes: usize,
    pub coverage: InkCoverageEstimate,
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

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: msg.into(),
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: 409,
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
    resolved_printer_ip: RwLock<Option<Ipv4Addr>>,
    data_dir: PathBuf,
    persistent: RwLock<PersistentDaemonState>,
    history: Mutex<HistoryStore>,
    notifier: MacNotifier,
    telemetry: RwLock<TelemetrySnapshot>,
    scan_pages: RwLock<(u64, VecDeque<StoredScanPage>)>,
    scan_docs: RwLock<(u64, VecDeque<StoredScanDocument>)>,
    held_jobs: RwLock<BTreeMap<i32, StoredHeldJob>>,
    last_wake_attempt: Mutex<Option<Instant>>,
}

impl CanonBackend {
    pub fn new(config: BackendConfig) -> Self {
        let data_dir = PersistentDaemonState::default_data_dir();
        Self::with_data_dir(config, data_dir)
    }

    pub fn with_data_dir(config: BackendConfig, data_dir: PathBuf) -> Self {
        let persistent = PersistentDaemonState::load_from_dir(&data_dir);
        let history = HistoryStore::load_from_dir(&data_dir);
        let initial_ip = config.printer_ip;
        let initial = TelemetrySnapshot {
            printer_host: initial_ip.map(|ip| ip.to_string()),
            ..TelemetrySnapshot::default()
        };
        Self {
            config,
            resolved_printer_ip: RwLock::new(initial_ip),
            data_dir,
            persistent: RwLock::new(persistent),
            history: Mutex::new(history),
            notifier: MacNotifier::new(),
            telemetry: RwLock::new(initial),
            scan_pages: RwLock::new((1, VecDeque::new())),
            scan_docs: RwLock::new((1, VecDeque::new())),
            held_jobs: RwLock::new(BTreeMap::new()),
            last_wake_attempt: Mutex::new(None),
        }
    }

    /// Return the configured or most recently auto-discovered Canon printer IPv4 address.
    pub fn active_printer_ip(&self) -> Option<Ipv4Addr> {
        self.resolved_printer_ip
            .read()
            .ok()
            .and_then(|g| *g)
            .or(self.config.printer_ip)
    }

    fn try_rediscover_printer_ip(&self) -> Option<Ipv4Addr> {
        if !self.config.auto_discover {
            return self.active_printer_ip();
        }
        let discovered = BjnpClient::discover_on_port(self.config.bjnp_port, self.config.timeout)
            .ok()
            .and_then(|found| found.into_iter().find_map(|p| p.ip));
        if let Some(ip) = discovered {
            if let Ok(mut guard) = self.resolved_printer_ip.write() {
                if *guard != Some(ip) {
                    eprintln!("printmasterd: auto-discovered Canon printer at {ip}");
                    *guard = Some(ip);
                }
            }
            return Some(ip);
        }
        self.active_printer_ip()
    }

    pub fn persistent_state(&self) -> PersistentDaemonState {
        self.persistent
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn nozzle_guardian_status(&self) -> NozzleGuardianStatus {
        self.persistent_state()
            .nozzle_guardian
            .snapshot(now_unix_secs())
    }

    fn mutate_persistent(&self, f: impl FnOnce(&mut PersistentDaemonState)) {
        if let Ok(mut guard) = self.persistent.write() {
            f(&mut guard);
            let _ = guard.save_to_dir(&self.data_dir);
        }
    }

    pub fn send_test_notification(&self) -> bool {
        self.notifier.send_dedup(
            "test",
            "Notifications Active",
            "PrintMaster alerts are connected to macOS Notification Center.",
            Duration::ZERO,
        )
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
                        skew_deg: 0.0,
                        deskewed: false,
                        ocr_chars: 0,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn list_scan_documents(&self) -> Vec<ScanDocumentSummary> {
        self.scan_docs
            .read()
            .map(|guard| guard.1.iter().rev().map(doc_to_summary).collect())
            .unwrap_or_default()
    }

    pub fn get_scan_document(&self, id: u64) -> Option<StoredScanDocument> {
        self.scan_docs
            .read()
            .ok()?
            .1
            .iter()
            .find(|d| d.id == id)
            .cloned()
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
        let mut removed = 0usize;
        if let Ok(mut guard) = self.scan_pages.write() {
            removed += guard.1.len();
            guard.1.clear();
        }
        if let Ok(mut guard) = self.scan_docs.write() {
            removed += guard.1.len();
            guard.1.clear();
        }
        removed
    }

    /// Poll live read-only BJNP printer status and eSCL scanner status/capabilities,
    /// isolating failures per subsystem so one offline service never blanks the other.
    pub fn refresh_telemetry(&self, engine: &IppPrinterEngine) -> TelemetrySnapshot {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let Some(mut ip) = self
            .active_printer_ip()
            .or_else(|| self.try_rediscover_printer_ip())
        else {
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
        let probe_bjnp = |target: Ipv4Addr| {
            let bjnp = BjnpClient::with_port(target, self.config.bjnp_port)
                .with_timeout(self.config.timeout);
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
            }
        };
        let (mut printer_reachable, mut printer_error, mut device_id, mut printer_status) =
            probe_bjnp(ip);
        if !printer_reachable && self.config.auto_discover {
            if let Some(new_ip) = self.try_rediscover_printer_ip() {
                if new_ip != ip {
                    ip = new_ip;
                    let retry = probe_bjnp(ip);
                    printer_reachable = retry.0;
                    printer_error = retry.1;
                    device_id = retry.2;
                    printer_status = retry.3;
                }
            }
        }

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
            self.evaluate_telemetry_alerts(st);
            if let Ok(mut hist) = self.history.lock() {
                hist.record_telemetry(st, now);
            }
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

        let ip = self.active_printer_ip().ok_or_else(|| {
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

        let ip = self.active_printer_ip().ok_or_else(|| {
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

    /// Preview eSCL `<scan:ScanSettings>` XML or execute a live eSCL scan with optional
    /// blank-page filtering, auto-deskew, contrast cleanup, Vision OCR, and merged searchable PDF.
    pub fn handle_scan(&self, req: &ScanRequest) -> Result<ScanResponse, BackendApiError> {
        let source =
            ScanSource::from_name(&req.source).map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let color_mode = ScanColorMode::from_name(&req.color)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let requested_format =
            ScanFormat::from_name(&req.format).map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let intent =
            ScanIntent::from_name(&req.intent).map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let content_type = req
            .content_type
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(ScanContentType::from_name)
            .transpose()
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let max_b = ScanRegion::mb5150_max(source);
        let region = ScanRegion::from_name(&req.region, max_b.width, max_b.height)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        let use_pipeline = req.drop_blank
            || req.deskew
            || req.enhance_contrast
            || req.ocr
            || req.merge_pdf;
        // Pull raw lossless JPEGs from eSCL when host post-processing / merged searchable PDF is active.
        let wire_format = if use_pipeline {
            ScanFormat::Jpeg
        } else {
            requested_format
        };

        let settings = ScanSettings {
            version: "2.5".to_string(),
            source,
            dpi: req.dpi,
            color_mode,
            format: wire_format,
            intent: Some(intent),
            region,
            compression_factor: Some(req.compression),
            sharpen: Some(req.sharpen),
            include_document_format_ext: true,
            background_reduction: req.background_reduction,
            content_type,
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
                dropped_blank_pages: vec![],
                ocr_status: OcrStatus::Skipped,
                ocr_preview: String::new(),
                document: None,
            });
        }

        if !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to execute physical scans)",
            ));
        }

        let ip = self.active_printer_ip().ok_or_else(|| {
            BackendApiError::unavailable("no scanner IP configured for live scanning")
        })?;
        let escl = EsclClient::new(ip.to_string())
            .with_port(self.config.http_port)
            .with_timeout(self.config.timeout);

        let scanned = escl
            .scan_all(&settings, true)
            .map_err(|e| BackendApiError::unavailable(e.to_string()))?;

        if !use_pipeline {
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
                        skew_deg: 0.0,
                        deskewed: false,
                        ocr_chars: 0,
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
            return Ok(ScanResponse {
                dry_run: false,
                executed: true,
                settings,
                request_xml,
                pages: summaries,
                dropped_blank_pages: vec![],
                ocr_status: OcrStatus::Skipped,
                ocr_preview: String::new(),
                document: None,
            });
        }

        let raw_inputs: Vec<RawScanPage> = scanned
            .into_iter()
            .map(|p| RawScanPage {
                page_number: p.page_number,
                content_type: p.content_type,
                bytes: p.bytes,
            })
            .collect();
        let wants_pdf = req.merge_pdf || requested_format == ScanFormat::Pdf;
        let processed = process_scanned_pages(
            &raw_inputs,
            &ScanPipelineOptions {
                drop_blank: req.drop_blank,
                deskew: req.deskew,
                enhance_contrast: req.enhance_contrast,
                ocr: req.ocr,
                merge_pdf: wants_pdf,
                dpi: settings.dpi,
                ..ScanPipelineOptions::default()
            },
        )
        .map_err(|e| BackendApiError::internal(e.to_string()))?;

        let mut summaries = Vec::with_capacity(processed.pages.len());
        if let Ok(mut guard) = self.scan_pages.write() {
            for p in &processed.pages {
                let id = guard.0;
                guard.0 += 1;
                let summary = ScanPageSummary {
                    id,
                    page_number: p.page_number,
                    content_type: p.content_type.clone(),
                    bytes: p.bytes.len(),
                    url: format!("/api/scan/pages/{id}"),
                    skew_deg: p.metrics.skew_deg,
                    deskewed: p.metrics.deskewed,
                    ocr_chars: p.ocr_text.len(),
                };
                guard.1.push_back(StoredScanPage {
                    id,
                    page_number: p.page_number,
                    content_type: p.content_type.clone(),
                    bytes: p.bytes.clone(),
                });
                while guard.1.len() > MAX_STORED_SCAN_PAGES {
                    guard.1.pop_front();
                }
                summaries.push(summary);
            }
        }

        let ocr_preview: String = processed.full_text.chars().take(400).collect();
        let doc_summary = if let Some(pdf_bytes) = processed.merged_pdf {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if let Ok(mut guard) = self.scan_docs.write() {
                let id = guard.0;
                guard.0 += 1;
                let filename = format!("printmaster_scan_{id}.pdf");
                let stored = StoredScanDocument {
                    id,
                    created_at_unix: now,
                    filename,
                    page_count: processed.pages.len(),
                    dropped_blank_pages: processed.dropped_blank_pages.clone(),
                    ocr_status: processed.ocr_status.clone(),
                    ocr_text: processed.full_text.clone(),
                    bytes: pdf_bytes,
                };
                let summary = doc_to_summary(&stored);
                guard.1.push_back(stored);
                while guard.1.len() > MAX_STORED_SCAN_DOCS {
                    guard.1.pop_front();
                }
                Some(summary)
            } else {
                None
            }
        } else {
            None
        };

        let notif = self.persistent_state().notifications;
        if notif.enabled && notif.on_scan_complete {
            let msg = format!(
                "Scanned {} page(s) ({} blank dropped){}",
                summaries.len(),
                processed.dropped_blank_pages.len(),
                if doc_summary.is_some() {
                    " — searchable PDF ready"
                } else {
                    ""
                }
            );
            self.notifier
                .send_dedup("scan_done", "Scan Complete", &msg, Duration::ZERO);
        }

        Ok(ScanResponse {
            dry_run: false,
            executed: true,
            settings,
            request_xml,
            pages: summaries,
            dropped_blank_pages: processed.dropped_blank_pages,
            ocr_status: processed.ocr_status,
            ocr_preview,
            document: doc_summary,
        })
    }

    /// Preview or execute a 1-Click Photocopy (scan flatbed / duplex ADF -> clean up -> print direct).
    pub fn handle_copy(&self, req: &CopyRequest) -> Result<CopyResponse, BackendApiError> {
        let source = ScanSource::from_name(&req.source)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let paper_size = PaperSize::from_name(&req.paper_size)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let duplex_out = match req.duplex_out.trim().to_ascii_lowercase().as_str() {
            "off" | "one-sided" => DuplexMode::Off,
            "long-edge" | "two-sided-long-edge" => DuplexMode::LongEdge,
            "short-edge" | "two-sided-short-edge" => DuplexMode::ShortEdge,
            other => {
                return Err(BackendApiError::bad_request(format!(
                    "invalid duplex_out {other:?} (expected off, long-edge, or short-edge)"
                )));
            }
        };
        let (canvas_w, canvas_h) =
            validate_media_combination(paper_size, MediaType::Plain, duplex_out.is_enabled())
                .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let copies = req.copies.clamp(1, 99);
        let region_name = match paper_size {
            PaperSize::Letter => "letter",
            PaperSize::A5 => "a5",
            _ => "a4",
        };
        let max_b = ScanRegion::mb5150_max(source);
        let region = ScanRegion::from_name(region_name, max_b.width, max_b.height)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        let scan_settings = ScanSettings {
            version: "2.5".to_string(),
            source,
            dpi: req.dpi,
            color_mode: if req.mono {
                ScanColorMode::Grayscale8
            } else {
                ScanColorMode::Rgb24
            },
            format: ScanFormat::Jpeg,
            intent: Some(ScanIntent::Document),
            region,
            compression_factor: Some(1),
            sharpen: Some(0),
            include_document_format_ext: true,
            background_reduction: req.background_reduction,
            content_type: None,
        };

        let cached_caps = self.telemetry().scanner_capabilities;
        validate_scan_settings(&scan_settings, cached_caps.as_ref())
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let scan_xml = build_scan_settings_xml(&scan_settings)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        if !req.execute {
            return Ok(CopyResponse {
                dry_run: true,
                executed: false,
                scan_settings,
                scan_xml,
                paper_size: paper_size.pwg_name().to_string(),
                mono: req.mono,
                duplex_out: req.duplex_out.clone(),
                copies,
                pages_scanned: 0,
                dropped_blank_pages: vec![],
                pages_printed: 0,
                wire_bytes: 0,
            });
        }

        if !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to execute photocopies)",
            ));
        }

        let ip = self.active_printer_ip().ok_or_else(|| {
            BackendApiError::unavailable("no printer IP configured for live photocopy")
        })?;
        let escl = EsclClient::new(ip.to_string())
            .with_port(self.config.http_port)
            .with_timeout(self.config.timeout);
        let scanned = escl
            .scan_all(&scan_settings, true)
            .map_err(|e| BackendApiError::unavailable(e.to_string()))?;
        let pages_scanned = scanned.len();

        let raw_inputs: Vec<RawScanPage> = scanned
            .into_iter()
            .map(|p| RawScanPage {
                page_number: p.page_number,
                content_type: p.content_type,
                bytes: p.bytes,
            })
            .collect();
        let processed = process_scanned_pages(
            &raw_inputs,
            &ScanPipelineOptions {
                drop_blank: req.drop_blank,
                deskew: req.deskew,
                enhance_contrast: req.enhance_contrast,
                ocr: false,
                merge_pdf: false,
                dpi: req.dpi,
                ..ScanPipelineOptions::default()
            },
        )
        .map_err(|e| BackendApiError::internal(e.to_string()))?;

        let target_cs = if req.mono {
            PwgColorSpace::Sgray
        } else {
            PwgColorSpace::Srgb
        };
        let quality_pwg = if req.quality.eq_ignore_ascii_case("fine") {
            PwgPrintQuality::High
        } else {
            PwgPrintQuality::Normal
        };
        let quality_ivec = if req.quality.eq_ignore_ascii_case("fine") {
            PrintQuality::Best
        } else {
            PrintQuality::Normal
        };
        let header = PwgPageHeader::for_mb5150(
            paper_size,
            MediaType::Plain,
            target_cs,
            quality_pwg,
            duplex_out.is_enabled(),
            matches!(duplex_out, DuplexMode::ShortEdge),
        )
        .map_err(|e| BackendApiError::internal(e.to_string()))?;
        let rotation = match duplex_out {
            DuplexMode::LongEdge => DuplexRotationPolicy::CanonIvecOddPages180,
            DuplexMode::Off | DuplexMode::ShortEdge => DuplexRotationPolicy::None,
        };

        let mut base_rasters = Vec::with_capacity(processed.pages.len());
        for p in &processed.pages {
            let dyn_img = image::load_from_memory(&p.bytes)
                .map_err(|e| BackendApiError::internal(format!("decode copy page: {e}")))?;
            let rgb = dyn_img.into_rgb8();
            let (w, h) = rgb.dimensions();
            let img = RasterImage::new(w, h, PwgColorSpace::Srgb, rgb.into_raw())
                .map_err(|e| BackendApiError::internal(e.to_string()))?;
            let fitted = into_fitted(img, canvas_w, canvas_h)
                .map_err(|e| BackendApiError::internal(e.to_string()))?;
            let colored = if req.mono {
                into_sgray(fitted)
            } else {
                into_srgb(fitted)
            };
            base_rasters.push(colored);
        }

        let meta = daemon_ivec_meta("PrintMaster Photocopy");
        let ivec_cfg = PrintJobConfig {
            paper_size: paper_size.pwg_name().to_string(),
            paper_type: MediaType::Plain.pwg_name().to_string(),
            borderless: false,
            color_mode: if req.mono {
                PrintColorMode::Monochrome
            } else {
                PrintColorMode::Color
            },
            duplex: duplex_out,
            quality: Some(quality_ivec),
        };
        let total_pages = base_rasters.len() * (copies as usize);
        let (mut session, is_sleeping) = self
            .open_print_session(ip, &meta)
            .map_err(BackendApiError::unavailable)?;
        let wire_bytes = stream_ivec_pages(
            &mut *session,
            is_sleeping,
            &meta,
            &ivec_cfg,
            SendDataFormat::PwgRaster,
            total_pages,
            |tx| {
                let mut pnum = 0u32;
                for _ in 0..copies {
                    for base in &base_rasters {
                        pnum += 1;
                        let oriented = if rotation.should_rotate_page(pnum) {
                            into_rotated_180(base.clone())
                        } else {
                            base.clone()
                        };
                        let res = encode_single_page(&header, &oriented.pixels)
                            .map_err(|e| e.to_string());
                        let is_err = res.is_err();
                        if tx.send(res).is_err() || is_err {
                            return;
                        }
                    }
                }
            },
        )
        .map_err(BackendApiError::unavailable)?;

        let copy_cov = estimate_pages_coverage(&base_rasters, req.mono);
        self.mutate_persistent(|st| {
            st.nozzle_guardian.record_print(req.mono, now_unix_secs());
        });
        if let Ok(mut hist) = self.history.lock() {
            hist.record_job(
                now_unix_secs(),
                format!("Photocopy ({})", req.source),
                total_pages as u32,
                req.mono,
                false,
                "pwg".to_string(),
                false,
                Some(copy_cov),
            );
        }
        let notif = self.persistent_state().notifications;
        if notif.enabled && notif.on_job_complete {
            self.notifier.send_dedup(
                "copy_done",
                "Photocopy Complete",
                &format!("Printed {total_pages} page(s) from {pages_scanned} scanned."),
                Duration::ZERO,
            );
        }

        Ok(CopyResponse {
            dry_run: false,
            executed: true,
            scan_settings,
            scan_xml,
            paper_size: paper_size.pwg_name().to_string(),
            mono: req.mono,
            duplex_out: req.duplex_out.clone(),
            copies,
            pages_scanned,
            dropped_blank_pages: processed.dropped_blank_pages,
            pages_printed: total_pages,
            wire_bytes,
        })
    }

    /// Preview or print a 3 mm CMYK Nozzle Guardian micro-strip to keep all 4 pigment channels clear.
    pub fn handle_nozzle_strip(
        &self,
        req: &NozzleStripRequest,
    ) -> Result<NozzleStripResponse, BackendApiError> {
        let paper_size = PaperSize::from_name(&req.paper_size)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let header = PwgPageHeader::for_mb5150(
            paper_size,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        let st_now = self.persistent_state();
        let slot = req
            .slot
            .unwrap_or(st_now.nozzle_guardian.next_strip_slot)
            % NOZZLE_STRIP_SLOTS;
        let strip_img = render_nozzle_micro_strip(header.width, header.height, slot);
        let pwg = encode_single_page(&header, &strip_img.pixels)
            .map_err(|e| BackendApiError::internal(e.to_string()))?;
        let wire_bytes = pwg.len();

        if !req.execute {
            let status = st_now.nozzle_guardian.snapshot(now_unix_secs());
            return Ok(NozzleStripResponse {
                dry_run: true,
                executed: false,
                slot_used: slot,
                next_slot: st_now.nozzle_guardian.next_strip_slot,
                wire_bytes,
                status,
            });
        }

        if !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to print micro-strip)",
            ));
        }
        let ip = self.active_printer_ip().ok_or_else(|| {
            BackendApiError::unavailable("no printer IP configured for Nozzle Guardian print")
        })?;
        let meta = daemon_ivec_meta(&format!("Nozzle Guardian Strip (Slot {slot})"));
        let ivec_cfg = PrintJobConfig {
            paper_size: paper_size.pwg_name().to_string(),
            paper_type: MediaType::Plain.pwg_name().to_string(),
            borderless: false,
            color_mode: PrintColorMode::Color,
            duplex: DuplexMode::Off,
            quality: Some(PrintQuality::Normal),
        };
        let (mut session, is_sleeping) = self
            .open_print_session(ip, &meta)
            .map_err(BackendApiError::unavailable)?;
        stream_ivec_pages(
            &mut *session,
            is_sleeping,
            &meta,
            &ivec_cfg,
            SendDataFormat::PwgRaster,
            1,
            move |tx| {
                let _ = tx.send(Ok(pwg));
            },
        )
        .map_err(BackendApiError::unavailable)?;

        let now = now_unix_secs();
        self.mutate_persistent(|st| {
            st.nozzle_guardian.record_micro_strip(slot, now);
        });
        let updated = self.persistent_state().nozzle_guardian;
        let next_slot = updated.next_strip_slot;
        let status = updated.snapshot(now);
        Ok(NozzleStripResponse {
            dry_run: false,
            executed: true,
            slot_used: slot,
            next_slot,
            wire_bytes,
            status,
        })
    }

    /// List IDs of currently paused Hold-Mode jobs with previews ready.
    pub fn list_held_job_ids(&self) -> Vec<i32> {
        self.held_jobs
            .read()
            .map(|g| g.keys().copied().collect())
            .unwrap_or_default()
    }

    /// Fetch JSON preview metadata (thumbnails URL list + CMYK ink coverage/cost) for a held job.
    pub fn get_held_job_preview(&self, job_id: i32) -> Option<HeldJobPreview> {
        let guard = self.held_jobs.read().ok()?;
        let held = guard.get(&job_id)?;
        let page_count = held.thumbnails_png.len();
        let thumbnails = (1..=page_count)
            .map(|n| format!("/api/jobs/{job_id}/pages/{n}.png"))
            .collect();
        Some(HeldJobPreview {
            job_id: held.job_id,
            created_at_unix: held.created_at_unix,
            ticket: held.ticket.clone(),
            page_count,
            booklet_sheets_if_folded: page_count.div_ceil(4),
            coverage: held.coverage,
            thumbnails,
        })
    }

    /// Fetch 1-indexed PNG thumbnail bytes for a held job.
    pub fn get_held_job_page_png(&self, job_id: i32, page_1based: usize) -> Option<Vec<u8>> {
        if page_1based == 0 {
            return None;
        }
        let guard = self.held_jobs.read().ok()?;
        let held = guard.get(&job_id)?;
        held.thumbnails_png.get(page_1based - 1).cloned()
    }

    /// Release a paused Hold-Mode job, applying optional monochrome, copy-count, or saddle-stitch
    /// folded booklet imposition overrides before dispatching.
    pub fn release_held_job(
        &self,
        engine: &IppPrinterEngine,
        job_id: i32,
        req: &ReleaseJobRequest,
    ) -> Result<IppJobRecord, BackendApiError> {
        let allow_live = match req.execute {
            Some(true) if !self.config.live_mode => {
                return Err(BackendApiError::forbidden(
                    "daemon is running in safe dry-run mode (restart with --live to release live prints)",
                ));
            }
            Some(v) => v,
            None => self.config.live_mode,
        };

        let held = self
            .held_jobs
            .read()
            .ok()
            .and_then(|g| g.get(&job_id).cloned())
            .ok_or_else(|| BackendApiError::not_found(format!("no held preview found for job {job_id}")))?;

        let mut ticket = held.ticket.clone();
        if let Some(mono) = req.mono {
            ticket.color_mode = if mono {
                "monochrome".to_string()
            } else {
                "color".to_string()
            };
        }
        if let Some(c) = req.copies {
            ticket.copies = c.clamp(1, 99) as i32;
        }
        if req.booklet {
            ticket.sides = "two-sided-long-edge".to_string();
        }

        let mono_final = matches!(
            ticket.color_mode.to_ascii_lowercase().as_str(),
            "monochrome" | "auto-monochrome" | "process-monochrome" | "bi-level"
        );
        let coverage = held.coverage;
        let booklet = req.booklet;
        let doc_bytes = held.document_data;

        let res = engine.release_held_job(job_id, |_| {
            if booklet {
                let (pages, _) = decode_incoming_document(&ticket.document_format, &doc_bytes)?;
                self.dispatch_raster_pages(&ticket, pages, true, allow_live)
            } else {
                let dispatch_req = JobDispatchRequest {
                    job_id,
                    ticket: ticket.clone(),
                    document_data: doc_bytes,
                };
                self.dispatch_with_protocol(
                    &dispatch_req,
                    self.config.protocol,
                    self.config.halftone,
                    allow_live,
                )
            }
        });

        // Always free held memory once release ran (whether Completed or Aborted).
        if let Ok(mut guard) = self.held_jobs.write() {
            guard.remove(&job_id);
        }

        match res {
            Ok(rec) => {
                if rec.state == IppJobState::Completed {
                    if !rec.dry_run {
                        self.mutate_persistent(|st| {
                            st.nozzle_guardian.record_print(mono_final, now_unix_secs());
                        });
                        let notif = self.persistent_state().notifications;
                        if notif.enabled && notif.on_job_complete {
                            self.notifier.send_dedup(
                                "print_done",
                                "Held Print Released",
                                &format!(
                                    "{} ({} side(s){})",
                                    rec.ticket.job_name,
                                    rec.pages_printed,
                                    if booklet { ", folded booklet" } else { "" }
                                ),
                                Duration::ZERO,
                            );
                        }
                    }
                    if let Ok(mut hist) = self.history.lock() {
                        hist.record_job(
                            now_unix_secs(),
                            rec.ticket.job_name.clone(),
                            rec.pages_printed,
                            mono_final,
                            booklet,
                            rec.wire_protocol
                                .clone()
                                .unwrap_or_else(|| self.config.protocol.as_str().to_string()),
                            rec.dry_run,
                            Some(coverage),
                        );
                    }
                }
                Ok(rec)
            }
            Err((code, msg)) => {
                if code == ipp_status::CLIENT_NOT_FOUND {
                    Err(BackendApiError::not_found(msg))
                } else if code == ipp_status::CLIENT_NOT_POSSIBLE {
                    Err(BackendApiError::conflict(msg))
                } else {
                    Err(BackendApiError::internal(msg))
                }
            }
        }
    }

    /// Handle direct file upload / Folded Booklet printing from the Companion Web UI.
    pub fn handle_file_print(&self, req: &FilePrintRequest) -> Result<FilePrintResponse, BackendApiError> {
        if req.execute && !self.config.live_mode {
            return Err(BackendApiError::forbidden(
                "daemon is running in safe dry-run mode (restart with --live to send live prints)",
            ));
        }

        let mut b64_inputs = req.files_base64.clone();
        if let Some(ref single) = req.data_base64 {
            if !single.trim().is_empty() {
                b64_inputs.push(single.clone());
            }
        }
        if b64_inputs.is_empty() {
            return Err(BackendApiError::bad_request(
                "provide at least one uploaded file (data_base64 or files_base64)",
            ));
        }

        let paper_size = PaperSize::from_name(&req.paper_size)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let media_type = MediaType::from_name(&req.media_type)
            .map_err(|e| BackendApiError::bad_request(e.to_string()))?;
        let sides = if req.booklet {
            "two-sided-long-edge"
        } else {
            match req.duplex.trim().to_ascii_lowercase().as_str() {
                "off" | "one-sided" => "one-sided",
                "long-edge" | "two-sided-long-edge" => "two-sided-long-edge",
                "short-edge" | "two-sided-short-edge" => "two-sided-short-edge",
                other => {
                    return Err(BackendApiError::bad_request(format!(
                        "invalid duplex mode {other:?}"
                    )));
                }
            }
        };
        let quality_enum = match req.quality.trim().to_ascii_lowercase().as_str() {
            "draft" => 3,
            "standard" | "normal" | "auto" => 4,
            "fine" | "best" | "high" => 5,
            other => {
                return Err(BackendApiError::bad_request(format!(
                    "invalid quality {other:?}"
                )));
            }
        };

        let mut source_pages = Vec::new();
        for b64 in &b64_inputs {
            let raw = decode_base64(b64).map_err(BackendApiError::bad_request)?;
            let (mut pages, _) = decode_incoming_document(&req.content_type, &raw)
                .map_err(BackendApiError::bad_request)?;
            source_pages.append(&mut pages);
        }
        if source_pages.is_empty() {
            return Err(BackendApiError::bad_request(
                "uploaded file contained zero pages",
            ));
        }

        let source_count = source_pages.len();
        let coverage = estimate_pages_coverage(&source_pages, req.mono);
        let booklet_sheets = if req.booklet {
            source_count.div_ceil(4)
        } else {
            0
        };

        let ticket = JobTicket {
            job_name: req.filename.clone(),
            user_name: "printmaster-webui".to_string(),
            document_format: req.content_type.clone(),
            media: paper_size.pwg_name().to_string(),
            media_type: media_type.pwg_name().to_string(),
            color_mode: if req.mono {
                "monochrome".to_string()
            } else {
                "color".to_string()
            },
            sides: sides.to_string(),
            print_quality: quality_enum,
            resolution_dpi: 600,
            copies: req.copies.clamp(1, 99) as i32,
        };

        let result = self
            .dispatch_raster_pages(&ticket, source_pages, req.booklet, req.execute)
            .map_err(BackendApiError::bad_request)?;

        if !result.dry_run {
            self.mutate_persistent(|st| {
                st.nozzle_guardian.record_print(req.mono, now_unix_secs());
            });
            let notif = self.persistent_state().notifications;
            if notif.enabled && notif.on_job_complete {
                self.notifier.send_dedup(
                    "print_done",
                    if req.booklet {
                        "Booklet Printed"
                    } else {
                        "Direct Print Complete"
                    },
                    &format!(
                        "{} ({} side(s))",
                        req.filename, result.pages_printed
                    ),
                    Duration::ZERO,
                );
            }
        }
        if let Ok(mut hist) = self.history.lock() {
            hist.record_job(
                now_unix_secs(),
                req.filename.clone(),
                result.pages_printed,
                req.mono,
                req.booklet,
                result.wire_protocol.clone(),
                result.dry_run,
                Some(coverage),
            );
        }

        Ok(FilePrintResponse {
            dry_run: result.dry_run,
            executed: !result.dry_run,
            filename: req.filename.clone(),
            source_pages: source_count,
            printed_sides: result.pages_printed as usize,
            booklet: req.booklet,
            booklet_sheets,
            mono: req.mono,
            wire_protocol: result.wire_protocol,
            wire_bytes: result.wire_bytes,
            coverage,
        })
    }

    /// Return ink, DSI counter, and job cost analytics from persistent `history.jsonl`.
    pub fn history_analytics(&self) -> HistoryAnalytics {
        self.history
            .lock()
            .map(|h| h.analytics())
            .unwrap_or_default()
    }

    /// Render live printer, scanner, nozzle-guardian, queue, and history state in Prometheus
    /// text exposition format (`0.0.4`) for Home Assistant / Prometheus / Grafana scraping.
    pub fn render_prometheus_metrics(&self, engine: &IppPrinterEngine) -> String {
        let tel = self.telemetry();
        let ng = self.nozzle_guardian_status();
        let pers = self.persistent_state();
        let hist = self.history_analytics();
        let jobs = engine.list_jobs();
        let held_count = jobs
            .iter()
            .filter(|j| j.state == IppJobState::PendingHeld)
            .count();

        let mut out = String::with_capacity(2048);
        out.push_str("# HELP printmaster_up Always 1 while printmasterd is serving.\n");
        out.push_str("# TYPE printmaster_up gauge\nprintmaster_up 1\n");

        let _ = writeln!(
            out,
            "# HELP printmaster_printer_reachable Whether the Canon MB5150 responded to BJNP telemetry.\n# TYPE printmaster_printer_reachable gauge\nprintmaster_printer_reachable {}",
            u8::from(tel.printer_reachable)
        );
        let _ = writeln!(
            out,
            "# HELP printmaster_scanner_reachable Whether the eSCL scanner responded.\n# TYPE printmaster_scanner_reachable gauge\nprintmaster_scanner_reachable {}",
            u8::from(tel.scanner_reachable)
        );
        let adf_loaded = tel
            .scanner_status
            .as_ref()
            .is_some_and(|s| s.is_adf_loaded());
        let _ = writeln!(
            out,
            "# HELP printmaster_scanner_adf_loaded Whether sheets are currently loaded in the ADF.\n# TYPE printmaster_scanner_adf_loaded gauge\nprintmaster_scanner_adf_loaded {}",
            u8::from(adf_loaded)
        );
        let _ = writeln!(
            out,
            "# HELP printmaster_hold_mode Whether incoming IPP jobs pause for visual preview.\n# TYPE printmaster_hold_mode gauge\nprintmaster_hold_mode {}",
            u8::from(pers.hold_mode)
        );
        let _ = writeln!(
            out,
            "# HELP printmaster_jobs_held Number of IPP jobs currently awaiting preview release.\n# TYPE printmaster_jobs_held gauge\nprintmaster_jobs_held {held_count}"
        );
        let _ = writeln!(
            out,
            "# HELP printmaster_jobs_total Total print jobs tracked in daemon history.\n# TYPE printmaster_jobs_total counter\nprintmaster_jobs_total {}",
            hist.total_live_jobs
        );
        let _ = writeln!(
            out,
            "# HELP printmaster_pages_logged_total Total live pages logged by PrintMaster.\n# TYPE printmaster_pages_logged_total counter\nprintmaster_pages_logged_total {}",
            hist.total_pages_logged
        );
        let _ = writeln!(
            out,
            "# HELP printmaster_estimated_cost_usd_total Cumulative estimated ink cost in USD.\n# TYPE printmaster_estimated_cost_usd_total counter\nprintmaster_estimated_cost_usd_total {:.4}",
            hist.total_estimated_cost_usd
        );

        if let Some(ref st) = tel.printer_status {
            out.push_str("# HELP printmaster_ink_level_percent Live Canon cartridge ink level percentage.\n");
            out.push_str("# TYPE printmaster_ink_level_percent gauge\n");
            for m in &st.markers {
                if let Some(lvl) = m.level {
                    let model = escape_prom_label(m.model.as_deref().unwrap_or("PGI-2500"));
                    let color = escape_prom_label(&m.color);
                    let _ = writeln!(
                        out,
                        "printmaster_ink_level_percent{{color=\"{color}\",model=\"{model}\"}} {lvl}"
                    );
                }
            }
            if let Some(ref b) = st.bscce {
                if !b.dsi.is_empty() {
                    out.push_str("# HELP printmaster_dsi_counter Raw Canon BSCCe DSI hardware counter value.\n");
                    out.push_str("# TYPE printmaster_dsi_counter counter\n");
                    for d in &b.dsi {
                        let _ = writeln!(
                            out,
                            "printmaster_dsi_counter{{id=\"0x{:02X}\"}} {}",
                            d.id, d.count
                        );
                    }
                }
            }
        }

        out.push_str("# HELP printmaster_nozzle_idle_days Days since each pigment channel last fired.\n");
        out.push_str("# TYPE printmaster_nozzle_idle_days gauge\n");
        for ch in &ng.channels {
            let days = ch.idle_days.unwrap_or(0.0);
            let _ = writeln!(
                out,
                "printmaster_nozzle_idle_days{{channel=\"{}\"}} {:.1}",
                ch.channel, days
            );
        }
        out.push_str("# HELP printmaster_nozzle_dormant 1 when channel idle days >= threshold.\n");
        out.push_str("# TYPE printmaster_nozzle_dormant gauge\n");
        for ch in &ng.channels {
            let _ = writeln!(
                out,
                "printmaster_nozzle_dormant{{channel=\"{}\"}} {}",
                ch.channel,
                u8::from(ch.dormant)
            );
        }

        out
    }

    /// Dispatch pre-decoded raster pages through PWG Raster with optional saddle-stitch folded
    /// booklet imposition, copies expansion, and live streaming.
    fn dispatch_raster_pages(
        &self,
        ticket: &JobTicket,
        source_pages: Vec<RasterImage>,
        booklet: bool,
        allow_live: bool,
    ) -> Result<JobDispatchResult, String> {
        let copies = ticket.copies.clamp(1, 99) as usize;
        let paper_size = PaperSize::from_name(&ticket.media).map_err(|e| e.to_string())?;
        let media_type = MediaType::from_name(&ticket.media_type).map_err(|e| e.to_string())?;
        let mono = matches!(
            ticket.color_mode.to_ascii_lowercase().as_str(),
            "monochrome" | "auto-monochrome" | "process-monochrome" | "bi-level"
        );
        let duplex = if booklet {
            DuplexMode::LongEdge
        } else {
            match ticket.sides.as_str() {
                "two-sided-long-edge" => DuplexMode::LongEdge,
                "two-sided-short-edge" => DuplexMode::ShortEdge,
                _ => DuplexMode::Off,
            }
        };
        let (canvas_w, canvas_h) =
            validate_media_combination(paper_size, media_type, duplex.is_enabled())
                .map_err(|e| e.to_string())?;

        let final_base_pages = if booklet {
            impose_booklet(&source_pages, canvas_w, canvas_h).map_err(|e| e.to_string())?
        } else {
            source_pages
        };

        let target_cs = if mono {
            PwgColorSpace::Sgray
        } else {
            PwgColorSpace::Srgb
        };
        let quality_pwg = match ticket.print_quality {
            3 => PwgPrintQuality::Draft,
            5 => PwgPrintQuality::High,
            _ => PwgPrintQuality::Normal,
        };
        let quality_ivec = match ticket.print_quality {
            5 => PrintQuality::Best,
            _ => PrintQuality::Normal,
        };
        let header = PwgPageHeader::for_mb5150(
            paper_size,
            media_type,
            target_cs,
            quality_pwg,
            duplex.is_enabled(),
            matches!(duplex, DuplexMode::ShortEdge),
        )
        .map_err(|e| e.to_string())?;

        let rotation = match duplex {
            DuplexMode::LongEdge => DuplexRotationPolicy::CanonIvecOddPages180,
            DuplexMode::Off | DuplexMode::ShortEdge => DuplexRotationPolicy::None,
        };

        let live_send = allow_live && self.config.live_mode;
        let total_pages = final_base_pages.len() * copies;
        let producer = |tx: mpsc::SyncSender<Result<Vec<u8>, String>>| {
            let mut pnum = 0u32;
            for _ in 0..copies {
                for src in &final_base_pages {
                    pnum += 1;
                    let need_rotate = rotation.should_rotate_page(pnum);
                    let res = encode_raster_image_for_pwg(
                        src.clone(),
                        &header,
                        canvas_w,
                        canvas_h,
                        mono,
                        need_rotate,
                    );
                    let is_err = res.is_err();
                    if tx.send(res).is_err() || is_err {
                        return;
                    }
                }
            }
        };

        let total_bytes = if live_send {
            let ip = self.active_printer_ip().ok_or_else(|| {
                "live printing enabled but no printer IP is configured".to_string()
            })?;
            let meta = daemon_ivec_meta(&ticket.job_name);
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
            let (mut session, is_sleeping) = self.open_print_session(ip, &meta)?;
            stream_ivec_pages(
                &mut *session,
                is_sleeping,
                &meta,
                &ivec_cfg,
                SendDataFormat::PwgRaster,
                total_pages,
                producer,
            )?
        } else {
            drain_encoded_pages_dry_run(producer)?
        };

        Ok(JobDispatchResult {
            pages_printed: total_pages as u32,
            wire_protocol: if booklet {
                "pwg-booklet".to_string()
            } else {
                WireProtocol::Pwg.as_str().to_string()
            },
            wire_bytes: total_bytes,
            dry_run: !live_send,
        })
    }

    /// Update Nozzle Guardian threshold / slot settings.
    pub fn update_nozzle_config(
        &self,
        req: &NozzleConfigRequest,
    ) -> Result<NozzleGuardianStatus, BackendApiError> {
        if let Some(days) = req.dormant_threshold_days {
            if !(1..=60).contains(&days) {
                return Err(BackendApiError::bad_request(
                    "dormant_threshold_days must be between 1 and 60",
                ));
            }
        }
        self.mutate_persistent(|st| {
            if let Some(days) = req.dormant_threshold_days {
                st.nozzle_guardian.dormant_threshold_days = days;
            }
            if let Some(slot) = req.next_strip_slot {
                st.nozzle_guardian.next_strip_slot = slot % NOZZLE_STRIP_SLOTS;
            }
        });
        Ok(self.nozzle_guardian_status())
    }

    /// Update ADF Auto-Scan, macOS notification toggles, and Hold-Mode setting.
    pub fn update_automations(
        &self,
        req: &AutomationsUpdateRequest,
    ) -> Result<PersistentDaemonState, BackendApiError> {
        if let Some(ref cfg) = req.adf_auto_scan {
            if !matches!(cfg.dpi, 75 | 100 | 150 | 200 | 300 | 600) {
                return Err(BackendApiError::bad_request(
                    "adf_auto_scan.dpi must be one of 75, 100, 150, 200, 300, or 600",
                ));
            }
            if cfg.output_dir.trim().is_empty() {
                return Err(BackendApiError::bad_request(
                    "adf_auto_scan.output_dir must not be empty",
                ));
            }
        }
        self.mutate_persistent(|st| {
            if let Some(ref cfg) = req.adf_auto_scan {
                let prev_saved = st.adf_auto_scan.last_saved_path.clone();
                let prev_unix = st.adf_auto_scan.last_scan_unix;
                let prev_err = st.adf_auto_scan.last_error.clone();
                st.adf_auto_scan = cfg.clone();
                if st.adf_auto_scan.last_saved_path.is_none() {
                    st.adf_auto_scan.last_saved_path = prev_saved;
                }
                if st.adf_auto_scan.last_scan_unix.is_none() {
                    st.adf_auto_scan.last_scan_unix = prev_unix;
                }
                if st.adf_auto_scan.last_error.is_none() {
                    st.adf_auto_scan.last_error = prev_err;
                }
            }
            if let Some(ref notif) = req.notifications {
                st.notifications = notif.clone();
            }
            if let Some(hm) = req.hold_mode {
                st.hold_mode = hm;
            }
        });
        Ok(self.persistent_state())
    }

    /// Evaluate live telemetry against user notification preferences (low ink, jams, dormant nozzles).
    fn evaluate_telemetry_alerts(&self, st: &PrinterStatus) {
        let state = self.persistent_state();
        let notif = &state.notifications;
        if !notif.enabled {
            return;
        }
        if notif.on_low_ink {
            for m in &st.markers {
                if let Some(lvl) = m.level {
                    if lvl <= 15 {
                        self.notifier.send_dedup(
                            &format!("low_ink:{}", m.color),
                            "Low Ink Warning",
                            &format!(
                                "{} cartridge ({}) is at {}%.",
                                m.color,
                                m.model.as_deref().unwrap_or("PGI-2500"),
                                lvl
                            ),
                            Duration::from_secs(12 * 3600),
                        );
                    }
                }
            }
        }
        if notif.on_printer_error {
            if let Some(ref b) = st.bscce {
                for call in b.active_operator_calls() {
                    let desc = call.description.as_deref().unwrap_or("Printer needs attention");
                    self.notifier.send_dedup(
                        &format!("doc:{}", call.code),
                        "Printer Attention Needed",
                        &format!("Support code {}: {desc}", call.code),
                        Duration::from_secs(600),
                    );
                }
            }
        }
        if notif.on_dormant_nozzle {
            let ng = state.nozzle_guardian.snapshot(now_unix_secs());
            if ng.any_dormant {
                self.notifier.send_dedup(
                    "dormant_nozzle",
                    "Nozzle Guardian",
                    &format!(
                        "Channel(s) {} idle >= {} days. Open PrintMaster to run a 3 mm micro-strip.",
                        ng.dormant_channels.join(", "),
                        ng.dormant_threshold_days
                    ),
                    Duration::from_secs(24 * 3600),
                );
            }
        }
    }

    /// Single poll tick for the opt-in ADF Auto-Scan watcher.
    /// Triggers on rising edge (`empty -> loaded`) when enabled and in live mode.
    pub fn poll_adf_auto_scan_tick(&self, was_loaded: &mut bool) {
        if !self.config.live_mode {
            *was_loaded = false;
            return;
        }
        let cfg = self.persistent_state().adf_auto_scan;
        if !cfg.enabled {
            *was_loaded = false;
            return;
        }
        let Some(ip) = self.active_printer_ip() else {
            return;
        };
        let escl = EsclClient::new(ip.to_string())
            .with_port(self.config.http_port)
            .with_timeout(self.config.timeout);
        let Ok(status) = escl.get_status() else {
            return;
        };
        let is_loaded = status.is_adf_loaded();
        if !is_loaded {
            *was_loaded = false;
            return;
        }
        if *was_loaded || !status.is_idle() {
            return;
        }

        // Rising edge detected! Mark loaded immediately and pause briefly so sheets settle.
        *was_loaded = true;
        std::thread::sleep(Duration::from_millis(1500));

        let scan_req = ScanRequest {
            source: if cfg.duplex {
                "adf-duplex".to_string()
            } else {
                "adf".to_string()
            },
            dpi: cfg.dpi,
            color: cfg.color.clone(),
            format: "pdf".to_string(),
            region: "a4".to_string(),
            intent: "document".to_string(),
            content_type: None,
            compression: 1,
            sharpen: 0,
            background_reduction: cfg.background_reduction,
            drop_blank: cfg.drop_blank,
            deskew: cfg.deskew,
            enhance_contrast: false,
            ocr: cfg.ocr,
            merge_pdf: true,
            execute: true,
        };

        match self.handle_scan(&scan_req) {
            Ok(resp) => {
                if let Some(doc_summary) = resp.document {
                    if let Some(stored) = self.get_scan_document(doc_summary.id) {
                        let out_dir = PathBuf::from(&cfg.output_dir);
                        let now = now_unix_secs();
                        let out_path = out_dir.join(format!("adf_scan_{now}.pdf"));
                        match fs::create_dir_all(&out_dir).and_then(|_| fs::write(&out_path, &stored.bytes)) {
                            Ok(()) => {
                                let saved_str = out_path.display().to_string();
                                self.mutate_persistent(|st| {
                                    st.adf_auto_scan.last_saved_path = Some(saved_str.clone());
                                    st.adf_auto_scan.last_scan_unix = Some(now);
                                    st.adf_auto_scan.last_error = None;
                                });
                                let notif = self.persistent_state().notifications;
                                if notif.enabled && notif.on_scan_complete {
                                    self.notifier.send_dedup(
                                        "adf_auto_scan",
                                        "ADF Auto-Scan Saved",
                                        &format!(
                                            "Saved {} page(s) to {}",
                                            doc_summary.page_count, saved_str
                                        ),
                                        Duration::ZERO,
                                    );
                                }
                            }
                            Err(e) => {
                                let msg = format!("failed to write {}: {e}", out_path.display());
                                self.mutate_persistent(|st| {
                                    st.adf_auto_scan.last_error = Some(msg);
                                });
                            }
                        }
                    }
                }
            }
            Err(e) => {
                self.mutate_persistent(|st| {
                    st.adf_auto_scan.last_error = Some(e.message);
                });
            }
        }
    }

    fn send_ivec_bjl(
        &self,
        ip: Ipv4Addr,
        meta: &IvecJobMetadata,
        bjl: Option<&[u8]>,
        direct_xml: Option<&str>,
    ) -> Result<(), String> {
        // Prefer Raw TCP 9100 (verified live on MB5150 FW 4.011 to commit BJL/MSI settings
        // in <0.5s, whereas BJNP 8611 close can drop short BJL envelopes before EEPROM flush),
        // falling back cleanly to BJNP if port 9100 is unavailable.
        let (mut session, is_sleeping) = self.open_print_session(ip, meta)?;
        if is_sleeping {
            session
                .write_data(build_power_on("ModeA").as_bytes())
                .map_err(|e| e.to_string())?;
        }
        if let Some(xml) = direct_xml {
            session
                .write_data(xml.as_bytes())
                .map_err(|e| e.to_string())?;
            session.close().map_err(|e| e.to_string())?;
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
        session.close().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn dispatch_with_protocol(
        &self,
        req: &JobDispatchRequest,
        protocol: WireProtocol,
        halftone: HalftoneAlgorithm,
        allow_live: bool,
    ) -> Result<JobDispatchResult, String> {
        let copies = req.ticket.copies.clamp(1, 99) as usize;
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
                let (base_pages, _) =
                    decode_incoming_document(&req.ticket.document_format, &req.document_data)?;
                let mut pages = Vec::with_capacity(base_pages.len() * copies);
                for _ in 0..copies {
                    pages.extend(base_pages.iter().cloned());
                }
                let page_count = pages.len() as u32;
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
                    let ip = self.active_printer_ip().ok_or_else(|| {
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
                let quality_pwg = match req.ticket.print_quality {
                    3 => PwgPrintQuality::Draft,
                    5 => PwgPrintQuality::High,
                    _ => PwgPrintQuality::Normal,
                };
                let quality_ivec = match req.ticket.print_quality {
                    5 => PrintQuality::Best,
                    _ => PrintQuality::Normal,
                };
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

                // Fast path 1 (live-verified on MB5150 FW 4.011): baseline simplex color JPEG
                // streams directly via IVEC `SendData(JPEG)` with zero pixel decoding!
                let is_jpeg_input = req.ticket.document_format.eq_ignore_ascii_case("image/jpeg")
                    || req.document_data.starts_with(&[0xFF, 0xD8]);
                if is_jpeg_input
                    && !mono
                    && !duplex.is_enabled()
                    && is_baseline_jpeg_passthrough_eligible(&req.document_data)
                {
                    let wire_bytes = req.document_data.len() * copies;
                    if live_send {
                        let ip = self.active_printer_ip().ok_or_else(|| {
                            "live printing enabled but no printer IP is configured".to_string()
                        })?;
                        let (mut session, is_sleeping) = self.open_print_session(ip, &meta)?;
                        stream_ivec_pages(
                            &mut *session,
                            is_sleeping,
                            &meta,
                            &ivec_cfg,
                            SendDataFormat::Jpeg,
                            copies,
                            |tx| {
                                for _ in 0..copies {
                                    if tx.send(Ok(req.document_data.clone())).is_err() {
                                        break;
                                    }
                                }
                            },
                        )?;
                    }
                    return Ok(JobDispatchResult {
                        pages_printed: copies as u32,
                        wire_protocol: "ivec-jpeg".to_string(),
                        wire_bytes,
                        dry_run: !live_send,
                    });
                }

                // Live-verified on MB5150 FW 4.011: IVEC `SendData(PWGRaster)` accepts 8-bit `sGray`
                // directly for monochrome jobs (3x less RAM and wire bandwidth, zero quality loss).
                let target_cs = if mono {
                    PwgColorSpace::Sgray
                } else {
                    PwgColorSpace::Srgb
                };
                let header = PwgPageHeader::for_mb5150(
                    paper_size,
                    media_type,
                    target_cs,
                    quality_pwg,
                    duplex.is_enabled(),
                    matches!(duplex, DuplexMode::ShortEdge),
                )
                .map_err(|e| e.to_string())?;

                // Fast path 2: zero-copy PWG Raster passthrough + pipelined page-by-page streaming.
                let is_pwg_input =
                    req.ticket.document_format.eq_ignore_ascii_case("image/pwg-raster")
                        || req.document_data.starts_with(b"RaS2");
                if is_pwg_input {
                    let raw_pages = split_pwg_pages(&req.document_data)
                        .map_err(|e| format!("invalid PWG Raster document: {e}"))?;
                    let incoming_pwg_duplex = raw_pages.iter().any(|p| p.header.duplex);
                    let rotation = match duplex {
                        DuplexMode::LongEdge if !incoming_pwg_duplex => {
                            DuplexRotationPolicy::CanonIvecOddPages180
                        }
                        DuplexMode::Off | DuplexMode::ShortEdge | DuplexMode::LongEdge => {
                            DuplexRotationPolicy::None
                        }
                    };
                    let use_jpeg_fastpath =
                        should_use_color_jpeg_fastpath(&raw_pages, mono, req.ticket.print_quality);
                    let send_format = if use_jpeg_fastpath {
                        SendDataFormat::Jpeg
                    } else {
                        SendDataFormat::PwgRaster
                    };
                    // macOS CUPS pads odd-page duplex jobs with a trailing pure-white even page;
                    // drop it on the final copy so the printer ejects the last sheet immediately
                    // instead of pulling it back through the duplexer (~11s wasted). Keep it
                    // between earlier copies when `copies > 1` so the next copy starts on a fresh sheet.
                    let drop_final_blank_back = duplex.is_enabled()
                        && raw_pages.len() >= 2
                        && raw_pages.len() % 2 == 0
                        && raw_pages.last().is_some_and(|p| {
                            is_packbits_plane_all_white(
                                p.packbits_data,
                                p.header.width,
                                p.header.height,
                                p.header.color_space.bytes_per_pixel(),
                            )
                        });
                    let total_pages = raw_pages.len() * copies
                        - usize::from(drop_final_blank_back && copies > 0);
                    let producer = |tx: mpsc::SyncSender<Result<Vec<u8>, String>>| {
                        let mut pnum = 0u32;
                        for copy_idx in 0..copies {
                            let is_last_copy = copy_idx + 1 == copies;
                            let page_limit = if is_last_copy && drop_final_blank_back {
                                raw_pages.len() - 1
                            } else {
                                raw_pages.len()
                            };
                            for raw in &raw_pages[..page_limit] {
                                pnum += 1;
                                let need_rotate = rotation.should_rotate_page(pnum);
                                let page_res = if use_jpeg_fastpath {
                                    encode_raw_pwg_page_as_jpeg(
                                        raw,
                                        canvas_w,
                                        canvas_h,
                                        need_rotate,
                                    )
                                } else {
                                    encode_raw_pwg_page_fast(
                                        raw,
                                        &header,
                                        canvas_w,
                                        canvas_h,
                                        mono,
                                        need_rotate,
                                    )
                                };
                                let is_err = page_res.is_err();
                                if tx.send(page_res).is_err() || is_err {
                                    return;
                                }
                            }
                        }
                    };

                    let total_bytes = if live_send {
                        let ip = self.active_printer_ip().ok_or_else(|| {
                            "live printing enabled but no printer IP is configured".to_string()
                        })?;
                        let (mut session, is_sleeping) = self.open_print_session(ip, &meta)?;
                        stream_ivec_pages(
                            &mut *session,
                            is_sleeping,
                            &meta,
                            &ivec_cfg,
                            send_format,
                            total_pages,
                            producer,
                        )?
                    } else {
                        drain_encoded_pages_dry_run(producer)?
                    };

                    return Ok(JobDispatchResult {
                        pages_printed: total_pages as u32,
                        wire_protocol: if use_jpeg_fastpath {
                            "ivec-jpeg".to_string()
                        } else {
                            WireProtocol::Pwg.as_str().to_string()
                        },
                        wire_bytes: total_bytes,
                        dry_run: !live_send,
                    });
                }

                // Raster image input (PNG / BMP / non-passthrough JPEG): decode once, reuse across copies,
                // apply zero-clone transforms, and stream page-by-page.
                let (base_pages, _) =
                    decode_incoming_document(&req.ticket.document_format, &req.document_data)?;
                let rotation = match duplex {
                    DuplexMode::LongEdge => DuplexRotationPolicy::CanonIvecOddPages180,
                    DuplexMode::Off | DuplexMode::ShortEdge => DuplexRotationPolicy::None,
                };
                let total_pages = base_pages.len() * copies;
                let producer = |tx: mpsc::SyncSender<Result<Vec<u8>, String>>| {
                    let mut pnum = 0u32;
                    if copies == 1 {
                        for src in base_pages {
                            pnum += 1;
                            let need_rotate = rotation.should_rotate_page(pnum);
                            let page_res = encode_raster_image_for_pwg(
                                src,
                                &header,
                                canvas_w,
                                canvas_h,
                                mono,
                                need_rotate,
                            );
                            let is_err = page_res.is_err();
                            if tx.send(page_res).is_err() || is_err {
                                return;
                            }
                        }
                    } else {
                        for _ in 0..copies {
                            for src in &base_pages {
                                pnum += 1;
                                let need_rotate = rotation.should_rotate_page(pnum);
                                let page_res = encode_raster_image_for_pwg(
                                    src.clone(),
                                    &header,
                                    canvas_w,
                                    canvas_h,
                                    mono,
                                    need_rotate,
                                );
                                let is_err = page_res.is_err();
                                if tx.send(page_res).is_err() || is_err {
                                    return;
                                }
                            }
                        }
                    }
                };

                let total_bytes = if live_send {
                    let ip = self.active_printer_ip().ok_or_else(|| {
                        "live printing enabled but no printer IP is configured".to_string()
                    })?;
                    let (mut session, is_sleeping) = self.open_print_session(ip, &meta)?;
                    stream_ivec_pages(
                        &mut *session,
                        is_sleeping,
                        &meta,
                        &ivec_cfg,
                        SendDataFormat::PwgRaster,
                        total_pages,
                        producer,
                    )?
                } else {
                    drain_encoded_pages_dry_run(producer)?
                };

                Ok(JobDispatchResult {
                    pages_printed: total_pages as u32,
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

    /// Trigger an asynchronous best-effort wake-up (`PowerOn(ModeA)`) when a sleeping printer
    /// receives `Create-Job`, overlapping mechanical warm-up with CUPS document upload.
    fn trigger_early_wake_if_sleeping(&self) {
        if !self.config.live_mode {
            return;
        }
        let Some(ip) = self.active_printer_ip() else {
            return;
        };
        if let Ok(mut guard) = self.last_wake_attempt.lock() {
            let now = Instant::now();
            if let Some(prev) = *guard {
                if now.duration_since(prev) < EARLY_WAKE_COOLDOWN {
                    return;
                }
            }
            *guard = Some(now);
        }
        let bjnp_port = self.config.bjnp_port;
        let timeout = self.config.timeout;
        std::thread::spawn(move || {
            let client = BjnpClient::with_port(ip, bjnp_port).with_timeout(timeout);
            let Ok(dev_id) = client.get_device_id() else {
                return;
            };
            if !dev_id.is_sleeping() {
                return;
            }
            if let Ok(mut raw) = RawTcpSession::connect(ip, RAW_TCP_PRINT_PORT, timeout) {
                let _ = raw.write_data(build_power_on("ModeA").as_bytes());
                let _ = raw.close_session();
            }
        });
    }
}

impl PrintDispatcher for CanonBackend {
    fn on_job_created(&self, _job_id: i32) {
        if !self.persistent_state().hold_mode {
            self.trigger_early_wake_if_sleeping();
        }
    }

    fn should_hold_job(&self, ticket: &JobTicket) -> bool {
        self.persistent_state().hold_mode && !ticket.user_name.starts_with("pm-test:")
    }

    fn on_job_held(&self, req: JobDispatchRequest) -> Result<(), String> {
        let (pages, _) = decode_incoming_document(&req.ticket.document_format, &req.document_data)?;
        let mono = matches!(
            req.ticket.color_mode.to_ascii_lowercase().as_str(),
            "monochrome" | "auto-monochrome" | "process-monochrome" | "bi-level"
        );
        let coverage = estimate_pages_coverage(&pages, mono);
        let mut thumbnails_png = Vec::with_capacity(pages.len());
        for p in &pages {
            thumbnails_png.push(render_png_thumbnail(p, MAX_THUMBNAIL_WIDTH_PX)?);
        }
        let page_count = pages.len();
        let stored = StoredHeldJob {
            job_id: req.job_id,
            ticket: req.ticket.clone(),
            document_data: req.document_data,
            created_at_unix: now_unix_secs(),
            thumbnails_png,
            coverage,
        };
        if let Ok(mut guard) = self.held_jobs.write() {
            guard.insert(req.job_id, stored);
            while guard.len() > MAX_HELD_JOBS {
                if let Some(&oldest_key) = guard.keys().next() {
                    guard.remove(&oldest_key);
                } else {
                    break;
                }
            }
        }
        let notif = self.persistent_state().notifications;
        if notif.enabled {
            self.notifier.send_dedup(
                &format!("held_{}", req.job_id),
                "Print Job Held for Preview",
                &format!(
                    "{} ({} page(s), est. ${:.3}) — open PrintMaster to release.",
                    req.ticket.job_name, page_count, coverage.estimated_cost_usd
                ),
                Duration::ZERO,
            );
        }
        Ok(())
    }

    fn on_job_canceled(&self, job_id: i32) {
        if let Ok(mut guard) = self.held_jobs.write() {
            guard.remove(&job_id);
        }
    }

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
        let mono = matches!(
            req.ticket.color_mode.to_ascii_lowercase().as_str(),
            "monochrome" | "auto-monochrome" | "process-monochrome" | "bi-level"
        );
        let result = self.dispatch_with_protocol(&req, proto, halftone, allow_live)?;
        if !result.dry_run {
            self.mutate_persistent(|st| {
                st.nozzle_guardian.record_print(mono, now_unix_secs());
            });
            let notif = self.persistent_state().notifications;
            if notif.enabled && notif.on_job_complete {
                self.notifier.send_dedup(
                    "print_done",
                    "Print Complete",
                    &format!(
                        "{} ({} page(s), {})",
                        req.ticket.job_name, result.pages_printed, result.wire_protocol
                    ),
                    Duration::ZERO,
                );
            }
        }
        if let Ok(mut hist) = self.history.lock() {
            hist.record_job(
                now_unix_secs(),
                req.ticket.job_name.clone(),
                result.pages_printed,
                mono,
                false,
                result.wire_protocol.clone(),
                result.dry_run,
                None,
            );
        }
        Ok(result)
    }
}

/// Decide whether an incoming color PWG Raster job should switch to the full-resolution 600 dpi
/// IVEC `SendData(JPEG)` fast path. Keeps lossless PWG for monochrome, explicit High/Best quality,
/// and compact text/line-art pages, while cutting bloated screenshot/photo pages by ~4x on the wire.
fn should_use_color_jpeg_fastpath(
    raw_pages: &[printmaster_pwg_raster::RawPwgPage<'_>],
    mono: bool,
    print_quality: i32,
) -> bool {
    if mono || print_quality >= 5 || raw_pages.is_empty() {
        return false;
    }
    let total: usize = raw_pages.iter().map(|p| p.packbits_data.len()).sum();
    let peak: usize = raw_pages
        .iter()
        .map(|p| p.packbits_data.len())
        .max()
        .unwrap_or(0);
    total >= raw_pages
        .len()
        .saturating_mul(PWG_COLOR_JPEG_AVG_THRESHOLD_BYTES)
        || peak >= PWG_COLOR_JPEG_PEAK_THRESHOLD_BYTES
}

/// Decode a single raw PWG page, fit/white-crop onto the native 600 dpi MB5150 canvas,
/// apply duplex rotation if required, and encode as a Canon-compatible baseline `SOF0` JPEG.
fn encode_raw_pwg_page_as_jpeg(
    raw: &printmaster_pwg_raster::RawPwgPage<'_>,
    canvas_w: u32,
    canvas_h: u32,
    need_rotate: bool,
) -> Result<Vec<u8>, String> {
    let (pixels, _) = decode_packbits_plane(
        raw.packbits_data,
        raw.header.width,
        raw.header.height,
        raw.header.color_space.bytes_per_pixel(),
    )
    .map_err(|e| format!("invalid PWG PackBits payload: {e}"))?;
    let img = RasterImage::new(
        raw.header.width,
        raw.header.height,
        raw.header.color_space,
        pixels,
    )
    .map_err(|e| e.to_string())?;
    let fitted = into_fitted(img, canvas_w, canvas_h).map_err(|e| e.to_string())?;
    let rgb = into_srgb(fitted);
    let oriented = if need_rotate {
        into_rotated_180(rgb)
    } else {
        rgb
    };
    encode_rgb_as_baseline_jpeg(&oriented)
}

fn encode_rgb_as_baseline_jpeg(img: &RasterImage) -> Result<Vec<u8>, String> {
    debug_assert_eq!(img.color_space, PwgColorSpace::Srgb);
    for quality in [COLOR_JPEG_FASTPATH_QUALITY, 85, 80, 70] {
        let mut out = Vec::with_capacity((img.pixels.len() / 24).max(4096));
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        encoder
            .encode(
                &img.pixels,
                img.width,
                img.height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|e| format!("JPEG encode failed: {e}"))?;
        if out.len() <= MAX_JPEG_PASSTHROUGH_BYTES && is_baseline_jpeg_passthrough_eligible(&out) {
            return Ok(out);
        }
    }
    Err(format!(
        "encoded JPEG exceeds MB5150 {} MiB limit",
        MAX_JPEG_PASSTHROUGH_BYTES / (1024 * 1024)
    ))
}

/// Encode a single zero-copy PWG page: passes PackBits bytes straight through untouched when
/// geometry, color space, and rotation match; otherwise decodes only that page and runs zero-clone
/// owned transforms + parallel PackBits.
fn encode_raw_pwg_page_fast(
    raw: &printmaster_pwg_raster::RawPwgPage<'_>,
    target_header: &PwgPageHeader,
    canvas_w: u32,
    canvas_h: u32,
    mono: bool,
    need_rotate: bool,
) -> Result<Vec<u8>, String> {
    if raw.header.width == target_header.width
        && raw.header.height == target_header.height
        && raw.header.color_space == target_header.color_space
        && !need_rotate
    {
        return reframe_raw_pwg_page(target_header, raw.packbits_data).map_err(|e| e.to_string());
    }
    let (pixels, _) = decode_packbits_plane(
        raw.packbits_data,
        raw.header.width,
        raw.header.height,
        raw.header.color_space.bytes_per_pixel(),
    )
    .map_err(|e| format!("invalid PWG PackBits payload: {e}"))?;
    let img = RasterImage::new(
        raw.header.width,
        raw.header.height,
        raw.header.color_space,
        pixels,
    )
    .map_err(|e| e.to_string())?;
    encode_raster_image_for_pwg(img, target_header, canvas_w, canvas_h, mono, need_rotate)
}

/// Apply owned zero-clone fit, color conversion (`sGray` for mono, `sRGB` for color), and optional
/// 180° flip, then encode to a standalone single-page PWG Raster stream.
fn encode_raster_image_for_pwg(
    img: RasterImage,
    target_header: &PwgPageHeader,
    canvas_w: u32,
    canvas_h: u32,
    mono: bool,
    need_rotate: bool,
) -> Result<Vec<u8>, String> {
    let fitted = into_fitted(img, canvas_w, canvas_h).map_err(|e| e.to_string())?;
    let colored = if mono {
        into_sgray(fitted)
    } else {
        into_srgb(fitted)
    };
    let oriented = if need_rotate {
        into_rotated_180(colored)
    } else {
        colored
    };
    encode_single_page(target_header, &oriented.pixels).map_err(|e| e.to_string())
}

/// Return true if `data` is a well-formed baseline JPEG (`SOF0`, not progressive `SOF2`) within the
/// MB5150's native 12 MiB hardware limit so it can pass straight through IVEC `SendData(JPEG)`.
pub(crate) fn is_baseline_jpeg_passthrough_eligible(data: &[u8]) -> bool {
    if data.len() < 16 || data.len() > MAX_JPEG_PASSTHROUGH_BYTES {
        return false;
    }
    if data[0] != 0xFF || data[1] != 0xD8 {
        return false;
    }
    // Trim trailing zero padding and confirm EOI (0xFF 0xD9) exists near the end.
    let trimmed_end = data
        .iter()
        .rposition(|&b| b != 0)
        .map(|i| i + 1)
        .unwrap_or(0);
    if trimmed_end < 4 || data[trimmed_end - 2] != 0xFF || data[trimmed_end - 1] != 0xD9 {
        return false;
    }
    // Walk JPEG markers until SOS (0xDA) to confirm baseline DCT (0xC0) and reject progressive (0xC2).
    let mut pos = 2usize;
    let mut saw_sof0 = false;
    while pos + 1 < trimmed_end {
        if data[pos] != 0xFF {
            return false;
        }
        while pos < trimmed_end && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= trimmed_end {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if pos + 2 > trimmed_end {
            return false;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > trimmed_end {
            return false;
        }
        match marker {
            0xC0 => saw_sof0 = true,
            0xC1..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return false,
            _ => {}
        }
        pos += seg_len;
    }
    saw_sof0
}

/// Pipelined page-by-page IVEC streaming: encodes page `N+1` on a scoped worker thread while
/// streaming page `N` over `session` with bounded backpressure (`capacity = 2` pages).
pub(crate) fn stream_ivec_pages<F>(
    session: &mut dyn PrinterSession,
    is_sleeping: bool,
    meta: &IvecJobMetadata,
    ivec_cfg: &PrintJobConfig,
    format: SendDataFormat,
    total_pages: usize,
    produce: F,
) -> Result<usize, String>
where
    F: FnOnce(mpsc::SyncSender<Result<Vec<u8>, String>>) + Send,
{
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

    let mut total_bytes = 0usize;
    let stream_res: Result<(), String> = std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel::<Result<Vec<u8>, String>>(2);
        scope.spawn(move || produce(tx));

        let mut sent = 0usize;
        for page_res in rx {
            let page_bytes = page_res?;
            sent += 1;
            let has_next = sent < total_pages;
            let t_write = Instant::now();
            session
                .write_data(build_set_page_configuration(&active_job_id, has_next).as_bytes())
                .map_err(|e| e.to_string())?;
            let hdr = build_send_data(&active_job_id, format, page_bytes.len())
                .map_err(|e| e.to_string())?;
            session.write_data(hdr.as_bytes()).map_err(|e| e.to_string())?;
            session
                .write_data(&page_bytes)
                .map_err(|e| e.to_string())?;
            let write_ms = t_write.elapsed().as_millis();
            eprintln!(
                "printmasterd: streamed page {sent}/{total_pages} fmt={format:?} bytes={} write_ms={write_ms}",
                page_bytes.len()
            );
            total_bytes += page_bytes.len();
        }
        if sent != total_pages {
            return Err(format!(
                "expected {total_pages} pages in stream, produced only {sent}"
            ));
        }
        Ok(())
    });

    if let Err(err) = stream_res {
        let _ = session.write_data(build_end_job(&active_job_id).as_bytes());
        let _ = session.abort();
        return Err(err);
    }

    session
        .write_data(build_end_job(&active_job_id).as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(total_bytes)
}

/// Drain encoded pages one at a time in dry-run mode without retaining all pages in RAM.
fn drain_encoded_pages_dry_run<F>(produce: F) -> Result<usize, String>
where
    F: FnOnce(mpsc::SyncSender<Result<Vec<u8>, String>>) + Send,
{
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel::<Result<Vec<u8>, String>>(2);
        scope.spawn(move || produce(tx));
        let mut total = 0usize;
        for page_res in rx {
            let bytes = page_res?;
            total += bytes.len();
        }
        Ok(total)
    })
}

fn decode_incoming_document(format: &str, data: &[u8]) -> Result<(Vec<RasterImage>, bool), String> {
    if data.is_empty() {
        return Err("document payload is empty".to_string());
    }
    if format.eq_ignore_ascii_case("image/pwg-raster") || data.starts_with(b"RaS2") {
        let raw_pages =
            split_pwg_pages(data).map_err(|e| format!("invalid PWG Raster document: {e}"))?;
        let incoming_duplex = raw_pages.iter().any(|p| p.header.duplex);
        let mut out = Vec::with_capacity(raw_pages.len());
        for p in raw_pages {
            let (pixels, _) = decode_packbits_plane(
                p.packbits_data,
                p.header.width,
                p.header.height,
                p.header.color_space.bytes_per_pixel(),
            )
            .map_err(|e| format!("invalid PWG Raster payload: {e}"))?;
            let img = RasterImage::new(
                p.header.width,
                p.header.height,
                p.header.color_space,
                pixels,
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
        if !(1..=5).contains(&dry) {
            return Err(BackendApiError::bad_request(format!(
                "invalid dry_level {dry} (MB5150 accepts 1..=5; 1 = shortest/fastest, 2 = factory default)"
            )));
        }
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

fn doc_to_summary(d: &StoredScanDocument) -> ScanDocumentSummary {
    ScanDocumentSummary {
        id: d.id,
        created_at_unix: d.created_at_unix,
        filename: d.filename.clone(),
        page_count: d.page_count,
        dropped_blank_pages: d.dropped_blank_pages.clone(),
        ocr_status: d.ocr_status.clone(),
        ocr_chars: d.ocr_text.len(),
        ocr_preview: d.ocr_text.chars().take(400).collect(),
        bytes: d.bytes.len(),
        url: format!("/api/scan/documents/{}", d.id),
    }
}

fn daemon_ivec_meta(title: &str) -> IvecJobMetadata {
    IvecJobMetadata {
        job_name: title.to_string(),
        user_name: "printmasterd".to_string(),
        computer_name: "localhost".to_string(),
        job_description: "printmasterd-webui".to_string(),
    }
}

/// Compute aggregated CMYK ink coverage and estimated cost across a slice of raster pages.
fn estimate_pages_coverage(pages: &[RasterImage], force_mono: bool) -> InkCoverageEstimate {
    let per_page: Vec<InkCoverageEstimate> = pages
        .iter()
        .map(|p| estimate_page_ink_coverage(p, force_mono))
        .collect();
    aggregate_job_coverage(&per_page)
}

/// Render a compact PNG thumbnail (`<= max_w` px wide) for visual Hold-Mode job preview.
fn render_png_thumbnail(img: &RasterImage, max_w: u32) -> Result<Vec<u8>, String> {
    let rgb_img = match img.color_space {
        PwgColorSpace::Srgb => image::RgbImage::from_raw(img.width, img.height, img.pixels.clone())
            .ok_or_else(|| "invalid sRGB image buffer for thumbnail".to_string())?,
        PwgColorSpace::Sgray => {
            let mut rgb = Vec::with_capacity(img.pixels.len() * 3);
            for &g in &img.pixels {
                rgb.extend_from_slice(&[g, g, g]);
            }
            image::RgbImage::from_raw(img.width, img.height, rgb)
                .ok_or_else(|| "invalid sGray image buffer for thumbnail".to_string())?
        }
    };
    let (w, h) = rgb_img.dimensions();
    let dyn_img = if w > max_w {
        let new_h = ((u64::from(h) * u64::from(max_w)) / u64::from(w.max(1))).max(1) as u32;
        image::DynamicImage::ImageRgb8(image::imageops::resize(
            &rgb_img,
            max_w,
            new_h,
            image::imageops::FilterType::Triangle,
        ))
    } else {
        image::DynamicImage::ImageRgb8(rgb_img)
    };
    let mut png = Vec::new();
    dyn_img
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("failed to encode PNG thumbnail: {e}"))?;
    Ok(png)
}

/// Escape Prometheus label string values per exposition format 0.0.4.
fn escape_prom_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

/// Minimal RFC 4648 base64 decoder (ignores ASCII whitespace and optional `data:...;base64,` prefix).
pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim();
    let payload = if let Some(idx) = trimmed.find(";base64,") {
        &trimmed[idx + 8..]
    } else {
        trimmed
    };
    let mut out = Vec::with_capacity((payload.len() * 3) / 4);
    let mut buf = [0u8; 4];
    let mut count = 0usize;
    let mut pad = 0usize;

    for b in payload.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            buf[count] = 0;
            count += 1;
        } else {
            if pad > 0 {
                return Err("invalid base64: non-padding character after '='".to_string());
            }
            let val = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(format!("invalid base64 byte 0x{b:02x}")),
            };
            buf[count] = val;
            count += 1;
        }
        if count == 4 {
            let n = (u32::from(buf[0]) << 18)
                | (u32::from(buf[1]) << 12)
                | (u32::from(buf[2]) << 6)
                | u32::from(buf[3]);
            out.push(((n >> 16) & 0xFF) as u8);
            if pad < 2 {
                out.push(((n >> 8) & 0xFF) as u8);
            }
            if pad < 1 {
                out.push((n & 0xFF) as u8);
            }
            count = 0;
            pad = 0;
        }
    }
    if count != 0 {
        return Err("invalid base64: truncated trailing quartet".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use printmaster_ipp_server::JobTicket;
    use printmaster_transport::TransportError;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct GatedMockSession {
        writes: Vec<Vec<u8>>,
        page1_written: Arc<AtomicBool>,
        page2_gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl PrinterSession for GatedMockSession {
        fn write_data(&mut self, data: &[u8]) -> Result<(), TransportError> {
            self.writes.push(data.to_vec());
            if data == b"PAGE1_PAYLOAD" {
                self.page1_written.store(true, Ordering::SeqCst);
                let (lock, cv) = &*self.page2_gate;
                let mut open = lock.lock().unwrap();
                *open = true;
                cv.notify_all();
            }
            Ok(())
        }
        fn read_status(&mut self) -> Result<Vec<u8>, TransportError> {
            Ok(Vec::new())
        }
        fn abort(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn close(self: Box<Self>) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn should_stream_page_1_to_printer_before_page_2_finishes_encoding() {
        let page1_written = Arc::new(AtomicBool::new(false));
        let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let mut session = GatedMockSession {
            writes: Vec::new(),
            page1_written: Arc::clone(&page1_written),
            page2_gate: Arc::clone(&gate),
        };
        let gate_prod = Arc::clone(&gate);
        let p1_check = Arc::clone(&page1_written);

        let meta = daemon_ivec_meta("Pipeline Test");
        let cfg = PrintJobConfig {
            paper_size: "iso_a4_210x297mm".to_string(),
            paper_type: "stationery".to_string(),
            borderless: false,
            color_mode: PrintColorMode::Monochrome,
            duplex: DuplexMode::Off,
            quality: Some(PrintQuality::Normal),
        };

        let total = stream_ivec_pages(
            &mut session,
            false,
            &meta,
            &cfg,
            SendDataFormat::PwgRaster,
            2,
            move |tx| {
                tx.send(Ok(b"PAGE1_PAYLOAD".to_vec())).unwrap();
                // Wait up to 3s for consumer to actually write page 1 before producing page 2!
                let (lock, cv) = &*gate_prod;
                let guard = lock.lock().unwrap();
                let (guard, _) = cv
                    .wait_timeout_while(guard, Duration::from_secs(3), |open| !*open)
                    .unwrap();
                assert!(
                    *guard && p1_check.load(Ordering::SeqCst),
                    "consumer must stream page 1 before producer finishes page 2"
                );
                tx.send(Ok(b"PAGE2_PAYLOAD".to_vec())).unwrap();
            },
        )
        .unwrap();

        assert_eq!(total, b"PAGE1_PAYLOAD".len() + b"PAGE2_PAYLOAD".len());
        let joined: Vec<u8> = session.writes.into_iter().flatten().collect();
        let text = String::from_utf8_lossy(&joined);
        assert!(text.contains("<vcn:nextpage>ON</vcn:nextpage>"));
        assert!(text.contains("<vcn:nextpage>OFF</vcn:nextpage>"));
        assert!(text.contains("PAGE1_PAYLOAD"));
        assert!(text.contains("PAGE2_PAYLOAD"));
        assert!(text.contains("<ivec:operation>EndJob</ivec:operation>"));
    }

    #[test]
    fn should_detect_baseline_jpeg_and_reject_progressive_or_truncated_jpegs() {
        // Minimal valid baseline JPEG markers: SOI + SOF0(len=8) + SOS + EOI.
        let baseline = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x08, 0x08, 0x00, 0x10, 0x00, 0x10, 0x03, 0xFF, 0xDA,
            0x00, 0x02, 0x00, 0xFF, 0xD9,
        ];
        assert!(is_baseline_jpeg_passthrough_eligible(&baseline));

        // Progressive JPEG (SOF2 = 0xFF 0xC2) must NOT pass straight through.
        let mut progressive = baseline;
        progressive[3] = 0xC2;
        assert!(!is_baseline_jpeg_passthrough_eligible(&progressive));

        // Truncated (no EOI) rejected.
        assert!(!is_baseline_jpeg_passthrough_eligible(&baseline[..baseline.len() - 2]));
    }

    #[test]
    fn should_use_ivec_jpeg_passthrough_for_simplex_color_and_pwg_sgray_for_mono() {
        let dir = std::env::temp_dir().join(format!(
            "pm_jpeg_test_{}_{}",
            std::process::id(),
            now_unix_secs()
        ));
        let backend = CanonBackend::with_data_dir(
            BackendConfig {
                printer_ip: None,
                auto_discover: false,
                bjnp_port: 8611,
                http_port: 80,
                timeout: Duration::from_secs(2),
                protocol: WireProtocol::Pwg,
                halftone: HalftoneAlgorithm::FloydSteinberg,
                live_mode: false,
            },
            dir.clone(),
        );

        // Encode a real 4x4 RGB JPEG in memory via `image`.
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 120, 220]));
        let mut jpeg_buf = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg_buf),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        assert!(is_baseline_jpeg_passthrough_eligible(&jpeg_buf));

        // Simplex color JPEG -> ivec-jpeg zero-decode passthrough!
        let req_color = JobDispatchRequest {
            job_id: 1,
            ticket: JobTicket {
                document_format: "image/jpeg".to_string(),
                color_mode: "color".to_string(),
                sides: "one-sided".to_string(),
                copies: 2,
                ..JobTicket::default()
            },
            document_data: jpeg_buf.clone(),
        };
        let res_color = backend.dispatch(req_color).unwrap();
        assert_eq!(res_color.wire_protocol, "ivec-jpeg");
        assert_eq!(res_color.pages_printed, 2);
        assert_eq!(res_color.wire_bytes, jpeg_buf.len() * 2);

        // Monochrome JPEG -> falls back cleanly to PWG 8-bit sGray!
        let req_mono = JobDispatchRequest {
            job_id: 2,
            ticket: JobTicket {
                document_format: "image/jpeg".to_string(),
                color_mode: "monochrome".to_string(),
                sides: "one-sided".to_string(),
                media: "iso_a6_105x148mm".to_string(),
                ..JobTicket::default()
            },
            document_data: jpeg_buf,
        };
        let res_mono = backend.dispatch(req_mono).unwrap();
        assert_eq!(res_mono.wire_protocol, "pwg");
        assert_eq!(res_mono.pages_printed, 1);
        assert!(res_mono.wire_bytes > 1800);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_passthrough_matching_pwg_sgray_without_reencoding() {
        let hdr = PwgPageHeader::for_mb5150(
            PaperSize::A6,
            MediaType::Plain,
            PwgColorSpace::Sgray,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .unwrap();
        let pixels = vec![0xFFu8; (hdr.width as usize) * (hdr.height as usize)];
        let pwg_in = encode_single_page(&hdr, &pixels).unwrap();
        let raw_pages = split_pwg_pages(&pwg_in).unwrap();
        let out = encode_raw_pwg_page_fast(
            &raw_pages[0],
            &hdr,
            hdr.width,
            hdr.height,
            true,
            false,
        )
        .unwrap();
        assert_eq!(out, pwg_in);
    }

    #[test]
    fn should_select_600dpi_jpeg_fastpath_only_for_bloated_normal_color_pwg() {
        let hdr = PwgPageHeader::for_mb5150(
            PaperSize::A6,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .unwrap();
        let small = vec![0u8; 400_000];
        let huge = vec![0u8; 3_000_000];
        let small_pages = [printmaster_pwg_raster::RawPwgPage {
            header: hdr.clone(),
            packbits_data: &small,
        }];
        let huge_pages = [printmaster_pwg_raster::RawPwgPage {
            header: hdr.clone(),
            packbits_data: &huge,
        }];

        // Small text/line-art page stays lossless PWG.
        assert!(!should_use_color_jpeg_fastpath(&small_pages, false, 4));
        // Bloated color page at Normal/Draft switches to 600 dpi JPEG.
        assert!(should_use_color_jpeg_fastpath(&huge_pages, false, 4));
        assert!(should_use_color_jpeg_fastpath(&huge_pages, false, 3));
        // Monochrome and explicit Best/High (5) stay lossless PWG.
        assert!(!should_use_color_jpeg_fastpath(&huge_pages, true, 4));
        assert!(!should_use_color_jpeg_fastpath(&huge_pages, false, 5));

        // Verify raw PWG -> baseline SOF0 JPEG encoder produces valid Canon-eligible JPEG
        // and respects 180-degree rotation.
        let mut pixels = vec![255u8; (hdr.width as usize) * (hdr.height as usize) * 3];
        // Paint distinct colored stripe along top rows so output is non-trivial.
        for px in pixels[..(hdr.width as usize) * 16 * 3].chunks_exact_mut(3) {
            px.copy_from_slice(&[20, 140, 220]);
        }
        let pwg_in = encode_single_page(&hdr, &pixels).unwrap();
        let parsed = split_pwg_pages(&pwg_in).unwrap();
        let jpeg = encode_raw_pwg_page_as_jpeg(&parsed[0], hdr.width, hdr.height, true).unwrap();
        assert!(is_baseline_jpeg_passthrough_eligible(&jpeg));
        assert!(jpeg.len() <= MAX_JPEG_PASSTHROUGH_BYTES);
        // Decode back and verify exact native dimensions and that 180-degree rotation moved
        // the blue top stripe to the bottom edge.
        let decoded = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (hdr.width, hdr.height));
        let top_px = decoded.get_pixel(hdr.width / 2, 4);
        let bot_px = decoded.get_pixel(hdr.width / 2, hdr.height - 5);
        assert!(top_px[0] > 240 && top_px[1] > 240 && top_px[2] > 240);
        assert!(bot_px[2] > 180 && bot_px[0] < 60);
    }

    #[test]
    fn should_drop_trailing_blank_duplex_back_only_on_final_copy() {
        let dir = std::env::temp_dir().join(format!(
            "pm_blank_back_test_{}_{}",
            std::process::id(),
            now_unix_secs()
        ));
        let backend = CanonBackend::with_data_dir(
            BackendConfig {
                printer_ip: None,
                auto_discover: false,
                bjnp_port: 8611,
                http_port: 80,
                timeout: Duration::from_secs(2),
                protocol: WireProtocol::Pwg,
                halftone: HalftoneAlgorithm::FloydSteinberg,
                live_mode: false,
            },
            dir.clone(),
        );
        let hdr = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Sgray,
            PwgPrintQuality::Normal,
            true,
            false,
        )
        .unwrap();
        let mut small_hdr = hdr;
        small_hdr.width = 16;
        small_hdr.height = 16;
        small_hdr.image_box = [0, 0, 16, 16];
        let marked = vec![0x40u8; 16 * 16];
        let blank = vec![0xFFu8; 16 * 16];
        let pwg_doc = printmaster_pwg_raster::encode_document(&[
            (&small_hdr, marked.as_slice()),
            (&small_hdr, marked.as_slice()),
            (&small_hdr, marked.as_slice()),
            (&small_hdr, blank.as_slice()),
        ])
        .unwrap();

        // Single copy: drops trailing blank Page 4 -> 3 printed sides!
        let res1 = backend
            .dispatch(JobDispatchRequest {
                job_id: 10,
                ticket: JobTicket {
                    document_format: "image/pwg-raster".to_string(),
                    color_mode: "monochrome".to_string(),
                    sides: "two-sided-long-edge".to_string(),
                    media: "iso_a4_210x297mm".to_string(),
                    copies: 1,
                    ..JobTicket::default()
                },
                document_data: pwg_doc.clone(),
            })
            .unwrap();
        assert_eq!(res1.pages_printed, 3);

        // Two copies: keeps blank Page 4 between copy 1 and copy 2, drops it on final copy -> 4 + 3 = 7 sides!
        let res2 = backend
            .dispatch(JobDispatchRequest {
                job_id: 11,
                ticket: JobTicket {
                    document_format: "image/pwg-raster".to_string(),
                    color_mode: "monochrome".to_string(),
                    sides: "two-sided-long-edge".to_string(),
                    media: "iso_a4_210x297mm".to_string(),
                    copies: 2,
                    ..JobTicket::default()
                },
                document_data: pwg_doc,
            })
            .unwrap();
        assert_eq!(res2.pages_printed, 7);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_reject_unsupported_dry_level_zero_and_accept_1_to_5() {
        let bad = SettingsRequest {
            silent_mode: None,
            silent_start: None,
            silent_end: None,
            dry_level: Some(0),
            paper_gap: None,
            feeder: None,
            auto_power_on: None,
            auto_power_off: None,
            prevent_double_feed: None,
            prevent_paper_jam: None,
            ink_detection: None,
            paper_size_detection: None,
            execute: false,
        };
        assert_eq!(collect_device_settings(&bad).unwrap_err().status, 400);

        for level in 1..=5 {
            let mut ok = bad.clone();
            ok.dry_level = Some(level);
            let parsed = collect_device_settings(&ok).unwrap();
            assert_eq!(parsed, vec![DeviceSetting::DryLevel(level)]);
        }
    }

    #[test]
    fn should_decode_rfc4648_base64_and_reject_corrupt_input() {
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(
            decode_base64("data:image/png;base64, U0dWc2JHOD0=").unwrap(),
            b"SGVsbG8="
        );
        assert!(decode_base64("not!valid!base64").is_err());
        assert!(decode_base64("abc").is_err());
    }

    #[test]
    fn should_handle_direct_file_booklet_print_and_enforce_dry_run_guard() {
        let dir = std::env::temp_dir().join(format!("pm_file_test_{}", std::process::id()));
        let backend = CanonBackend::with_data_dir(
            BackendConfig {
                printer_ip: None,
                auto_discover: false,
                bjnp_port: 8611,
                http_port: 80,
                timeout: Duration::from_secs(2),
                protocol: WireProtocol::Pwg,
                halftone: HalftoneAlgorithm::FloydSteinberg,
                live_mode: false,
            },
            dir.clone(),
        );
        let img = image::RgbImage::from_pixel(12, 18, image::Rgb([10, 40, 200]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        // Simple RFC 4648 encoder for test input
        const ALPHA: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut b64 = String::new();
        for chunk in png.chunks(3) {
            let n = ((chunk[0] as u32) << 16)
                | ((*chunk.get(1).unwrap_or(&0) as u32) << 8)
                | (*chunk.get(2).unwrap_or(&0) as u32);
            b64.push(ALPHA[((n >> 18) & 63) as usize] as char);
            b64.push(ALPHA[((n >> 12) & 63) as usize] as char);
            b64.push(if chunk.len() > 1 {
                ALPHA[((n >> 6) & 63) as usize] as char
            } else {
                '='
            });
            b64.push(if chunk.len() > 2 {
                ALPHA[(n & 63) as usize] as char
            } else {
                '='
            });
        }

        // 5-page uploaded booklet -> 2 sheets = 4 printed duplex sides!
        let req = FilePrintRequest {
            filename: "zine.png".to_string(),
            content_type: "image/png".to_string(),
            files_base64: vec![b64.clone(), b64.clone(), b64.clone(), b64.clone(), b64.clone()],
            data_base64: None,
            paper_size: "a4".to_string(),
            media_type: "plain".to_string(),
            quality: "standard".to_string(),
            mono: false,
            duplex: "off".to_string(),
            booklet: true,
            copies: 1,
            execute: false,
        };
        let resp = backend.handle_file_print(&req).unwrap();
        assert!(resp.dry_run);
        assert_eq!(resp.source_pages, 5);
        assert_eq!(resp.booklet_sheets, 2);
        assert_eq!(resp.printed_sides, 4);
        assert_eq!(resp.wire_protocol, "pwg-booklet");
        assert!(resp.coverage.estimated_cost_usd > 0.0);

        // Live execute rejected with 403 in dry-run daemon mode.
        let mut live_req = req;
        live_req.execute = true;
        let err = backend.handle_file_print(&live_req).unwrap_err();
        assert_eq!(err.status, 403);
        let _ = fs::remove_dir_all(&dir);
    }
}
