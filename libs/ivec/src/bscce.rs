//! Canon BSCCe telemetry string parser and SSR binary frame builder.
//!
//! Verified directly from `BJStatus2` (`TBJStatus*` classes), `470.sts`, `0.sts`, and live
//! captures from a Canon MAXIFY MB5150. See `docs/protocols/ivec-and-status.md`.

use crate::IvecError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Full set of 20 BSCCe telemetry keys configured in Canon's `470.sts` for MAXIFY MB5100 series.
pub const MB5100_SSR_KEYS: &[&str] = &[
    "DJS", "DBS", "DWS", "DOC", "DSC", "BST", "PID", "CHD", "LVR", "MID", "CTK", "CIR", "FSI",
    "HRI", "MSI", "PDR", "HRC", "TCA", "DSI", "TNI",
];

/// Active page tracking state from `PID:<phase>,<page>[,<completed>]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintId {
    /// Current phase byte.
    pub phase: u8,
    /// Current active page number.
    pub active_page: u8,
    /// Completed page number (present in PID format v2, e.g. MB5100).
    pub completed_page: Option<u8>,
}

impl PrintId {
    /// True when all page tracking bytes are zero (no print job active).
    pub fn is_idle(&self) -> bool {
        self.phase == 0 && self.active_page == 0 && self.completed_page.unwrap_or(0) == 0
    }
}

/// Ink cartridge install/status entry from `CTK:Y,SET,/,BK,SET,...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TankCondition {
    /// Color token (`Y`, `BK`, `C`, `M`, etc.).
    pub color: String,
    /// Condition token (`SET`, `NO`, `LOW`, `IO`, `EMP`, `UK`, etc.).
    pub state: String,
}

/// Ink remaining level entry from `CIR:Y=070,BK=030,...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InkLevel {
    /// Color token (`Y`, `BK`, `C`, `M`, etc.).
    pub color: String,
    /// Percentage `0..=100`, or `None` when firmware reports `UK` (unknown).
    pub percent: Option<u8>,
}

/// Ink cartridge authentication/status entry from `TCA:Y,AC,/,BK,AC,...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TankAuth {
    /// Color token.
    pub color: String,
    /// Authentication/condition token (`AC` = active/genuine).
    pub auth: String,
}

/// Ink cartridge model name entry from `TNI:Y,PGI-2500<Y>SETUP,...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TankModel {
    /// Color token.
    pub color: String,
    /// Model string (e.g. `PGI-2500<Y>SETUP`).
    pub model: String,
}

/// Operator call entry from `DOC:<group>,<detail>,<code>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorCall {
    /// Operator call group byte.
    pub group: u8,
    /// Detail byte.
    pub detail: u8,
    /// Support/error code (`NO` when idle, or e.g. `1003`, `1200`, `1688`).
    pub code: String,
    /// Known human-readable description from `470.sts`/`0.sts` if available.
    pub description: Option<String>,
}

/// Device Sheet/Usage Info counter from `DSI:<hex_id>,<hex_val>,/,...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSheetCounter {
    /// Raw hexadecimal counter ID reported by firmware (e.g. `0x21`, `0x31`, `0x2F`, `0x3F`).
    pub id: u32,
    /// Raw counter value decoded from hexadecimal.
    pub count: u32,
}

/// Silent mode setting reported in `MSI` (`J` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SilentModeState {
    /// `JOFF`
    Off,
    /// `JON`
    On,
    /// `JTIME` (uses `K` schedule start/end)
    Scheduled,
}

/// Paper gap / abrasion prevention setting reported in `MSI` (`D` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaperGapState {
    /// `DAT` / `auto`
    Auto,
    /// `DCW` / `wide`
    Wide,
}

/// Plain paper feeder source reported in `MSI` (`H` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlainPaperFeeder {
    /// `HASF` (`feeder1` / rear tray)
    Asf,
    /// `HFSF` (`feeder2` / front cassette)
    Fsf,
}

