//! Shared transport types and session trait.

use crate::{DeviceId, TransportError};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// Transport medium used to communicate with a Canon printer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    /// Canon BJNP / BJNP2 / BJNPe over UDP/TCP.
    Bjnp,
    /// Canon USB Printer Class (`0x07/0x01`).
    Usb,
    /// Canon HTTP Management Protocol (`/canon/ij/command2/port1`).
    Chmp,
}

/// Negotiated BJNPe version and metadata returned by command `0x0150`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BjnpeVersion {
    /// Protocol version (`0x0100` = v1.0).
    pub version: u16,
    /// Trailing 2-byte metadata tag (e.g. `"xm"` on MB5150).
    pub metadata: [u8; 2],
}

impl BjnpeVersion {
    /// Major version byte (e.g. `1` for `0x0100`).
    pub fn major(&self) -> u8 {
        (self.version >> 8) as u8
    }

    /// Minor version byte (e.g. `0` for `0x0100`).
    pub fn minor(&self) -> u8 {
        (self.version & 0xFF) as u8
    }
}

/// Active print job details returned by BJNP command `0x0112`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveJobInfo {
    /// Non-zero status/ticket when a job is currently active.
    pub status: u32,
    /// Client host name (UTF-16BE decoded).
    pub host: String,
    /// Client user name (UTF-16BE decoded).
    pub user: String,
    /// Document title (UTF-16BE decoded).
    pub title: String,
}

/// Client metadata sent when opening a BJNP print/maintenance session (`0x0110`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobMetadata {
    /// Originating host name (encoded to at most 64 bytes UTF-16BE).
    pub host: String,
    /// Originating user name (encoded to at most 64 bytes UTF-16BE).
    pub user: String,
    /// Job title (encoded to at most 256 bytes UTF-16BE).
    pub title: String,
}

impl Default for JobMetadata {
    fn default() -> Self {
        Self {
            host: "localhost".to_string(),
            user: "printmaster".to_string(),
            title: "PrintMaster Job".to_string(),
        }
    }
}

/// Unified discovery record for a LAN (BJNP) or USB Canon printer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPrinter {
    /// Transport over which the printer was discovered.
    pub transport: TransportKind,
    /// IPv4 address for network printers.
    pub ip: Option<Ipv4Addr>,
    /// BJNP UDP/TCP port for network printers (usually `8611`).
    pub port: Option<u16>,
    /// Printer Ethernet/Wi-Fi MAC address (`aa:bb:cc:dd:ee:ff`) if known.
    pub mac_address: Option<String>,
    /// USB Vendor ID if discovered over USB.
    pub usb_vendor_id: Option<u16>,
    /// USB Product ID if discovered over USB.
    pub usb_product_id: Option<u16>,
    /// USB serial number string if available.
    pub usb_serial: Option<String>,
    /// Parsed IEEE 1284 Device ID if queried successfully.
    pub device_id: Option<DeviceId>,
    /// Negotiated BJNPe version (`0x0150`) if supported.
    pub bjnpe_version: Option<BjnpeVersion>,
    /// Negotiated BJNPe maximum chunk size in bytes (`0x0151`) if supported.
    pub max_chunk_size: Option<u32>,
}

/// Active bidirectional session to a printer (BJNP TCP session or USB Printer Class handle).
pub trait PrinterSession {
    /// Write raw job/command bytes (IVEC XML, BJL, PWG Raster, or BJRaster3) with backpressure handling.
    fn write_data(&mut self, data: &[u8]) -> Result<(), TransportError>;

    /// Read raw printer status payload (IVEC XML `GetStatusResponse` on IVEC printers).
    fn read_status(&mut self) -> Result<Vec<u8>, TransportError>;

    /// Abort the active job / soft-reset the print channel.
    fn abort(&mut self) -> Result<(), TransportError>;

    /// Close the session cleanly, releasing the printer for other hosts.
    fn close(self: Box<Self>) -> Result<(), TransportError>;
}
