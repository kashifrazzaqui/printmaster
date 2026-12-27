//! `printmaster scan` subcommand — Mopria eSCL v2.5 scanning for the Canon MAXIFY MB5150.

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use printmaster_escl::{
    EsclClient, InputSourceCaps, ScanColorMode, ScanFormat, ScanIntent, ScanRegion, ScanSettings,
    ScanSource, ScannerCapabilities, ScannerStatus, build_scan_settings_xml,
    validate_scan_settings,
};
use serde::Serialize;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Args)]
pub struct ScanArgs {
    #[command(subcommand)]
    pub action: ScanAction,
}

#[derive(Debug, Subcommand)]
pub enum ScanAction {
    /// Query live scanner state (Idle/Processing) and ADF paper sensor (/eSCL/ScannerStatus).
    Status {
        /// Print raw eSCL XML response.
        #[arg(long)]
        raw: bool,
    },

    /// Query live scanner capabilities: flatbed/ADF bounds, resolutions, formats (/eSCL/ScannerCapabilities).
    Capabilities {
        /// Print raw eSCL XML response.
        #[arg(long)]
        raw: bool,
    },

    /// Preview (dry-run by default) or execute a flatbed or single-pass duplex ADF scan.
    Run(ScanRunArgs),
}

#[derive(Debug, Args)]
pub struct ScanRunArgs {
    /// Input source (`platen`, `adf`, or `adf-duplex`).
    #[arg(long, default_value = "platen")]
    pub source: String,

    /// Scan resolution in DPI (`75`, `100`, `150`, `200`, `300`, `600`, or `1200` on platen).
    #[arg(long, default_value_t = 300)]
    pub dpi: u32,

    /// Color mode (`color`/`rgb24` or `gray`/`grayscale8`).
    #[arg(long, default_value = "color")]
    pub color: String,

    /// Output format (`jpeg` or `pdf`).
    #[arg(long, default_value = "jpeg")]
    pub format: String,

    /// Scan area (`max`, `a4`, `letter`, `legal`, `a5`, `4x6`, `5x7`, `mm:WxH`, or `in:WxH`).
    #[arg(long, default_value = "a4")]
    pub region: String,

    /// Scan intent (`document`, `photo`, `preview`, `text-and-graphic`, `auto`).
    #[arg(long, default_value = "document")]
    pub intent: String,

    /// Compression factor (`0` = highest quality .. `2` = smallest file on MB5150).
    #[arg(long, default_value_t = 1)]
    pub compression: u32,

    /// Sharpen level (`0` = off, `1` = on on MB5150).
    #[arg(long, default_value_t = 0)]
    pub sharpen: u32,

    /// Output file path (e.g. `scan.jpg` or `doc.pdf`; multi-page ADF appends `_001`, `_002`, ...).
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Per-page scan timeout in seconds.
    #[arg(long, default_value_t = 90)]
    pub page_timeout: u64,

    /// Skip live capabilities/status preflight check when executing.
    #[arg(long)]
    pub skip_preflight: bool,

    /// Actually trigger a physical scan on the device (default is safe dry-run preview).
    #[arg(long)]
    pub execute: bool,
}

#[derive(Debug, Serialize)]
struct ScanStatusReport {
    host: String,
    http_port: u16,
    status: ScannerStatus,
}

#[derive(Debug, Serialize)]
struct ScanCapabilitiesReport {
    host: String,
    http_port: u16,
    capabilities: ScannerCapabilities,
}

#[derive(Debug, Serialize)]
struct SavedPageSummary {
    page: u32,
    content_type: String,
    bytes: usize,
    output_path: String,
}

#[derive(Debug, Serialize)]
struct ScanRunReport {
    dry_run: bool,
    executed: bool,
    host: Option<String>,
    http_port: u16,
    settings: ScanSettings,
    request_xml: String,
    pages: Vec<SavedPageSummary>,
}

pub fn run_scan(
    host: Option<&str>,
    port: u16,
    http_port: u16,
    timeout: Duration,
    json_out: bool,
    args: ScanArgs,
    resolve_ip: impl FnOnce(Option<&str>, u16, Duration) -> Result<Ipv4Addr>,
) -> Result<()> {
    match args.action {
        ScanAction::Status { raw } => {
            let ip = resolve_ip(host, port, timeout)?;
            cmd_scan_status(ip, http_port, timeout, raw, json_out)
        }
        ScanAction::Capabilities { raw } => {
            let ip = resolve_ip(host, port, timeout)?;
            cmd_scan_capabilities(ip, http_port, timeout, raw, json_out)
        }
        ScanAction::Run(run_args) => {
            cmd_scan_run(host, port, http_port, timeout, json_out, run_args, resolve_ip)
        }
    }
}

