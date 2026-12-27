//! Persistent daemon configuration & runtime state (Nozzle Guardian channel dormancy,
//! opt-in ADF Auto-Scan watcher settings, macOS notification toggles, and Hold/Preview mode).

use printmaster_pwg_raster::NOZZLE_STRIP_SLOTS;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Per-channel last-fired UNIX timestamps for Canon PGI-2500 pigment inks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTimestamps {
    pub bk_unix: Option<u64>,
    pub c_unix: Option<u64>,
    pub m_unix: Option<u64>,
    pub y_unix: Option<u64>,
}

/// Persisted Nozzle Guardian configuration & channel tracking state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NozzleGuardianConfig {
    /// Alert when any ink channel has not fired for at least this many days (`1..=60`).
    #[serde(default = "default_dormant_days")]
    pub dormant_threshold_days: u32,
    /// Next vertical slot (`0..=9`) for reusable scrap-sheet 3 mm micro-strips.
    #[serde(default)]
    pub next_strip_slot: u8,
    /// Last recorded print/maintenance timestamp per ink channel.
    #[serde(default)]
    pub channels: ChannelTimestamps,
}

fn default_dormant_days() -> u32 {
    7
}

impl Default for NozzleGuardianConfig {
    fn default() -> Self {
        Self {
            dormant_threshold_days: default_dormant_days(),
            next_strip_slot: 0,
            channels: ChannelTimestamps::default(),
        }
    }
}

/// Computed per-channel dormancy status returned by `/api/state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelDormancy {
    pub channel: String,
    pub label: String,
    pub color_hex: String,
    pub last_used_unix: Option<u64>,
    pub idle_days: Option<f64>,
    pub dormant: bool,
}

/// Complete Nozzle Guardian snapshot returned to the Web UI and notifications checker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NozzleGuardianStatus {
    pub dormant_threshold_days: u32,
    pub next_strip_slot: u8,
    pub max_strip_slots: u8,
    pub any_dormant: bool,
    pub dormant_channels: Vec<String>,
    pub channels: Vec<ChannelDormancy>,
}

impl NozzleGuardianConfig {
    /// Update timestamps after a physical print or copy job completes.
    /// Monochrome jobs refresh `BK` only; color jobs and CMYK micro-strips refresh all 4 channels.
    pub fn record_print(&mut self, mono: bool, now_unix: u64) {
        self.channels.bk_unix = Some(now_unix);
        if !mono {
            self.channels.c_unix = Some(now_unix);
            self.channels.m_unix = Some(now_unix);
            self.channels.y_unix = Some(now_unix);
        }
    }

    /// Record a live 3 mm CMYK micro-strip run: refreshes all 4 channels and advances reusable slot.
    pub fn record_micro_strip(&mut self, used_slot: u8, now_unix: u64) {
        self.record_print(false, now_unix);
        self.next_strip_slot = (used_slot + 1) % NOZZLE_STRIP_SLOTS;
    }

    /// Compute current per-channel dormancy against `now_unix`.
    pub fn snapshot(&self, now_unix: u64) -> NozzleGuardianStatus {
        let thresh_secs = (self.dormant_threshold_days.max(1) as f64) * 86_400.0;
        let defs = [
            ("BK", "Black (PGI-2500)", "#1f2937", self.channels.bk_unix),
            ("C", "Cyan (PGI-2500)", "#2563eb", self.channels.c_unix),
            ("M", "Magenta (PGI-2500)", "#db2777", self.channels.m_unix),
            ("Y", "Yellow (PGI-2500)", "#eab308", self.channels.y_unix),
        ];
        let mut channels = Vec::with_capacity(4);
        let mut dormant_channels = Vec::new();
        for (code, label, hex, last) in defs {
            let idle_secs = last.map(|t| now_unix.saturating_sub(t) as f64);
            let idle_days = idle_secs.map(|s| (s / 86_400.0 * 10.0).round() / 10.0);
            let dormant = idle_secs.is_some_and(|s| s >= thresh_secs);
            if dormant {
                dormant_channels.push(code.to_string());
            }
            channels.push(ChannelDormancy {
                channel: code.to_string(),
                label: label.to_string(),
                color_hex: hex.to_string(),
                last_used_unix: last,
                idle_days,
                dormant,
            });
        }
        NozzleGuardianStatus {
            dormant_threshold_days: self.dormant_threshold_days,
            next_strip_slot: self.next_strip_slot,
            max_strip_slots: NOZZLE_STRIP_SLOTS,
            any_dormant: !dormant_channels.is_empty(),
            dormant_channels,
            channels,
        }
    }
}

