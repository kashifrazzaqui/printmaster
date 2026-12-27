//! Canon BJNP / BJNP2 / BJNPe UDP & TCP transport.
//!
//! Wire format and behavior verified from `canonijnetwork` v11.0.0 and live probes against
//! a Canon MAXIFY MB5150 (`10.0.0.208:8611`). See `docs/protocols/bjnp-and-usb.md`.

use crate::{
    ActiveJobInfo, BjnpeVersion, DeviceId, DiscoveredPrinter, JobMetadata, PrinterSession,
    TransportError, TransportKind,
};
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// 4-byte ASCII magic header for every BJNP frame.
pub const BJNP_MAGIC: &[u8; 4] = b"BJNP";
/// Fixed size of a BJNP wire header in bytes.
pub const BJNP_HEADER_LEN: usize = 16;
/// Standard Canon BJNP print port (UDP & TCP).
pub const BJNP_PRINT_PORT: u16 = 8611;
/// Standard Canon BJNP scan port (UDP & TCP).
pub const BJNP_SCAN_PORT: u16 = 8612;
/// Legacy BJNP maximum data chunk size (4 KiB).
pub const LEGACY_CHUNK_SIZE: usize = 4096;
/// Maximum safe BJNPe chunk size used for `0x0121` writes (16 KiB; MB5150 firmware reports
/// 65536 via `0x0151` but rejects full 65536-byte `0x0121` frames with `bytes_accepted = 0`).
pub const MAX_NEGOTIATED_CHUNK_SIZE: usize = 16384;
/// Maximum allowed incoming BJNP response payload (256 KiB safety cap).
pub const MAX_RESPONSE_PAYLOAD: usize = 256 * 1024;
/// Delay before retrying a `0x0121` write when printer reports `bytes_accepted == 0` (40 ms).
pub const BACKPRESSURE_DELAY: Duration = Duration::from_millis(40);
/// BJNP status: OK.
pub const STATUS_OK: u16 = 0x0000;
/// BJNP status: printer busy (modern / BJNP2).
pub const STATUS_BUSY: u16 = 0x8502;
/// BJNP status: printer busy (legacy).
pub const STATUS_LEGACY_BUSY: u16 = 0x8300;

/// BJNP `dev_type` byte values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BjnpDeviceType {
    /// Print channel request (`0x01`).
    PrintRequest = 0x01,
    /// Scan channel request (`0x02`).
    ScanRequest = 0x02,
    /// Print channel response (`0x81`).
    PrintResponse = 0x81,
    /// Scan channel response (`0x82`).
    ScanResponse = 0x82,
}

impl BjnpDeviceType {
    /// Decode a raw byte into a known device type.
    pub fn from_u8(v: u8) -> Result<Self, TransportError> {
        match v {
            0x01 => Ok(Self::PrintRequest),
            0x02 => Ok(Self::ScanRequest),
            0x81 => Ok(Self::PrintResponse),
            0x82 => Ok(Self::ScanResponse),
            other => Err(TransportError::InvalidPacket(format!(
                "unknown BJNP dev_type 0x{other:02x}"
            ))),
        }
    }

    /// Expected response device type for a request type (`| 0x80`).
    pub fn response_type(self) -> Self {
        match self {
            Self::PrintRequest | Self::PrintResponse => Self::PrintResponse,
            Self::ScanRequest | Self::ScanResponse => Self::ScanResponse,
        }
    }
}

/// BJNP command codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BjnpCommand {
    /// Discover printer NIC/IP (`0x01`).
    Discover = 0x01,
    /// Open print/maintenance session (`0x10`, UDP).
    StartPrintJob = 0x10,
    /// Close print/maintenance session (`0x11`, UDP).
    EndPrintJob = 0x11,
    /// Query active job metadata (`0x12`, UDP).
    GetJobDetails = 0x12,
    /// Read IVEC/BSCCe printer status (`0x20`, UDP or TCP).
    GetPrinterStatus = 0x20,
    /// Write job stream bytes (`0x21`, TCP only).
    PrintData = 0x21,
    /// Read IEEE 1284 Device ID (`0x30`, UDP or TCP).
    GetDeviceId = 0x30,
    /// Soft reset / abort active job (`0x31`, UDP or TCP).
    SoftReset = 0x31,
    /// Query BJNPe protocol version (`0x50`, UDP).
    GetBjnpeVersion = 0x50,
    /// Query BJNPe maximum chunk size (`0x51`, UDP or TCP).
    GetMaxDataSize = 0x51,
}

/// 16-byte big-endian BJNP wire header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BjnpHeader {
    /// Device type (`0x01`/`0x81` print, `0x02`/`0x82` scan).
    pub dev_type: BjnpDeviceType,
    /// Command byte.
    pub command: u8,
    /// Status code (`0x0000` OK, `0x8502` busy, `0x8300` legacy busy).
    pub status: u16,
    /// Sequence number echoed by printer.
    pub seq_no: u16,
    /// Session ID allocated by `0x8110` (`0` outside session).
    pub session_id: u16,
    /// Byte length of payload following this header.
    pub payload_len: u32,
}

impl BjnpHeader {
    /// Encode header into 16 big-endian wire bytes.
    pub fn encode(&self) -> [u8; BJNP_HEADER_LEN] {
        let mut buf = [0u8; BJNP_HEADER_LEN];
        buf[0..4].copy_from_slice(BJNP_MAGIC);
        buf[4] = self.dev_type as u8;
        buf[5] = self.command;
        buf[6..8].copy_from_slice(&self.status.to_be_bytes());
        buf[8..10].copy_from_slice(&self.seq_no.to_be_bytes());
        buf[10..12].copy_from_slice(&self.session_id.to_be_bytes());
        buf[12..16].copy_from_slice(&self.payload_len.to_be_bytes());
        buf
    }

