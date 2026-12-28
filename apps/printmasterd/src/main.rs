//! `printmasterd` — local IPP 2.0 / IPP Everywhere / AirPrint Printer Application
//! and companion Web UI for the Canon MAXIFY MB5150.

mod backend;
mod history;
mod mdns;
mod notify;
mod server;
mod state;

use anyhow::{Context, Result};
use backend::{BackendConfig, CanonBackend, WireProtocol};
use clap::{Parser, ValueEnum};
use mdns::MdnsAdvertiser;
use printmaster_bjraster3::HalftoneAlgorithm;
use printmaster_ipp_server::{IppPrinterEngine, PrinterConfig};
use printmaster_transport::BjnpClient;
use printmaster_transport::bjnp::BJNP_PRINT_PORT;
use printmaster_transport::chmp::CHMP_DEFAULT_PORT;
use server::{AppState, build_router};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "printmasterd",
    version,
    about = "IPP 2.0 / AirPrint Printer Application daemon and Web UI for Canon MAXIFY MB5150"
)]
struct Cli {
    /// Local address to bind HTTP + IPP 2.0 server (`0.0.0.0` for LAN AirPrint).
    #[arg(long, default_value = "127.0.0.1")]
    bind: IpAddr,

    /// Local TCP port for IPP 2.0 (`/ipp/print`) and Web UI (`/`).
    #[arg(long, default_value_t = 6310)]
    port: u16,

    /// Target Canon MB5150 IPv4 address or hostname (auto-discovers over BJNP if omitted).
    #[arg(long)]
    printer_host: Option<String>,

    /// Target printer BJNP UDP/TCP port.
    #[arg(long, default_value_t = BJNP_PRINT_PORT)]
    bjnp_port: u16,

    /// Target printer HTTP port (CHMP & eSCL).
    #[arg(long, default_value_t = CHMP_DEFAULT_PORT)]
    http_port: u16,

    /// Per-operation hardware network timeout in seconds.
    #[arg(long, default_value_t = 3)]
    timeout: u64,

    /// Default wire print protocol for incoming IPP 2.0 jobs (`pwg` or `bjraster3`).
    #[arg(long, value_enum, default_value_t = CliWireProtocol::Pwg)]
    protocol: CliWireProtocol,

    /// Default halftoning algorithm when `--protocol bjraster3` is active.
    #[arg(long, value_enum, default_value_t = CliHalftone::FloydSteinberg)]
    halftone: CliHalftone,

    /// Display name advertised in IPP and Bonjour/AirPrint.
    #[arg(long, default_value = "Canon MAXIFY MB5150 (PrintMaster)")]
    name: String,

    /// Enable live hardware execution (printing, maintenance, settings, scanning).
    /// Without `--live`, mutating operations render/validate safely in dry-run mode.
    #[arg(long)]
    live: bool,