/// Decoded maintenance settings from BSCCe `MSI:...` and/or XML `<vcn:msi>`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceSettings {
    /// `A`: Auto Power On (`ON`/`OFF`).
    pub auto_power_on: Option<bool>,
    /// `B`: Auto Power Off in minutes (`Some(0)` = off).
    pub auto_power_off_mins: Option<u16>,
    /// `C`: Auto Power Off on battery in minutes (`Some(0)` = off).
    pub auto_power_off_battery_mins: Option<u16>,
    /// `D`: Paper gap / prevent abrasion (`auto` vs `wide`).
    pub paper_gap: Option<PaperGapState>,
    /// `E`: Ink drying wait level (`0..=5`).
    pub dry_level: Option<u8>,
    /// `F`: Detect paper width / paper size detection.
    pub paper_size_detection: Option<bool>,
    /// `G`: Auto ink agitation / maintenance.
    pub auto_agitation: Option<bool>,
    /// `H`: Plain paper feeder source (`ASF` / `FSF`).
    pub plain_paper_feeder: Option<PlainPaperFeeder>,
    /// `I`: Prevent paper jam.
    pub prevent_paper_jam: Option<bool>,
    /// `J`: Silent mode (`Off`, `On`, `Scheduled`).
    pub silent_mode: Option<SilentModeState>,
    /// `KS`: Silent schedule start time (`HHMM`, e.g. `"2100"`).
    pub silent_start_time: Option<String>,
    /// `KE`: Silent schedule end time (`HHMM`, e.g. `"0700"`).
    pub silent_end_time: Option<String>,
    /// `L`: Prevent double feed.
    pub prevent_double_feed: Option<bool>,
    /// `M`: Ink level detection.
    pub ink_detection: Option<bool>,
    /// Raw single-letter MSI items preserved verbatim.
    pub raw_items: BTreeMap<String, String>,
}

impl MaintenanceSettings {
    /// Apply one MSI item (`key` like `"D"`, `val` like `"AT"` or `"auto"`).
    pub fn apply_item(&mut self, key: char, val: &str) {
        let trimmed = val.trim();
        self.raw_items.insert(key.to_string(), trimmed.to_string());
        match key {
            'A' => self.auto_power_on = parse_on_off(trimmed),
            'B' => self.auto_power_off_mins = parse_off_or_u16(trimmed),
            'C' => self.auto_power_off_battery_mins = parse_off_or_u16(trimmed),
            'D' => {
                self.paper_gap = if trimmed.eq_ignore_ascii_case("AT")
                    || trimmed.eq_ignore_ascii_case("AUTO")
                {
                    Some(PaperGapState::Auto)
                } else if trimmed.eq_ignore_ascii_case("CW")
                    || trimmed.eq_ignore_ascii_case("WD")
                    || trimmed.eq_ignore_ascii_case("WIDE")
                {
                    Some(PaperGapState::Wide)
                } else {
                    None
                };
            }
            'E' => {
                if let Ok(n) = trimmed.parse::<u8>() {
                    self.dry_level = Some(n);
                }
            }
            'F' => self.paper_size_detection = parse_on_off(trimmed),
            'G' => self.auto_agitation = parse_on_off(trimmed),
            'H' => {
                self.plain_paper_feeder = if trimmed.eq_ignore_ascii_case("ASF") {
                    Some(PlainPaperFeeder::Asf)
                } else if trimmed.eq_ignore_ascii_case("FSF") {
                    Some(PlainPaperFeeder::Fsf)
                } else {
                    None
                };
            }
            'I' => self.prevent_paper_jam = parse_on_off(trimmed),
            'J' => {
                self.silent_mode = if trimmed.eq_ignore_ascii_case("OFF") {
                    Some(SilentModeState::Off)
                } else if trimmed.eq_ignore_ascii_case("ON") {
                    Some(SilentModeState::On)
                } else if trimmed.eq_ignore_ascii_case("TIME") {
                    Some(SilentModeState::Scheduled)
                } else {
                    None
                };
            }
            'K' => {
                if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    self.silent_start_time = Some(trimmed[0..4].to_string());
                    self.silent_end_time = Some(trimmed[4..8].to_string());
                }
            }
            'L' => self.prevent_double_feed = parse_on_off(trimmed),
            'M' => self.ink_detection = parse_on_off(trimmed),
            _ => {}
        }
    }
}

