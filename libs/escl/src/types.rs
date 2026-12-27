//! Data types for Mopria eSCL v2.5 capabilities, status, scan settings, and scanned pages.

use crate::EsclError;
use serde::{Deserialize, Serialize};

/// eSCL scan input source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanSource {
    /// Flatbed glass (`Platen`). On MB5150: up to 1200 dpi, 2550×3508 (1/300").
    Platen,
    /// Single-sided automatic document feeder (`Feeder`, `Duplex=false`). On MB5150: up to 600 dpi, 2550×4200.
    AdfSimplex,
    /// Single-pass dual-sided automatic document feeder (`Feeder`, `Duplex=true`). On MB5150: up to 600 dpi, 2550×4200.
    AdfDuplex,
}

impl ScanSource {
    /// eSCL `<pwg:InputSource>` wire string.
    pub const fn input_source_wire(self) -> &'static str {
        match self {
            Self::Platen => "Platen",
            Self::AdfSimplex | Self::AdfDuplex => "Feeder",
        }
    }

    /// Whether `<scan:Duplex>` applies and is enabled (`None` for Platen).
    pub const fn duplex_flag(self) -> Option<bool> {
        match self {
            Self::Platen => None,
            Self::AdfSimplex => Some(false),
            Self::AdfDuplex => Some(true),
        }
    }

    /// Whether this source uses the automatic document feeder.
    pub const fn is_adf(self) -> bool {
        matches!(self, Self::AdfSimplex | Self::AdfDuplex)
    }

    /// Parse a human-friendly CLI alias.
    pub fn from_name(s: &str) -> Result<Self, EsclError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "platen" | "flatbed" | "glass" => Ok(Self::Platen),
            "adf" | "adf-simplex" | "feeder" | "simplex" => Ok(Self::AdfSimplex),
            "adf-duplex" | "duplex" | "feeder-duplex" => Ok(Self::AdfDuplex),
            other => Err(EsclError::InvalidSetting(format!(
                "unknown scan source {other:?} (expected platen, adf, or adf-duplex)"
            ))),
        }
    }
}

/// eSCL `<scan:ColorMode>` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanColorMode {
    #[serde(rename = "rgb24")]
    Rgb24,
    #[serde(rename = "grayscale8")]
    Grayscale8,
    #[serde(rename = "bw1")]
    BlackAndWhite1,
}

impl ScanColorMode {
    /// Exact eSCL XML token.
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Rgb24 => "RGB24",
            Self::Grayscale8 => "Grayscale8",
            Self::BlackAndWhite1 => "BlackAndWhite1",
        }
    }

    /// Parse an eSCL XML token or CLI alias.
    pub fn from_name(s: &str) -> Result<Self, EsclError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rgb24" | "rgb" | "color" => Ok(Self::Rgb24),
            "grayscale8" | "gray8" | "gray" | "grayscale" => Ok(Self::Grayscale8),
            "blackandwhite1" | "bw1" | "bw" | "mono" | "lineart" => Ok(Self::BlackAndWhite1),
            other => Err(EsclError::InvalidSetting(format!(
                "unknown color mode {other:?} (expected color/rgb24, gray/grayscale8, or bw1)"
            ))),
        }
    }
}

/// eSCL output document MIME format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanFormat {
    Jpeg,
    Pdf,
}

impl ScanFormat {
    /// Wire MIME type (`image/jpeg` or `application/pdf`).
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Pdf => "application/pdf",
        }
    }

    /// Default file extension without leading dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Pdf => "pdf",
        }
    }

    /// Parse a MIME type or file-extension alias.
    pub fn from_name(s: &str) -> Result<Self, EsclError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "image/jpeg" => Ok(Self::Jpeg),
            "pdf" | "application/pdf" => Ok(Self::Pdf),
            other => Err(EsclError::InvalidSetting(format!(
                "unknown scan format {other:?} (expected jpeg or pdf)"
            ))),
        }
    }
}

/// eSCL `<scan:Intent>` values supported by Canon MB5150.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanIntent {
    Document,
    Photo,
    Preview,
    TextAndGraphic,
    Auto,
}

