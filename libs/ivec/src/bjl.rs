//! Canon BJL maintenance and device settings command builders.
//!
//! Verified byte-for-byte from `CIJUtilityCommand` (`0x7084..0x70b0`), `470CIJCommandInfo.ucmd`,
//! `CIJCommandInfo.ucmd`, and `Command2CanonIJ` (`IJUtilityJobManager`).

use crate::xml::{
    IvecJobMetadata, build_end_job, build_mode_shift_enter, build_power_off, build_start_job,
};
use crate::IvecError;
use serde::{Deserialize, Serialize};

/// `_CIJMode_EMULATION` (2 bytes): `ESC @`.
pub const BJL_EMULATION: &[u8] = b"\x1b@";
/// `_CIJMode_BJLSTART` (16 bytes): `ESC [ K 02 00 00 1f BJLSTART\n`.
pub const BJL_START: &[u8] = b"\x1b[K\x02\x00\x00\x1fBJLSTART\n";
/// `_CIJMode_Control` (19 bytes): `CONTROLMODE=COMMON\n`.
pub const BJL_CONTROL_COMMON: &[u8] = b"CONTROLMODE=COMMON\n";
/// `_CIJMode_BJLEND` (7 bytes): `BJLEND\n`.
pub const BJL_END: &[u8] = b"BJLEND\n";

/// Ink group selector for MB5100 head cleaning commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InkGroup {
    /// All four channels (`ALL`).
    All,
    /// Pigment Black only (`K`).
    Black,
    /// Color channels Cyan/Magenta/Yellow (`CMY`).
    Color,
}

impl InkGroup {
    const fn suffix(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Black => "K",
            Self::Color => "CMY",
        }
    }
}

/// One column adjustment entry for manual print head alignment (`SETREGI2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlignmentEntry {
    /// Column identifier (`1A`..`1M` or `2N`..`2T`).
    pub column: String,
    /// Signed adjustment offset (`-10..=10`).
    pub offset: i8,
}

impl AlignmentEntry {
    fn to_wire(&self) -> Result<String, IvecError> {
        let valid_col = matches!(
            self.column.as_str(),
            "1A" | "1B"
                | "1C"
                | "1D"
                | "1E"
                | "1F"
                | "1G"
                | "1H"
                | "1I"
                | "1J"
                | "1K"
                | "1L"
                | "1M"
                | "2N"
                | "2O"
                | "2P"
                | "2Q"
                | "2R"
                | "2S"
                | "2T"
        );
        if !valid_col {
            return Err(IvecError::InvalidParameter(format!(
                "invalid MB5100 alignment column {:?} (expected 1A..1M or 2N..2T)",
                self.column
            )));
        }
        if !(-10..=10).contains(&self.offset) {
            return Err(IvecError::InvalidParameter(format!(
                "alignment offset {} out of range -10..=10",
                self.offset
            )));
        }
        if self.offset >= 0 {
            Ok(format!("{}+{}", self.column, self.offset))
        } else {
            Ok(format!("{}{}", self.column, self.offset))
        }
    }
}

/// MB5100 maintenance operations verified from `470CIJCommandInfo.ucmd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceCommand {
    /// Regular head cleaning (`@CLEANING=1{ALL|K|CMY}`).
    Cleaning(InkGroup),
    /// Deep head cleaning (`@CLEANING=2{ALL|K|CMY}`).
    DeepCleaning(InkGroup),
    /// Ink agitation (`@CLEANING=3ALL`).
    InkAgitation,
    /// System cleaning / ink flush (`@CLEANING=4ALL`).
    SystemCleaning,
    /// Nozzle check pattern (`@TESTPRINT=NOZZLECHECK`).
    NozzleCheck,
    /// Automatic print head alignment (`@TESTPRINT=REGI_AUTO1`).
    AutoHeadAlignment,
    /// Manual head alignment pattern 1 (`@TESTPRINT=REGI1`).
    ManualHeadAlignment1,
    /// Manual head alignment pattern 2 (`@TESTPRINT=REGI2`).
    ManualHeadAlignment2,
    /// Print current head alignment values (`@TESTPRINT=REGICHECK`).
    HeadAlignmentCheck,
    /// Roller cleaning (`@ROLLERCLEANING=ROLLER`).
    RollerCleaning,
    /// Bottom plate cleaning (`@ROLLERCLEANING=PLATEN`).
    PlatenCleaning,
    /// Sheet cleaning (`@ROLLERCLEANING=SHEET`).
    SheetCleaning,
    /// Apply manual head alignment offsets (`SETREGI2=...`).
    SetHeadAlignment(Vec<AlignmentEntry>),
    /// Power off the printer (sent as native IVEC `PowerOff` XML on IVEC printers).
    PowerOff,
}