    /// Decode a 16-byte wire header.
    pub fn decode(bytes: &[u8]) -> Result<Self, TransportError> {
        if bytes.len() < BJNP_HEADER_LEN {
            return Err(TransportError::InvalidPacket(format!(
                "BJNP header truncated ({} bytes)",
                bytes.len()
            )));
        }
        if &bytes[0..4] != BJNP_MAGIC {
            return Err(TransportError::InvalidPacket(format!(
                "invalid BJNP magic: {:02x?}",
                &bytes[0..4]
            )));
        }
        let dev_type = BjnpDeviceType::from_u8(bytes[4])?;
        let command = bytes[5];
        let status = u16::from_be_bytes([bytes[6], bytes[7]]);
        let seq_no = u16::from_be_bytes([bytes[8], bytes[9]]);
        let session_id = u16::from_be_bytes([bytes[10], bytes[11]]);
        let payload_len = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        Ok(Self {
            dev_type,
            command,
            status,
            seq_no,
            session_id,
            payload_len,
        })
    }
}

/// Complete BJNP wire packet (header + payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BjnpPacket {
    /// Parsed 16-byte header.
    pub header: BjnpHeader,
    /// Raw payload bytes.
    pub payload: Vec<u8>,
}

impl BjnpPacket {
    /// Construct a request packet.
    pub fn request(
        dev_type: BjnpDeviceType,
        command: BjnpCommand,
        seq_no: u16,
        session_id: u16,
        payload: Vec<u8>,
    ) -> Result<Self, TransportError> {
        let payload_len = u32::try_from(payload.len()).map_err(|_| {
            TransportError::InvalidArgument("BJNP payload exceeds u32::MAX".to_string())
        })?;
        Ok(Self {
            header: BjnpHeader {
                dev_type,
                command: command as u8,
                status: STATUS_OK,
                seq_no,
                session_id,
                payload_len,
            },
            payload,
        })
    }

    /// Serialize header and payload into wire bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BJNP_HEADER_LEN + self.payload.len());
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(&self.payload);
        out
    }

    /// Decode a complete BJNP packet from a datagram buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, TransportError> {
        let header = BjnpHeader::decode(bytes)?;
        let expected_len = header.payload_len as usize;
        if expected_len > MAX_RESPONSE_PAYLOAD {
            return Err(TransportError::InvalidPacket(format!(
                "BJNP payload length {expected_len} exceeds safety limit {MAX_RESPONSE_PAYLOAD}"
            )));
        }
        let total = BJNP_HEADER_LEN + expected_len;
        if bytes.len() < total {
            return Err(TransportError::InvalidPacket(format!(
                "BJNP packet truncated: expected {total} bytes, got {}",
                bytes.len()
            )));
        }
        Ok(Self {
            header,
            payload: bytes[BJNP_HEADER_LEN..total].to_vec(),
        })
    }
}

/// Parsed response from BJNP `0x0101` (`DISCOVER`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverReply {
    /// Hardware MAC address formatted as lowercase hex (`50:03:cf:e4:6a:90`).
    pub mac_address: String,
    /// Printer IPv4 address reported inside the discovery payload.
    pub ipv4: Ipv4Addr,
}

/// Encode a UTF-8 string into a fixed-size zero-padded UTF-16BE byte array without ever
/// splitting a surrogate pair.
pub fn encode_utf16be_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let mut pos = 0;
    for ch in s.chars() {
        let mut units = [0u16; 2];
        let encoded = ch.encode_utf16(&mut units);
        let needed = encoded.len() * 2;
        if pos + needed > N {
            break;
        }
        for u in encoded.iter().copied() {
            let be = u.to_be_bytes();
            out[pos] = be[0];
            out[pos + 1] = be[1];
            pos += 2;
        }
    }
    out
}

/// Decode a fixed-size zero-padded UTF-16BE field back into a Rust `String`.
pub fn decode_utf16be_fixed(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let u = u16::from_be_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}

/// Build the 392-byte (`0x188`) payload for `0x0110` (`START_PRINT_JOB`).
pub fn build_start_job_payload(retry_count: u32, flags: u32, job: &JobMetadata) -> Vec<u8> {
    let mut payload = Vec::with_capacity(392);
    payload.extend_from_slice(&retry_count.to_be_bytes());
    payload.extend_from_slice(&flags.to_be_bytes());
    payload.extend_from_slice(&encode_utf16be_fixed::<64>(&job.host));
    payload.extend_from_slice(&encode_utf16be_fixed::<64>(&job.user));
    payload.extend_from_slice(&encode_utf16be_fixed::<256>(&job.title));
    debug_assert_eq!(payload.len(), 392);
    payload
}

/// Parse the 16-byte `0x8101` (`DISCOVER`) response payload.
pub fn parse_discover_payload(payload: &[u8]) -> Result<DiscoverReply, TransportError> {
    if payload.len() < 16 {
        return Err(TransportError::InvalidPacket(format!(
            "BJNP discover payload too short ({} bytes)",
            payload.len()
        )));
    }
    let mac_len = payload[4] as usize;
    let ip_len = payload[5] as usize;
    if mac_len != 6 || ip_len != 4 || payload.len() < 6 + mac_len + ip_len {
        return Err(TransportError::InvalidPacket(format!(
            "unexpected BJNP discover lengths: mac_len={mac_len}, ip_len={ip_len}"
        )));
    }
    let mac = &payload[6..12];
    let mac_address = format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    );
    let ipv4 = Ipv4Addr::new(payload[12], payload[13], payload[14], payload[15]);
    Ok(DiscoverReply { mac_address, ipv4 })
}