impl ScanIntent {
    /// Exact eSCL XML token.
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Photo => "Photo",
            Self::Preview => "Preview",
            Self::TextAndGraphic => "TextAndGraphic",
            Self::Auto => "Auto",
        }
    }

    /// Parse an eSCL XML token or CLI alias.
    pub fn from_name(s: &str) -> Result<Self, EsclError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "document" | "doc" => Ok(Self::Document),
            "photo" => Ok(Self::Photo),
            "preview" => Ok(Self::Preview),
            "textandgraphic" | "text-and-graphic" | "mixed" => Ok(Self::TextAndGraphic),
            "auto" => Ok(Self::Auto),
            other => Err(EsclError::InvalidSetting(format!(
                "unknown scan intent {other:?} (expected document, photo, preview, text-and-graphic, or auto)"
            ))),
        }
    }
}

/// Rectangular scan region measured in eSCL `ThreeHundredthsOfInches` (`300 units = 1 inch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScanRegion {
    pub x_offset: u32,
    pub y_offset: u32,
    pub width: u32,
    pub height: u32,
}

impl ScanRegion {
    /// ISO A4 (`210 × 297 mm` -> `2480 × 3508` @ 1/300").
    pub const fn a4() -> Self {
        Self {
            x_offset: 0,
            y_offset: 0,
            width: 2480,
            height: 3508,
        }
    }

    /// US Letter (`8.5 × 11.0 in` -> `2550 × 3300` @ 1/300").
    pub const fn letter() -> Self {
        Self {
            x_offset: 0,
            y_offset: 0,
            width: 2550,
            height: 3300,
        }
    }

    /// US Legal (`8.5 × 14.0 in` -> `2550 × 4200` @ 1/300"; ADF only on MB5150).
    pub const fn legal() -> Self {
        Self {
            x_offset: 0,
            y_offset: 0,
            width: 2550,
            height: 4200,
        }
    }

    /// ISO A5 (`148 × 210 mm` -> `1748 × 2480` @ 1/300").
    pub const fn a5() -> Self {
        Self {
            x_offset: 0,
            y_offset: 0,
            width: 1748,
            height: 2480,
        }
    }

    /// 4×6 inch photo (`1200 × 1800` @ 1/300").
    pub const fn photo_4x6() -> Self {
        Self {
            x_offset: 0,
            y_offset: 0,
            width: 1200,
            height: 1800,
        }
    }

    /// 5×7 inch photo (`1500 × 2100` @ 1/300").
    pub const fn photo_5x7() -> Self {
        Self {
            x_offset: 0,
            y_offset: 0,
            width: 1500,
            height: 2100,
        }
    }

    /// Full scan bed / feeder maximum bounds for the selected source on MB5150.
    pub const fn mb5150_max(source: ScanSource) -> Self {
        match source {
            ScanSource::Platen => Self {
                x_offset: 0,
                y_offset: 0,
                width: 2550,
                height: 3508,
            },
            ScanSource::AdfSimplex | ScanSource::AdfDuplex => Self {
                x_offset: 0,
                y_offset: 0,
                width: 2550,
                height: 4200,
            },
        }
    }

    /// Parse a preset name (`max`, `a4`, `letter`, `legal`, `a5`, `4x6`, `5x7`) or explicit
    /// dimensions (`mm:WxH`, `in:WxH`, or raw 1/300" `WxH`).
    pub fn from_name(s: &str, max_width: u32, max_height: u32) -> Result<Self, EsclError> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "max" | "auto" | "full" => Ok(Self {
                x_offset: 0,
                y_offset: 0,
                width: max_width,
                height: max_height,
            }),
            "a4" => Ok(Self::a4()),
            "letter" | "us-letter" => Ok(Self::letter()),
            "legal" | "us-legal" => Ok(Self::legal()),
            "a5" => Ok(Self::a5()),
            "4x6" | "4x6in" => Ok(Self::photo_4x6()),
            "5x7" | "5x7in" => Ok(Self::photo_5x7()),
            other => {
                if let Some(rest) = other.strip_prefix("mm:") {
                    let (w, h) = parse_f64_pair(rest, other)?;
                    return Ok(Self {
                        x_offset: 0,
                        y_offset: 0,
                        width: (w * 300.0 / 25.4).round() as u32,
                        height: (h * 300.0 / 25.4).round() as u32,
                    });
                }
                if let Some(rest) = other.strip_prefix("in:") {
                    let (w, h) = parse_f64_pair(rest, other)?;
                    return Ok(Self {
                        x_offset: 0,
                        y_offset: 0,
                        width: (w * 300.0).round() as u32,
                        height: (h * 300.0).round() as u32,
                    });
                }
                if let Some((w_s, h_s)) = other.split_once('x') {
                    if let (Ok(width), Ok(height)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) {
                        return Ok(Self {
                            x_offset: 0,
                            y_offset: 0,
                            width,
                            height,
                        });
                    }
                }
                Err(EsclError::InvalidSetting(format!(
                    "unknown scan region {other:?} (expected max, a4, letter, legal, a5, 4x6, 5x7, mm:WxH, or in:WxH)"
                )))
            }
        }
    }
}

