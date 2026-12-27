//! Domain types for the IPP 2.0 Printer Application engine and pluggable print backend.

use serde::{Deserialize, Serialize};

/// RFC 8011 `printer-state` enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IppPrinterState {
    Idle = 3,
    Processing = 4,
    Stopped = 5,
}

/// RFC 8011 `job-state` enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IppJobState {
    Pending = 3,
    PendingHeld = 4,
    Processing = 5,
    ProcessingStopped = 6,
    Canceled = 7,
    Aborted = 8,
    Completed = 9,
}

impl IppJobState {
    /// True once a job has reached a terminal state (`Completed`, `Canceled`, or `Aborted`).
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Canceled | Self::Aborted | Self::Completed)
    }

    /// Standard RFC 8011 `job-state-reasons` keyword for this state.
    pub const fn default_reason(self) -> &'static str {
        match self {
            Self::Pending => "none",
            Self::PendingHeld => "job-data-insufficient",
            Self::Processing => "job-printing",
            Self::ProcessingStopped => "printer-stopped",
            Self::Canceled => "job-canceled-by-user",
            Self::Aborted => "aborted-by-system",
            Self::Completed => "job-completed-successfully",
        }
    }
}

/// One physical ink marker advertised via IPP `marker-*` attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerSupply {
    pub name: String,
    pub color_hex: String,
    pub supply_type: String,
    /// `0..=100`, or `-2` when unknown.
    pub level: i32,
    pub low_level: i32,
    pub high_level: i32,
}

/// Static + identity configuration for the IPP printer instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterConfig {
    /// Display name advertised in Bonjour / IPP (`printer-name`).
    pub name: String,
    /// Descriptive info string (`printer-info`).
    pub info: String,
    /// Make and model string (`printer-make-and-model`).
    pub make_and_model: String,
    /// Location text (`printer-location`).
    pub location: String,
    /// Stable RFC 4122 UUID (`urn:uuid:...`).
    pub uuid: String,
    /// Public IPP endpoint URI (e.g. `ipp://127.0.0.1:6310/ipp/print`).
    pub printer_uri: String,
    /// Web UI URL advertised in `printer-more-info` (e.g. `http://127.0.0.1:6310/`).
    pub more_info_uri: String,
    /// Serial / MAC identifier string.
    pub device_id_1284: String,
}

impl PrinterConfig {
    /// Default Canon MAXIFY MB5150 Printer Application identity.
    pub fn default_mb5150(host: &str, port: u16) -> Self {
        Self {
            name: "Canon MAXIFY MB5150 (PrintMaster)".to_string(),
            info: "Canon MAXIFY MB5150 via PrintMaster Open Driver".to_string(),
            make_and_model: "Canon MAXIFY MB5150 (PrintMaster)".to_string(),
            location: "Local Network".to_string(),
            uuid: "urn:uuid:7c65a402-5150-4b00-9a10-000000e46a90".to_string(),
            printer_uri: format!("ipp://{host}:{port}/ipp/print"),
            more_info_uri: format!("http://{host}:{port}/"),
            device_id_1284: "MFG:Canon;MDL:MB5100 series;CMD:PWGRaster,BJRaster3,IVEC;CLS:PRINTER;"
                .to_string(),
        }
    }
}

/// Live printer telemetry reflected in `Get-Printer-Attributes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterRuntimeState {
    pub state: IppPrinterState,
    pub state_reasons: Vec<String>,
    pub accepting_jobs: bool,
    pub media_ready: String,
    pub media_type_ready: String,
    pub markers: Vec<MarkerSupply>,
}