/// Parse the 388-byte (`0x184`) `0x8112` (`GET_JOB_DETAILS`) response payload.
pub fn parse_job_details_payload(payload: &[u8]) -> Result<ActiveJobInfo, TransportError> {
    if payload.len() < 388 {
        return Err(TransportError::InvalidPacket(format!(
            "BJNP job details payload too short ({} bytes, expected 388)",
            payload.len()
        )));
    }
    let status = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let host = decode_utf16be_fixed(&payload[4..68]);
    let user = decode_utf16be_fixed(&payload[68..132]);
    let title = decode_utf16be_fixed(&payload[132..388]);
    Ok(ActiveJobInfo {
        status,
        host,
        user,
        title,
    })
}

/// Stateless UDP client for a Canon BJNP/BJNPe network printer.
#[derive(Debug)]
pub struct BjnpClient {
    addr: Ipv4Addr,
    port: u16,
    timeout: Duration,
    retries: usize,
    seq: AtomicU16,
}

impl BjnpClient {
    /// Create a client targeting `addr` on default BJNP print port `8611`.
    pub fn new(addr: Ipv4Addr) -> Self {
        Self::with_port(addr, BJNP_PRINT_PORT)
    }

    /// Create a client targeting `addr:port`.
    pub fn with_port(addr: Ipv4Addr, port: u16) -> Self {
        Self {
            addr,
            port,
            timeout: Duration::from_secs(2),
            retries: 3,
            seq: AtomicU16::new(1),
        }
    }

