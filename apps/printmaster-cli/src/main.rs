//! `printmaster` CLI — discover, inspect, configure, maintain, and print to Canon MAXIFY MB5150 printers.

mod copy_cmd;
mod print_cmd;
mod scan_cmd;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use copy_cmd::{CopyArgs, run_copy};
use print_cmd::{PrintArgs, run_print};
use scan_cmd::{ScanArgs, run_scan};
use printmaster_ivec::{
    DeviceCapability, DeviceSetting, FeederSource, InkGroup, IvecJobMetadata,
    MaintenanceCapability, MaintenanceCommand, PaperGapMode, PrintCapability, PrinterStatus,
    ServiceType, SilentModeSetting, WireFrame, build_end_job, build_get_capability,
    build_maintenance_sequence, build_mode_shift_enter, build_power_on, build_settings_sequence,
    build_start_job, describe_busy_status, describe_service_call, describe_warning,
    parse_device_capability, parse_maintenance_capability, parse_operation_response,
    parse_print_capability, parse_status_response,
};
use printmaster_transport::bjnp::BJNP_PRINT_PORT;
use printmaster_transport::chmp::CHMP_DEFAULT_PORT;
use printmaster_transport::{
    ActiveJobInfo, BjnpClient, BjnpeVersion, ChmpClient, DeviceId, DiscoveredPrinter, JobMetadata,
    PrinterSession, RAW_TCP_PRINT_PORT, RawTcpSession, usb,
};
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Debug, Parser)]
#[command(
    name = "printmaster",
    version,
    about = "Open-source Canon MAXIFY MB5150 protocol tool and driver CLI"
)]
struct Cli {
    /// Target printer IPv4 address or hostname (auto-discovers via BJNP if omitted).
    #[arg(long, global = true)]
    host: Option<String>,

    /// BJNP UDP/TCP port.
    #[arg(long, global = true, default_value_t = BJNP_PRINT_PORT)]
    port: u16,

    /// CHMP HTTP port.
    #[arg(long, global = true, default_value_t = CHMP_DEFAULT_PORT)]
    http_port: u16,

    /// Per-operation timeout in seconds.
    #[arg(long, global = true, default_value_t = 3)]
    timeout: u64,

    /// Emit machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Discover Canon printers on LAN (BJNP UDP) and USB (Printer Class).
    Discover,

    /// Read full printer status, ink levels, loaded paper, settings, and counters.
    Status {
        /// Print raw IVEC XML response from BJNP 0x0120 instead of formatted summary.
        #[arg(long)]
        raw: bool,
    },

    /// Query native firmware capabilities over CHMP HTTP (/canon/ij/command2/port1).
    Capabilities {
        /// Which IVEC service capability to query.
        #[arg(long, value_enum, default_value_t = CapabilityTarget::All)]
        service: CapabilityTarget,

        /// Print raw IVEC capability XML response(s).
        #[arg(long)]
        raw: bool,
    },

    /// View or update persistent printer maintenance settings (MSI / BJL).
    Settings {
        #[command(subcommand)]
        action: Option<SettingsAction>,
    },

    /// Preview (dry-run by default) or execute printer maintenance commands.
    Maint(MaintArgs),

    /// Render/encode and print images, PWG files, or a 600 dpi test page via IVEC + PWG Raster or native BJRaster3 (dry-run by default).
    Print(PrintArgs),

    /// Inspect scanner status/capabilities or run flatbed / single-pass duplex ADF scans over eSCL v2.5.
    Scan(ScanArgs),

