//! `printmaster print` subcommand — IVEC + PWG Raster v2 print pipeline for Canon MAXIFY MB5150.

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use printmaster_ivec::{
    DuplexMode, IvecJobMetadata, MismatchMode, PrintColorMode, PrintJobConfig, PrintQuality,
    SendDataFormat, build_end_job, build_power_on, build_send_data, build_set_configuration,
    build_set_job_configuration, build_set_page_configuration, build_start_job,
    parse_operation_response,
};
use printmaster_pwg_raster::{
    DuplexRotationPolicy, MediaType, PaperSize, PwgColorSpace, PwgPageHeader, PwgPrintQuality,
    RasterImage, decode_document, encode_document, encode_single_page, fit_to_canvas,
    render_test_page, rotate_180, to_neutral_srgb, to_sgray, to_srgb, validate_media_combination,
};
use printmaster_transport::{BjnpClient, JobMetadata, PrinterSession};
use serde::Serialize;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Args)]
pub struct PrintArgs {
    /// Input image (.png, .jpg, .bmp) or PWG Raster (.pwg) file(s). Each file adds one or more pages.
    #[arg(value_name = "FILE")]
    pub files: Vec<PathBuf>,

    /// Generate the built-in 600 dpi MB5150 calibration test page instead of reading files.
    #[arg(long)]
    pub test_page: bool,

    /// Number of test pages to generate (used with --test-page, 1..=20).
    #[arg(long, default_value_t = 1)]
    pub pages: u32,

    /// Paper size alias (`a4`, `letter`, `legal`, `a5`, `a6`, `b5`, `4x6`, `5x7`, `dl`, ...) or PWG wire name.
    #[arg(long, default_value = "a4")]
    pub paper_size: String,

    /// Media type alias (`plain`, `glossy`, `glossy-ii`, `semi-gloss`, `matte`, `luster`, `highres`, `envelope`, `label`, ...) or IVEC wire name.
    #[arg(long, default_value = "plain")]
    pub media_type: String,

    /// Print in monochrome (sets IVEC printcolormode=monochrome and neutralizes RGB channels).
    #[arg(long)]
    pub mono: bool,

    /// Wire PWG Raster pixel color space (`srgb` matches Canon `tocnpwg`; `sgray` emits 8-bit grayscale).
    #[arg(long, value_enum, default_value_t = CliColorSpace::Srgb)]
    pub colorspace: CliColorSpace,

    /// Print quality (`auto`, `normal`, `best`).
    #[arg(long, value_enum, default_value_t = CliPrintQuality::Auto)]
    pub quality: CliPrintQuality,

    /// Duplex mode (`off`, `long-edge`, `short-edge`). Supported only on plain A4/Letter.
    #[arg(long, value_enum, default_value_t = CliDuplex::Off)]
    pub duplex: CliDuplex,

    /// Number of collated copies (`1..=99`).
    #[arg(long, default_value_t = 1)]
    pub copies: u32,

    /// Write the encoded PWG Raster v2 document (`RaS2`) to a local file for inspection.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Write the complete IVEC XML + PWG Raster binary wire stream to a local file.
    #[arg(long, value_name = "PATH")]
    pub output_wire: Option<PathBuf>,