    /// Override the per-attempt UDP/TCP timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.max(Duration::from_millis(50));
        self
    }

    /// Override the UDP retry count (minimum 1 attempt).
    pub fn with_retries(mut self, retries: usize) -> Self {
        self.retries = retries.max(1);
        self
    }

    /// Target IPv4 address.
    pub fn addr(&self) -> Ipv4Addr {
        self.addr
    }

    /// Target UDP/TCP port.
    pub fn port(&self) -> u16 {
        self.port
    }

    fn next_seq(&self) -> u16 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn target(&self) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(self.addr, self.port))
    }

    /// Send a single UDP BJNP request and validate the matching response.
    fn udp_exchange(
        &self,
        command: BjnpCommand,
        session_id: u16,
        payload: Vec<u8>,
        allow_busy: bool,
    ) -> Result<BjnpPacket, TransportError> {
        let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_read_timeout(Some(self.timeout))?;
        socket.set_write_timeout(Some(self.timeout))?;

        let mut last_err = None;
        let mut rx_buf = vec![0u8; 65535];

        for _ in 0..self.retries {
            let seq_no = self.next_seq();
            let req = BjnpPacket::request(
                BjnpDeviceType::PrintRequest,
                command,
                seq_no,
                session_id,
                payload.clone(),
            )?;
            let wire = req.encode();
            socket.send_to(&wire, self.target())?;

            let attempt_deadline = Instant::now() + self.timeout;
            loop {
                let Some(remaining) = attempt_deadline.checked_duration_since(Instant::now())
                else {
                    last_err = Some(TransportError::Timeout(format!(
                        "UDP BJNP command 0x{:02x} to {} timed out",
                        command as u8,
                        self.target()
                    )));
                    break;
                };
                socket.set_read_timeout(Some(remaining))?;
                match socket.recv_from(&mut rx_buf) {
                    Ok((n, from)) => {
                        if from.ip() != IpAddr::V4(self.addr) {
                            continue;
                        }
                        let resp = match BjnpPacket::decode(&rx_buf[..n]) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        if resp.header.dev_type != BjnpDeviceType::PrintResponse
                            || resp.header.command != command as u8
                            || resp.header.seq_no != seq_no
                        {
                            continue;
                        }
                        if command != BjnpCommand::StartPrintJob
                            && resp.header.session_id != session_id
                        {
                            continue;
                        }
                        if resp.header.status != STATUS_OK {
                            if allow_busy
                                && matches!(resp.header.status, STATUS_BUSY | STATUS_LEGACY_BUSY)
                            {
                                return Ok(resp);
                            }
                            return Err(TransportError::ProtocolStatus {
                                status: resp.header.status,
                                command: command as u8,
                            });
                        }
                        return Ok(resp);
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        last_err = Some(TransportError::Timeout(format!(
                            "UDP BJNP command 0x{:02x} to {} timed out",
                            command as u8,
                            self.target()
                        )));
                        break;
                    }
                    Err(e) => return Err(TransportError::Io(e)),
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            TransportError::Timeout(format!("BJNP UDP request to {} failed", self.target()))
        }))
    }

    /// Unicast `0x0101` (`DISCOVER`) against this client's target.
    pub fn discover_unicast(&self) -> Result<DiscoverReply, TransportError> {
        let resp = self.udp_exchange(BjnpCommand::Discover, 0, Vec::new(), false)?;
        parse_discover_payload(&resp.payload)
    }

    /// Fetch the IEEE 1284 Device ID (`0x0130`).
    pub fn get_device_id(&self) -> Result<DeviceId, TransportError> {
        let resp = self.udp_exchange(BjnpCommand::GetDeviceId, 0, vec![0, 0, 0, 0], false)?;
        DeviceId::parse_length_prefixed(&resp.payload)
    }

    /// Fetch raw printer status (`0x0120`, IVEC XML `GetStatusResponse` on IVEC printers).
    pub fn get_status_raw(&self) -> Result<Vec<u8>, TransportError> {
        let resp = self.udp_exchange(BjnpCommand::GetPrinterStatus, 0, Vec::new(), false)?;
        Ok(resp.payload)
    }

    /// Fetch active print job details (`0x0112`).
    pub fn get_active_job(&self) -> Result<ActiveJobInfo, TransportError> {
        let resp = self.udp_exchange(BjnpCommand::GetJobDetails, 0, Vec::new(), false)?;
        parse_job_details_payload(&resp.payload)
    }

    /// Query BJNPe protocol version (`0x0150`).
    pub fn get_bjnpe_version(&self) -> Result<BjnpeVersion, TransportError> {
        let resp = self.udp_exchange(BjnpCommand::GetBjnpeVersion, 0, Vec::new(), false)?;
        if resp.payload.len() < 4 {
            return Err(TransportError::InvalidPacket(format!(
                "BJNPe version payload too short ({} bytes)",
                resp.payload.len()
            )));
        }
        Ok(BjnpeVersion {
            version: u16::from_be_bytes([resp.payload[0], resp.payload[1]]),
            metadata: [resp.payload[2], resp.payload[3]],
        })
    }

    /// Query BJNPe maximum chunk size (`0x0151`).
    pub fn get_max_chunk_size(&self) -> Result<u32, TransportError> {
        let resp = self.udp_exchange(BjnpCommand::GetMaxDataSize, 0, Vec::new(), false)?;
        if resp.payload.len() < 4 {
            return Err(TransportError::InvalidPacket(format!(
                "BJNPe max chunk payload too short ({} bytes)",
                resp.payload.len()
            )));
        }
        Ok(u32::from_be_bytes([
            resp.payload[0],
            resp.payload[1],
            resp.payload[2],
            resp.payload[3],
        ]))
    }

    /// Probe this printer (unicast discover + Device ID + optional BJNPe capabilities).
    pub fn probe(&self) -> Result<DiscoveredPrinter, TransportError> {
        let disc = self.discover_unicast().ok();
        let device_id = self.get_device_id().ok();
        if disc.is_none() && device_id.is_none() {
            return Err(TransportError::Timeout(format!(
                "no BJNP response from {}",
                self.target()
            )));
        }
        let bjnpe_version = self.get_bjnpe_version().ok();
        let max_chunk_size = if bjnpe_version
            .as_ref()
            .is_some_and(|v| v.version >= 0x0100)
        {
            self.get_max_chunk_size().ok()
        } else {
            None
        };
        Ok(DiscoveredPrinter {
            transport: TransportKind::Bjnp,
            ip: Some(disc.as_ref().map_or(self.addr, |d| d.ipv4)),
            port: Some(self.port),
            mac_address: disc.map(|d| d.mac_address),
            usb_vendor_id: None,
            usb_product_id: None,
            usb_serial: None,
            device_id,
            bjnpe_version,
            max_chunk_size,
        })
    }

    /// Open an exclusive BJNP TCP session (`UDP 0x0110` → `TCP connect` → `BJNPe chunk negotiation`).
    ///
    /// If TCP setup fails after acquiring a `session_id`, this method immediately rolls back by
    /// sending `UDP 0x0111` (`END_PRINT_JOB`) so the printer does not hold a leaked session.
    pub fn open_session(
        &self,
        job: &JobMetadata,
        timeout: Duration,
    ) -> Result<BjnpSession, TransportError> {
        let deadline = Instant::now() + timeout.max(Duration::from_millis(100));
        let mut retry_count: u32 = 0;
        let mut flags: u32 = 0x8000_0000; // Enable Canon job queuing ticket flag

        let session_id = loop {
            let payload = build_start_job_payload(retry_count, flags, job);
            let resp = self.udp_exchange(BjnpCommand::StartPrintJob, 0, payload, true)?;
            if resp.header.status == STATUS_OK {
                if resp.header.session_id == 0 {
                    return Err(TransportError::InvalidPacket(
                        "printer returned session_id=0 for StartPrintJob".to_string(),
                    ));
                }
                break resp.header.session_id;
            }

            // Busy (`0x8502` or `0x8300`): extract ticket if present and retry until deadline.
            if resp.payload.len() >= 4 {
                let ticket = u32::from_be_bytes([
                    resp.payload[0],
                    resp.payload[1],
                    resp.payload[2],
                    resp.payload[3],
                ]);
                if ticket != 0 {
                    flags = ticket;
                }
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(TransportError::PrinterBusy(resp.header.status));
            };
            thread::sleep(remaining.min(Duration::from_secs(1)));
            retry_count = retry_count.saturating_add(1);
        };

        let connect_timeout = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or(Duration::from_millis(250));

        let stream = match TcpStream::connect_timeout(&self.target(), connect_timeout) {
            Ok(s) => s,
            Err(e) => {
                // Roll back acquired UDP session cleanly.
                let _ = self.send_end_job(session_id);
                return Err(TransportError::Io(e));
            }
        };

        if let Err(e) = configure_tcp_stream(&stream, Duration::from_secs(30)) {
            let _ = self.send_end_job(session_id);
            return Err(TransportError::Io(e));
        }

        // Negotiate BJNPe high-throughput chunk size (fallback cleanly to 4 KiB).
        let chunk_size = self
            .get_bjnpe_version()
            .ok()
            .filter(|v| v.version >= 0x0100)
            .and_then(|_| self.get_max_chunk_size().ok())
            .map(|sz| (sz as usize).clamp(LEGACY_CHUNK_SIZE, MAX_NEGOTIATED_CHUNK_SIZE))
            .unwrap_or(LEGACY_CHUNK_SIZE);

        Ok(BjnpSession {
            addr: self.addr,
            port: self.port,
            session_id,
            seq: self.next_seq(),
            stream,
            chunk_size,
            write_timeout: Duration::from_secs(120),
            udp_timeout: self.timeout,
            closed: false,
        })
    }

    fn send_end_job(&self, session_id: u16) -> Result<(), TransportError> {
        let _ = self.udp_exchange(BjnpCommand::EndPrintJob, session_id, Vec::new(), false)?;
        Ok(())
    }

    /// Discover Canon BJNP printers on local IPv4 subnets (subnet broadcast + `224.0.0.1:8611`).
    pub fn discover(timeout: Duration) -> Result<Vec<DiscoveredPrinter>, TransportError> {
        Self::discover_on_port(BJNP_PRINT_PORT, timeout)
    }

    /// Discover Canon BJNP printers on a specific UDP port.
    ///
    /// Matches `canonijnetwork`'s macOS discovery model: binds one UDP socket per non-loopback
    /// IPv4 interface address (required on macOS for directed subnet broadcasts), sets
    /// `SO_BROADCAST` and `IP_MULTICAST_IF`, and probes subnet broadcast, `255.255.255.255`,
    /// and `224.0.0.1`.
    pub fn discover_on_port(
        port: u16,
        timeout: Duration,
    ) -> Result<Vec<DiscoveredPrinter>, TransportError> {
        let mut iface_sockets: Vec<(UdpSocket, Vec<Ipv4Addr>)> = Vec::new();
        let mut seen_locals: HashSet<Ipv4Addr> = HashSet::new();

        if let Ok(ifaces) = if_addrs::get_if_addrs() {
            for iface in ifaces {
                if iface.is_loopback() {
                    continue;
                }
                if let if_addrs::IfAddr::V4(v4) = iface.addr {
                    let local_ip = v4.ip;
                    if local_ip.is_link_local() || !seen_locals.insert(local_ip) {
                        continue;
                    }
                    let Ok(sock) = UdpSocket::bind(SocketAddrV4::new(local_ip, 0)) else {
                        continue;
                    };
                    let _ = sock.set_broadcast(true);
                    let _ = sock.set_nonblocking(true);

                    let mut dests = Vec::new();
                    if let Some(bcast) = v4.broadcast {
                        dests.push(bcast);
                    }
                    if !dests.contains(&Ipv4Addr::BROADCAST) {
                        dests.push(Ipv4Addr::BROADCAST);
                    }
                    dests.push(Ipv4Addr::new(224, 0, 0, 1));
                    iface_sockets.push((sock, dests));
                }
            }
        }

        if iface_sockets.is_empty() {
            let sock = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?;
            sock.set_broadcast(true)?;
            sock.set_nonblocking(true)?;
            iface_sockets.push((
                sock,
                vec![Ipv4Addr::BROADCAST, Ipv4Addr::new(224, 0, 0, 1)],
            ));
        }

        let send_probes = |seq_no: u16| -> Result<(), TransportError> {
            let req = BjnpPacket::request(
                BjnpDeviceType::PrintRequest,
                BjnpCommand::Discover,
                seq_no,
                0,
                Vec::new(),
            )?;
            let wire = req.encode();
            for (sock, dests) in &iface_sockets {
                for dst in dests {
                    let _ = sock.send_to(&wire, SocketAddrV4::new(*dst, port));
                }
            }
            Ok(())
        };

        let start = Instant::now();
        let total_timeout = timeout.max(Duration::from_millis(150));
        let deadline = start + total_timeout;
        let retry_at = start + Duration::from_millis(350);
        let mut retried = false;

        send_probes(1)?;

        let mut found: BTreeMap<Ipv4Addr, DiscoverReply> = BTreeMap::new();
        let mut buf = [0u8; 2048];

        while Instant::now() < deadline {
            let mut got_any = false;
            for (sock, _) in &iface_sockets {
                loop {
                    match sock.recv_from(&mut buf) {
                        Ok((n, from)) => {
                            got_any = true;
                            let IpAddr::V4(src_ip) = from.ip() else {
                                continue;
                            };
                            let Ok(pkt) = BjnpPacket::decode(&buf[..n]) else {
                                continue;
                            };
                            if pkt.header.dev_type != BjnpDeviceType::PrintResponse
                                || pkt.header.command != BjnpCommand::Discover as u8
                                || pkt.header.status != STATUS_OK
                            {
                                continue;
                            }
                            if let Ok(reply) = parse_discover_payload(&pkt.payload) {
                                found.entry(src_ip).or_insert(reply);
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) => return Err(TransportError::Io(e)),
                    }
                }
            }

            if !retried && Instant::now() >= retry_at {
                retried = true;
                let _ = send_probes(2);
            }

            if !got_any {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                thread::sleep(remaining.min(Duration::from_millis(25)));
            }
        }

        let probe_timeout = timeout.min(Duration::from_secs(2));
        let mut printers = Vec::with_capacity(found.len());
        for (ip, disc) in found {
            let client = BjnpClient::with_port(ip, port)
                .with_timeout(probe_timeout)
                .with_retries(2);
            let device_id = client.get_device_id().ok();
            let bjnpe_version = client.get_bjnpe_version().ok();
            let max_chunk_size = if bjnpe_version
                .as_ref()
                .is_some_and(|v| v.version >= 0x0100)
            {
                client.get_max_chunk_size().ok()
            } else {
                None
            };
            printers.push(DiscoveredPrinter {
                transport: TransportKind::Bjnp,
                ip: Some(disc.ipv4),
                port: Some(port),
                mac_address: Some(disc.mac_address),
                usb_vendor_id: None,
                usb_product_id: None,
                usb_serial: None,
                device_id,
                bjnpe_version,
                max_chunk_size,
            });
        }

        Ok(printers)
    }
}