    /// 1-Click Photocopy: scan from flatbed or duplex ADF and print directly (dry-run by default).
    Copy(CopyArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CapabilityTarget {
    All,
    Print,
    Maintenance,
    Device,
}

#[derive(Debug, Subcommand)]
enum SettingsAction {
    /// Display current maintenance settings and cassette paper registration.
    Show,
    /// Build or apply persistent printer settings (dry-run by default unless --execute is passed).
    Set(SetSettingsArgs),
}

#[derive(Debug, Args)]
struct SetSettingsArgs {
    /// Silent mode (`off`, `on`, `scheduled`).
    #[arg(long, value_enum)]
    silent: Option<CliSilentMode>,

    /// Silent schedule start time (`HHMM`, e.g. `2100`). Requires --silent-end.
    #[arg(long)]
    silent_start: Option<String>,

    /// Silent schedule end time (`HHMM`, e.g. `0700`). Requires --silent-start.
    #[arg(long)]
    silent_end: Option<String>,

    /// Ink drying wait level (`1`..`5`; `1` = shortest/fastest, `2` = default, `5` = longest).
    #[arg(long)]
    dry_level: Option<u8>,

    /// Paper gap / abrasion prevention (`auto` or `wide`).
    #[arg(long, value_enum)]
    paper_gap: Option<CliPaperGap>,

    /// Plain paper feeder (`asf` or `fsf`).
    #[arg(long, value_enum)]
    feeder: Option<CliFeeder>,

    /// Auto power on (`true` or `false`).
    #[arg(long)]
    auto_power_on: Option<bool>,

    /// Auto power off (`off`, `15`, `30`, `60`, `120`, or `240` minutes).
    #[arg(long)]
    auto_power_off: Option<String>,

    /// Prevent double feed (`true` or `false`).
    #[arg(long)]
    prevent_double_feed: Option<bool>,

    /// Prevent paper jam (`true` or `false`).
    #[arg(long)]
    prevent_paper_jam: Option<bool>,

    /// Ink level detection (`true` or `false`).
    #[arg(long)]
    ink_detection: Option<bool>,

    /// Paper size/width detection (`true` or `false`).
    #[arg(long)]
    paper_size_detection: Option<bool>,

    /// Actually send the BJL settings job to the printer (default is safe dry-run preview).
    #[arg(long)]
    execute: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSilentMode {
    Off,
    On,
    Scheduled,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPaperGap {
    Auto,
    Wide,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliFeeder {
    Asf,
    Fsf,
}

#[derive(Debug, Args)]
struct MaintArgs {
    /// Maintenance operation to preview or execute.
    #[arg(value_enum)]
    op: MaintOp,

    /// Ink channel group for `clean` and `deep-clean`.
    #[arg(long, value_enum, default_value_t = CliInkGroup::All)]
    group: CliInkGroup,

    /// Actually send the command to the printer (default is safe dry-run preview).
    #[arg(long)]
    execute: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum MaintOp {
    NozzleCheck,
    Clean,
    DeepClean,
    SystemClean,
    Agitate,
    AutoAlign,
    ManualAlign1,
    ManualAlign2,
    AlignCheck,
    RollerClean,
    PlatenClean,
    SheetClean,
    PowerOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliInkGroup {
    All,
    Black,
    Color,
}

impl From<CliInkGroup> for InkGroup {
    fn from(g: CliInkGroup) -> Self {
        match g {
            CliInkGroup::All => Self::All,
            CliInkGroup::Black => Self::Black,
            CliInkGroup::Color => Self::Color,
        }
    }
}

#[derive(Debug, Serialize)]
struct StatusReport {
    host: String,
    port: u16,
    device_id: DeviceId,
    bjnpe_version: Option<BjnpeVersion>,
    max_chunk_size: Option<u32>,
    active_job: Option<ActiveJobInfo>,
    status: PrinterStatus,
}

#[derive(Debug, Serialize)]
struct CapabilitiesReport {
    host: String,
    http_port: u16,
    device: Option<DeviceCapability>,
    print: Option<PrintCapability>,
    maintenance: Option<MaintenanceCapability>,
}

#[derive(Debug, Serialize)]
struct DryRunReport {
    dry_run: bool,
    description: String,
    frames: Vec<FramePreview>,
}

#[derive(Debug, Serialize)]
struct FramePreview {
    kind: &'static str,
    bytes: usize,
    text: String,
    hex: Option<String>,
}

fn main() -> Result<()> {
    let Cli {
        host,
        port,
        http_port,
        timeout,
        json,
        command,
    } = Cli::parse();
    let timeout = Duration::from_secs(timeout.max(1));

    match command {
        Commands::Discover => cmd_discover(port, timeout, json),
        Commands::Status { raw } => {
            let ip = resolve_target_ip(host.as_deref(), port, timeout)?;
            cmd_status(ip, port, timeout, raw, json)
        }
        Commands::Capabilities { service, raw } => {
            let ip = resolve_target_ip(host.as_deref(), port, timeout)?;
            cmd_capabilities(ip, http_port, timeout, service, raw, json)
        }
        Commands::Settings { action } => match action.unwrap_or(SettingsAction::Show) {
            SettingsAction::Show => {
                let ip = resolve_target_ip(host.as_deref(), port, timeout)?;
                cmd_settings_show(ip, port, timeout, json)
            }
            SettingsAction::Set(args) => {
                cmd_settings_set(host.as_deref(), port, timeout, json, args)
            }
        },
        Commands::Maint(args) => cmd_maint(host.as_deref(), port, timeout, json, args),
        Commands::Print(args) => run_print(
            host.as_deref(),
            port,
            timeout,
            json,
            args,
            resolve_target_ip,
            default_ivec_meta,
        ),
        Commands::Scan(args) => run_scan(
            host.as_deref(),
            port,
            http_port,
            timeout,
            json,
            args,
            resolve_target_ip,
        ),
        Commands::Copy(args) => run_copy(
            host.as_deref(),
            port,
            http_port,
            timeout,
            json,
            args,
            resolve_target_ip,
        ),
    }
}

fn resolve_target_ip(host: Option<&str>, port: u16, timeout: Duration) -> Result<Ipv4Addr> {
    if let Some(h) = host {
        return resolve_host_ipv4(h);
    }
    let found = BjnpClient::discover_on_port(port, timeout)
        .context("BJNP auto-discovery failed; pass --host <ip> explicitly")?;
    match found.as_slice() {
        [] => bail!("no Canon BJNP printers found on LAN; pass --host <ip> explicitly"),
        [only] => only
            .ip
            .context("discovered printer lacked an IPv4 address"),
        many => {
            let list: Vec<String> = many
                .iter()
                .filter_map(|p| p.ip.map(|ip| ip.to_string()))
                .collect();
            bail!(
                "multiple Canon printers found ({}); specify one with --host",
                list.join(", ")
            );
        }
    }
}

fn resolve_host_ipv4(host: &str) -> Result<Ipv4Addr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip);
    }
    let addrs = (host, 0)
        .to_socket_addrs()
        .with_context(|| format!("failed to resolve host {host:?}"))?;
    for addr in addrs {
        if let IpAddr::V4(v4) = addr.ip() {
            return Ok(v4);
        }
    }
    bail!("no IPv4 address resolved for host {host:?}")
}

fn cmd_discover(port: u16, timeout: Duration, json_out: bool) -> Result<()> {
    let mut printers: Vec<DiscoveredPrinter> = BjnpClient::discover_on_port(port, timeout)?;

    if let Ok(usb_printers) = usb::discover_canon_printers() {
        for info in usb_printers {
            printers.push(info.into_discovered(None));
        }
    }

    if json_out {
        println!("{}", serde_json::to_string_pretty(&printers)?);
        return Ok(());
    }

    if printers.is_empty() {
        println!("No Canon printers discovered over LAN (BJNP UDP {port}) or USB.");
        return Ok(());
    }

    for p in &printers {
        let model = p
            .device_id
            .as_ref()
            .and_then(|d| d.model())
            .unwrap_or("Unknown Canon");
        let fw = p
            .device_id
            .as_ref()
            .and_then(|d| d.firmware_version())
            .unwrap_or("-");
        match p.transport {
            printmaster_transport::TransportKind::Bjnp => {
                let ip = p
                    .ip
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "-".to_string());
                let mac = p.mac_address.as_deref().unwrap_or("-");
                let bjnpe = match (&p.bjnpe_version, p.max_chunk_size) {
                    (Some(v), Some(sz)) => {
                        format!("BJNPe v{}.{} ({} KiB chunks)", v.major(), v.minor(), sz / 1024)
                    }
                    (Some(v), None) => format!("BJNPe v{}.{}", v.major(), v.minor()),
                    _ => "BJNP legacy".to_string(),
                };
                println!(
                    "[LAN] {model}  ip={ip}:{}  mac={mac}  fw={fw}  {bjnpe}",
                    p.port.unwrap_or(port)
                );
            }
            printmaster_transport::TransportKind::Usb => {
                println!(
                    "[USB] {model}  vid=0x{:04x} pid=0x{:04x}  serial={}",
                    p.usb_vendor_id.unwrap_or(0),
                    p.usb_product_id.unwrap_or(0),
                    p.usb_serial.as_deref().unwrap_or("-")
                );
            }
            printmaster_transport::TransportKind::Chmp => {
                println!("[CHMP] {model}");
            }
        }
    }
    Ok(())
}

fn cmd_status(
    ip: Ipv4Addr,
    port: u16,
    timeout: Duration,
    raw: bool,
    json_out: bool,
) -> Result<()> {
    let client = BjnpClient::with_port(ip, port).with_timeout(timeout);
    let status_bytes = client
        .get_status_raw()
        .with_context(|| format!("failed to fetch BJNP status from {ip}:{port}"))?;
    let status_xml = String::from_utf8_lossy(&status_bytes).into_owned();

    if raw {
        println!("{status_xml}");
        return Ok(());
    }

    let device_id = client
        .get_device_id()
        .with_context(|| format!("failed to fetch Device ID from {ip}:{port}"))?;
    let bjnpe_version = client.get_bjnpe_version().ok();
    let max_chunk_size = if bjnpe_version
        .as_ref()
        .is_some_and(|v| v.version >= 0x0100)
    {
        client.get_max_chunk_size().ok()
    } else {
        None
    };
    let active_job = client.get_active_job().ok();
    let status = parse_status_response(&status_xml).context("failed to parse IVEC status XML")?;

    let report = StatusReport {
        host: ip.to_string(),
        port,
        device_id,
        bjnpe_version,
        max_chunk_size,
        active_job,
        status,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    print_status_report(&report);
    Ok(())
}

fn print_status_report(r: &StatusReport) {
    let model = r.device_id.model().unwrap_or("Unknown");
    let fw = r.device_id.firmware_version().unwrap_or("-");
    let serial = r.device_id.product_serial().unwrap_or("-");
    println!("Printer:  {model} ({}:{})", r.host, r.port);
    println!(
        "Firmware: {fw}   Serial: {serial}   Region: HRI={} PDR={}",
        r.status.hri.as_deref().unwrap_or("-"),
        r.status.pdr.as_deref().unwrap_or("-")
    );
    if let Some(v) = &r.bjnpe_version {
        println!(
            "Link:     BJNPe v{}.{} (max chunk {} bytes)   Protocols: {}",
            v.major(),
            v.minor(),
            r.max_chunk_size.unwrap_or(4096),
            r.device_id.soj_protocols().join(", ")
        );
    }

    let state = r.status.status.as_deref().unwrap_or("unknown");
    let power = if r.device_id.is_sleeping() {
        "sleeping"
    } else if r.device_id.is_in_use() {
        "awake (in use)"
    } else {
        "awake"
    };
    println!("State:    {state} ({power})");

    if let Some(b) = &r.status.bscce {
        if let Some(dbs) = &b.dbs {
            if dbs != "NO" {
                let desc = describe_busy_status(dbs).unwrap_or("Busy");
                println!("Busy:     {dbs} ({desc})");
            }
        }
        for op in b.active_operator_calls() {
            println!(
                "Error:    Support Code {} — {}",
                op.code,
                op.description.as_deref().unwrap_or("Operator call")
            );
        }
        for w in b.active_warnings() {
            println!(
                "Warning:  {} — {}",
                w,
                describe_warning(w).unwrap_or("Warning")
            );
        }
        if let Some(sc) = b.active_service_call() {
            println!(
                "Service:  {} — {}",
                sc,
                describe_service_call(sc).unwrap_or("Service call")
            );
        }
    }

    if !r.status.markers.is_empty() {
        println!("\nInk Levels:");
        for m in &r.status.markers {
            let pct_str = m
                .level
                .map(|p| format!("{p:3}%"))
                .unwrap_or_else(|| "  ?%".to_string());
            let bar = render_bar(m.level);
            println!(
                "  {:<3} {} {}  {:<20} (auth={}, icon={})",
                m.color,
                bar,
                pct_str,
                m.model.as_deref().unwrap_or("-"),
                m.tca.as_deref().unwrap_or("-"),
                m.icon.as_deref().unwrap_or("-")
            );
        }
    }

    if !r.status.trays.is_empty() {
        println!("\nLoaded Paper:");
        for t in &r.status.trays {
            let dims = match (t.width_hundredths_mm, t.height_hundredths_mm) {
                (Some(w), Some(h)) => format!(" ({:.1}x{:.1} mm)", w as f64 / 100.0, h as f64 / 100.0),
                _ => String::new(),
            };
            println!(
                "  {}: {} / {}{}",
                t.input_bin,
                t.paper_size.as_deref().unwrap_or("-"),
                t.paper_type.as_deref().unwrap_or("-"),
                dims
            );
        }
    }

    println!("\nSettings:");
    print_settings(&r.status.settings);

    if let Some(b) = &r.status.bscce {
        if !b.dsi.is_empty() {
            let items: Vec<String> = b
                .dsi
                .iter()
                .map(|c| format!("0x{:02X}={}", c.id, c.count))
                .collect();
            println!("\nDSI Counters (raw): {}", items.join(", "));
        }
    }
}

fn render_bar(pct: Option<u8>) -> String {
    let Some(p) = pct else {
        return "[??????????]".to_string();
    };
    let filled = ((p.min(100) as usize) + 5) / 10;
    let empty = 10usize.saturating_sub(filled);
    format!("[{}{}]", "#".repeat(filled), "-".repeat(empty))
}

fn print_settings(s: &printmaster_ivec::MaintenanceSettings) {
    if let Some(gap) = s.paper_gap {
        println!("  Paper gap (abrasion): {gap:?}");
    }
    if let Some(dry) = s.dry_level {
        println!("  Ink dry wait level:   {dry} (0..5)");
    }
    if let Some(feeder) = s.plain_paper_feeder {
        println!("  Plain paper feeder:   {feeder:?}");
    }
    if let Some(silent) = s.silent_mode {
        let sched = match (&s.silent_start_time, &s.silent_end_time) {
            (Some(st), Some(en)) => format!(" (schedule {st}..{en})"),
            _ => String::new(),
        };
        println!("  Silent mode:          {silent:?}{sched}");
    }
    if let Some(v) = s.auto_power_on {
        println!("  Auto power on:        {v}");
    }
    if let Some(v) = s.auto_power_off_mins {
        println!("  Auto power off:       {} min", v);
    }
    if let Some(v) = s.paper_size_detection {
        println!("  Paper width detect:   {v}");
    }
    if let Some(v) = s.prevent_paper_jam {
        println!("  Prevent paper jam:    {v}");
    }
    if let Some(v) = s.prevent_double_feed {
        println!("  Prevent double feed:  {v}");
    }
    if let Some(v) = s.ink_detection {
        println!("  Ink level detection:  {v}");
    }
}

fn cmd_capabilities(
    ip: Ipv4Addr,
    http_port: u16,
    timeout: Duration,
    target: CapabilityTarget,
    raw: bool,
    json_out: bool,
) -> Result<()> {
    let chmp = ChmpClient::new(IpAddr::V4(ip))
        .with_port(http_port)
        .with_timeout(timeout);

    let fetch = |svc: ServiceType| -> Result<String> {
        let req = build_get_capability(svc);
        let bytes = chmp.exchange(req.as_bytes()).with_context(|| {
            format!(
                "CHMP GetCapability({}) failed against {ip}:{http_port}",
                svc.as_str()
            )
        })?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };

    let want_dev = matches!(target, CapabilityTarget::All | CapabilityTarget::Device);
    let want_print = matches!(target, CapabilityTarget::All | CapabilityTarget::Print);
    let want_maint = matches!(
        target,
        CapabilityTarget::All | CapabilityTarget::Maintenance
    );

    let dev_xml = if want_dev {
        Some(fetch(ServiceType::Device)?)
    } else {
        None
    };
    let print_xml = if want_print {
        Some(fetch(ServiceType::Print)?)
    } else {
        None
    };
    let maint_xml = if want_maint {
        Some(fetch(ServiceType::Maintenance)?)
    } else {
        None
    };

    if raw {
        for (label, xml) in [
            ("device", dev_xml),
            ("print", print_xml),
            ("maintenance", maint_xml),
        ] {
            if let Some(x) = xml {
                if target == CapabilityTarget::All {
                    println!("<!-- servicetype=\"{label}\" -->");
                }
                println!("{x}");
            }
        }
        return Ok(());
    }

    let report = CapabilitiesReport {
        host: ip.to_string(),
        http_port,
        device: dev_xml
            .as_deref()
            .map(parse_device_capability)
            .transpose()?,
        print: print_xml
            .as_deref()
            .map(parse_print_capability)
            .transpose()?,
        maintenance: maint_xml
            .as_deref()
            .map(parse_maintenance_capability)
            .transpose()?,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    if let Some(d) = &report.device {
        println!("Device Capabilities ({}:{}):", report.host, report.http_port);
        println!(
            "  Model: {}   Firmware: {}   Serial: {} ({})",
            d.model.as_deref().unwrap_or("-"),
            d.firmware_version.as_deref().unwrap_or("-"),
            d.product_serial_number.as_deref().unwrap_or("-"),
            d.serial_number.as_deref().unwrap_or("-")
        );
        println!(
            "  Services: {}   Bin info settable: {}",
            d.services.join(", "),
            d.bin_info_settable
        );
    }

    if let Some(p) = &report.print {
        println!("\nPrint Capabilities:");
        println!("  Formats:       {}", p.supported_formats.join(", "));
        println!("  Qualities:     {}", p.print_qualities.join(", "));
        if let Some(c) = &p.cigar_info {
            println!(
                "  Engine memory: {} bytes   Max width: {} px",
                c.total_mem_size_bytes.unwrap_or(0),
                c.max_printarea_width.unwrap_or(0)
            );
        }
        println!(
            "  Input bins:    {}",
            p.input_bins
                .iter()
                .map(|b| format!(
                    "{} ({})",
                    b.name,
                    b.hardware_id.as_deref().unwrap_or("-")
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        println!("  Paper sizes:   {} supported", p.paper_sizes.len());
        println!("  Paper types:   {} supported", p.paper_types.len());
        let duplex_types: Vec<&str> = p
            .paper_types
            .iter()
            .filter(|t| t.duplex)
            .map(|t| t.name.as_str())
            .collect();
        println!(
            "  Auto duplex:   {} (edges: {})",
            duplex_types.join(", "),
            p.staple_sides.join(", ")
        );
    }

    if let Some(m) = &report.maintenance {
        println!("\nMaintenance Capabilities (native IVEC):");
        for c in &m.cleaning {
            println!("  Cleaning:   {} ({})", c.kind, c.ink_groups.join(", "));
        }
        for tp in &m.test_prints {
            println!(
                "  Test print: {} (bins: {}; sizes: {})",
                tp.kind,
                tp.input_bins.join(", "),
                tp.paper_sizes.join(", ")
            );
        }
    }
    Ok(())
}

fn cmd_settings_show(ip: Ipv4Addr, port: u16, timeout: Duration, json_out: bool) -> Result<()> {
    let client = BjnpClient::with_port(ip, port).with_timeout(timeout);
    let raw = client.get_status_raw()?;
    let status = parse_status_response(&String::from_utf8_lossy(&raw))?;
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "host": ip.to_string(),
                "settings": status.settings,
                "trays": status.trays,
            }))?
        );
    } else {
        println!("Maintenance Settings ({ip}:{port}):");
        print_settings(&status.settings);
        if !status.trays.is_empty() {
            println!("\nRegistered Tray Media:");
            for t in &status.trays {
                println!(
                    "  {}: {} / {}",
                    t.input_bin,
                    t.paper_size.as_deref().unwrap_or("-"),
                    t.paper_type.as_deref().unwrap_or("-")
                );
            }
        }
    }
    Ok(())
}

fn collect_settings(args: &SetSettingsArgs) -> Result<Vec<DeviceSetting>> {
    let mut out = Vec::new();
    if let Some(m) = args.silent {
        out.push(DeviceSetting::SilentMode(match m {
            CliSilentMode::Off => SilentModeSetting::Off,
            CliSilentMode::On => SilentModeSetting::On,
            CliSilentMode::Scheduled => SilentModeSetting::Scheduled,
        }));
    }
    match (&args.silent_start, &args.silent_end) {
        (Some(start), Some(end)) => out.push(DeviceSetting::SilentSchedule {
            start_hhmm: start.clone(),
            end_hhmm: end.clone(),
        }),
        (Some(_), None) | (None, Some(_)) => {
            bail!("--silent-start and --silent-end must be specified together");
        }
        (None, None) => {}
    }
    if let Some(lvl) = args.dry_level {
        out.push(DeviceSetting::DryLevel(lvl));
    }
    if let Some(gap) = args.paper_gap {
        out.push(DeviceSetting::PaperGap(match gap {
            CliPaperGap::Auto => PaperGapMode::Auto,
            CliPaperGap::Wide => PaperGapMode::Wide,
        }));
    }
    if let Some(f) = args.feeder {
        out.push(DeviceSetting::PlainPaperFeeder(match f {
            CliFeeder::Asf => FeederSource::Asf,
            CliFeeder::Fsf => FeederSource::Fsf,
        }));
    }
    if let Some(v) = args.auto_power_on {
        out.push(DeviceSetting::AutoPowerOn(v));
    }
    if let Some(ref s) = args.auto_power_off {
        if s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("disable") {
            out.push(DeviceSetting::AutoPowerOff(None));
        } else {
            let mins: u16 = s
                .parse()
                .with_context(|| format!("invalid --auto-power-off value {s:?}"))?;
            out.push(DeviceSetting::AutoPowerOff(Some(mins)));
        }
    }
    if let Some(v) = args.prevent_double_feed {
        out.push(DeviceSetting::PreventDoubleFeed(v));
    }
    if let Some(v) = args.prevent_paper_jam {
        out.push(DeviceSetting::PreventPaperJam(v));
    }
    if let Some(v) = args.ink_detection {
        out.push(DeviceSetting::InkDetection(v));
    }
    if let Some(v) = args.paper_size_detection {
        out.push(DeviceSetting::PaperSizeDetection(v));
    }
    if out.is_empty() {
        bail!("no setting flags provided; see `printmaster settings set --help`");
    }
    Ok(out)
}

fn cmd_settings_set(
    host: Option<&str>,
    port: u16,
    timeout: Duration,
    json_out: bool,
    args: SetSettingsArgs,
) -> Result<()> {
    let settings = collect_settings(&args)?;
    let meta = default_ivec_meta("PrintMaster Settings");
    let frames = build_settings_sequence("00000001", true, Some(&meta), &settings)?;

    if !args.execute {
        return print_dry_run("Apply device settings (BJL over IVEC)", &frames, json_out);
    }

    let ip = resolve_target_ip(host, port, timeout)?;
    let bjl_payload = frames
        .iter()
        .find_map(|f| match f {
            WireFrame::BjlBytes(b) => Some(b.as_slice()),
            _ => None,
        })
        .context("missing BJL payload in settings sequence")?;
    execute_ivec_bjl_job(ip, port, timeout, &meta, Some(bjl_payload), None, false)?;
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "executed": true,
                "host": ip.to_string(),
                "settings": settings,
            }))?
        );
    } else {
        println!("Applied {} setting(s) to {ip}:{port}.", settings.len());
    }
    Ok(())
}