impl MaintenanceCommand {
    /// Convert this maintenance operation into its BJL command line (or `None` for IVEC-native `PowerOff`).
    pub fn to_bjl_line(&self) -> Result<Option<String>, IvecError> {
        let line = match self {
            Self::Cleaning(g) => format!("@CLEANING=1{}", g.suffix()),
            Self::DeepCleaning(g) => format!("@CLEANING=2{}", g.suffix()),
            Self::InkAgitation => "@CLEANING=3ALL".to_string(),
            Self::SystemCleaning => "@CLEANING=4ALL".to_string(),
            Self::NozzleCheck => "@TESTPRINT=NOZZLECHECK".to_string(),
            Self::AutoHeadAlignment => "@TESTPRINT=REGI_AUTO1".to_string(),
            Self::ManualHeadAlignment1 => "@TESTPRINT=REGI1".to_string(),
            Self::ManualHeadAlignment2 => "@TESTPRINT=REGI2".to_string(),
            Self::HeadAlignmentCheck => "@TESTPRINT=REGICHECK".to_string(),
            Self::RollerCleaning => "@ROLLERCLEANING=ROLLER".to_string(),
            Self::PlatenCleaning => "@ROLLERCLEANING=PLATEN".to_string(),
            Self::SheetCleaning => "@ROLLERCLEANING=SHEET".to_string(),
            Self::SetHeadAlignment(entries) => {
                if entries.is_empty() {
                    return Err(IvecError::InvalidParameter(
                        "SetHeadAlignment requires at least one column entry".to_string(),
                    ));
                }
                let parts: Result<Vec<_>, _> = entries.iter().map(AlignmentEntry::to_wire).collect();
                format!("SETREGI2={}", parts?.join(","))
            }
            Self::PowerOff => return Ok(None),
        };
        Ok(Some(line))
    }
}

/// Silent mode target for `SETSILENT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SilentModeSetting {
    /// Always off (`OFF`).
    Off,
    /// Always on (`ON`).
    On,
    /// Active during scheduled window (`TIME`).
    Scheduled,
}

/// Paper gap / abrasion prevention setting for `PAPERGAP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaperGapMode {
    /// Normal gap (`AUTO`).
    Auto,
    /// Wide gap to prevent paper abrasion (`WIDE`).
    Wide,
}

/// Plain paper feeder source for `SETPPFEEDER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeederSource {
    /// Rear / auto sheet feeder (`ASF`).
    Asf,
    /// Front cassette feeder (`FSF`).
    Fsf,
}

/// Persistent MB5100 device settings verified from `470CIJCommandInfo.ucmd` / `CIJCommandInfo.ucmd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSetting {
    /// `SETSILENT=ON|OFF|TIME`.
    SilentMode(SilentModeSetting),
    /// `SETSILENTTIME=HHMMHHMM` (24-hour clock).
    SilentSchedule {
        /// Start time (`0000`..`2359`).
        start_hhmm: String,
        /// End time (`0000`..`2359`).
        end_hhmm: String,
    },
    /// `DRYLEVEL=0..5`.
    DryLevel(u8),
    /// `PAPERGAP=AUTO|WIDE`.
    PaperGap(PaperGapMode),
    /// `AUTOPOWERON=ENABLE|DISABLE`.
    AutoPowerOn(bool),
    /// `AUTOPOWEROFF=DISABLE|<minutes>` (valid minutes: 15, 30, 60, 120, 240).
    AutoPowerOff(Option<u16>),
    /// `SETPPFEEDER=ASF|FSF`.
    PlainPaperFeeder(FeederSource),
    /// `PSDETECTION=ON|OFF`.
    PaperSizeDetection(bool),
    /// `MEDIADETECTION=ON|OFF`.
    MediaDetection(bool),
    /// `PEDGEDETECTION=ON|OFF`.
    PaperEdgeDetection(bool),
    /// `INKDETECTION=ON|OFF`.
    InkDetection(bool),
    /// `PREVENTWFEED=ON|OFF`.
    PreventDoubleFeed(bool),
    /// `PREVENTPAPERJAM=ON|OFF`.
    PreventPaperJam(bool),
}