fn configure_tcp_stream(stream: &TcpStream, io_timeout: Duration) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(io_timeout))?;
    stream.set_write_timeout(Some(io_timeout))?;
    Ok(())
}

/// Active BJNP/BJNPe TCP session opened via `BjnpClient::open_session`.
#[derive(Debug)]
pub struct BjnpSession {
    addr: Ipv4Addr,
    port: u16,
    session_id: u16,
    seq: u16,
    stream: TcpStream,
    chunk_size: usize,
    write_timeout: Duration,
    udp_timeout: Duration,
    closed: bool,
}

impl BjnpSession {
    /// Printer-assigned 16-bit session ID.
    pub fn session_id(&self) -> u16 {
        self.session_id
    }

    /// Negotiated maximum chunk size per `0x0121` TCP frame (up to 65536 bytes with BJNPe).
    pub fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// Override the maximum total time spent waiting for backpressure on a single `write_data` call.
    pub fn with_write_timeout(mut self, timeout: Duration) -> Self {
        self.write_timeout = timeout.max(Duration::from_millis(50));
        self
    }

    fn next_seq(&mut self) -> u16 {
        let s = self.seq;
        self.seq = self.seq.wrapping_add(1);
        s
    }

    fn tcp_exchange(
        &mut self,
        command: BjnpCommand,
        payload: &[u8],
    ) -> Result<BjnpPacket, TransportError> {
        if self.closed {
            return Err(TransportError::SessionClosed);
        }
        let seq_no = self.next_seq();
        let payload_len = u32::try_from(payload.len()).map_err(|_| {
            TransportError::InvalidArgument("BJNP TCP chunk exceeds u32::MAX".to_string())
        })?;
        let header = BjnpHeader {
            dev_type: BjnpDeviceType::PrintRequest,
            command: command as u8,
            status: STATUS_OK,
            seq_no,
            session_id: self.session_id,
            payload_len,
        };

        self.stream.write_all(&header.encode())?;
        if !payload.is_empty() {
            self.stream.write_all(payload)?;
        }

        let mut hdr_buf = [0u8; BJNP_HEADER_LEN];
        self.stream.read_exact(&mut hdr_buf)?;
        let resp_hdr = BjnpHeader::decode(&hdr_buf)?;
        let resp_len = resp_hdr.payload_len as usize;
        if resp_len > MAX_RESPONSE_PAYLOAD {
            return Err(TransportError::InvalidPacket(format!(
                "BJNP TCP response payload {resp_len} exceeds safety cap {MAX_RESPONSE_PAYLOAD}"
            )));
        }

        let mut resp_payload = vec![0u8; resp_len];
        if resp_len > 0 {
            self.stream.read_exact(&mut resp_payload)?;
        }

        if resp_hdr.dev_type != BjnpDeviceType::PrintResponse
            || resp_hdr.command != command as u8
            || resp_hdr.seq_no != seq_no
            || resp_hdr.session_id != self.session_id
        {
            return Err(TransportError::InvalidPacket(format!(
                "BJNP TCP response mismatch: expected cmd=0x{:02x} seq={seq_no} sid={}, got cmd=0x{:02x} seq={} sid={}",
                command as u8,
                self.session_id,
                resp_hdr.command,
                resp_hdr.seq_no,
                resp_hdr.session_id
            )));
        }
        if resp_hdr.status != STATUS_OK {
            return Err(TransportError::ProtocolStatus {
                status: resp_hdr.status,
                command: command as u8,
            });
        }

        Ok(BjnpPacket {
            header: resp_hdr,
            payload: resp_payload,
        })
    }