fn maint_op_to_command(op: MaintOp, group: CliInkGroup) -> MaintenanceCommand {
    match op {
        MaintOp::NozzleCheck => MaintenanceCommand::NozzleCheck,
        MaintOp::Clean => MaintenanceCommand::Cleaning(group.into()),
        MaintOp::DeepClean => MaintenanceCommand::DeepCleaning(group.into()),
        MaintOp::SystemClean => MaintenanceCommand::SystemCleaning,
        MaintOp::Agitate => MaintenanceCommand::InkAgitation,
        MaintOp::AutoAlign => MaintenanceCommand::AutoHeadAlignment,
        MaintOp::ManualAlign1 => MaintenanceCommand::ManualHeadAlignment1,
        MaintOp::ManualAlign2 => MaintenanceCommand::ManualHeadAlignment2,
        MaintOp::AlignCheck => MaintenanceCommand::HeadAlignmentCheck,
        MaintOp::RollerClean => MaintenanceCommand::RollerCleaning,
        MaintOp::PlatenClean => MaintenanceCommand::PlatenCleaning,
        MaintOp::SheetClean => MaintenanceCommand::SheetCleaning,
        MaintOp::PowerOff => MaintenanceCommand::PowerOff,
    }
}

fn cmd_maint(
    host: Option<&str>,
    port: u16,
    timeout: Duration,
    json_out: bool,
    args: MaintArgs,
) -> Result<()> {
    let cmd = maint_op_to_command(args.op, args.group);
    let meta = default_ivec_meta(&format!("PrintMaster {:?}", args.op));
    let frames = build_maintenance_sequence("00000001", true, Some(&meta), &cmd)?;

    if !args.execute {
        return print_dry_run(&format!("Maintenance: {:?}", args.op), &frames, json_out);
    }

    let ip = resolve_target_ip(host, port, timeout)?;
    if matches!(cmd, MaintenanceCommand::PowerOff) {
        let xml = match &frames[0] {
            WireFrame::IvecXml(x) => x.as_str(),
            _ => bail!("expected IVEC XML for PowerOff"),
        };
        execute_ivec_bjl_job(ip, port, timeout, &meta, None, Some(xml), false)?;
    } else {
        let bjl_payload = frames
            .iter()
            .find_map(|f| match f {
                WireFrame::BjlBytes(b) => Some(b.as_slice()),
                _ => None,
            })
            .context("missing BJL payload in maintenance sequence")?;
        execute_ivec_bjl_job(ip, port, timeout, &meta, Some(bjl_payload), None, true)?;
    }

    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "executed": true,
                "host": ip.to_string(),
                "command": cmd,
            }))?
        );
    } else {
        println!("Executed {:?} on {ip}:{port}.", args.op);
    }
    Ok(())
}