impl DeviceSetting {
    /// Convert this setting into its exact Canon BJL line.
    pub fn to_bjl_line(&self) -> Result<String, IvecError> {
        let on_off = |b: bool| if b { "ON" } else { "OFF" };
        let line = match self {
            Self::SilentMode(m) => format!(
                "SETSILENT={}",
                match m {
                    SilentModeSetting::Off => "OFF",
                    SilentModeSetting::On => "ON",
                    SilentModeSetting::Scheduled => "TIME",
                }
            ),
            Self::SilentSchedule {
                start_hhmm,
                end_hhmm,
            } => {
                validate_hhmm(start_hhmm)?;
                validate_hhmm(end_hhmm)?;
                format!("SETSILENTTIME={start_hhmm}{end_hhmm}")
            }
            Self::DryLevel(n) => {
                if *n > 5 {
                    return Err(IvecError::InvalidParameter(format!(
                        "dry level {n} out of range 0..=5"
                    )));
                }
                format!("DRYLEVEL={n}")
            }
            Self::PaperGap(mode) => format!(
                "PAPERGAP={}",
                match mode {
                    PaperGapMode::Auto => "AUTO",
                    PaperGapMode::Wide => "WIDE",
                }
            ),
            Self::AutoPowerOn(enable) => format!(
                "AUTOPOWERON={}",
                if *enable { "ENABLE" } else { "DISABLE" }
            ),
            Self::AutoPowerOff(None) => "AUTOPOWEROFF=DISABLE".to_string(),
            Self::AutoPowerOff(Some(mins)) => {
                if !matches!(mins, 15 | 30 | 60 | 120 | 240) {
                    return Err(IvecError::InvalidParameter(format!(
                        "auto power-off minutes {mins} must be one of 15, 30, 60, 120, 240"
                    )));
                }
                format!("AUTOPOWEROFF={mins}")
            }
            Self::PlainPaperFeeder(src) => format!(
                "SETPPFEEDER={}",
                match src {
                    FeederSource::Asf => "ASF",
                    FeederSource::Fsf => "FSF",
                }
            ),
            Self::PaperSizeDetection(b) => format!("PSDETECTION={}", on_off(*b)),
            Self::MediaDetection(b) => format!("MEDIADETECTION={}", on_off(*b)),
            Self::PaperEdgeDetection(b) => format!("PEDGEDETECTION={}", on_off(*b)),
            Self::InkDetection(b) => format!("INKDETECTION={}", on_off(*b)),
            Self::PreventDoubleFeed(b) => format!("PREVENTWFEED={}", on_off(*b)),
            Self::PreventPaperJam(b) => format!("PREVENTPAPERJAM={}", on_off(*b)),
        };
        Ok(line)
    }
}

fn validate_hhmm(s: &str) -> Result<(), IvecError> {
    if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IvecError::InvalidParameter(format!(
            "time {s:?} must be 4 digits HHMM"
        )));
    }
    let hh: u8 = s[0..2].parse().unwrap_or(99);
    let mm: u8 = s[2..4].parse().unwrap_or(99);
    if hh > 23 || mm > 59 {
        return Err(IvecError::InvalidParameter(format!(
            "time {s:?} has invalid hour/minute"
        )));
    }
    Ok(())
}

/// Wrap one or more BJL command lines into the exact Canon binary envelope.
pub fn build_bjl_envelope(lines: &[String]) -> Result<Vec<u8>, IvecError> {
    if lines.is_empty() {
        return Err(IvecError::InvalidParameter(
            "BJL envelope requires at least one command line".to_string(),
        ));
    }
    for line in lines {
        if line.is_empty()
            || !line
                .bytes()
                .all(|b| (0x20..=0x7E).contains(&b))
        {
            return Err(IvecError::InvalidParameter(format!(
                "BJL command line must be non-empty printable ASCII: {line:?}"
            )));
        }
    }

    let mut out = Vec::with_capacity(64 + lines.iter().map(|l| l.len() + 1).sum::<usize>());
    out.extend_from_slice(BJL_EMULATION);
    out.extend_from_slice(BJL_START);
    out.extend_from_slice(BJL_CONTROL_COMMON);
    for line in lines {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    out.extend_from_slice(BJL_END);
    Ok(out)
}

/// Ordered wire step in an IVEC + BJL job sequence (useful for dry-run inspection or execution).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum WireFrame {
    /// UTF-8 IVEC XML command (`StartJob`, `VendorCmd`, `EndJob`, `PowerOff`).
    IvecXml(String),
    /// Raw BJL binary envelope bytes.
    BjlBytes(Vec<u8>),
}