    /// Close the session cleanly (`UDP 0x0111` + TCP shutdown).
    pub fn close_session(mut self) -> Result<(), TransportError> {
        self.close_inner()
    }

    fn close_inner(&mut self) -> Result<(), TransportError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        // Send UDP 0x0111 EndPrintJob before shutting down TCP (matches canonijnetwork sub_100006700).
        let client = BjnpClient::with_port(self.addr, self.port)
            .with_timeout(self.udp_timeout)
            .with_retries(2);
        let res = client.send_end_job(self.session_id);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        res
    }
}

impl PrinterSession for BjnpSession {
    fn write_data(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::SessionClosed);
        }
        if data.is_empty() {
            return Ok(());
        }

        let mut offset = 0;
        let mut stall_deadline: Option<Instant> = None;
        let mut active_chunk = self.chunk_size.max(LEGACY_CHUNK_SIZE);

        while offset < data.len() {
            let end = (offset + active_chunk).min(data.len());
            let chunk = &data[offset..end];
            let resp = self.tcp_exchange(BjnpCommand::PrintData, chunk)?;
            if resp.payload.len() < 4 {
                return Err(TransportError::InvalidPacket(format!(
                    "BJNP PrintData response too short ({} bytes)",
                    resp.payload.len()
                )));
            }
            let accepted = u32::from_be_bytes([
                resp.payload[0],
                resp.payload[1],
                resp.payload[2],
                resp.payload[3],
            ]) as usize;

            if accepted > chunk.len() {
                return Err(TransportError::InvalidPacket(format!(
                    "printer reported accepted={accepted} > chunk_len={}",
                    chunk.len()
                )));
            }

            if accepted == 0 {
                // If a large BJNPe chunk was rejected with accepted=0, step down toward 4 KiB
                // so a partially-occupied printer buffer can still drain without deadlocking.
                if active_chunk > LEGACY_CHUNK_SIZE {
                    active_chunk = (active_chunk / 2).max(LEGACY_CHUNK_SIZE);
                }
                let deadline =
                    *stall_deadline.get_or_insert_with(|| Instant::now() + self.write_timeout);
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(TransportError::Timeout(
                        "printer backpressure stalled PrintData beyond write timeout".to_string(),
                    ));
                };
                thread::sleep(remaining.min(BACKPRESSURE_DELAY));
            } else {
                stall_deadline = None;
                offset += accepted;
            }
        }
        Ok(())
    }

    fn read_status(&mut self) -> Result<Vec<u8>, TransportError> {
        let resp = self.tcp_exchange(BjnpCommand::GetPrinterStatus, &[])?;
        Ok(resp.payload)
    }

    fn abort(&mut self) -> Result<(), TransportError> {
        let _ = self.tcp_exchange(BjnpCommand::SoftReset, &[])?;
        Ok(())
    }

    fn close(mut self: Box<Self>) -> Result<(), TransportError> {
        self.close_inner()
    }
}