fn parse_f64_pair(rest: &str, full: &str) -> Result<(f64, f64), EsclError> {
    let (w_s, h_s) = rest.split_once('x').ok_or_else(|| {
        EsclError::InvalidSetting(format!("expected WxH in scan region {full:?}"))
    })?;
    let w: f64 = w_s.parse().map_err(|_| {
        EsclError::InvalidSetting(format!("invalid width in scan region {full:?}"))
    })?;
    let h: f64 = h_s.parse().map_err(|_| {
        EsclError::InvalidSetting(format!("invalid height in scan region {full:?}"))
    })?;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(EsclError::InvalidSetting(format!(
            "scan region dimensions must be positive finite numbers: {full:?}"
        )));
    }
    Ok((w, h))
}

/// eSCL `<pwg:ContentType>` values advertised by Canon MB5150.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanContentType {
    Photo,
    Text,
    TextAndPhoto,
    Halftone,
    Thru,
    Auto,
}

impl ScanContentType {
    /// Exact eSCL XML token.
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Text => "Text",
            Self::TextAndPhoto => "TextAndPhoto",
            Self::Halftone => "Halftone",
            Self::Thru => "Thru",
            Self::Auto => "Auto",
        }
    }

    /// Parse an eSCL XML token or CLI alias.
    pub fn from_name(s: &str) -> Result<Self, EsclError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "photo" => Ok(Self::Photo),
            "text" => Ok(Self::Text),
            "textandphoto" | "text-and-photo" | "mixed" => Ok(Self::TextAndPhoto),
            "halftone" => Ok(Self::Halftone),
            "thru" => Ok(Self::Thru),
            "auto" => Ok(Self::Auto),
            other => Err(EsclError::InvalidSetting(format!(
                "unknown content type {other:?} (expected auto, text, photo, text-and-photo, halftone, or thru)"
            ))),
        }
    }
}

/// Complete eSCL scan job parameters sent in `POST /eSCL/ScanJobs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSettings {
    /// eSCL schema version string (default `"2.5"`).
    pub version: String,
    /// Input source (`Platen`, `AdfSimplex`, or `AdfDuplex`).
    pub source: ScanSource,
    /// Symmetric X/Y scan resolution in DPI (`75`, `100`, `150`, `200`, `300`, `600`, or `1200` on Platen).
    pub dpi: u32,
    /// Pixel color mode (`RGB24` or `Grayscale8` on MB5150).
    pub color_mode: ScanColorMode,
    /// Output format (`image/jpeg` or `application/pdf`).
    pub format: ScanFormat,
    /// Optional scan intent (`Document`, `Photo`, `Preview`, `TextAndGraphic`, `Auto`).
    pub intent: Option<ScanIntent>,
    /// Scan region in `ThreeHundredthsOfInches` (`1/300"` units).
    pub region: ScanRegion,
    /// Optional compression factor (`0..=2` on MB5150; `0` highest quality, `1` normal).
    pub compression_factor: Option<u32>,
    /// Optional sharpen filter (`0..=1` on MB5150).
    pub sharpen: Option<u32>,
    /// Emit `<scan:DocumentFormatExt>` alongside `<pwg:DocumentFormat>` (advertised by MB5150).
    pub include_document_format_ext: bool,
    /// Enable hardware `BackgroundReduction` (bleed-through / paper-tint suppression on MB5150).
    #[serde(default)]
    pub background_reduction: bool,
    /// Optional `<pwg:ContentType>` hint (`Auto`, `Text`, `Photo`, `TextAndPhoto`).
    #[serde(default)]
    pub content_type: Option<ScanContentType>,
}

impl ScanSettings {
    /// Sensible default scan settings for `source` (300 dpi, RGB24, JPEG, A4/full-bed).
    pub fn default_for_source(source: ScanSource) -> Self {
        Self {
            version: "2.5".to_string(),
            source,
            dpi: 300,
            color_mode: ScanColorMode::Rgb24,
            format: ScanFormat::Jpeg,
            intent: Some(ScanIntent::Document),
            region: ScanRegion::a4(),
            compression_factor: Some(1),
            sharpen: Some(0),
            include_document_format_ext: true,
            background_reduction: false,
            content_type: None,
        }
    }
}

