# `printmaster-transport` Specification

## Purpose

Provide reliable, bounded-timeout communication with Canon MAXIFY/PIXMA printers over:
1. **BJNP / BJNP2 / BJNPe** (UDP `8611` discovery/status/session control + TCP `8611` high-throughput job streaming up to 64 KiB/chunk).
2. **CHMP HTTP** (`POST` + `GET` half-duplex IVEC XML exchange over `/canon/ij/command2/port1` with `X-CHMP-Version: 1.0.0`).
3. **USB Printer Class** (`0x07/0x01`, Canon VID `0x04A9`, bidirectional alt setting `0x02`, IEEE 1284 control requests, 32 KiB bulk transfers).

All network and USB operations enforce explicit timeouts and bounded retries; no call may block indefinitely.

## Public API

### Core Types & Traits
- `TransportError`: structured error enum (`Io`, `Timeout`, `InvalidPacket`, `ProtocolStatus`, `PrinterBusy`, `SessionClosed`, `HttpStatus`, `Usb`, `InvalidArgument`).
- `DeviceId`: parsed IEEE 1284 Device ID (`raw: String`, `fields: BTreeMap<String, String>`) with accessors (`manufacturer()`, `model()`, `description()`, `command_sets()`, `soj_protocols()`, `firmware_version()`, `sta_byte()`, `supports_bjnpe()`, `supports_ivec()`, `supports_chmp()`).
- `DiscoveredPrinter`: unified discovery result (`transport`, `address`, `port`, `mac_address`, `device_id`, `bjnpe_version`, `max_chunk_size`).
- `JobMetadata`: `{ host: String, user: String, title: String }` (UTF-16BE encoded into fixed BJNP fields without splitting surrogate pairs or overflowing buffers).
- `PrinterSession` trait:
  - `write_data(&mut self, data: &[u8]) -> Result<(), TransportError>`
  - `read_status(&mut self) -> Result<Vec<u8>, TransportError>`
  - `abort(&mut self) -> Result<(), TransportError>`
  - `close(self: Box<Self>) -> Result<(), TransportError>`

### BJNP Module (`bjnp`)
- `BjnpHeader`, `BjnpCommand`, `BjnpDeviceType`, `BjnpPacket` (wire encode/decode with strict validation).
- `BjnpClient`: stateless UDP client targeting `(IpAddr, u16)` (default port `8611`) with configurable per-attempt timeout & retries:
  - `discover(timeout: Duration) -> Result<Vec<DiscoveredPrinter>, TransportError>` (interface subnet broadcasts + `224.0.0.1:8611`, deduplicated by IP/MAC, enriched with `0x0130` Device ID and `0x0150`/`0x0151` BJNPe info).
  - `probe_host(ip: Ipv4Addr, port: u16, timeout: Duration) -> Result<DiscoveredPrinter, TransportError>`
  - `get_device_id(&self) -> Result<DeviceId, TransportError>` (`0x0130`)
  - `get_status_raw(&self) -> Result<Vec<u8>, TransportError>` (`0x0120`)
  - `get_active_job(&self) -> Result<ActiveJobInfo, TransportError>` (`0x0112`)
  - `get_bjnpe_version(&self) -> Result<BjnpeVersion, TransportError>` (`0x0150`)
  - `get_max_chunk_size(&self) -> Result<u32, TransportError>` (`0x0151`)
  - `open_session(&self, job: &JobMetadata, timeout: Duration) -> Result<BjnpSession, TransportError>`
- `BjnpSession`:
  - Opens UDP `0x0110` (retrying `0x8502` busy up to deadline), connects TCP `8611` (`TCP_NODELAY`), negotiates BJNPe chunk size (up to 65536 B, falling back to 4096 B).
  - Streams via `0x0121` honoring `bytes_accepted` partial writes and 40 ms backpressure waits with overall write deadline.
  - `Drop` ensures UDP `0x0111` close is attempted if not explicitly closed.

### Raw TCP Module (`raw_tcp`)
- `RawTcpSession`: AppSocket / JetDirect TCP port `9100` streaming session (`connect`, `connect_default`, `with_write_timeout`, `is_pacing_active`, `close_session`, `PrinterSession`):
  - Runs unpaced at full line rate on lossless links, with a bounded send-buffer watermark and explicit write timeouts.
  - On macOS (`TCP_CONNECTION_INFO`), automatically switches to adaptive 1-MSS (`<= 1460 B`) pacing (`2.5..5.0 ms`) with `sb <= 3 * MSS` backpressure as soon as TCP retransmissions are observed, eliminating 230 ms RTO collapse on legacy no-SACK 100M printer NICs.

### CHMP Module (`chmp`)
- `ChmpClient`: targeting `(IpAddr, u16)` (default port `80`, path `/canon/ij/command2/port1`):
  - `exchange(&self, ivec_xml: &[u8]) -> Result<Vec<u8>, TransportError>` (`POST` `application/octet-stream` + `X-CHMP-Version: 1.0.0`, followed by `GET` with chunked transfer decoding, bounded timeout).

### USB Module (`usb`)
- `UsbPrinterInfo`, `UsbPrinter`:
  - `discover_canon_printers() -> Result<Vec<UsbPrinterInfo>, TransportError>` (filters VID `0x04A9`, Printer Class `0x07/0x01`).
  - `open(info) -> Result<UsbPrinter, TransportError>` (claims Printer Class interface, selects bidirectional alt setting `0x02`).
  - `get_device_id()`, `get_port_status()`, `soft_reset()`, `write_bulk()`, `read_bulk()` (32 KiB buffer).

## Dependencies
- `if-addrs`, `nusb`, `serde`, `thiserror`.