impl Drop for BjnpSession {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close_inner();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn should_round_trip_bjnp_packet_and_reject_corrupt_frames() {
        let pkt = BjnpPacket::request(
            BjnpDeviceType::PrintRequest,
            BjnpCommand::GetDeviceId,
            42,
            7,
            vec![1, 2, 3, 4],
        )
        .unwrap();
        let encoded = pkt.encode();
        assert_eq!(encoded.len(), 20);
        assert_eq!(&encoded[0..4], b"BJNP");
        let decoded = BjnpPacket::decode(&encoded).unwrap();
        assert_eq!(decoded, pkt);

        assert!(BjnpPacket::decode(&encoded[..10]).is_err());
        let mut bad_magic = encoded.clone();
        bad_magic[0] = b'X';
        assert!(BjnpPacket::decode(&bad_magic).is_err());
        assert!(BjnpPacket::decode(&encoded[..19]).is_err());
    }

    #[test]
    fn should_encode_utf16be_without_splitting_surrogate_pairs() {
        // 3 bytes remaining can't hold a 4-byte surrogate pair (😀 = U+1F600)
        let encoded = encode_utf16be_fixed::<6>("A😀B");
        let decoded = decode_utf16be_fixed(&encoded);
        assert_eq!(decoded, "A😀");

        let tight = encode_utf16be_fixed::<4>("A😀");
        assert_eq!(decode_utf16be_fixed(&tight), "A");
        assert_eq!(tight[2..4], [0, 0]);
    }