/// Discrete `(x_dpi, y_dpi)` resolution advertised by an input source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DiscreteResolution {
    pub x_resolution: u32,
    pub y_resolution: u32,
    pub is_default: bool,
}

/// Integer setting range advertised by `CompressionFactorSupport` or `SharpenSupport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntRangeSupport {
    pub min: u32,
    pub max: u32,
    pub normal: Option<u32>,
    pub step: Option<u32>,
}

/// Capabilities for a single input source (`PlatenInputCaps`, `AdfSimplexInputCaps`, or `AdfDuplexInputCaps`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputSourceCaps {
    pub min_width: u32,
    pub max_width: u32,
    pub min_height: u32,
    pub max_height: u32,
    pub max_scan_regions: Option<u32>,
    pub color_modes: Vec<String>,
    pub default_color_mode: Option<String>,
    pub content_types: Vec<String>,
    pub document_formats: Vec<String>,
    pub document_formats_ext: Vec<String>,
    pub default_document_format: Option<String>,
    pub discrete_resolutions: Vec<DiscreteResolution>,
    pub intents: Vec<String>,
    pub max_optical_x_resolution: Option<u32>,
    pub max_optical_y_resolution: Option<u32>,
}

impl InputSourceCaps {
    /// Whether this input source advertises `dpi` as a discrete symmetric resolution.
    pub fn supports_dpi(&self, dpi: u32) -> bool {
        self.discrete_resolutions
            .iter()
            .any(|r| r.x_resolution == dpi && r.y_resolution == dpi)
    }

    /// Sorted list of discrete symmetric DPI values.
    pub fn symmetric_dpis(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self
            .discrete_resolutions
            .iter()
            .filter(|r| r.x_resolution == r.y_resolution)
            .map(|r| r.x_resolution)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Parsed `/eSCL/ScannerCapabilities` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannerCapabilities {
    pub version: String,
    pub make_and_model: Option<String>,
    pub serial_number: Option<String>,
    pub platen: Option<InputSourceCaps>,
    pub adf_simplex: Option<InputSourceCaps>,
    pub adf_duplex: Option<InputSourceCaps>,
    pub adf_feeder_capacity: Option<u32>,
    pub adf_options: Vec<String>,
    pub compression_factor: Option<IntRangeSupport>,
    pub sharpen: Option<IntRangeSupport>,
    pub supported_media_types: Vec<String>,
}

impl ScannerCapabilities {
    /// Look up the input capabilities matching `source`.
    pub fn caps_for_source(&self, source: ScanSource) -> Option<&InputSourceCaps> {
        match source {
            ScanSource::Platen => self.platen.as_ref(),
            ScanSource::AdfSimplex => self.adf_simplex.as_ref(),
            ScanSource::AdfDuplex => self.adf_duplex.as_ref(),
        }
    }
}

/// Active or recent scan job entry reported inside `<scan:ScannerStatus><scan:Jobs>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanJobInfo {
    pub job_uri: Option<String>,
    pub job_uuid: Option<String>,
    pub age_seconds: Option<u32>,
    pub images_completed: Option<u32>,
    pub images_to_transfer: Option<u32>,
    pub job_state: Option<String>,
    pub job_state_reasons: Vec<String>,
}

/// Parsed `/eSCL/ScannerStatus` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannerStatus {
    pub version: String,
    pub state: String,
    pub adf_state: Option<String>,
    pub jobs: Vec<ScanJobInfo>,
}

impl ScannerStatus {
    /// True when the scanner reports `Idle`.
    pub fn is_idle(&self) -> bool {
        self.state.eq_ignore_ascii_case("Idle")
    }

    /// True when the ADF paper sensor reports paper is loaded (`ScannerAdfLoaded`).
    pub fn is_adf_loaded(&self) -> bool {
        self.adf_state
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("ScannerAdfLoaded"))
    }

    /// True when the ADF explicitly reports empty or no paper.
    pub fn is_adf_empty(&self) -> bool {
        self.adf_state.as_deref().is_some_and(|s| {
            s.eq_ignore_ascii_case("ScannerAdfEmpty")
                || s.eq_ignore_ascii_case("ScannerAdfNoPaper")
        })
    }
}

/// One scanned page returned by `GET <job_url>/NextDocument`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedPage {
    /// 1-based page index within the scan job.
    pub page_number: u32,
    /// HTTP `Content-Type` header reported by the scanner (e.g. `"image/jpeg"`).
    pub content_type: String,
    /// Raw document bytes (JPEG or PDF).
    pub bytes: Vec<u8>,
}