fn parse_on_off(s: &str) -> Option<bool> {
    if s.eq_ignore_ascii_case("ON") {
        Some(true)
    } else if s.eq_ignore_ascii_case("OFF") {
        Some(false)
    } else {
        None
    }
}

fn parse_off_or_u16(s: &str) -> Option<u16> {
    if s.eq_ignore_ascii_case("OFF") {
        Some(0)
    } else {
        s.parse::<u16>().ok()
    }
}

/// Complete parsed Canon BSCCe telemetry payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BscceStatus {
    /// Raw BSCCe string as received.
    pub raw: String,
    /// `BST`: base status bitmask (`0x80` BJL active, `0x38` busy flags).
    pub bst: Option<u8>,
    /// `PID`: print phase/page progress.
    pub pid: Option<PrintId>,
    /// `CHD`: installed print head type(s).
    pub chd: Vec<String>,
    /// `LVR`: lever / gap key-value states.
    pub lvr: BTreeMap<String, String>,
    /// `MID`: machine/engine serial ID.
    pub mid: Option<String>,
    /// `CTK`: ink tank installation/status list.
    pub ctk: Vec<TankCondition>,
    /// `CIR`: remaining ink level percentages.
    pub cir: Vec<InkLevel>,
    /// `DJS`: device job status (`NO`, `S1`, `WP`, `PR`, `LD`).
    pub djs: Option<String>,
    /// `DBS`: device busy status (`NO`, `WU`, `CL`, `FD`, `TP`, `TCO`, etc.).
    pub dbs: Option<String>,
    /// `DWS`: device warning codes (`NO` or warning codes like `1500`, `1900`).
    pub dws: Vec<String>,
    /// `DOC`: device operator calls (`4,00,NO` at idle).
    pub doc: Vec<OperatorCall>,
    /// `DSC`: device service call (`NO` at idle, or fatal hardware code like `5100`, `B200`).
    pub dsc: Option<String>,
    /// `FSI`: function set ID (hex).
    pub fsi: Option<u16>,
    /// `HRI`: head region information (`D` on European MB5150).
    pub hri: Option<String>,
    /// `MSI`: decoded maintenance settings.
    pub msi: MaintenanceSettings,
    /// `PDR`: printer destination region (hex).
    pub pdr: Option<u16>,
    /// `HRC`: head replacement/rank calibration state.
    pub hrc: Option<String>,
    /// `TCA`: ink tank authentication/condition list.
    pub tca: Vec<TankAuth>,
    /// `DSI`: device sheet/usage hex counters.
    pub dsi: Vec<DeviceSheetCounter>,
    /// `TNI`: ink tank model names.
    pub tni: Vec<TankModel>,
    /// Any unrecognized BSCCe `KEY:VALUE` entries preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

impl BscceStatus {
    /// True when the printer is idle (`TBJStatus::PrinterIsIdle`: `DJS == "NO"`, `PID == 0`, `(BST & 0xB8) == 0`).
    pub fn is_idle(&self) -> bool {
        let djs_idle = self.djs.as_deref().is_none_or(|s| s == "NO");
        let pid_idle = self.pid.is_none_or(|p| p.is_idle());
        let bst_idle = self.bst.is_none_or(|b| (b & 0xB8) == 0);
        djs_idle && pid_idle && bst_idle
    }

    /// True when the printer is busy (`TBJStatus::PrinterIsBusy`: `(BST & 0x38) != 0 || DBS != "NO"`).
    pub fn is_busy(&self) -> bool {
        let bst_busy = self.bst.is_some_and(|b| (b & 0x38) != 0);
        let dbs_busy = self.dbs.as_deref().is_some_and(|s| s != "NO");
        bst_busy || dbs_busy
    }

    /// True when a BJL maintenance command has completed (`TBJStatus::BJLJobDone`: `DBS == "NO" && !(BST & 0x80)`).
    pub fn is_bjl_job_done(&self) -> bool {
        let dbs_idle = self.dbs.as_deref() == Some("NO");
        let bst_done = self.bst.is_some_and(|b| (b & 0x80) == 0);
        dbs_idle && bst_done
    }

