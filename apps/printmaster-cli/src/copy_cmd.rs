//! `printmaster copy` subcommand — 1-click Photocopy (scan flatbed or duplex ADF -> print direct).

use anyhow::{Context, Result};
use clap::Args;
use printmaster_escl::{
    EsclClient, ScanColorMode, ScanFormat, ScanIntent, ScanRegion, ScanSettings, ScanSource,
    build_scan_settings_xml, validate_scan_settings,
};
use printmaster_ivec::{
    DuplexMode, IvecJobMetadata, MismatchMode, PrintColorMode, PrintJobConfig, PrintQuality,
    SendDataFormat, build_end_job, build_power_on, build_send_data, build_set_configuration,
    build_set_job_configuration, build_set_page_configuration, build_start_job,
    parse_operation_response,
};
use printmaster_pwg_raster::{
    DuplexRotationPolicy, MediaType, PaperSize, PwgColorSpace, PwgPageHeader, PwgPrintQuality,
    RasterImage, encode_single_page, into_fitted, into_rotated_180, into_sgray, into_srgb,
    validate_media_combination,
};
use printmaster_scan_pipeline::{RawScanPage, ScanPipelineOptions, process_scanned_pages};
use printmaster_transport::{
    BjnpClient, JobMetadata, PrinterSession, RAW_TCP_PRINT_PORT, RawTcpSession,
};
use serde::Serialize;
use std::net::Ipv4Addr;
use std::time::Duration;

#[derive(Debug, Args)]
pub struct CopyArgs {
    /// Scan input source (`platen`, `adf`, or `adf-duplex`).
    #[arg(long, default_value = "platen")]
    pub source: String,

    /// Scan resolution in DPI (`150`, `200`, `300`, or `600`).
    #[arg(long, default_value_t = 300)]
    pub dpi: u32,

    /// Output color mode (`color` or `mono`).
    #[arg(long)]
    pub mono: bool,

    /// Print output duplex mode (`off`, `long-edge`, `short-edge`).
    #[arg(long, default_value = "off")]
    pub duplex: String,

    /// Output paper size (`a4`, `letter`, `a5`, ...).
    #[arg(long, default_value = "a4")]
    pub paper_size: String,

    /// Number of copies (`1..=99`).
    #[arg(long, default_value_t = 1)]
    pub copies: u32,

    /// Print quality (`standard` or `fine`).
    #[arg(long, default_value = "standard")]
    pub quality: String,

    /// Disable hardware BackgroundReduction.
    #[arg(long)]
    pub no_background_reduction: bool,

    /// Drop blank scanned pages before printing (ideal for mixed duplex ADF stacks).
    #[arg(long)]
    pub drop_blank: bool,

    /// Disable auto-deskew.
    #[arg(long)]
    pub no_deskew: bool,

    /// Disable white-point contrast cleanup.
    #[arg(long)]
    pub no_enhance: bool,

    /// Actually run the physical scan + print copy (default is safe dry-run preview).
    #[arg(long)]
    pub execute: bool,
}

#[derive(Debug, Serialize)]
struct CopyReport {
    dry_run: bool,
    executed: bool,
    scan_settings: ScanSettings,
    scan_xml: String,
    paper_size: String,
    mono: bool,
    duplex_out: String,
    copies: u32,
    pages_scanned: usize,
    dropped_blank_pages: Vec<u32>,
    pages_printed: usize,
    wire_bytes: usize,
}