impl Default for PrinterRuntimeState {
    fn default() -> Self {
        Self {
            state: IppPrinterState::Idle,
            state_reasons: vec!["none".to_string()],
            accepting_jobs: true,
            media_ready: "iso_a4_210x297mm".to_string(),
            media_type_ready: "stationery".to_string(),
            markers: vec![
                MarkerSupply {
                    name: "Black".to_string(),
                    color_hex: "#000000".to_string(),
                    supply_type: "ink-cartridge".to_string(),
                    level: -2,
                    low_level: 15,
                    high_level: 100,
                },
                MarkerSupply {
                    name: "Cyan".to_string(),
                    color_hex: "#00FFFF".to_string(),
                    supply_type: "ink-cartridge".to_string(),
                    level: -2,
                    low_level: 15,
                    high_level: 100,
                },
                MarkerSupply {
                    name: "Magenta".to_string(),
                    color_hex: "#FF00FF".to_string(),
                    supply_type: "ink-cartridge".to_string(),
                    level: -2,
                    low_level: 15,
                    high_level: 100,
                },
                MarkerSupply {
                    name: "Yellow".to_string(),
                    color_hex: "#FFFF00".to_string(),
                    supply_type: "ink-cartridge".to_string(),
                    level: -2,
                    low_level: 15,
                    high_level: 100,
                },
            ],
        }
    }
}

/// Validated print options extracted from IPP Operation + Job Template attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobTicket {
    pub job_name: String,
    pub user_name: String,
    pub document_format: String,
    pub media: String,
    pub media_type: String,
    pub color_mode: String,
    pub sides: String,
    /// `3` = Draft, `4` = Normal, `5` = High.
    pub print_quality: i32,
    pub resolution_dpi: i32,
    pub copies: i32,
}

impl Default for JobTicket {
    fn default() -> Self {
        Self {
            job_name: "Untitled PrintMaster Job".to_string(),
            user_name: "anonymous".to_string(),
            document_format: "image/pwg-raster".to_string(),
            media: "iso_a4_210x297mm".to_string(),
            media_type: "stationery".to_string(),
            color_mode: "color".to_string(),
            sides: "one-sided".to_string(),
            print_quality: 4,
            resolution_dpi: 600,
            copies: 1,
        }
    }
}

/// Complete job record exposed via IPP `Get-Jobs`/`Get-Job-Attributes` and the companion Web UI API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IppJobRecord {
    pub id: i32,
    pub uri: String,
    pub state: IppJobState,
    pub state_reason: String,
    pub ticket: JobTicket,
    pub created_at_uptime: i32,
    pub completed_at_uptime: Option<i32>,
    pub document_bytes: usize,
    pub pages_printed: u32,
    pub wire_protocol: Option<String>,
    pub wire_bytes: Option<usize>,
    pub dry_run: bool,
    pub error_message: Option<String>,
}

/// Payload handed to the pluggable [`PrintDispatcher`] when a job has its final document bytes.
#[derive(Debug, Clone)]
pub struct JobDispatchRequest {
    pub job_id: i32,
    pub ticket: JobTicket,
    pub document_data: Vec<u8>,
}

/// Outcome returned by [`PrintDispatcher::dispatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobDispatchResult {
    pub pages_printed: u32,
    pub wire_protocol: String,
    pub wire_bytes: usize,
    pub dry_run: bool,
}

/// Backend hook invoked by [`crate::IppPrinterEngine`] when a print job is ready to render/send.
pub trait PrintDispatcher: Send + Sync {
    /// Optional hook called immediately on IPP `Create-Job` before `Send-Document` uploads finish
    /// (for example, to asynchronously wake a sleeping printer so warm-up overlaps upload).
    fn on_job_created(&self, _job_id: i32) {}

    /// Return `true` to pause an incoming job in [`IppJobState::PendingHeld`] for visual preview
    /// and manual release instead of dispatching immediately.
    fn should_hold_job(&self, _ticket: &JobTicket) -> bool {
        false
    }

    /// Called when [`Self::should_hold_job`] returned `true` and the document bytes finished
    /// uploading. Implementations store the payload and precompute previews/ink estimates.
    fn on_job_held(&self, _req: JobDispatchRequest) -> Result<(), String> {
        Ok(())
    }

    /// Optional hook called after a job is canceled so backends can release any held buffers.
    fn on_job_canceled(&self, _job_id: i32) {}

    fn dispatch(&self, req: JobDispatchRequest) -> Result<JobDispatchResult, String>;
}