    /// Disable Bonjour/mDNS-SD (`_ipp._tcp`) advertisement.
    #[arg(long)]
    no_mdns: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliWireProtocol {
    Bjraster3,
    Pwg,
}

impl From<CliWireProtocol> for WireProtocol {
    fn from(v: CliWireProtocol) -> Self {
        match v {
            CliWireProtocol::Bjraster3 => Self::Bjraster3,
            CliWireProtocol::Pwg => Self::Pwg,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliHalftone {
    FloydSteinberg,
    Bayer,
}

impl From<CliHalftone> for HalftoneAlgorithm {
    fn from(v: CliHalftone) -> Self {
        match v {
            CliHalftone::FloydSteinberg => Self::FloydSteinberg,
            CliHalftone::Bayer => Self::OrderedBayer8x8,
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let timeout = Duration::from_secs(cli.timeout.max(1));

    let env_host = std::env::var("PRINTMASTER_HOST")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let effective_host = cli.printer_host.as_deref().or(env_host.as_deref());
    let auto_discover = effective_host.is_none();
    let printer_ip = resolve_printer_ip(effective_host, cli.bjnp_port, timeout);
    let advertise_host = match cli.bind {
        IpAddr::V4(v4) if v4.is_unspecified() => "127.0.0.1".to_string(),
        other => other.to_string(),
    };

    let mut printer_cfg = PrinterConfig::default_mb5150(&advertise_host, cli.port);
    printer_cfg.name = cli.name.clone();
    printer_cfg.make_and_model = cli.name.clone();

    let backend = Arc::new(CanonBackend::new(BackendConfig {
        printer_ip,
        auto_discover,
        bjnp_port: cli.bjnp_port,
        http_port: cli.http_port,
        timeout,
        protocol: cli.protocol.into(),
        halftone: cli.halftone.into(),
        live_mode: cli.live,
    }));

    let engine = Arc::new(IppPrinterEngine::new(printer_cfg.clone(), backend.clone()));

    // Initial read-only live telemetry poll (gracefully degrades if printer is offline/asleep).
    let initial_reachable = {
        let b = Arc::clone(&backend);
        let e = Arc::clone(&engine);
        let snap = tokio::task::spawn_blocking(move || b.refresh_telemetry(&e))
            .await
            .context("initial telemetry task failed")?;
        eprintln!(
            "printmasterd: printer_host={} reachable={} scanner_reachable={} protocol={} mode={}",
            snap.printer_host.as_deref().unwrap_or("none"),
            snap.printer_reachable,
            snap.scanner_reachable,
            backend.config().protocol.as_str(),
            if cli.live { "LIVE" } else { "DRY-RUN" }
        );
        snap.printer_reachable
    };

    // Background telemetry refresh task: retries quickly if startup poll missed, then every 60s.
    {
        let b = Arc::clone(&backend);
        let e = Arc::clone(&engine);
        tokio::spawn(async move {
            if !initial_reachable {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let b_r = Arc::clone(&b);
                let e_r = Arc::clone(&e);
                let _ = tokio::task::spawn_blocking(move || b_r.refresh_telemetry(&e_r)).await;
            }
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            interval.tick().await; // consume immediate tick
            loop {
                interval.tick().await;
                let b_r = Arc::clone(&b);
                let e_r = Arc::clone(&e);
                let _ = tokio::task::spawn_blocking(move || b_r.refresh_telemetry(&e_r)).await;
            }
        });
    }

    // Opt-in ADF Auto-Scan watcher: only polls `/eSCL/ScannerStatus` while enabled in live mode.
    {
        let b = Arc::clone(&backend);
        tokio::spawn(async move {
            let mut was_loaded = false;
            let mut interval = tokio::time::interval(Duration::from_secs(4));
            interval.tick().await;
            loop {
                interval.tick().await;
                let b_tick = Arc::clone(&b);
                let prev = was_loaded;
                if let Ok(next_loaded) = tokio::task::spawn_blocking(move || {
                    let mut state = prev;
                    b_tick.poll_adf_auto_scan_tick(&mut state);
                    state
                })
                .await
                {
                    was_loaded = next_loaded;
                }
            }
        });
    }

    let _mdns = if !cli.no_mdns {
        match MdnsAdvertiser::start(&printer_cfg, cli.port) {
            Ok(adv) => {
                eprintln!(
                    "printmasterd: mDNS-SD advertising {:?} (_ipp._tcp + AirPrint) on port {}",
                    printer_cfg.name, cli.port
                );
                Some(adv)
            }
            Err(e) => {
                eprintln!("printmasterd: mDNS-SD disabled ({e})");
                None
            }
        }
    } else {
        None
    };

    let bind_addr = SocketAddr::new(cli.bind, cli.port);
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;

    eprintln!(
        "printmasterd: listening on http://{bind_addr}/  (IPP 2.0: ipp://{advertise_host}:{}/ipp/print)",
        cli.port
    );

    let app = build_router(AppState { engine, backend });
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP/IPP server exited with error")?;
    Ok(())
}

fn resolve_printer_ip(
    host: Option<&str>,
    bjnp_port: u16,
    timeout: Duration,
) -> Option<Ipv4Addr> {
    if let Some(h) = host {
        if let Ok(ip) = h.parse::<Ipv4Addr>() {
            return Some(ip);
        }
        if let Ok(addrs) = (h, 0).to_socket_addrs() {
            for a in addrs {
                if let IpAddr::V4(v4) = a.ip() {
                    return Some(v4);
                }
            }
        }
        eprintln!("printmasterd: warning — could not resolve --printer-host {h:?}");
        return None;
    }

    match BjnpClient::discover_on_port(bjnp_port, timeout) {
        Ok(found) => found.into_iter().find_map(|p| p.ip),
        Err(e) => {
            eprintln!("printmasterd: BJNP auto-discovery warning: {e}");
            None
        }
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    eprintln!("\nprintmasterd: shutting down cleanly...");
}
