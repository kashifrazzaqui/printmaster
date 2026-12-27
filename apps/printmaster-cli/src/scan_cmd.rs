//! `printmaster scan` subcommand — Mopria eSCL v2.5 scanning for the Canon MAXIFY MB5150.

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use printmaster_escl::{
    EsclClient, InputSourceCaps, ScanColorMode, ScanContentType, ScanFormat, ScanIntent,
    ScanRegion, ScanSettings, ScanSource, ScannerCapabilities, ScannerStatus,
    build_scan_settings_xml, validate_scan_settings,
};
use printmaster_scan_pipeline::{
    OcrStatus, RawScanPage, ScanPipelineOptions, process_scanned_pages,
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
    Run(Box<ScanRunArgs>),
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

    /// Enable hardware BackgroundReduction (suppresses bleed-through & paper tint on MB5150).
    #[arg(long)]
    pub background_reduction: bool,

    /// Optional eSCL content type hint (`auto`, `text`, `photo`, `text-and-photo`).
    #[arg(long)]
    pub content_type: Option<String>,

    /// Automatically drop blank pages (e.g., blank backs on mixed duplex ADF stacks).
    #[arg(long)]
    pub drop_blank: bool,

    /// Automatically straighten crooked pages (`[-5°..+5°]`) while leaving straight pages untouched.
    #[arg(long)]
    pub deskew: bool,

    /// Whiten paper background and boost faded text contrast.
    #[arg(long)]
    pub enhance_contrast: bool,

    /// Run offline macOS Vision OCR and embed invisible searchable text in the output PDF.
    #[arg(long)]
    pub ocr: bool,

    /// Combine all kept pages into a single lossless multi-page PDF at `--output`.
    #[arg(long)]
    pub merge_pdf: bool,

    /// Optional path to write extracted OCR plain text alongside the scan.
    #[arg(long, value_name = "PATH")]
    pub ocr_text: Option<PathBuf>,

    /// Optional directory to archive raw unmodified scanned pages before post-processing.
    #[arg(long, value_name = "DIR")]
    pub raw_dir: Option<PathBuf>,

    /// Output file path (e.g. `scan.jpg` or `doc.pdf`; multi-page non-merged appends `_001`, `_002`, ...).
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
    dropped_blank_pages: Vec<u32>,
    merged_pdf_path: Option<String>,
    merged_pdf_bytes: Option<usize>,
    ocr_status: OcrStatus,
    ocr_chars: usize,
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
            cmd_scan_run(host, port, http_port, timeout, json_out, *run_args, resolve_ip)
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
    let needs_jpeg_pipeline =
        args.drop_blank || args.deskew || args.enhance_contrast || args.ocr || args.merge_pdf;
    // When host post-processing / merged searchable PDF is requested, pull raw lossless JPEGs
    // from the scanner so we can inspect/deskew/OCR and embed them losslessly into one PDF.
    let format = if needs_jpeg_pipeline {
        ScanFormat::Jpeg
    } else {
        ScanFormat::from_name(&args.format)?
    };
    let intent = ScanIntent::from_name(&args.intent)?;
    let content_type = args
        .content_type
        .as_deref()
        .map(ScanContentType::from_name)
        .transpose()?;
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
        background_reduction: args.background_reduction,
        content_type,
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
            dropped_blank_pages: vec![],
            merged_pdf_path: None,
            merged_pdf_bytes: None,
            ocr_status: OcrStatus::Skipped,
            ocr_chars: 0,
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

    if let Some(ref raw_dir) = args.raw_dir {
        fs::create_dir_all(raw_dir)
            .with_context(|| format!("failed to create raw archive dir {}", raw_dir.display()))?;
        for p in &pages {
            let ext = if p.content_type.contains("pdf") {
                "pdf"
            } else {
                "jpg"
            };
            let raw_path = raw_dir.join(format!("raw_page_{:03}.{ext}", p.page_number));
            fs::write(&raw_path, &p.bytes)?;
        }
    }

    let wants_pdf = args.merge_pdf
        || args.format.eq_ignore_ascii_case("pdf")
        || out_base
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    let use_pipeline = args.drop_blank
        || args.deskew
        || args.enhance_contrast
        || args.ocr
        || args.merge_pdf;

    let mut saved = Vec::new();
    let mut dropped_blank_pages = Vec::new();
    let mut merged_pdf_path = None;
    let mut merged_pdf_bytes = None;
    let mut ocr_status = OcrStatus::Skipped;
    let mut ocr_chars = 0usize;

    if use_pipeline {
        let raw_inputs: Vec<RawScanPage> = pages
            .iter()
            .map(|p| RawScanPage {
                page_number: p.page_number,
                content_type: p.content_type.clone(),
                bytes: p.bytes.clone(),
            })
            .collect();
        let pipe_opts = ScanPipelineOptions {
            drop_blank: args.drop_blank,
            deskew: args.deskew,
            enhance_contrast: args.enhance_contrast,
            ocr: args.ocr,
            merge_pdf: wants_pdf,
            dpi: settings.dpi,
            ..ScanPipelineOptions::default()
        };
        let processed = process_scanned_pages(&raw_inputs, &pipe_opts)
            .context("scan post-processing pipeline failed")?;
        dropped_blank_pages = processed.dropped_blank_pages;
        ocr_status = processed.ocr_status;
        ocr_chars = processed.full_text.len();

        if let Some(ref ocr_path) = args.ocr_text {
            fs::write(ocr_path, &processed.full_text)
                .with_context(|| format!("failed to write OCR text to {}", ocr_path.display()))?;
        }

        if let Some(pdf_bytes) = processed.merged_pdf {
            fs::write(&out_base, &pdf_bytes)
                .with_context(|| format!("failed to write merged PDF to {}", out_base.display()))?;
            merged_pdf_path = Some(out_base.display().to_string());
            merged_pdf_bytes = Some(pdf_bytes.len());
            for p in &processed.pages {
                saved.push(SavedPageSummary {
                    page: p.page_number,
                    content_type: p.content_type.clone(),
                    bytes: p.bytes.len(),
                    output_path: out_base.display().to_string(),
                });
            }
        } else {
            for p in &processed.pages {
                let path = resolve_output_path(&out_base, p.page_number, processed.pages.len(), "jpg");
                fs::write(&path, &p.bytes)
                    .with_context(|| format!("failed to write scanned page to {}", path.display()))?;
                saved.push(SavedPageSummary {
                    page: p.page_number,
                    content_type: p.content_type.clone(),
                    bytes: p.bytes.len(),
                    output_path: path.display().to_string(),
                });
            }
        }
    } else {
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
    }

    let report = ScanRunReport {
        dry_run: false,
        executed: true,
        host: Some(ip.to_string()),
        http_port,
        settings,
        request_xml,
        pages: saved,
        dropped_blank_pages,
        merged_pdf_path,
        merged_pdf_bytes,
        ocr_status,
        ocr_chars,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Scanned {} kept page(s) from {ip}:{http_port} (dropped blank: {:?}):",
            report.pages.len(),
            report.dropped_blank_pages
        );
        if let (Some(pdf_p), Some(pdf_b)) = (&report.merged_pdf_path, report.merged_pdf_bytes) {
            println!("  Combined PDF: {pdf_p} ({pdf_b} bytes)");
        } else {
            for p in &report.pages {
                println!(
                    "  Page {}: {} ({} bytes) -> {}",
                    p.page, p.content_type, p.bytes, p.output_path
                );
            }
        }
        if !matches!(report.ocr_status, OcrStatus::Skipped) {
            println!(
                "  OCR: {:?} ({} chars extracted)",
                report.ocr_status, report.ocr_chars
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
            background_reduction: true,
            content_type: Some("text".to_string()),
            drop_blank: false,
            deskew: false,
            enhance_contrast: false,
            ocr: false,
            merge_pdf: false,
            ocr_text: None,
            raw_dir: None,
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
