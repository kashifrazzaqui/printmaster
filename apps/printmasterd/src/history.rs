//! Persistent append-only ink, page-counter (`DSI`), and print-job history log
//! plus analytics (burn rate, estimated pages remaining) and Prometheus `/metrics` export.

use printmaster_ivec::PrinterStatus;
use printmaster_pwg_raster::InkCoverageEstimate;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Minimum interval between identical telemetry snapshots (6 hours).
const TELEMETRY_HEARTBEAT_SECS: u64 = 6 * 3600;
/// Maximum retained in-memory events loaded from `history.jsonl` (prevents unbounded RAM growth).
const MAX_LOADED_EVENTS: usize = 5_000;

/// Rated PGI-2500XL ISO/IEC 24711 page yields used as fallback when no ink drop has been observed yet.
const RATED_PAGES_BK: f64 = 2500.0;
const RATED_PAGES_COLOR: f64 = 1500.0;

/// One append-only event persisted as a JSON line in `history.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryEvent {
    TelemetrySample {
        timestamp_unix: u64,
        ink_bk: Option<u8>,
        ink_c: Option<u8>,
        ink_m: Option<u8>,
        ink_y: Option<u8>,
        dsi_counters: Vec<(u32, u32)>,
    },
    PrintJob {
        timestamp_unix: u64,
        job_name: String,
        pages: u32,
        mono: bool,
        booklet: bool,
        protocol: String,
        dry_run: bool,
        coverage: Option<InkCoverageEstimate>,
        estimated_cost_usd: f64,
    },
}

/// One time-series point for ink-level trend sparklines in the Web UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InkSeriesPoint {
    pub timestamp_unix: u64,
    pub bk: Option<u8>,
    pub c: Option<u8>,
    pub m: Option<u8>,
    pub y: Option<u8>,
    pub dsi_total_hint: Option<u32>,
}

/// Per-channel ink burn rate and estimated pages remaining.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelBurnEstimate {
    pub channel: String,
    pub label: String,
    pub color_hex: String,
    pub current_percent: Option<u8>,
    /// Observed ink drop (% per 100 pages) when real drops exist, otherwise ISO rated baseline.
    pub drop_per_100_pages: f64,
    pub observed: bool,
    pub estimated_pages_remaining: Option<u32>,
}

/// Raw Canon BSCCe `DSI` counter summary (preserves exact hex IDs without guessing labels).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DsiCounterSummary {
    pub id_hex: String,
    pub id: u32,
    pub latest: u32,
    pub delta_since_first: i64,
}

/// Recent print/copy job entry returned by `GET /api/history`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggedJobSummary {
    pub timestamp_unix: u64,
    pub job_name: String,
    pub pages: u32,
    pub mono: bool,
    pub booklet: bool,
    pub protocol: String,
    pub dry_run: bool,
    pub estimated_cost_usd: f64,
    pub coverage_percent: Option<f64>,
}

/// Aggregated ink, page-counter, and job-cost analytics returned by `GET /api/history`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryAnalytics {
    pub sample_count: usize,
    pub total_jobs: usize,
    pub total_live_jobs: usize,
    pub total_pages_logged: u64,
    pub total_estimated_cost_usd: f64,
    pub dsi_counters: Vec<DsiCounterSummary>,
    pub channel_burn: Vec<ChannelBurnEstimate>,
    pub ink_series: Vec<InkSeriesPoint>,
    pub recent_jobs: Vec<LoggedJobSummary>,
}

/// Persistent JSONL history store rooted at `<data_dir>/history.jsonl`.
pub struct HistoryStore {
    path: PathBuf,
    events: Vec<HistoryEvent>,
}