    /// Active operator calls (excluding `NO`).
    pub fn active_operator_calls(&self) -> Vec<&OperatorCall> {
        self.doc.iter().filter(|c| c.code != "NO").collect()
    }

    /// Active warnings (excluding `NO`).
    pub fn active_warnings(&self) -> Vec<&str> {
        self.dws
            .iter()
            .map(String::as_str)
            .filter(|&w| w != "NO")
            .collect()
    }

    /// Active fatal service call code if not `NO`.
    pub fn active_service_call(&self) -> Option<&str> {
        self.dsc.as_deref().filter(|&s| s != "NO")
    }
}

/// Parse a BSCCe telemetry string (semicolon-delimited `KEY:VALUE;` entries).
pub fn parse_bscce(raw: &str) -> Result<BscceStatus, IvecError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IvecError::InvalidBscce("empty BSCCe payload".to_string()));
    }

    let mut st = BscceStatus {
        raw: trimmed.to_string(),
        ..BscceStatus::default()
    };

    let mut parsed_any = false;
    for entry in trimmed.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((key, val)) = entry.split_once(':') else {
            return Err(IvecError::InvalidBscce(format!(
                "missing ':' in BSCCe segment {entry:?}"
            )));
        };
        let key = key.trim();
        let val = val.trim();
        parsed_any = true;

        match key {
            "BST" => {
                st.bst = Some(u8::from_str_radix(val, 16).map_err(|_| {
                    IvecError::InvalidBscce(format!("invalid BST hex byte: {val:?}"))
                })?);
            }
            "PID" => {
                let parts: Vec<&str> = val.split(',').collect();
                if parts.len() < 2 || parts.len() > 3 {
                    return Err(IvecError::InvalidBscce(format!("invalid PID value: {val:?}")));
                }
                let phase = u8::from_str_radix(parts[0].trim(), 16)
                    .map_err(|_| IvecError::InvalidBscce(format!("invalid PID phase: {val:?}")))?;
                let active_page = u8::from_str_radix(parts[1].trim(), 16)
                    .map_err(|_| IvecError::InvalidBscce(format!("invalid PID page: {val:?}")))?;
                let completed_page = if parts.len() == 3 {
                    Some(u8::from_str_radix(parts[2].trim(), 16).map_err(|_| {
                        IvecError::InvalidBscce(format!("invalid PID completed page: {val:?}"))
                    })?)
                } else {
                    None
                };
                st.pid = Some(PrintId {
                    phase,
                    active_page,
                    completed_page,
                });
            }
            "CHD" => {
                st.chd = val
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "LVR" => {
                for pair in val.split(",/,") {
                    if let Some((k, v)) = pair.split_once(',') {
                        st.lvr.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
            }
            "MID" => st.mid = Some(val.to_string()),
            "CTK" => {
                for item in val.split(",/,") {
                    if let Some((color, state)) = item.split_once(',') {
                        st.ctk.push(TankCondition {
                            color: color.trim().to_string(),
                            state: state.trim().to_string(),
                        });
                    }
                }
            }
            "CIR" => {
                for item in val.split(',') {
                    if let Some((color, lvl)) = item.split_once('=') {
                        let lvl = lvl.trim();
                        let percent = if lvl.eq_ignore_ascii_case("UK") {
                            None
                        } else {
                            lvl.parse::<u8>().ok()
                        };
                        st.cir.push(InkLevel {
                            color: color.trim().to_string(),
                            percent,
                        });
                    }
                }
            }
            "DJS" => st.djs = Some(val.to_string()),
            "DBS" => st.dbs = Some(val.to_string()),
            "DWS" => {
                st.dws = val
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "DOC" => {
                for item in val.split(",/,") {
                    let parts: Vec<&str> = item.split(',').collect();
                    if parts.len() >= 3 {
                        let group = u8::from_str_radix(parts[0].trim(), 16).unwrap_or(0);
                        let detail = u8::from_str_radix(parts[1].trim(), 16).unwrap_or(0);
                        let code = parts[2].trim().to_string();
                        let description = describe_operator_call(&code).map(str::to_string);
                        st.doc.push(OperatorCall {
                            group,
                            detail,
                            code,
                            description,
                        });
                    }
                }
            }
            "DSC" => st.dsc = Some(val.to_string()),
            "FSI" => {
                st.fsi = u16::from_str_radix(val, 16).ok();
            }
            "HRI" => st.hri = Some(val.to_string()),
            "MSI" => {
                for token in val.split(',') {
                    let token = token.trim();
                    let mut chars = token.chars();
                    if let Some(code) = chars.next() {
                        st.msi.apply_item(code, chars.as_str());
                    }
                }
            }
            "PDR" => {
                st.pdr = u16::from_str_radix(val, 16).ok();
            }
            "HRC" => st.hrc = Some(val.to_string()),
            "TCA" => {
                for item in val.split(",/,") {
                    if let Some((color, auth)) = item.split_once(',') {
                        st.tca.push(TankAuth {
                            color: color.trim().to_string(),
                            auth: auth.trim().to_string(),
                        });
                    }
                }
            }
            "DSI" => {
                for item in val.split(",/,") {
                    if let Some((id_hex, val_hex)) = item.split_once(',') {
                        let id = u32::from_str_radix(id_hex.trim(), 16).map_err(|_| {
                            IvecError::InvalidBscce(format!("invalid DSI id: {id_hex:?}"))
                        })?;
                        let count = u32::from_str_radix(val_hex.trim(), 16).map_err(|_| {
                            IvecError::InvalidBscce(format!("invalid DSI count: {val_hex:?}"))
                        })?;
                        st.dsi.push(DeviceSheetCounter { id, count });
                    }
                }
            }
            "TNI" => {
                for item in val.split(",/,") {
                    if let Some((color, model)) = item.split_once(',') {
                        st.tni.push(TankModel {
                            color: color.trim().to_string(),
                            model: model.trim().to_string(),
                        });
                    }
                }
            }
            other => {
                st.extra.insert(other.to_string(), val.to_string());
            }
        }
    }

    if !parsed_any {
        return Err(IvecError::InvalidBscce(
            "no BSCCe fields found".to_string(),
        ));
    }
    Ok(st)
}

/// Build an `ESC [ K` binary SSR (Status Set Request) frame matching Canon `470.sts`.
pub fn build_ssr_command(keys: &[&str]) -> Result<Vec<u8>, IvecError> {
    if keys.is_empty() {
        return Err(IvecError::InvalidParameter(
            "SSR key list cannot be empty".to_string(),
        ));
    }
    for key in keys {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(IvecError::InvalidParameter(format!(
                "invalid SSR key: {key:?}"
            )));
        }
    }
    let body = format!("SSR={};", keys.join(","));
    build_ssr_frame(body.as_bytes())
}

/// Build the `ESC [ K` SSR reset frame (`SSR=DF;`) matching Canon `470.sts`.
pub fn build_ssr_reset_command() -> Vec<u8> {
    build_ssr_frame(b"SSR=DF;").expect("static SSR=DF; fits u16")
}

fn build_ssr_frame(body: &[u8]) -> Result<Vec<u8>, IvecError> {
    let inner_len = u16::try_from(body.len() + 2).map_err(|_| {
        IvecError::InvalidParameter("SSR command exceeds u16 length".to_string())
    })?;
    let outer_len = u16::try_from(body.len() + 4).map_err(|_| {
        IvecError::InvalidParameter("SSR command exceeds u16 length".to_string())
    })?;
    let mut out = Vec::with_capacity(5 + outer_len as usize);
    out.extend_from_slice(b"\x1b[K");
    out.extend_from_slice(&outer_len.to_le_bytes());
    out.extend_from_slice(&[0x00, 0x1e]);
    out.extend_from_slice(&inner_len.to_be_bytes());
    out.extend_from_slice(body);
    Ok(out)
}

/// Human-readable description for Canon `DBS` busy codes (verified from `0.sts` + `470.sts`).
pub fn describe_busy_status(code: &str) -> Option<&'static str> {
    match code {
        "NO" => Some("Idle"),
        "WU" => Some("Warming up"),
        "CL" => Some("Cleaning the print head"),
        "FD" => Some("Aligning the print head"),
        "TP" => Some("Printing a test page"),
        "TCO" => Some("Preparing for ink tank replacement"),
        "CC" | "SS" | "TC" | "TCC" => Some("Preparing"),
        "CC1" => Some("Replacing the color cartridge"),
        "CC2" => Some("Replacing the photo cartridge"),
        "DS" => Some("Performing another operation"),
        "OB" => Some("Printer is busy"),
        "AU" => Some("In use by another host"),
        "SD" | "SL" => Some("Shutting down"),
        _ => None,
    }
}