fn default_ivec_meta(title: &str) -> IvecJobMetadata {
    let user = std::env::var("USER").unwrap_or_else(|_| "printmaster".to_string());
    IvecJobMetadata {
        job_name: title.to_string(),
        user_name: user,
        computer_name: "localhost".to_string(),
        job_description: "printmaster-cli".to_string(),
    }
}

fn execute_ivec_bjl_job(
    ip: Ipv4Addr,
    port: u16,
    timeout: Duration,
    meta: &IvecJobMetadata,
    bjl_payload: Option<&[u8]>,
    direct_xml: Option<&str>,
    wait_bjl_done: bool,
) -> Result<()> {
    let client = BjnpClient::with_port(ip, port).with_timeout(timeout);
    let is_sleeping = client
        .get_device_id()
        .map(|d| d.is_sleeping())
        .unwrap_or(false);
    let job_meta = JobMetadata {
        host: meta.computer_name.clone(),
        user: meta.user_name.clone(),
        title: meta.job_name.clone(),
    };

    let mut session: Box<dyn PrinterSession> =
        if let Ok(raw) = RawTcpSession::connect(ip, RAW_TCP_PRINT_PORT, timeout) {
            Box::new(raw)
        } else {
            Box::new(client.open_session(&job_meta, Duration::from_secs(15))?)
        };
    if is_sleeping {
        let wake = build_power_on("ModeA");
        session.write_data(wake.as_bytes())?;
    }

    if let Some(xml) = direct_xml {
        session.write_data(xml.as_bytes())?;
        session.close()?;
        return Ok(());
    }

    let bjl = bjl_payload.context("missing BJL payload")?;
    let start_xml = build_start_job("00000001", true, Some(meta));
    session.write_data(start_xml.as_bytes())?;

    // Check if the printer returned an explicit StartJobResponse with a printer-assigned jobID.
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

    let mode_shift = build_mode_shift_enter(&active_job_id);
    session.write_data(mode_shift.as_bytes())?;
    session.write_data(bjl)?;

    if wait_bjl_done {
        // Poll printer status out-of-band via BJNP UDP with bounded 60-second ceiling until BJL finishes.
        let poll_deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < poll_deadline {
            std::thread::sleep(Duration::from_millis(500));
            if let Ok(raw) = client.get_status_raw() {
                if let Ok(st) = parse_status_response(&String::from_utf8_lossy(&raw)) {
                    if st.bscce.as_ref().is_some_and(|b| b.is_bjl_job_done()) {
                        break;
                    }
                }
            }
        }
    }

    let end_xml = build_end_job(&active_job_id);
    session.write_data(end_xml.as_bytes())?;
    session.close()?;
    Ok(())
}