/// Opt-in ADF Auto-Scan watcher settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdfAutoScanConfig {
    /// Strictly off by default; when true, dropping sheets into the ADF auto-scans and saves a PDF.
    #[serde(default)]
    pub enabled: bool,
    /// Destination directory where auto-scanned PDFs are saved.
    #[serde(default = "default_auto_scan_dir")]
    pub output_dir: String,
    #[serde(default = "default_true")]
    pub duplex: bool,
    #[serde(default = "default_dpi")]
    pub dpi: u32,
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default = "default_true")]
    pub background_reduction: bool,
    #[serde(default = "default_true")]
    pub drop_blank: bool,
    #[serde(default = "default_true")]
    pub deskew: bool,
    #[serde(default = "default_true")]
    pub ocr: bool,
    #[serde(default)]
    pub last_saved_path: Option<String>,
    #[serde(default)]
    pub last_scan_unix: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_dpi() -> u32 {
    300
}
fn default_color() -> String {
    "color".to_string()
}
fn default_auto_scan_dir() -> String {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Documents/PrintMaster Scans"))
        .unwrap_or_else(|| PathBuf::from("./scans"))
        .display()
        .to_string()
}

impl Default for AdfAutoScanConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            output_dir: default_auto_scan_dir(),
            duplex: true,
            dpi: 300,
            color: "color".to_string(),
            background_reduction: true,
            drop_blank: true,
            deskew: true,
            ocr: true,
            last_saved_path: None,
            last_scan_unix: None,
            last_error: None,
        }
    }
}

/// Toggleable native macOS notification categories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub on_job_complete: bool,
    #[serde(default = "default_true")]
    pub on_scan_complete: bool,
    #[serde(default = "default_true")]
    pub on_low_ink: bool,
    #[serde(default = "default_true")]
    pub on_printer_error: bool,
    #[serde(default = "default_true")]
    pub on_dormant_nozzle: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            on_job_complete: true,
            on_scan_complete: true,
            on_low_ink: true,
            on_printer_error: true,
            on_dormant_nozzle: true,
        }
    }
}

/// Top-level persisted daemon state stored in `daemon_state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentDaemonState {
    #[serde(default)]
    pub nozzle_guardian: NozzleGuardianConfig,
    #[serde(default)]
    pub adf_auto_scan: AdfAutoScanConfig,
    #[serde(default)]
    pub notifications: NotificationConfig,
    /// When enabled, incoming IPP jobs pause in `PendingHeld` for visual preview before printing.
    #[serde(default)]
    pub hold_mode: bool,
}

impl PersistentDaemonState {
    /// Resolve the default daemon data directory (`~/Library/Application Support/PrintMaster`
    /// on macOS, overridable via `PRINTMASTER_DATA_DIR`).
    pub fn default_data_dir() -> PathBuf {
        if let Ok(custom) = std::env::var("PRINTMASTER_DATA_DIR") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/PrintMaster"))
            .unwrap_or_else(|| PathBuf::from(".printmaster-data"))
    }

    /// Load `daemon_state.json` from `dir`, gracefully falling back to defaults on missing/corrupt file.
    pub fn load_from_dir(dir: &Path) -> Self {
        let path = dir.join("daemon_state.json");
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Atomically persist `daemon_state.json` inside `dir`.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
        let path = dir.join("daemon_state.json");
        let tmp = dir.join(format!("daemon_state.tmp.{}", std::process::id()));
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize daemon state: {e}"))?;
        fs::write(&tmp, json).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path)
            .map_err(|e| format!("failed to commit {}: {e}", path.display()))?;
        Ok(())
    }
}

/// Current UNIX timestamp in seconds.
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_track_mono_vs_color_nozzle_dormancy_and_advance_slots() {
        let mut ng = NozzleGuardianConfig {
            dormant_threshold_days: 7,
            next_strip_slot: 0,
            channels: ChannelTimestamps::default(),
        };
        let day0 = 1_700_000_000u64;
        ng.record_print(false, day0);

        // 8 days later, print a monochrome job -> BK refreshes, C/M/Y become dormant!
        let day8 = day0 + 8 * 86_400;
        ng.record_print(true, day8);
        let snap = ng.snapshot(day8);
        assert!(snap.any_dormant);
        assert_eq!(snap.dormant_channels, vec!["C", "M", "Y"]);
        assert!(!snap.channels[0].dormant); // BK is fresh

        // Running micro-strip refreshes all 4 channels and advances slot 0 -> 1.
        ng.record_micro_strip(0, day8);
        let snap2 = ng.snapshot(day8);
        assert!(!snap2.any_dormant);
        assert_eq!(snap2.next_strip_slot, 1);
    }

    #[test]
    fn should_round_trip_persistent_state_to_disk() {
        let dir = std::env::temp_dir().join(format!(
            "pm_state_test_{}_{}",
            std::process::id(),
            now_unix_secs()
        ));
        let mut st = PersistentDaemonState::default();
        st.nozzle_guardian.dormant_threshold_days = 10;
        st.adf_auto_scan.enabled = true;
        st.notifications.on_low_ink = false;
        st.save_to_dir(&dir).unwrap();

        let loaded = PersistentDaemonState::load_from_dir(&dir);
        assert_eq!(loaded, st);
        let _ = fs::remove_dir_all(&dir);
    }
}