/// Build the complete IVEC + BJL frame sequence for an MB5100 maintenance command.
pub fn build_maintenance_sequence(
    job_id: &str,
    bidi: bool,
    meta: Option<&IvecJobMetadata>,
    cmd: &MaintenanceCommand,
) -> Result<Vec<WireFrame>, IvecError> {
    let Some(bjl_line) = cmd.to_bjl_line()? else {
        // IVEC-native PowerOff does not wrap in StartJob/ModeShift/EndJob.
        return Ok(vec![WireFrame::IvecXml(build_power_off())]);
    };
    let bjl = build_bjl_envelope(&[bjl_line])?;
    Ok(vec![
        WireFrame::IvecXml(build_start_job(job_id, bidi, meta)),
        WireFrame::IvecXml(build_mode_shift_enter(job_id)),
        WireFrame::BjlBytes(bjl),
        WireFrame::IvecXml(build_end_job(job_id)),
    ])
}

/// Build the complete IVEC + BJL frame sequence for updating one or more persistent device settings.
pub fn build_settings_sequence(
    job_id: &str,
    bidi: bool,
    meta: Option<&IvecJobMetadata>,
    settings: &[DeviceSetting],
) -> Result<Vec<WireFrame>, IvecError> {
    if settings.is_empty() {
        return Err(IvecError::InvalidParameter(
            "at least one DeviceSetting is required".to_string(),
        ));
    }
    let lines: Result<Vec<String>, IvecError> =
        settings.iter().map(DeviceSetting::to_bjl_line).collect();
    let bjl = build_bjl_envelope(&lines?)?;
    Ok(vec![
        WireFrame::IvecXml(build_start_job(job_id, bidi, meta)),
        WireFrame::IvecXml(build_mode_shift_enter(job_id)),
        WireFrame::BjlBytes(bjl),
        WireFrame::IvecXml(build_end_job(job_id)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_build_exact_canon_bjl_envelope_bytes() {
        let line = MaintenanceCommand::NozzleCheck
            .to_bjl_line()
            .unwrap()
            .unwrap();
        let bytes = build_bjl_envelope(&[line]).unwrap();
        let expected = b"\x1b@\x1b[K\x02\x00\x00\x1fBJLSTART\nCONTROLMODE=COMMON\n@TESTPRINT=NOZZLECHECK\nBJLEND\n";
        assert_eq!(bytes.as_slice(), expected);
    }

    #[test]
    fn should_wrap_maintenance_and_settings_in_ivec_job_sequence() {
        let frames = build_maintenance_sequence(
            "00000001",
            true,
            None,
            &MaintenanceCommand::Cleaning(InkGroup::Black),
        )
        .unwrap();
        assert_eq!(frames.len(), 4);
        assert!(matches!(&frames[0], WireFrame::IvecXml(s) if s.contains("StartJob")));
        assert!(matches!(&frames[1], WireFrame::IvecXml(s) if s.contains("ModeShift") && s.contains("<vcn:ijmode>1</vcn:ijmode>")));
        assert!(matches!(&frames[2], WireFrame::BjlBytes(b) if b.windows(14).any(|w| w == b"@CLEANING=1K\nB")));
        assert!(matches!(&frames[3], WireFrame::IvecXml(s) if s.contains("EndJob")));

        let po = build_maintenance_sequence("00000001", true, None, &MaintenanceCommand::PowerOff)
            .unwrap();
        assert_eq!(po.len(), 1);
        assert!(matches!(&po[0], WireFrame::IvecXml(s) if s.contains("<ivec:operation>PowerOff</ivec:operation>")));
    }

    #[test]
    fn should_validate_settings_and_reject_control_char_injection() {
        assert_eq!(
            DeviceSetting::SilentSchedule {
                start_hhmm: "2100".into(),
                end_hhmm: "0700".into()
            }
            .to_bjl_line()
            .unwrap(),
            "SETSILENTTIME=21000700"
        );
        assert!(DeviceSetting::DryLevel(6).to_bjl_line().is_err());
        assert!(DeviceSetting::AutoPowerOff(Some(45)).to_bjl_line().is_err());
        assert!(DeviceSetting::SilentSchedule {
            start_hhmm: "2500".into(),
            end_hhmm: "0700".into()
        }
        .to_bjl_line()
        .is_err());
        assert!(build_bjl_envelope(&["DRYLEVEL=2\n@POWEROFF".to_string()]).is_err());
    }
}