fn escape_ascii_preview(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(b as char),
            other => out.push_str(&format!("\\x{other:02x}")),
        }
    }
    out
}

fn print_dry_run(description: &str, frames: &[WireFrame], json_out: bool) -> Result<()> {
    let previews: Vec<FramePreview> = frames
        .iter()
        .map(|f| match f {
            WireFrame::IvecXml(xml) => FramePreview {
                kind: "ivec_xml",
                bytes: xml.len(),
                text: xml.clone(),
                hex: None,
            },
            WireFrame::BjlBytes(b) => FramePreview {
                kind: "bjl_bytes",
                bytes: b.len(),
                text: escape_ascii_preview(b),
                hex: Some(
                    b.iter()
                        .map(|x| format!("{x:02x}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
            },
        })
        .collect();

    let report = DryRunReport {
        dry_run: true,
        description: description.to_string(),
        frames: previews,
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("DRY RUN (no packets sent — pass --execute to send to printer)");
    println!("Operation: {}", report.description);
    for (idx, f) in report.frames.iter().enumerate() {
        println!("\nFrame {} [{} — {} bytes]:", idx + 1, f.kind, f.bytes);
        println!("  {}", f.text);
        if let Some(hex) = &f.hex {
            println!("  hex: {hex}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_default_maintenance_and_settings_set_to_safe_dry_run() {
        let cli = Cli::try_parse_from(["printmaster", "maint", "nozzle-check"]).unwrap();
        match cli.command {
            Commands::Maint(args) => {
                assert_eq!(args.op, MaintOp::NozzleCheck);
                assert!(!args.execute);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli_set =
            Cli::try_parse_from(["printmaster", "settings", "set", "--dry-level", "3"]).unwrap();
        match cli_set.command {
            Commands::Settings {
                action: Some(SettingsAction::Set(args)),
            } => {
                assert!(!args.execute);
                let parsed = collect_settings(&args).unwrap();
                assert_eq!(parsed, vec![DeviceSetting::DryLevel(3)]);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn should_reject_partial_silent_schedule_arguments() {
        let cli = Cli::try_parse_from([
            "printmaster",
            "settings",
            "set",
            "--silent-start",
            "2100",
        ])
        .unwrap();
        match cli.command {
            Commands::Settings {
                action: Some(SettingsAction::Set(args)),
            } => {
                assert!(collect_settings(&args).is_err());
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn should_parse_direct_ipv4_host_without_dns() {
        assert_eq!(
            resolve_host_ipv4("10.0.0.208").unwrap(),
            Ipv4Addr::new(10, 0, 0, 208)
        );
    }

    #[test]
    fn should_escape_control_bytes_in_dry_run_preview() {
        let preview = escape_ascii_preview(b"\x1b@\x1b[K\x02\x00\x00\x1fBJLSTART\n");
        assert_eq!(preview, "\\x1b@\\x1b[K\\x02\\x00\\x00\\x1fBJLSTART\\n");
    }

    #[test]
    fn should_default_print_bjraster3_to_safe_dry_run() {
        let cli = Cli::try_parse_from([
            "printmaster",
            "print",
            "--protocol",
            "bjraster3",
            "--halftone",
            "bayer",
            "--quality",
            "fine",
            "--media-type",
            "glossy-ii",
            "--test-page",
        ])
        .unwrap();
        match cli.command {
            Commands::Print(args) => {
                assert!(!args.execute);
                assert_eq!(args.protocol, print_cmd::CliPrintProtocol::Bjraster3);
                assert_eq!(args.halftone, print_cmd::CliHalftone::Bayer);
                assert_eq!(args.quality, print_cmd::CliPrintQuality::Best);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn should_default_scan_run_to_safe_dry_run() {
        let cli = Cli::try_parse_from([
            "printmaster",
            "scan",
            "run",
            "--source",
            "adf-duplex",
            "--dpi",
            "600",
        ])
        .unwrap();
        match cli.command {
            Commands::Scan(args) => match args.action {
                scan_cmd::ScanAction::Run(run) => {
                    assert!(!run.execute);
                    assert_eq!(run.source, "adf-duplex");
                    assert_eq!(run.dpi, 600);
                }
                other => panic!("unexpected scan action: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