    #[test]
    fn should_run_full_bjnp_session_with_busy_retry_bjnpe_and_backpressure() {
        // Bind loopback UDP + TCP on the same ephemeral port.
        let udp_srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp_srv.local_addr().unwrap().port();
        let tcp_srv = TcpListener::bind(("127.0.0.1", port)).unwrap();
        udp_srv
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();

        let received_data: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let end_job_seen = Arc::new(Mutex::new(false));
        let received_clone = Arc::clone(&received_data);
        let end_clone = Arc::clone(&end_job_seen);

        let udp_handle = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let mut start_attempts = 0u32;
            for _ in 0..10 {
                let Ok((n, from)) = udp_srv.recv_from(&mut buf) else {
                    break;
                };
                let req = BjnpPacket::decode(&buf[..n]).unwrap();
                let (status, sid, payload) = match req.header.command {
                    0x10 => {
                        start_attempts += 1;
                        if start_attempts == 1 {
                            (STATUS_BUSY, 0, 99u32.to_be_bytes().to_vec())
                        } else {
                            (STATUS_OK, 0x0042, 99u32.to_be_bytes().to_vec())
                        }
                    }
                    0x50 => (STATUS_OK, 0, vec![0x01, 0x00, b'x', b'm']),
                    0x51 => (STATUS_OK, 0, 16384u32.to_be_bytes().to_vec()),
                    0x11 => {
                        *end_clone.lock().unwrap() = true;
                        (STATUS_OK, req.header.session_id, Vec::new())
                    }
                    _ => (STATUS_OK, req.header.session_id, Vec::new()),
                };
                let resp = BjnpPacket {
                    header: BjnpHeader {
                        dev_type: BjnpDeviceType::PrintResponse,
                        command: req.header.command,
                        status,
                        seq_no: req.header.seq_no,
                        session_id: sid,
                        payload_len: payload.len() as u32,
                    },
                    payload,
                };
                udp_srv.send_to(&resp.encode(), from).unwrap();
                if req.header.command == 0x11 {
                    break;
                }
            }
        });

        let tcp_handle = thread::spawn(move || {
            let (mut stream, _) = tcp_srv.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut write_calls = 0usize;
            loop {
                let mut hdr_buf = [0u8; BJNP_HEADER_LEN];
                if stream.read_exact(&mut hdr_buf).is_err() {
                    break;
                }
                let req_hdr = BjnpHeader::decode(&hdr_buf).unwrap();
                let mut payload = vec![0u8; req_hdr.payload_len as usize];
                if !payload.is_empty() {
                    stream.read_exact(&mut payload).unwrap();
                }
                let resp_payload = match req_hdr.command {
                    0x21 => {
                        write_calls += 1;
                        if write_calls == 1 {
                            // Simulate printer buffer full (0 bytes accepted -> 40 ms retry)
                            0u32.to_be_bytes().to_vec()
                        } else if write_calls == 2 {
                            // Simulate partial acceptance
                            let take = payload.len() / 2;
                            received_clone
                                .lock()
                                .unwrap()
                                .extend_from_slice(&payload[..take]);
                            (take as u32).to_be_bytes().to_vec()
                        } else {
                            received_clone.lock().unwrap().extend_from_slice(&payload);
                            (payload.len() as u32).to_be_bytes().to_vec()
                        }
                    }
                    0x20 => b"<status>idle</status>".to_vec(),
                    0x31 => Vec::new(),
                    _ => Vec::new(),
                };
                let resp = BjnpPacket {
                    header: BjnpHeader {
                        dev_type: BjnpDeviceType::PrintResponse,
                        command: req_hdr.command,
                        status: STATUS_OK,
                        seq_no: req_hdr.seq_no,
                        session_id: req_hdr.session_id,
                        payload_len: resp_payload.len() as u32,
                    },
                    payload: resp_payload,
                };
                stream.write_all(&resp.encode()).unwrap();
            }
        });

        let client = BjnpClient::with_port(Ipv4Addr::LOCALHOST, port)
            .with_timeout(Duration::from_secs(2))
            .with_retries(2);
        let mut session = client
            .open_session(&JobMetadata::default(), Duration::from_secs(5))
            .expect("session should open after busy retry");

        assert_eq!(session.session_id(), 0x0042);
        assert_eq!(session.chunk_size(), 16384);

        let data = b"hello canon mb5150 world!".to_vec();
        session.write_data(&data).unwrap();
        assert_eq!(*received_data.lock().unwrap(), data);

        let status = session.read_status().unwrap();
        assert_eq!(status, b"<status>idle</status>");

        session.abort().unwrap();
        session.close_session().unwrap();

        udp_handle.join().unwrap();
        tcp_handle.join().unwrap();
        assert!(*end_job_seen.lock().unwrap());
    }

    #[test]
    fn should_rollback_udp_session_when_tcp_connect_fails() {
        let udp_srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp_srv.local_addr().unwrap().port();
        udp_srv
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        // Intentionally do NOT listen on TCP `port` so connect_timeout fails.

        let rolled_back = Arc::new(Mutex::new(false));
        let rb_clone = Arc::clone(&rolled_back);

        let udp_handle = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            for _ in 0..4 {
                let Ok((n, from)) = udp_srv.recv_from(&mut buf) else {
                    break;
                };
                let req = BjnpPacket::decode(&buf[..n]).unwrap();
                let (sid, payload) = match req.header.command {
                    0x10 => (0x0077, 1u32.to_be_bytes().to_vec()),
                    0x11 => {
                        *rb_clone.lock().unwrap() = req.header.session_id == 0x0077;
                        (req.header.session_id, Vec::new())
                    }
                    _ => (req.header.session_id, Vec::new()),
                };
                let resp = BjnpPacket {
                    header: BjnpHeader {
                        dev_type: BjnpDeviceType::PrintResponse,
                        command: req.header.command,
                        status: STATUS_OK,
                        seq_no: req.header.seq_no,
                        session_id: sid,
                        payload_len: payload.len() as u32,
                    },
                    payload,
                };
                udp_srv.send_to(&resp.encode(), from).unwrap();
                if req.header.command == 0x11 {
                    break;
                }
            }
        });

        let client = BjnpClient::with_port(Ipv4Addr::LOCALHOST, port)
            .with_timeout(Duration::from_secs(1))
            .with_retries(1);
        let err = client.open_session(&JobMetadata::default(), Duration::from_secs(2));
        assert!(err.is_err());

        udp_handle.join().unwrap();
        assert!(*rolled_back.lock().unwrap());
    }

    #[test]
    fn should_reject_writes_after_close_and_auto_close_on_drop() {
        let udp_srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp_srv.local_addr().unwrap().port();
        let tcp_srv = TcpListener::bind(("127.0.0.1", port)).unwrap();
        udp_srv
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();

        let end_count = Arc::new(Mutex::new(0u32));
        let end_clone = Arc::clone(&end_count);

        let udp_handle = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            for _ in 0..8 {
                let Ok((n, from)) = udp_srv.recv_from(&mut buf) else {
                    break;
                };
                let req = BjnpPacket::decode(&buf[..n]).unwrap();
                let (sid, payload) = match req.header.command {
                    0x10 => (0x0012, 1u32.to_be_bytes().to_vec()),
                    0x11 => {
                        *end_clone.lock().unwrap() += 1;
                        (req.header.session_id, Vec::new())
                    }
                    _ => (req.header.session_id, Vec::new()),
                };
                let resp = BjnpPacket {
                    header: BjnpHeader {
                        dev_type: BjnpDeviceType::PrintResponse,
                        command: req.header.command,
                        status: STATUS_OK,
                        seq_no: req.header.seq_no,
                        session_id: sid,
                        payload_len: payload.len() as u32,
                    },
                    payload,
                };
                udp_srv.send_to(&resp.encode(), from).unwrap();
                if req.header.command == 0x11 {
                    break;
                }
            }
        });

        let tcp_handle = thread::spawn(move || {
            let (_stream, _) = tcp_srv.accept().unwrap();
        });

        let client = BjnpClient::with_port(Ipv4Addr::LOCALHOST, port)
            .with_timeout(Duration::from_secs(1))
            .with_retries(1);
        {
            let mut session = client
                .open_session(&JobMetadata::default(), Duration::from_secs(2))
                .unwrap();
            // Simulate terminal closed state rejecting later writes
            session.close_inner().unwrap();
            assert!(matches!(
                session.write_data(b"late"),
                Err(TransportError::SessionClosed)
            ));
            // Drop must not send a second EndPrintJob
        }

        udp_handle.join().unwrap();
        tcp_handle.join().unwrap();
        assert_eq!(*end_count.lock().unwrap(), 1);
    }
}
