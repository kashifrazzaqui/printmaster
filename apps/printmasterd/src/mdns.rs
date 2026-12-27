//! Bonjour / mDNS-SD `_ipp._tcp` (+ `_universal._sub._ipp._tcp` AirPrint) advertiser.

use anyhow::{Context, Result};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use printmaster_ipp_server::PrinterConfig;

/// Guard holding a live mDNS-SD advertisement; unregisters cleanly on `Drop`.
pub struct MdnsAdvertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl MdnsAdvertiser {
    /// Start advertising the PrintMaster IPP 2.0 / AirPrint service on the local network.
    pub fn start(cfg: &PrinterConfig, port: u16) -> Result<Self> {
        let daemon = ServiceDaemon::new().context("failed to start mDNS-SD daemon")?;
        let uuid_bare = cfg
            .uuid
            .strip_prefix("urn:uuid:")
            .unwrap_or(cfg.uuid.as_str());
        let host_label = hostname_local();

        let props: Vec<(&str, String)> = vec![
            ("txtvers", "1".to_string()),
            ("qtotal", "1".to_string()),
            ("rp", "ipp/print".to_string()),
            ("ty", cfg.make_and_model.clone()),
            ("product", "(Canon MB5100 series)".to_string()),
            ("note", cfg.location.clone()),
            ("adminurl", cfg.more_info_uri.clone()),
            ("UUID", uuid_bare.to_string()),
            (
                "pdl",
                "image/pwg-raster,image/jpeg,image/png,application/octet-stream".to_string(),
            ),
            ("Color", "T".to_string()),
            ("Duplex", "T".to_string()),
            ("Copies", "T".to_string()),
            ("priority", "30".to_string()),
        ];

        let prop_refs: Vec<(&str, &str)> = props.iter().map(|(k, v)| (*k, v.as_str())).collect();

        // Advertise standard IPP Everywhere + Apple AirPrint `_universal` subtype.
        let service_type = "_ipp._tcp.local.";
        let info = ServiceInfo::new(
            service_type,
            &cfg.name,
            &host_label,
            "",
            port,
            prop_refs.as_slice(),
        )
        .context("failed to build mDNS ServiceInfo")?
        .enable_addr_auto();

        let fullname = info.get_fullname().to_string();
        daemon
            .register(info)
            .context("failed to register _ipp._tcp mDNS service")?;

        // Also register AirPrint subtype `_universal._sub._ipp._tcp.local.` best-effort.
        if let Ok(airprint) = ServiceInfo::new(
            "_universal._sub._ipp._tcp.local.",
            &cfg.name,
            &host_label,
            "",
            port,
            prop_refs.as_slice(),
        ) {
            let _ = daemon.register(airprint.enable_addr_auto());
        }

        Ok(Self { daemon, fullname })
    }
}

impl Drop for MdnsAdvertiser {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

fn hostname_local() -> String {
    let raw = std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "printmaster".to_string());
    let clean: String = raw
        .trim()
        .trim_end_matches(".local")
        .trim_end_matches('.')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if clean.is_empty() {
        "printmaster.local.".to_string()
    } else {
        format!("{clean}.local.")
    }
}