fn cmd_scan_status(
    ip: Ipv4Addr,
    http_port: u16,
    timeout: Duration,
    raw: bool,
    json_out: bool,
) -> Result<()> {
    let client = EsclClient::new(ip.to_string())
        .with_port(http_port)
        .with_timeout(timeout);
    if raw {
        let xml = client
            .get_status_raw()
            .with_context(|| format!("failed to fetch eSCL ScannerStatus from {ip}:{http_port}"))?;
        println!("{xml}");
        return Ok(());
    }

    let status = client
        .get_status()
        .with_context(|| format!("failed to query eSCL ScannerStatus from {ip}:{http_port}"))?;
    let report = ScanStatusReport {
        host: ip.to_string(),
        http_port,
        status,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!(
        "Scanner ({}:{})  eSCL v{}",
        report.host, report.http_port, report.status.version
    );
    println!("  State:     {}", report.status.state);
    if let Some(ref adf) = report.status.adf_state {
        println!("  ADF State: {adf}");
    }
    if !report.status.jobs.is_empty() {
        println!("  Jobs ({}):", report.status.jobs.len());
        for j in &report.status.jobs {
            println!(
                "    {} state={} completed={} pending={}",
                j.job_uri.as_deref().unwrap_or("-"),
                j.job_state.as_deref().unwrap_or("-"),
                j.images_completed.unwrap_or(0),
                j.images_to_transfer.unwrap_or(0)
            );
        }
    }
    Ok(())
}

fn cmd_scan_capabilities(
    ip: Ipv4Addr,
    http_port: u16,
    timeout: Duration,
    raw: bool,
    json_out: bool,
) -> Result<()> {
    let client = EsclClient::new(ip.to_string())
        .with_port(http_port)
        .with_timeout(timeout);
    if raw {
        let xml = client.get_capabilities_raw().with_context(|| {
            format!("failed to fetch eSCL ScannerCapabilities from {ip}:{http_port}")
        })?;
        println!("{xml}");
        return Ok(());
    }

    let capabilities = client.get_capabilities().with_context(|| {
        format!("failed to query eSCL ScannerCapabilities from {ip}:{http_port}")
    })?;
    let report = ScanCapabilitiesReport {
        host: ip.to_string(),
        http_port,
        capabilities,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let c = &report.capabilities;
    println!(
        "Scanner Capabilities ({}:{})  eSCL v{}",
        report.host, report.http_port, c.version
    );
    println!(
        "  Model:  {}   Serial: {}",
        c.make_and_model.as_deref().unwrap_or("-"),
        c.serial_number.as_deref().unwrap_or("-")
    );
    if let Some(ref platen) = c.platen {
        print_source_caps("Platen (Flatbed)", platen);
    }
    if let Some(ref adf) = c.adf_simplex {
        print_source_caps("ADF Simplex", adf);
    }
    if let Some(ref adf_d) = c.adf_duplex {
        print_source_caps("ADF Duplex", adf_d);
    }
    if let Some(cap) = c.adf_feeder_capacity {
        println!(
            "  ADF Capacity: {} sheets   Options: {}",
            cap,
            if c.adf_options.is_empty() {
                "-".to_string()
            } else {
                c.adf_options.join(", ")
            }
        );
    }
    if let Some(cf) = c.compression_factor {
        println!(
            "  Compression:  {}..={} (normal={})",
            cf.min,
            cf.max,
            cf.normal.unwrap_or(cf.min)
        );
    }
    if let Some(sh) = c.sharpen {
        println!(
            "  Sharpen:      {}..={} (normal={})",
            sh.min,
            sh.max,
            sh.normal.unwrap_or(sh.min)
        );
    }
    Ok(())
}

fn print_source_caps(label: &str, caps: &InputSourceCaps) {
    let w_mm = caps.max_width as f64 * 25.4 / 300.0;
    let h_mm = caps.max_height as f64 * 25.4 / 300.0;
    let dpis: Vec<String> = caps.symmetric_dpis().iter().map(u32::to_string).collect();
    println!("\n  {label}:");
    println!(
        "    Max Area:    {}x{} (1/300\") = {:.1}x{:.1} mm",
        caps.max_width, caps.max_height, w_mm, h_mm
    );
    println!("    Resolutions: {} dpi", dpis.join(", "));
    println!("    Color Modes: {}", caps.color_modes.join(", "));
    println!("    Formats:     {}", caps.document_formats.join(", "));
}

/// Build validated `ScanSettings` from CLI flags (offline-testable).
pub fn build_settings_from_args(args: &ScanRunArgs) -> Result<ScanSettings> {
    let source = ScanSource::from_name(&args.source)?;
    let color_mode = ScanColorMode::from_name(&args.color)?;
    let format = ScanFormat::from_name(&args.format)?;
    let intent = ScanIntent::from_name(&args.intent)?;
    let max_bounds = ScanRegion::mb5150_max(source);
    let region = ScanRegion::from_name(&args.region, max_bounds.width, max_bounds.height)?;

    let settings = ScanSettings {
        version: "2.5".to_string(),
        source,
        dpi: args.dpi,
        color_mode,
        format,
        intent: Some(intent),
        region,
        compression_factor: Some(args.compression),
        sharpen: Some(args.sharpen),
        include_document_format_ext: true,
    };
    validate_scan_settings(&settings, None)?;
    Ok(settings)
}

/// Compute output path for page `page_num` (`1`-based) out of `total_pages`.
pub fn resolve_output_path(base: &Path, page_num: u32, total_pages: usize, ext: &str) -> PathBuf {
    if total_pages <= 1 {
        return base.to_path_buf();
    }
    let parent = base.parent().unwrap_or_else(|| Path::new(""));
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("scan");
    let chosen_ext = base
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .unwrap_or(ext);
    parent.join(format!("{stem}_{page_num:03}.{chosen_ext}"))
}

fn cmd_scan_run(
    host: Option<&str>,
    port: u16,
    http_port: u16,
    timeout: Duration,
    json_out: bool,
    args: ScanRunArgs,
    resolve_ip: impl FnOnce(Option<&str>, u16, Duration) -> Result<Ipv4Addr>,
) -> Result<()> {
    let settings = build_settings_from_args(&args)?;
    let request_xml = build_scan_settings_xml(&settings)?;

    if !args.execute {
        let report = ScanRunReport {
            dry_run: true,
            executed: false,
            host: None,
            http_port,
            settings,
            request_xml,
            pages: vec![],
        };
        if json_out {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!("DRY RUN (no scan started — pass --execute --output <file> to scan)");
            println!(
                "Source: {:?}  DPI: {}  Color: {:?}  Format: {}  Region: {}x{} (1/300\")",
                report.settings.source,
                report.settings.dpi,
                report.settings.color_mode,
                report.settings.format.mime(),
                report.settings.region.width,
                report.settings.region.height
            );
            println!("\nPOST /eSCL/ScanJobs payload:\n{}", report.request_xml);
        }
        return Ok(());
    }

    let out_base = match args.output {
        Some(ref p) => p.clone(),
        None => bail!("--output <PATH> is required when running with --execute"),
    };

    let ip = resolve_ip(host, port, timeout)?;
    let client = EsclClient::new(ip.to_string())
        .with_port(http_port)
        .with_timeout(timeout)
        .with_page_timeout(Duration::from_secs(args.page_timeout.max(5)));

    let pages = client
        .scan_all(&settings, !args.skip_preflight)
        .with_context(|| format!("eSCL scan failed against {ip}:{http_port}"))?;

    let mut saved = Vec::with_capacity(pages.len());
    for page in &pages {
        let path = resolve_output_path(
            &out_base,
            page.page_number,
            pages.len(),
            settings.format.extension(),
        );
        fs::write(&path, &page.bytes)
            .with_context(|| format!("failed to write scanned page to {}", path.display()))?;
        saved.push(SavedPageSummary {
            page: page.page_number,
            content_type: page.content_type.clone(),
            bytes: page.bytes.len(),
            output_path: path.display().to_string(),
        });
    }

    let report = ScanRunReport {
        dry_run: false,
        executed: true,
        host: Some(ip.to_string()),
        http_port,
        settings,
        request_xml,
        pages: saved,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Scanned {} page(s) from {ip}:{http_port}:",
            report.pages.len()
        );
        for p in &report.pages {
            println!(
                "  Page {}: {} ({} bytes) -> {}",
                p.page, p.content_type, p.bytes, p.output_path
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_resolve_single_and_multipage_scan_output_paths() {
        let single = resolve_output_path(Path::new("/tmp/invoice.jpg"), 1, 1, "jpg");
        assert_eq!(single, PathBuf::from("/tmp/invoice.jpg"));

        let multi_1 = resolve_output_path(Path::new("/tmp/invoice.pdf"), 1, 3, "pdf");
        let multi_2 = resolve_output_path(Path::new("/tmp/invoice.pdf"), 2, 3, "pdf");
        assert_eq!(multi_1, PathBuf::from("/tmp/invoice_001.pdf"));
        assert_eq!(multi_2, PathBuf::from("/tmp/invoice_002.pdf"));
    }

    #[test]
    fn should_build_valid_escl_settings_from_cli_flags() {
        let args = ScanRunArgs {
            source: "adf-duplex".to_string(),
            dpi: 600,
            color: "gray".to_string(),
            format: "pdf".to_string(),
            region: "legal".to_string(),
            intent: "text-and-graphic".to_string(),
            compression: 0,
            sharpen: 1,
            output: None,
            page_timeout: 90,
            skip_preflight: false,
            execute: false,
        };
        let s = build_settings_from_args(&args).unwrap();
        assert_eq!(s.source, ScanSource::AdfDuplex);
        assert_eq!(s.dpi, 600);
        assert_eq!(s.color_mode, ScanColorMode::Grayscale8);
        assert_eq!(s.format, ScanFormat::Pdf);
        assert_eq!(s.region, ScanRegion::legal());
        assert_eq!(s.intent, Some(ScanIntent::TextAndGraphic));
        assert_eq!(s.compression_factor, Some(0));
        assert_eq!(s.sharpen, Some(1));
    }
}