/// Human-readable description for MB5100 `DOC` operator call codes (verified from `470.sts`).
pub fn describe_operator_call(code: &str) -> Option<&'static str> {
    match code {
        "NO" => None,
        "0069" => Some("Firmware update in progress / interrupted"),
        "1003" => Some("No paper in cassette"),
        "1200" => Some("Printer cover is open"),
        "1300" => Some("Paper jammed behind the front cover"),
        "1303" | "1313" | "1314" => Some("Paper jammed behind the rear cover"),
        "1309" | "1310" | "1319" => Some("Paper size or media type incompatible with auto duplex"),
        "1600" => Some("Ink may have run out"),
        "1660" => Some("Ink tank cannot be recognized"),
        "1688" | "1755" => Some("Ink has run out"),
        "1700" | "1701" => Some("Ink absorber is almost full"),
        "1754" => Some("Ink tank is not installed properly"),
        "1871" => Some("Cassette is not installed"),
        "2001" | "2002" => Some("Unsupported USB flash drive connected"),
        "2110" => Some("Paper setting mismatches registered cassette media"),
        "2120" => Some("Cassette paper registration incomplete"),
        "2500" => Some("Automatic print head alignment error"),
        "4100" => Some("Ink tank not recognized as genuine Canon"),
        "4103" => Some("Cannot print with current print settings"),
        "JBCC" => Some("Print job canceled at printer panel"),
        _ => None,
    }
}