pub fn run_copy(
    host: Option<&str>,
    port: u16,
    http_port: u16,
    timeout: Duration,
    json_out: bool,
    args: CopyArgs,
    resolve_ip: impl FnOnce(Option<&str>, u16, Duration) -> Result<Ipv4Addr>,
) -> Result<()> {
    let source = ScanSource::from_name(&args.source)?;
    let paper_size = PaperSize::from_name(&args.paper_size)?;
    let duplex_out = match args.duplex.trim().to_ascii_lowercase().as_str() {
        "off" | "one-sided" => DuplexMode::Off,
        "long-edge" | "two-sided-long-edge" => DuplexMode::LongEdge,
        "short-edge" | "two-sided-short-edge" => DuplexMode::ShortEdge,
        other => anyhow::bail!("invalid duplex mode {other:?} (expected off, long-edge, or short-edge)"),
    };
    let (canvas_w, canvas_h) =
        validate_media_combination(paper_size, MediaType::Plain, duplex_out.is_enabled())?;
    let copies = args.copies.clamp(1, 99);
    let region_name = match paper_size {
        PaperSize::Letter => "letter",
        PaperSize::A5 => "a5",
        _ => "a4",
    };
    let max_b = ScanRegion::mb5150_max(source);
    let region = ScanRegion::from_name(region_name, max_b.width, max_b.height)?;

    let scan_settings = ScanSettings {
        version: "2.5".to_string(),
        source,
        dpi: args.dpi,
        color_mode: if args.mono {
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
        background_reduction: !args.no_background_reduction,
        content_type: None,
    };
    validate_scan_settings(&scan_settings, None)?;
    let scan_xml = build_scan_settings_xml(&scan_settings)?;

    if !args.execute {
        let rep = CopyReport {
            dry_run: true,
            executed: false,
            scan_settings,
            scan_xml,
            paper_size: paper_size.pwg_name().to_string(),
            mono: args.mono,
            duplex_out: args.duplex,
            copies,
            pages_scanned: 0,
            dropped_blank_pages: vec![],
            pages_printed: 0,
            wire_bytes: 0,
        };
        if json_out {
            println!("{}", serde_json::to_string_pretty(&rep)?);
        } else {
            println!("DRY RUN Photocopy (pass --execute to scan and print)");
            println!(
                "  Scan:  {:?} @ {} dpi  bg_reduction={}  drop_blank={}  deskew={}  enhance={}",
                rep.scan_settings.source,
                rep.scan_settings.dpi,
                rep.scan_settings.background_reduction,
                args.drop_blank,
                !args.no_deskew,
                !args.no_enhance
            );
            println!(
                "  Print: {} {} duplex={} copies={}",
                rep.paper_size,
                if rep.mono { "mono (sGray)" } else { "color (sRGB)" },
                rep.duplex_out,
                rep.copies
            );
        }
        return Ok(());
    }

    let ip = resolve_ip(host, port, timeout)?;
    let escl = EsclClient::new(ip.to_string())
        .with_port(http_port)
        .with_timeout(timeout);
    let scanned = escl
        .scan_all(&scan_settings, true)
        .with_context(|| format!("photocopy scan failed against {ip}:{http_port}"))?;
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
            drop_blank: args.drop_blank,
            deskew: !args.no_deskew,
            enhance_contrast: !args.no_enhance,
            ocr: false,
            merge_pdf: false,
            dpi: args.dpi,
            ..ScanPipelineOptions::default()
        },
    )?;

    let target_cs = if args.mono {
        PwgColorSpace::Sgray
    } else {
        PwgColorSpace::Srgb
    };
    let quality_pwg = if args.quality.eq_ignore_ascii_case("fine") {
        PwgPrintQuality::High
    } else {
        PwgPrintQuality::Normal
    };
    let quality_ivec = if args.quality.eq_ignore_ascii_case("fine") {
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
    )?;

    let rotation = match duplex_out {
        DuplexMode::LongEdge => DuplexRotationPolicy::CanonIvecOddPages180,
        DuplexMode::Off | DuplexMode::ShortEdge => DuplexRotationPolicy::None,
    };

    let mut base_rasters = Vec::with_capacity(processed.pages.len());
    for p in &processed.pages {
        let dyn_img = image::load_from_memory(&p.bytes)?;
        let rgb = dyn_img.into_rgb8();
        let (w, h) = rgb.dimensions();
        let img = RasterImage::new(w, h, PwgColorSpace::Srgb, rgb.into_raw())?;
        let fitted = into_fitted(img, canvas_w, canvas_h)?;
        let colored = if args.mono {
            into_sgray(fitted)
        } else {
            into_srgb(fitted)
        };
        base_rasters.push(colored);
    }

    let meta = IvecJobMetadata {
        job_name: "PrintMaster Photocopy".to_string(),
        user_name: "printmaster".to_string(),
        computer_name: "localhost".to_string(),
        job_description: "photocopy".to_string(),
    };
    let ivec_cfg = PrintJobConfig {
        paper_size: paper_size.pwg_name().to_string(),
        paper_type: MediaType::Plain.pwg_name().to_string(),
        borderless: false,
        color_mode: if args.mono {
            PrintColorMode::Monochrome
        } else {
            PrintColorMode::Color
        },
        duplex: duplex_out,
        quality: Some(quality_ivec),
    };

    let client = BjnpClient::with_port(ip, port).with_timeout(timeout);
    let is_sleeping = client.get_device_id().map(|d| d.is_sleeping()).unwrap_or(false);
    let mut session: Box<dyn PrinterSession> =
        if let Ok(raw) = RawTcpSession::connect(ip, RAW_TCP_PRINT_PORT, timeout) {
            Box::new(raw)
        } else {
            Box::new(client.open_session(
                &JobMetadata {
                    host: meta.computer_name.clone(),
                    user: meta.user_name.clone(),
                    title: meta.job_name.clone(),
                },
                Duration::from_secs(20),
            )?)
        };

    if is_sleeping {
        session.write_data(build_power_on("ModeA").as_bytes())?;
    }
    session.write_data(build_start_job("00000001", true, Some(&meta)).as_bytes())?;
    let mut active_job_id = "00000001".to_string();
    if let Ok(raw) = session.read_status() {
        if let Ok(resp) = parse_operation_response(&String::from_utf8_lossy(&raw)) {
            if resp.operation == "StartJobResponse" {
                resp.ensure_ok()?;
                if let Some(id) = resp.job_id {
                    active_job_id = id;
                }
            }
        }
    }
    session.write_data(build_set_job_configuration(&active_job_id, MismatchMode::None, None)?.as_bytes())?;
    session.write_data(build_set_configuration(&active_job_id, &ivec_cfg)?.as_bytes())?;

    let total_out = base_rasters.len() * (copies as usize);
    let mut wire_bytes = 0usize;
    let mut pnum = 0u32;
    for _ in 0..copies {
        for base in &base_rasters {
            pnum += 1;
            let oriented = if rotation.should_rotate_page(pnum) {
                into_rotated_180(base.clone())
            } else {
                base.clone()
            };
            let pwg = encode_single_page(&header, &oriented.pixels)?;
            let has_next = (pnum as usize) < total_out;
            session.write_data(build_set_page_configuration(&active_job_id, has_next).as_bytes())?;
            session.write_data(build_send_data(&active_job_id, SendDataFormat::PwgRaster, pwg.len())?.as_bytes())?;
            session.write_data(&pwg)?;
            wire_bytes += pwg.len();
        }
    }
    session.write_data(build_end_job(&active_job_id).as_bytes())?;
    session.close()?;

    let rep = CopyReport {
        dry_run: false,
        executed: true,
        scan_settings,
        scan_xml,
        paper_size: paper_size.pwg_name().to_string(),
        mono: args.mono,
        duplex_out: args.duplex,
        copies,
        pages_scanned,
        dropped_blank_pages: processed.dropped_blank_pages,
        pages_printed: total_out,
        wire_bytes,
    };
    if json_out {
        println!("{}", serde_json::to_string_pretty(&rep)?);
    } else {
        println!(
            "Copied {} page(s) ({} scanned, dropped blank {:?}) x{} -> {} printed pages ({} B)",
            processed.pages.len(),
            rep.pages_scanned,
            rep.dropped_blank_pages,
            rep.copies,
            rep.pages_printed,
            rep.wire_bytes
        );
    }
    Ok(())
}