    /// Actually transmit the print job to the printer (default is safe dry-run preview).
    #[arg(long)]
    pub execute: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliColorSpace {
    Srgb,
    Sgray,
}

impl From<CliColorSpace> for PwgColorSpace {
    fn from(v: CliColorSpace) -> Self {
        match v {
            CliColorSpace::Srgb => Self::Srgb,
            CliColorSpace::Sgray => Self::Sgray,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPrintQuality {
    Auto,
    Normal,
    Best,
}

impl CliPrintQuality {
    fn to_ivec(self) -> PrintQuality {
        match self {
            Self::Auto => PrintQuality::Auto,
            Self::Normal => PrintQuality::Normal,
            Self::Best => PrintQuality::Best,
        }
    }

    fn to_pwg(self) -> PwgPrintQuality {
        match self {
            Self::Auto => PwgPrintQuality::Default,
            Self::Normal => PwgPrintQuality::Normal,
            Self::Best => PwgPrintQuality::High,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliDuplex {
    Off,
    LongEdge,
    ShortEdge,
}

impl From<CliDuplex> for DuplexMode {
    fn from(v: CliDuplex) -> Self {
        match v {
            CliDuplex::Off => Self::Off,
            CliDuplex::LongEdge => Self::LongEdge,
            CliDuplex::ShortEdge => Self::ShortEdge,
        }
    }
}

/// Prepared, fully-encoded single page ready for IVEC `SendData(PWGRaster)`.
pub struct PreparedPage {
    pub page_number: u32,
    pub rotated_180: bool,
    pub header: PwgPageHeader,
    pub raw_pixels: Vec<u8>,
    pub pwg_bytes: Vec<u8>,
}

/// Prepared print job containing validated IVEC config and all encoded PWG pages.
pub struct PreparedPrintJob {
    pub title: String,
    pub paper_size: PaperSize,
    pub media_type: MediaType,
    pub ivec_config: PrintJobConfig,
    pub pages: Vec<PreparedPage>,
}

#[derive(Debug, Serialize)]
struct PrintPageSummary {
    page: u32,
    width: u32,
    height: u32,
    color_space: PwgColorSpace,
    rotated_180: bool,
    raw_bytes: usize,
    pwg_bytes: usize,
    compression_ratio: f64,
}

#[derive(Debug, Serialize)]
struct PrintSummaryReport {
    dry_run: bool,
    executed: bool,
    host: Option<String>,
    job_id: String,
    title: String,
    paper_size: String,
    media_type: String,
    color_mode: PrintColorMode,
    duplex: DuplexMode,
    quality: Option<PrintQuality>,
    total_pages: usize,
    total_pwg_bytes: usize,
    output_pwg_path: Option<String>,
    output_wire_path: Option<String>,
    pages: Vec<PrintPageSummary>,
    ivec_frames: Vec<String>,
}

pub fn run_print(
    host: Option<&str>,
    port: u16,
    timeout: Duration,
    json_out: bool,
    args: PrintArgs,
    resolve_ip: impl FnOnce(Option<&str>, u16, Duration) -> Result<Ipv4Addr>,
    default_meta: impl FnOnce(&str) -> IvecJobMetadata,
) -> Result<()> {
    let job = prepare_print_job(&args)?;
    let meta = default_meta(&job.title);

    if let Some(ref pwg_path) = args.output {
        let page_refs: Vec<(&PwgPageHeader, &[u8])> = job
            .pages
            .iter()
            .map(|p| (&p.header, p.raw_pixels.as_slice()))
            .collect();
        let doc = encode_document(&page_refs)?;
        fs::write(pwg_path, &doc)
            .with_context(|| format!("failed to write PWG Raster file {}", pwg_path.display()))?;
    }

    if let Some(ref wire_path) = args.output_wire {
        let wire = assemble_wire_stream("00000001", &meta, &job)?;
        fs::write(wire_path, &wire)
            .with_context(|| format!("failed to write wire stream {}", wire_path.display()))?;
    }

    let (executed, target_host, final_job_id) = if args.execute {
        let ip = resolve_ip(host, port, timeout)?;
        let assigned_id = execute_ivec_print_job(ip, port, timeout, &meta, &job)?;
        (true, Some(ip.to_string()), assigned_id)
    } else {
        (false, None, "00000001".to_string())
    };

    let ivec_frames = build_ivec_preview_frames(&final_job_id, &meta, &job)?;
    let total_pwg_bytes: usize = job.pages.iter().map(|p| p.pwg_bytes.len()).sum();
    let page_summaries: Vec<PrintPageSummary> = job
        .pages
        .iter()
        .map(|p| PrintPageSummary {
            page: p.page_number,
            width: p.header.width,
            height: p.header.height,
            color_space: p.header.color_space,
            rotated_180: p.rotated_180,
            raw_bytes: p.raw_pixels.len(),
            pwg_bytes: p.pwg_bytes.len(),
            compression_ratio: p.raw_pixels.len() as f64 / p.pwg_bytes.len().max(1) as f64,
        })
        .collect();

    let report = PrintSummaryReport {
        dry_run: !executed,
        executed,
        host: target_host,
        job_id: final_job_id,
        title: job.title,
        paper_size: job.paper_size.pwg_name().to_string(),
        media_type: job.media_type.pwg_name().to_string(),
        color_mode: job.ivec_config.color_mode,
        duplex: job.ivec_config.duplex,
        quality: job.ivec_config.quality,
        total_pages: job.pages.len(),
        total_pwg_bytes,
        output_pwg_path: args.output.as_ref().map(|p| p.display().to_string()),
        output_wire_path: args.output_wire.as_ref().map(|p| p.display().to_string()),
        pages: page_summaries,
        ivec_frames,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    if report.dry_run {
        println!("DRY RUN (no packets sent — pass --execute to print)");
    } else {
        println!(
            "Printed {} page(s) to {} (jobID={})",
            report.total_pages,
            report.host.as_deref().unwrap_or("-"),
            report.job_id
        );
    }
    println!(
        "Job:     {}  paper={}  media={}  color={:?}  duplex={:?}  quality={:?}",
        report.title,
        report.paper_size,
        report.media_type,
        report.color_mode,
        report.duplex,
        report.quality
    );
    for p in &report.pages {
        println!(
            "  Page {}: {}x{} ({:?}){}  raw={:.2} MiB -> pwg={} bytes ({:.1}x)",
            p.page,
            p.width,
            p.height,
            p.color_space,
            if p.rotated_180 { " [rot180]" } else { "" },
            p.raw_bytes as f64 / (1024.0 * 1024.0),
            p.pwg_bytes,
            p.compression_ratio
        );
    }
    println!("Total PWG payload: {} bytes", report.total_pwg_bytes);
    if let Some(ref p) = report.output_pwg_path {
        println!("Wrote PWG Raster document: {p}");
    }
    if let Some(ref p) = report.output_wire_path {
        println!("Wrote IVEC+PWG wire stream: {p}");
    }
    if report.dry_run {
        println!("\nIVEC XML envelope sequence ({} frames):", report.ivec_frames.len());
        for (i, frame) in report.ivec_frames.iter().enumerate() {
            println!("  [{}] {}", i + 1, frame);
        }
    }
    Ok(())
}

/// Validate arguments, load/render source pages, fit to MB5150 canvas, apply duplex rotation,
/// and PackBits-encode each page into a standalone 1-page PWG Raster v2 stream.
pub fn prepare_print_job(args: &PrintArgs) -> Result<PreparedPrintJob> {
    if args.test_page && !args.files.is_empty() {
        bail!("cannot combine --test-page with input FILE arguments");
    }
    if !args.test_page && args.files.is_empty() {
        bail!("specify --test-page or at least one input FILE (.png, .jpg, .bmp, .pwg)");
    }
    if args.copies == 0 || args.copies > 99 {
        bail!("--copies must be between 1 and 99");
    }
    if args.test_page && (args.pages == 0 || args.pages > 20) {
        bail!("--pages must be between 1 and 20");
    }

    let paper_size = PaperSize::from_name(&args.paper_size)?;
    let media_type = MediaType::from_name(&args.media_type)?;
    let duplex_mode: DuplexMode = args.duplex.into();
    let (canvas_w, canvas_h) =
        validate_media_combination(paper_size, media_type, duplex_mode.is_enabled())?;
    let wire_cs: PwgColorSpace = args.colorspace.into();

    let mut base_pages: Vec<RasterImage> = Vec::new();
    let title = if args.test_page {
        for p in 1..=args.pages {
            let mut img = render_test_page(canvas_w, canvas_h, wire_cs, p, args.pages);
            if args.mono && wire_cs == PwgColorSpace::Srgb {
                img = to_neutral_srgb(&img);
            }
            base_pages.push(img);
        }
        format!("PrintMaster Test Page ({}p)", args.pages)
    } else {
        for path in &args.files {
            let mut loaded = load_input_pages(path)?;
            base_pages.append(&mut loaded);
        }
        if args.files.len() == 1 {
            args.files[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "PrintMaster Job".to_string())
        } else {
            format!("PrintMaster ({} files)", args.files.len())
        }
    };

    // Expand collated copies (`*cupsManualCopies: True` on MB5150).
    let mut expanded: Vec<RasterImage> = Vec::with_capacity(base_pages.len() * args.copies as usize);
    for copy_idx in 0..args.copies {
        if copy_idx + 1 == args.copies {
            expanded.append(&mut base_pages);
        } else {
            expanded.extend(base_pages.iter().cloned());
        }
    }

    let rotation_policy = match duplex_mode {
        DuplexMode::LongEdge => DuplexRotationPolicy::CanonIvecOddPages180,
        DuplexMode::Off | DuplexMode::ShortEdge => DuplexRotationPolicy::None,
    };

    let tumble = matches!(duplex_mode, DuplexMode::ShortEdge);
    let header_template = PwgPageHeader::for_mb5150(
        paper_size,
        media_type,
        wire_cs,
        args.quality.to_pwg(),
        duplex_mode.is_enabled(),
        tumble,
    )?;

    let mut prepared_pages = Vec::with_capacity(expanded.len());
    for (idx, src) in expanded.into_iter().enumerate() {
        let page_num = (idx + 1) as u32;
        let fitted = fit_to_canvas(&src, canvas_w, canvas_h)?;
        let converted = match (wire_cs, args.mono) {
            (PwgColorSpace::Sgray, _) => to_sgray(&fitted),
            (PwgColorSpace::Srgb, true) => to_neutral_srgb(&fitted),
            (PwgColorSpace::Srgb, false) => to_srgb(&fitted),
        };
        let rotated_180 = rotation_policy.should_rotate_page(page_num);
        let final_img = if rotated_180 {
            rotate_180(&converted)
        } else {
            converted
        };

        let pwg_bytes = encode_single_page(&header_template, &final_img.pixels)?;
        prepared_pages.push(PreparedPage {
            page_number: page_num,
            rotated_180,
            header: header_template.clone(),
            raw_pixels: final_img.pixels,
            pwg_bytes,
        });
    }

    let ivec_config = PrintJobConfig {
        paper_size: paper_size.pwg_name().to_string(),
        paper_type: media_type.pwg_name().to_string(),
        borderless: false,
        color_mode: if args.mono {
            PrintColorMode::Monochrome
        } else {
            PrintColorMode::Color
        },
        duplex: duplex_mode,
        quality: Some(args.quality.to_ivec()),
    };

    Ok(PreparedPrintJob {
        title,
        paper_size,
        media_type,
        ivec_config,
        pages: prepared_pages,
    })
}

fn load_input_pages(path: &Path) -> Result<Vec<RasterImage>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    if ext.as_deref() == Some("pwg") {
        let raw = fs::read(path)
            .with_context(|| format!("failed to read PWG Raster file {}", path.display()))?;
        let pages = decode_document(&raw)
            .with_context(|| format!("failed to decode PWG Raster file {}", path.display()))?;
        let mut out = Vec::with_capacity(pages.len());
        for p in pages {
            out.push(RasterImage::new(
                p.header.width,
                p.header.height,
                p.header.color_space,
                p.pixels,
            )?);
        }
        return Ok(out);
    }

    let dyn_img = image::open(path)
        .with_context(|| format!("failed to decode image file {}", path.display()))?;
    let rgba = dyn_img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        if a == 255 {
            rgb.extend_from_slice(&[r, g, b]);
        } else {
            // Composite transparent pixels over white paper (255, 255, 255).
            let a_u = a as u32;
            let inv = 255 - a_u;
            let blend = |c: u8| -> u8 { ((c as u32 * a_u + 255 * inv + 127) / 255) as u8 };
            rgb.extend_from_slice(&[blend(r), blend(g), blend(b)]);
        }
    }
    Ok(vec![RasterImage::new(w, h, PwgColorSpace::Srgb, rgb)?])
}

/// Build the list of IVEC XML envelopes in transmission order (for dry-run preview).
pub fn build_ivec_preview_frames(
    job_id: &str,
    meta: &IvecJobMetadata,
    job: &PreparedPrintJob,
) -> Result<Vec<String>> {
    let mut frames = Vec::with_capacity(4 + job.pages.len() * 2);
    frames.push(build_start_job(job_id, true, Some(meta)));
    frames.push(build_set_job_configuration(job_id, MismatchMode::None, None)?);
    frames.push(build_set_configuration(job_id, &job.ivec_config)?);
    for (idx, page) in job.pages.iter().enumerate() {
        let has_next = idx + 1 < job.pages.len();
        frames.push(build_set_page_configuration(job_id, has_next));
        frames.push(build_send_data(
            job_id,
            SendDataFormat::PwgRaster,
            page.pwg_bytes.len(),
        )?);
    }
    frames.push(build_end_job(job_id));
    Ok(frames)
}

/// Assemble the exact contiguous wire byte stream (IVEC XML envelopes + raw PWG Raster bytes).
pub fn assemble_wire_stream(
    job_id: &str,
    meta: &IvecJobMetadata,
    job: &PreparedPrintJob,
) -> Result<Vec<u8>> {
    let total_pwg: usize = job.pages.iter().map(|p| p.pwg_bytes.len()).sum();
    let mut out = Vec::with_capacity(total_pwg + 4096);
    out.extend_from_slice(build_start_job(job_id, true, Some(meta)).as_bytes());
    out.extend_from_slice(
        build_set_job_configuration(job_id, MismatchMode::None, None)?.as_bytes(),
    );
    out.extend_from_slice(build_set_configuration(job_id, &job.ivec_config)?.as_bytes());
    for (idx, page) in job.pages.iter().enumerate() {
        let has_next = idx + 1 < job.pages.len();
        out.extend_from_slice(build_set_page_configuration(job_id, has_next).as_bytes());
        out.extend_from_slice(
            build_send_data(job_id, SendDataFormat::PwgRaster, page.pwg_bytes.len())?.as_bytes(),
        );
        out.extend_from_slice(&page.pwg_bytes);
    }
    out.extend_from_slice(build_end_job(job_id).as_bytes());
    Ok(out)
}

/// Transmit a prepared IVEC + PWG Raster print job over a BJNP TCP session and return the job ID.
pub fn execute_ivec_print_job(
    ip: Ipv4Addr,
    port: u16,
    timeout: Duration,
    meta: &IvecJobMetadata,
    job: &PreparedPrintJob,
) -> Result<String> {
    let client = BjnpClient::with_port(ip, port).with_timeout(timeout);
    let dev_id = client
        .get_device_id()
        .with_context(|| format!("failed to fetch Device ID from {ip}:{port}"))?;

    let job_meta = JobMetadata {
        host: meta.computer_name.clone(),
        user: meta.user_name.clone(),
        title: meta.job_name.clone(),
    };

    let mut session = client
        .open_session(&job_meta, Duration::from_secs(20))
        .with_context(|| format!("failed to open BJNP print session on {ip}:{port}"))?;

    if dev_id.is_sleeping() {
        let wake = build_power_on("ModeA");
        session.write_data(wake.as_bytes())?;
    }

    let start_xml = build_start_job("00000001", true, Some(meta));
    session.write_data(start_xml.as_bytes())?;

    let mut active_job_id = "00000001".to_string();
    if let Ok(raw) = session.read_status() {
        let text = String::from_utf8_lossy(&raw);
        if let Ok(resp) = parse_operation_response(&text) {
            if resp.operation == "StartJobResponse" {
                resp.ensure_ok()?;
                if let Some(id) = resp.job_id {
                    active_job_id = id;
                }
            }
        }
    }

    let job_cfg = build_set_job_configuration(&active_job_id, MismatchMode::None, None)?;
    session.write_data(job_cfg.as_bytes())?;

    let cfg = build_set_configuration(&active_job_id, &job.ivec_config)?;
    session.write_data(cfg.as_bytes())?;

    for (idx, page) in job.pages.iter().enumerate() {
        let has_next = idx + 1 < job.pages.len();
        let page_cfg = build_set_page_configuration(&active_job_id, has_next);
        session.write_data(page_cfg.as_bytes())?;

        let send_hdr = build_send_data(
            &active_job_id,
            SendDataFormat::PwgRaster,
            page.pwg_bytes.len(),
        )?;
        session.write_data(send_hdr.as_bytes())?;
        session.write_data(&page.pwg_bytes)?;
    }

    let end_xml = build_end_job(&active_job_id);
    session.write_data(end_xml.as_bytes())?;
    session.close_session()?;

    Ok(active_job_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use printmaster_transport::bjnp::{
        BJNP_HEADER_LEN, BjnpCommand, BjnpDeviceType, BjnpHeader, STATUS_OK,
    };
    use std::io::{Read, Write};
    use std::net::{TcpListener, UdpSocket};
    use std::sync::{Arc, Mutex};
    use std::thread;

    fn sample_args_test_page() -> PrintArgs {
        PrintArgs {
            files: vec![],
            test_page: true,
            pages: 2,
            paper_size: "a4".to_string(),
            media_type: "plain".to_string(),
            mono: false,
            colorspace: CliColorSpace::Srgb,
            quality: CliPrintQuality::Normal,
            duplex: CliDuplex::LongEdge,
            copies: 1,
            output: None,
            output_wire: None,
            execute: false,
        }
    }

    #[test]
    fn should_prepare_duplex_test_pages_with_canon_odd_page_rotation() {
        let args = sample_args_test_page();
        let job = prepare_print_job(&args).unwrap();
        assert_eq!(job.pages.len(), 2);
        // A4 duplex printable dimensions from ivec-capability-print.xml.
        assert_eq!(job.pages[0].header.width, 4800);
        assert_eq!(job.pages[0].header.height, 6779);
        assert!(job.pages[0].header.duplex);
        assert!(!job.pages[0].header.tumble);
        assert!(job.pages[0].rotated_180);
        assert!(!job.pages[1].rotated_180);

        // Both encoded pages decode cleanly back to exact raw pixels.
        for page in &job.pages {
            let decoded = decode_document(&page.pwg_bytes).unwrap();
            assert_eq!(decoded.len(), 1);
            assert_eq!(decoded[0].header, page.header);
            assert_eq!(decoded[0].pixels, page.raw_pixels);
        }
    }

    #[test]
    fn should_reject_duplex_on_glossy_media() {
        let mut args = sample_args_test_page();
        args.media_type = "glossy".to_string();
        assert!(prepare_print_job(&args).is_err());
    }

    #[test]
    fn should_stream_complete_ivec_and_pwg_job_over_loopback_bjnp_session() {
        // Bind a real loopback UDP+TCP mock BJNP printer on an ephemeral port.
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp.local_addr().unwrap().port();
        let tcp = TcpListener::bind(("127.0.0.1", port)).unwrap();
        udp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp.set_nonblocking(false).unwrap();

        let received = Arc::new(Mutex::new(Vec::<u8>::new()));
        let received_tcp = Arc::clone(&received);

        // UDP control thread (DeviceId 0x30, BJNPe 0x50/0x51, StartJob 0x10, EndJob 0x11).
        let udp_handle = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let dev_id_str = b"MFG:Canon;CMD:BJL,BJRaster3,BSCCe,IVEC;MDL:MB5100 series;CLS:PRINTER;DES:Canon MB5100 series;VER:4.011;STA:10;";
            loop {
                let Ok((n, peer)) = udp.recv_from(&mut buf) else {
                    break;
                };
                if n < BJNP_HEADER_LEN {
                    continue;
                }
                let hdr = BjnpHeader::decode(&buf[..BJNP_HEADER_LEN]).unwrap();
                let (session_id, payload): (u16, Vec<u8>) = match hdr.command {
                    x if x == BjnpCommand::GetDeviceId as u8 => {
                        let mut p = Vec::with_capacity(2 + dev_id_str.len());
                        p.extend_from_slice(&((dev_id_str.len() + 2) as u16).to_be_bytes());
                        p.extend_from_slice(dev_id_str);
                        (0, p)
                    }
                    x if x == BjnpCommand::GetBjnpeVersion as u8 => {
                        (0, vec![0x01, 0x00, 0x00, 0x00])
                    }
                    x if x == BjnpCommand::GetMaxDataSize as u8 => {
                        (0, 65536u32.to_be_bytes().to_vec())
                    }
                    x if x == BjnpCommand::StartPrintJob as u8 => (0x0042, vec![]),
                    x if x == BjnpCommand::EndPrintJob as u8 => {
                        let resp = BjnpHeader {
                            dev_type: BjnpDeviceType::PrintResponse,
                            command: hdr.command,
                            status: STATUS_OK,
                            seq_no: hdr.seq_no,
                            session_id: hdr.session_id,
                            payload_len: 0,
                        };
                        let _ = udp.send_to(&resp.encode(), peer);
                        break;
                    }
                    _ => (hdr.session_id, vec![]),
                };
                let resp = BjnpHeader {
                    dev_type: BjnpDeviceType::PrintResponse,
                    command: hdr.command,
                    status: STATUS_OK,
                    seq_no: hdr.seq_no,
                    session_id,
                    payload_len: payload.len() as u32,
                };
                let mut pkt = resp.encode().to_vec();
                pkt.extend_from_slice(&payload);
                let _ = udp.send_to(&pkt, peer);
            }
        });

        // TCP data thread (handles 0x21 PrintData and 0x20 GetPrinterStatus with StartJobResponse).
        let tcp_handle = thread::spawn(move || {
            let (mut stream, _) = tcp.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut hdr_buf = [0u8; BJNP_HEADER_LEN];
            while stream.read_exact(&mut hdr_buf).is_ok() {
                let hdr = BjnpHeader::decode(&hdr_buf).unwrap();
                let mut payload = vec![0u8; hdr.payload_len as usize];
                if !payload.is_empty() {
                    stream.read_exact(&mut payload).unwrap();
                }
                if hdr.command == BjnpCommand::PrintData as u8 {
                    received_tcp.lock().unwrap().extend_from_slice(&payload);
                    let ack = (payload.len() as u32).to_be_bytes();
                    let resp = BjnpHeader {
                        dev_type: BjnpDeviceType::PrintResponse,
                        command: hdr.command,
                        status: STATUS_OK,
                        seq_no: hdr.seq_no,
                        session_id: hdr.session_id,
                        payload_len: 4,
                    };
                    stream.write_all(&resp.encode()).unwrap();
                    stream.write_all(&ack).unwrap();
                } else if hdr.command == BjnpCommand::GetPrinterStatus as u8 {
                    let xml = b"<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>StartJobResponse</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:response>OK</ivec:response><ivec:jobID>00000099</ivec:jobID></ivec:param_set></ivec:contents></cmd>";
                    let resp = BjnpHeader {
                        dev_type: BjnpDeviceType::PrintResponse,
                        command: hdr.command,
                        status: STATUS_OK,
                        seq_no: hdr.seq_no,
                        session_id: hdr.session_id,
                        payload_len: xml.len() as u32,
                    };
                    stream.write_all(&resp.encode()).unwrap();
                    stream.write_all(xml).unwrap();
                }
            }
        });

        // Build a compact 1-page A4 test job and transmit end-to-end over loopback BJNP!
        let mut args = sample_args_test_page();
        args.pages = 1;
        args.duplex = CliDuplex::Off;
        let job = prepare_print_job(&args).unwrap();
        let meta = IvecJobMetadata {
            job_name: "Loopback Test".to_string(),
            user_name: "tester".to_string(),
            computer_name: "localhost".to_string(),
            job_description: "integration".to_string(),
        };

        let assigned_id = execute_ivec_print_job(
            Ipv4Addr::LOCALHOST,
            port,
            Duration::from_secs(3),
            &meta,
            &job,
        )
        .unwrap();
        assert_eq!(assigned_id, "00000099");

        udp_handle.join().unwrap();
        tcp_handle.join().unwrap();

        // Verify the exact reassembled TCP payload contains every IVEC frame with printer-assigned
        // jobID 00000099 AND a valid, decodable PWG Raster stream!
        let wire = received.lock().unwrap();
        let expected_send_hdr = build_send_data(
            "00000099",
            SendDataFormat::PwgRaster,
            job.pages[0].pwg_bytes.len(),
        )
        .unwrap();
        let pos = wire
            .windows(expected_send_hdr.len())
            .position(|w| w == expected_send_hdr.as_bytes())
            .expect("wire stream must contain SendData(PWGRaster) header with jobID 00000099");
        let pwg_start = pos + expected_send_hdr.len();
        let pwg_slice = &wire[pwg_start..pwg_start + job.pages[0].pwg_bytes.len()];
        let decoded = decode_document(pwg_slice).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].header.width, 4800);
        assert_eq!(decoded[0].header.height, 6826);
        assert_eq!(decoded[0].pixels, job.pages[0].raw_pixels);

        let expected_end = build_end_job("00000099");
        assert!(wire.ends_with(expected_end.as_bytes()));
    }

    #[test]
    fn should_decode_png_with_alpha_onto_white_and_reload_pwg_output() {
        let dir = std::env::temp_dir().join(format!(
            "printmaster_test_{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("sample_alpha.png");
        let pwg_path = dir.join("sample_out.pwg");

        // 4x2 RGBA PNG: top-left pixel fully transparent black -> must composite to white (255,255,255);
        // bottom-right pixel opaque pure red (255,0,0).
        let mut rgba = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 0, 0]));
        rgba.put_pixel(3, 1, image::Rgba([255, 0, 0, 255]));
        rgba.save(&png_path).unwrap();

        let args = PrintArgs {
            files: vec![png_path.clone()],
            test_page: false,
            pages: 1,
            paper_size: "a6".to_string(),
            media_type: "plain".to_string(),
            mono: false,
            colorspace: CliColorSpace::Srgb,
            quality: CliPrintQuality::Auto,
            duplex: CliDuplex::Off,
            copies: 1,
            output: Some(pwg_path.clone()),
            output_wire: None,
            execute: false,
        };
        let job = prepare_print_job(&args).unwrap();
        assert_eq!(job.pages.len(), 1);
        assert_eq!(job.pages[0].header.width, 2319);
        assert_eq!(job.pages[0].header.height, 3307);
        // Top-left pixel of canvas must be pure white (transparent black composited over white).
        assert_eq!(&job.pages[0].raw_pixels[0..3], &[255, 255, 255]);

        // Write .pwg file and re-load it via prepare_print_job.
        fs::write(&pwg_path, &job.pages[0].pwg_bytes).unwrap();
        let reload_args = PrintArgs {
            files: vec![pwg_path.clone()],
            ..args
        };
        let reloaded = prepare_print_job(&reload_args).unwrap();
        assert_eq!(reloaded.pages.len(), 1);
        assert_eq!(reloaded.pages[0].raw_pixels, job.pages[0].raw_pixels);

        let _ = fs::remove_dir_all(&dir);
    }
}