/// Human-readable description for MB5100 `DSC` service call codes (verified from `470.sts`).
pub fn describe_service_call(code: &str) -> Option<&'static str> {
    match code {
        "NO" => None,
        "5011" | "5012" => Some("Scanner / optical hardware error"),
        "5100" => Some("Carriage error"),
        "5200" => Some("Print head temperature error"),
        "5B00" | "5B01" => Some("Ink absorber is full (service required)"),
        "6000" => Some("Line feed / paper feed encoder error"),
        "6800" => Some("EEPROM / NVRAM error"),
        "B200" | "B203" => Some("Print head hardware fault (repair required)"),
        "C000" => Some("Drive / cam sensor error"),
        _ => None,
    }
}

/// Human-readable description for common `DWS` warning codes (verified from `470.sts`/`0.sts`).
pub fn describe_warning(code: &str) -> Option<&'static str> {
    match code {
        "NO" => None,
        "1500" | "1501" | "1510" | "1511" | "1512" | "1513" => Some("Ink level is low"),
        "1900" => Some("Print head is overheated"),
        "1910" => Some("Printer is busy"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVE_MB5150_BSCCE: &str = "BST:00;PID:00,00,00;CHD:CL;LVR:GAL,AT;MID:243F9A;CTK:Y,SET,/,BK,SET,/,C,SET,/,M,SET;CIR:Y=070,BK=030,C=070,M=070;DJS:NO;DBS:NO;DWS:NO;DOC:4,00,NO;DSC:NO;FSI:04;HRI:D;MSI:DAT,E2,HFSF,JOFF,K21000700;PDR:4;HRC:NO;TCA:Y,AC,/,BK,AC,/,C,AC,/,M,AC;DSI:21,000A,/,31,0013,/,22,0000,/,32,0000,/,2F,00E0,/,3F,01BC;TNI:Y,PGI-2500<Y>SETUP,/,BK,PGI-2500<BK>SETUP,/,C,PGI-2500<C>SETUP,/,M,PGI-2500<M>SETUP;";

    #[test]
    fn should_parse_live_mb5150_bscce_payload() {
        let s = parse_bscce(LIVE_MB5150_BSCCE).unwrap();
        assert_eq!(s.bst, Some(0x00));
        assert_eq!(
            s.pid,
            Some(PrintId {
                phase: 0,
                active_page: 0,
                completed_page: Some(0)
            })
        );
        assert!(s.is_idle());
        assert!(!s.is_busy());
        assert!(s.is_bjl_job_done());
        assert!(s.active_operator_calls().is_empty());
        assert!(s.active_warnings().is_empty());
        assert_eq!(s.active_service_call(), None);

        assert_eq!(s.mid.as_deref(), Some("243F9A"));
        assert_eq!(s.chd, vec!["CL"]);
        assert_eq!(s.lvr.get("GAL").map(String::as_str), Some("AT"));
        assert_eq!(s.fsi, Some(0x04));
        assert_eq!(s.hri.as_deref(), Some("D"));
        assert_eq!(s.pdr, Some(0x04));

        assert_eq!(s.cir.len(), 4);
        assert_eq!(s.cir[0].color, "Y");
        assert_eq!(s.cir[0].percent, Some(70));
        assert_eq!(s.cir[1].color, "BK");
        assert_eq!(s.cir[1].percent, Some(30));

        assert_eq!(s.msi.paper_gap, Some(PaperGapState::Auto));
        assert_eq!(s.msi.dry_level, Some(2));
        assert_eq!(s.msi.plain_paper_feeder, Some(PlainPaperFeeder::Fsf));
        assert_eq!(s.msi.silent_mode, Some(SilentModeState::Off));
        assert_eq!(s.msi.silent_start_time.as_deref(), Some("2100"));
        assert_eq!(s.msi.silent_end_time.as_deref(), Some("0700"));

        assert_eq!(
            s.dsi,
            vec![
                DeviceSheetCounter { id: 0x21, count: 10 },
                DeviceSheetCounter { id: 0x31, count: 19 },
                DeviceSheetCounter { id: 0x22, count: 0 },
                DeviceSheetCounter { id: 0x32, count: 0 },
                DeviceSheetCounter { id: 0x2F, count: 224 },
                DeviceSheetCounter { id: 0x3F, count: 444 },
            ]
        );
        assert_eq!(s.tni.len(), 4);
        assert_eq!(s.tni[1].model, "PGI-2500<BK>SETUP");
    }

    #[test]
    fn should_match_470_sts_ssr_and_reset_frames_byte_for_byte() {
        let ssr = build_ssr_command(MB5100_SSR_KEYS).unwrap();
        let expected: &[u8] =
            b"\x1b[KX\x00\x00\x1e\x00VSSR=DJS,DBS,DWS,DOC,DSC,BST,PID,CHD,LVR,MID,CTK,CIR,FSI,HRI,MSI,PDR,HRC,TCA,DSI,TNI;";
        assert_eq!(ssr.as_slice(), expected);

        let reset = build_ssr_reset_command();
        assert_eq!(reset.as_slice(), b"\x1b[K\x0b\x00\x00\x1e\x00\tSSR=DF;");
    }

    #[test]
    fn should_detect_busy_error_and_unknown_ink_states() {
        let s = parse_bscce(
            "BST:88;PID:01,02,01;CIR:BK=UK,C=010;DJS:PR;DBS:CL;DWS:1500;DOC:4,00,1003;DSC:5100;",
        )
        .unwrap();
        assert!(!s.is_idle());
        assert!(s.is_busy());
        assert!(!s.is_bjl_job_done());
        assert_eq!(s.cir[0].percent, None);
        assert_eq!(s.cir[1].percent, Some(10));
        assert_eq!(s.active_warnings(), vec!["1500"]);
        assert_eq!(s.active_service_call(), Some("5100"));
        let ops = s.active_operator_calls();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].code, "1003");
        assert_eq!(ops[0].description.as_deref(), Some("No paper in cassette"));
    }
}