impl HistoryStore {
    /// Load existing `history.jsonl` from `data_dir` (missing or corrupt lines are skipped safely).
    pub fn load_from_dir(data_dir: &Path) -> Self {
        let path = data_dir.join("history.jsonl");
        let mut events = Vec::new();
        if let Ok(raw) = fs::read_to_string(&path) {
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(ev) = serde_json::from_str::<HistoryEvent>(trimmed) {
                    events.push(ev);
                }
            }
        }
        if events.len() > MAX_LOADED_EVENTS {
            let drain = events.len() - MAX_LOADED_EVENTS;
            events.drain(..drain);
        }
        Self { path, events }
    }

    /// Record a live telemetry snapshot if ink levels or `DSI` counters changed, or if at least
    /// `TELEMETRY_HEARTBEAT_SECS` elapsed since the last sample. Returns `true` if persisted.
    pub fn record_telemetry(&mut self, st: &PrinterStatus, now_unix: u64) -> bool {
        let find_ink = |code: &str| -> Option<u8> {
            st.markers
                .iter()
                .find(|m| m.color.eq_ignore_ascii_case(code))
                .and_then(|m| m.level)
        };
        let ink_bk = find_ink("BK").or_else(|| find_ink("K"));
        let ink_c = find_ink("C");
        let ink_m = find_ink("M");
        let ink_y = find_ink("Y");
        let dsi_counters: Vec<(u32, u32)> = st
            .bscce
            .as_ref()
            .map(|b| b.dsi.iter().map(|d| (d.id, d.count)).collect())
            .unwrap_or_default();

        if ink_bk.is_none() && ink_c.is_none() && ink_m.is_none() && ink_y.is_none() && dsi_counters.is_empty() {
            return false;
        }

        let last_sample = self.events.iter().rev().find_map(|ev| match ev {
            HistoryEvent::TelemetrySample {
                timestamp_unix,
                ink_bk: lbk,
                ink_c: lc,
                ink_m: lm,
                ink_y: ly,
                dsi_counters: ldsi,
            } => Some((*timestamp_unix, *lbk, *lc, *lm, *ly, ldsi)),
            _ => None,
        });

        if let Some((prev_ts, lbk, lc, lm, ly, ldsi)) = last_sample {
            let unchanged = lbk == ink_bk
                && lc == ink_c
                && lm == ink_m
                && ly == ink_y
                && *ldsi == dsi_counters;
            if unchanged && now_unix.saturating_sub(prev_ts) < TELEMETRY_HEARTBEAT_SECS {
                return false;
            }
        }

        let ev = HistoryEvent::TelemetrySample {
            timestamp_unix: now_unix,
            ink_bk,
            ink_c,
            ink_m,
            ink_y,
            dsi_counters,
        };
        self.append(ev);
        true
    }

    /// Append a completed print or photocopy job record.
    #[allow(clippy::too_many_arguments)]
    pub fn record_job(
        &mut self,
        timestamp_unix: u64,
        job_name: String,
        pages: u32,
        mono: bool,
        booklet: bool,
        protocol: String,
        dry_run: bool,
        coverage: Option<InkCoverageEstimate>,
    ) {
        let estimated_cost_usd = coverage
            .as_ref()
            .map(|c| f64::from(c.estimated_cost_usd))
            .unwrap_or_else(|| {
                // Conservative baseline when job bypassed pixel decoding (e.g., raw JPEG passthrough).
                let per_page = if mono { 0.015 } else { 0.055 };
                (per_page * (pages as f64) * 10000.0).round() / 10000.0
            });
        self.append(HistoryEvent::PrintJob {
            timestamp_unix,
            job_name,
            pages,
            mono,
            booklet,
            protocol,
            dry_run,
            coverage,
            estimated_cost_usd,
        });
    }

    /// Compute analytics summary for `GET /api/history` and `/metrics`.
    pub fn analytics(&self) -> HistoryAnalytics {
        struct SampleRef<'a> {
            ts: u64,
            bk: Option<u8>,
            c: Option<u8>,
            m: Option<u8>,
            y: Option<u8>,
            dsi: &'a [(u32, u32)],
        }
        let mut samples: Vec<SampleRef<'_>> = Vec::new();
        let mut jobs: Vec<LoggedJobSummary> = Vec::new();
        let mut total_live_jobs = 0usize;
        let mut total_pages_logged = 0u64;
        let mut total_estimated_cost_usd = 0.0f64;

        for ev in &self.events {
            match ev {
                HistoryEvent::TelemetrySample {
                    timestamp_unix,
                    ink_bk,
                    ink_c,
                    ink_m,
                    ink_y,
                    dsi_counters,
                } => {
                    samples.push(SampleRef {
                        ts: *timestamp_unix,
                        bk: *ink_bk,
                        c: *ink_c,
                        m: *ink_m,
                        y: *ink_y,
                        dsi: dsi_counters.as_slice(),
                    });
                }
                HistoryEvent::PrintJob {
                    timestamp_unix,
                    job_name,
                    pages,
                    mono,
                    booklet,
                    protocol,
                    dry_run,
                    coverage,
                    estimated_cost_usd,
                } => {
                    if !dry_run {
                        total_live_jobs += 1;
                        total_pages_logged += u64::from(*pages);
                        total_estimated_cost_usd += *estimated_cost_usd;
                    }
                    let coverage_percent = coverage
                        .as_ref()
                        .map(|c| (f64::from(c.total_pct) * 10.0).round() / 10.0);
                    jobs.push(LoggedJobSummary {
                        timestamp_unix: *timestamp_unix,
                        job_name: job_name.clone(),
                        pages: *pages,
                        mono: *mono,
                        booklet: *booklet,
                        protocol: protocol.clone(),
                        dry_run: *dry_run,
                        estimated_cost_usd: *estimated_cost_usd,
                        coverage_percent,
                    });
                }
            }
        }

        // Compute DSI first vs latest per hex ID.
        let mut first_dsi: BTreeMap<u32, u32> = BTreeMap::new();
        let mut latest_dsi: BTreeMap<u32, u32> = BTreeMap::new();
        for s in &samples {
            for &(id, count) in s.dsi {
                first_dsi.entry(id).or_insert(count);
                latest_dsi.insert(id, count);
            }
        }
        let dsi_counters: Vec<DsiCounterSummary> = latest_dsi
            .iter()
            .map(|(&id, &latest)| {
                let first = first_dsi.get(&id).copied().unwrap_or(latest);
                DsiCounterSummary {
                    id_hex: format!("0x{id:02X}"),
                    id,
                    latest,
                    delta_since_first: i64::from(latest) - i64::from(first),
                }
            })
            .collect();

        // Pages delta from highest DSI counter (0x3F is the largest lifetime counter on MB5150)
        // or logged live pages when hardware DSI hasn't moved yet.
        let dsi_max_delta: u64 = dsi_counters
            .iter()
            .map(|d| d.delta_since_first.max(0) as u64)
            .max()
            .unwrap_or(0);
        let observed_pages = dsi_max_delta.max(total_pages_logged);

        let channel_defs = [
            ("BK", "Black (PGI-2500)", "#1f2937", RATED_PAGES_BK, 0usize),
            ("C", "Cyan (PGI-2500)", "#2563eb", RATED_PAGES_COLOR, 1usize),
            ("M", "Magenta (PGI-2500)", "#db2777", RATED_PAGES_COLOR, 2usize),
            ("Y", "Yellow (PGI-2500)", "#eab308", RATED_PAGES_COLOR, 3usize),
        ];

        let mut channel_burn = Vec::with_capacity(4);
        for (code, label, hex, rated_pages, idx) in channel_defs {
            let extract = |s: &SampleRef<'_>| match idx {
                0 => s.bk,
                1 => s.c,
                2 => s.m,
                _ => s.y,
            };
            let first_pct = samples.iter().find_map(extract);
            let current_pct = samples.iter().rev().find_map(extract);
            let baseline_drop_per_100 = (100.0 / rated_pages) * 100.0;
            let (drop_per_100, observed) = match (first_pct, current_pct) {
                (Some(f), Some(c)) if f > c && observed_pages >= 5 => {
                    let drop = f64::from(f - c);
                    (((drop / (observed_pages as f64)) * 100.0).max(0.1), true)
                }
                _ => (baseline_drop_per_100, false),
            };
            let estimated_pages_remaining = current_pct.map(|pct| {
                if drop_per_100 <= 0.001 {
                    0
                } else {
                    ((f64::from(pct) / drop_per_100) * 100.0).round() as u32
                }
            });
            channel_burn.push(ChannelBurnEstimate {
                channel: code.to_string(),
                label: label.to_string(),
                color_hex: hex.to_string(),
                current_percent: current_pct,
                drop_per_100_pages: (drop_per_100 * 100.0).round() / 100.0,
                observed,
                estimated_pages_remaining,
            });
        }

        // Last 60 telemetry points for sparkline chart.
        let series_start = samples.len().saturating_sub(60);
        let ink_series: Vec<InkSeriesPoint> = samples[series_start..]
            .iter()
            .map(|s| {
                let dsi_hint = s.dsi.iter().map(|(_, v)| *v).max();
                InkSeriesPoint {
                    timestamp_unix: s.ts,
                    bk: s.bk,
                    c: s.c,
                    m: s.m,
                    y: s.y,
                    dsi_total_hint: dsi_hint,
                }
            })
            .collect();

        jobs.reverse();
        jobs.truncate(30);

        HistoryAnalytics {
            sample_count: samples.len(),
            total_jobs: self
                .events
                .iter()
                .filter(|e| matches!(e, HistoryEvent::PrintJob { .. }))
                .count(),
            total_live_jobs,
            total_pages_logged,
            total_estimated_cost_usd: (total_estimated_cost_usd * 10000.0).round() / 10000.0,
            dsi_counters,
            channel_burn,
            ink_series,
            recent_jobs: jobs,
        }
    }

    fn append(&mut self, ev: HistoryEvent) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(line) = serde_json::to_string(&ev) {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.path) {
                let _ = writeln!(file, "{line}");
            }
        }
        self.events.push(ev);
        if self.events.len() > MAX_LOADED_EVENTS {
            self.events.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use printmaster_ivec::{BscceStatus, DeviceSheetCounter, InkMarker, MaintenanceSettings};

    fn sample_status(bk: u8, c: u8, dsi_3f: u32) -> PrinterStatus {
        PrinterStatus {
            response: "OK".to_string(),
            response_detail: None,
            status: Some("idle".to_string()),
            status_detail: None,
            current_support_code: None,
            bscce: Some(BscceStatus {
                dsi: vec![DeviceSheetCounter {
                    id: 0x3F,
                    count: dsi_3f,
                }],
                ..BscceStatus::default()
            }),
            trays: vec![],
            markers: vec![
                InkMarker {
                    model: Some("PGI-2500<BK>".to_string()),
                    color: "BK".to_string(),
                    icon: Some("none".to_string()),
                    level: Some(bk),
                    tca: Some("AC".to_string()),
                    order: Some(2),
                },
                InkMarker {
                    model: Some("PGI-2500<C>".to_string()),
                    color: "C".to_string(),
                    icon: Some("none".to_string()),
                    level: Some(c),
                    tca: Some("AC".to_string()),
                    order: Some(3),
                },
            ],
            hri: None,
            pdr: None,
            settings: MaintenanceSettings::default(),
            active_print_job: None,
            active_maintenance_job: None,
        }
    }

    #[test]
    fn should_dedup_identical_telemetry_samples_and_compute_burn_rate_and_dsi_deltas() {
        let dir = std::env::temp_dir().join(format!("pm_hist_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let mut store = HistoryStore::load_from_dir(&dir);
        assert!(store.record_telemetry(&sample_status(80, 70, 400), 1_700_000_000));
        // Duplicate within 6h heartbeat must be skipped.
        assert!(!store.record_telemetry(&sample_status(80, 70, 400), 1_700_000_060));
        // Real change (BK dropped 10% after 50 sheets) must be persisted!
        assert!(store.record_telemetry(&sample_status(70, 70, 450), 1_700_001_000));

        store.record_job(
            1_700_001_100,
            "Quarterly Report".to_string(),
            10,
            true,
            false,
            "pwg".to_string(),
            false,
            None,
        );

        // Reload from disk to verify JSONL persistence.
        let reloaded = HistoryStore::load_from_dir(&dir);
        let a = reloaded.analytics();
        assert_eq!(a.sample_count, 2);
        assert_eq!(a.total_live_jobs, 1);
        assert_eq!(a.total_pages_logged, 10);
        assert_eq!(a.dsi_counters.len(), 1);
        assert_eq!(a.dsi_counters[0].id_hex, "0x3F");
        assert_eq!(a.dsi_counters[0].delta_since_first, 50);

        let bk = a.channel_burn.iter().find(|c| c.channel == "BK").unwrap();
        assert!(bk.observed);
        assert!((bk.drop_per_100_pages - 20.0).abs() < 0.01);
        assert_eq!(bk.estimated_pages_remaining, Some(350));

        let _ = fs::remove_dir_all(&dir);
    }
}
