//! Raw TCP (AppSocket / JetDirect port `9100`) print transport.
//!
//! Verified live against the Canon MAXIFY MB5150 (`10.0.0.208:9100`): accepts full
//! IVEC + PWG Raster, IVEC + JPEG, and IVEC + BJRaster3 print streams over plain TCP,
//! avoiding BJNP's 64 KiB chunk deadlock and 160 KiB FIFO pacing.
//!
//! Includes self-adapting burst-safe TCP pacing backed by kernel socket telemetry
//! (`TCP_CONNECTION_INFO` on macOS): healthy lossless links run unpaced at full line
//! rate, while links that drop back-to-back frames into legacy 100M/no-SACK printer
//! NICs automatically switch to 1-MSS pacing with send-buffer backpressure (`<= 3 MSS`),
//! eliminating the ~31% retransmit/230 ms RTO collapse.

use crate::{PrinterSession, TransportError};
use std::io::Write;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

/// Standard Raw TCP / AppSocket (JetDirect) print port on Canon MAXIFY network printers.
pub const RAW_TCP_PRINT_PORT: u16 = 9100;

/// Default write timeout for streaming multi-page print data over TCP 9100.
pub const DEFAULT_RAW_TCP_WRITE_TIMEOUT: Duration = Duration::from_secs(120);

/// Chunk size used in unpaced mode when kernel telemetry is unavailable or lossless.
const UNPACED_CHUNK_BYTES: usize = 4 * 1024;

/// High/low watermarks for kernel send-buffer backlog while probing unpaced.
/// Keeps healthy 1-4 ms LAN links fast while bounding worst-case pre-detection
/// backlog to ~16 KiB if a link begins dropping bursts.
const UNPACED_SB_HIGH_WATER: usize = 16 * 1024;
const UNPACED_SB_LOW_WATER: usize = 8 * 1024;

/// Minimum and maximum MSS bounds used when slicing paced 1-MSS writes.
const MIN_PACED_MSS: usize = 536;
const MAX_PACED_MSS: usize = 1460;

/// Adaptive inter-segment spacing bounds once burst-drop pacing engages.
/// Live-verified on Canon MB5150 + Orbi 2.5G->100M (`10.0.0.208:9100`): 3.0 ms with
/// `sb <= 3 * MSS` cut packet loss from 31% to 0.9% and sped upload up 7.7x.
const INITIAL_PACE_INTERVAL: Duration = Duration::from_micros(3_000);
const MIN_PACE_INTERVAL: Duration = Duration::from_micros(2_500);
const MAX_PACE_INTERVAL: Duration = Duration::from_micros(5_000);
const PACE_BACKOFF_STEP: Duration = Duration::from_micros(400);
const PACE_RECOVER_STEP: Duration = Duration::from_micros(200);
const CLEAN_SEGMENTS_BEFORE_RECOVER: u32 = 160;
const SB_POLL_INTERVAL: Duration = Duration::from_micros(500);
const SPIN_TAIL_THRESHOLD: Duration = Duration::from_micros(2_000);

/// Snapshot of kernel TCP socket state relevant to adaptive burst pacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TcpTelemetry {
    pub maxseg: u32,
    pub snd_wnd: u32,
    pub snd_sbbytes: u32,
    pub tx_retransmit_packets: u64,
}

/// Platform-independent adaptive burst-pacing controller.
#[derive(Debug, Clone)]
pub(crate) struct PacingController {
    paced: bool,
    draining_unpaced_backlog: bool,
    last_rexmt_packets: u64,
    pace_interval: Duration,
    clean_paced_segments: u32,
    last_paced_send: Option<Instant>,
}

impl PacingController {
    pub(crate) fn new(initial_rexmt_packets: u64) -> Self {
        Self {
            paced: false,
            draining_unpaced_backlog: false,
            last_rexmt_packets: initial_rexmt_packets,
            pace_interval: INITIAL_PACE_INTERVAL,
            clean_paced_segments: 0,
            last_paced_send: None,
        }
    }

    pub(crate) fn is_paced(&self) -> bool {
        self.paced
    }

    pub(crate) fn pace_interval(&self) -> Duration {
        self.pace_interval
    }

    /// Mark that the pre-detection unpaced send-buffer backlog has drained below the paced
    /// watermark so subsequent retransmits count as paced-mode backoff signals.
    pub(crate) fn mark_backlog_drained(&mut self) {
        self.draining_unpaced_backlog = false;
    }

    /// Update pacing state from the latest kernel telemetry snapshot.
    /// Returns `true` if a new retransmit was observed.
    pub(crate) fn observe(&mut self, info: TcpTelemetry) -> bool {
        if info.tx_retransmit_packets > self.last_rexmt_packets {
            self.last_rexmt_packets = info.tx_retransmit_packets;
            self.clean_paced_segments = 0;
            if !self.paced {
                self.paced = true;
                self.draining_unpaced_backlog = true;
                self.pace_interval = INITIAL_PACE_INTERVAL;
            } else if !self.draining_unpaced_backlog {
                self.pace_interval = (self.pace_interval + PACE_BACKOFF_STEP).min(MAX_PACE_INTERVAL);
            }
            return true;
        }
        false
    }

    /// Record one cleanly written paced segment with no newly observed retransmits.
    pub(crate) fn record_clean_paced_segment(&mut self) {
        if !self.paced {
            return;
        }
        self.clean_paced_segments = self.clean_paced_segments.saturating_add(1);
        if self.clean_paced_segments >= CLEAN_SEGMENTS_BEFORE_RECOVER {
            self.clean_paced_segments = 0;
            self.pace_interval = self
                .pace_interval
                .saturating_sub(PACE_RECOVER_STEP)
                .max(MIN_PACE_INTERVAL);
        }
    }

    /// Effective 1-MSS chunk size derived from socket telemetry.
    pub(crate) fn paced_mss(info: TcpTelemetry) -> usize {
        if info.maxseg == 0 {
            MAX_PACED_MSS
        } else {
            (info.maxseg as usize).clamp(MIN_PACED_MSS, MAX_PACED_MSS)
        }
    }

    /// Maximum allowed bytes already queued in `snd_sbbytes` before writing `chunk_len` bytes
    /// in paced mode so total queued bytes never exceed `3 * mss`.
    pub(crate) fn paced_sb_budget(mss: usize, chunk_len: usize) -> usize {
        (mss * 3).saturating_sub(chunk_len)
    }
}

/// Active Raw TCP (`9100`) print session implementing [`PrinterSession`].
#[derive(Debug)]
pub struct RawTcpSession {
    stream: TcpStream,
    write_timeout: Duration,
    pacing: PacingController,
    started_at: Instant,
    bytes_written: u64,
    sb_waits: u64,
    zero_rwin_waits: u64,
    closed: bool,
}

impl RawTcpSession {
    /// Connect to `addr:port` with bounded connect and write timeouts.
    pub fn connect(
        addr: Ipv4Addr,
        port: u16,
        connect_timeout: Duration,
    ) -> Result<Self, TransportError> {
        let target = SocketAddr::V4(SocketAddrV4::new(addr, port));
        let timeout = connect_timeout.max(Duration::from_millis(100));
        let stream = TcpStream::connect_timeout(&target, timeout)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(DEFAULT_RAW_TCP_WRITE_TIMEOUT))?;
        let initial_rexmt = read_tcp_telemetry(&stream)
            .map(|t| t.tx_retransmit_packets)
            .unwrap_or(0);
        Ok(Self {
            stream,
            write_timeout: DEFAULT_RAW_TCP_WRITE_TIMEOUT,
            pacing: PacingController::new(initial_rexmt),
            started_at: Instant::now(),
            bytes_written: 0,
            sb_waits: 0,
            zero_rwin_waits: 0,
            closed: false,
        })
    }

    /// Connect to `addr` on standard Raw TCP print port `9100`.
    pub fn connect_default(
        addr: Ipv4Addr,
        connect_timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::connect(addr, RAW_TCP_PRINT_PORT, connect_timeout)
    }

    /// Override the socket write timeout.
    pub fn with_write_timeout(mut self, timeout: Duration) -> Result<Self, TransportError> {
        let bounded = timeout.max(Duration::from_millis(50));
        self.stream.set_write_timeout(Some(bounded))?;
        self.write_timeout = bounded;
        Ok(self)
    }

    /// Returns whether burst-safe 1-MSS pacing is currently active on this socket.
    pub fn is_pacing_active(&self) -> bool {
        self.pacing.is_paced()
    }

    /// Flush and gracefully close the TCP write half so the printer finishes the job immediately.
    pub fn close_session(mut self) -> Result<(), TransportError> {
        self.close_inner()
    }

    fn close_inner(&mut self) -> Result<(), TransportError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let _ = self.stream.flush();
        if self.bytes_written >= 64 * 1024 {
            let elapsed = self.started_at.elapsed().as_secs_f64().max(0.001);
            let kib_s = (self.bytes_written as f64) / 1024.0 / elapsed;
            let (rexmt, rwin, sb) = read_tcp_telemetry(&self.stream)
                .map(|t| (t.tx_retransmit_packets, t.snd_wnd, t.snd_sbbytes))
                .unwrap_or((0, 0, 0));
            eprintln!(
                "printmaster: raw_tcp sent={}B elapsed={:.2}s ({:.1} KiB/s) paced={} pace_us={} rexmt={}p sb_waits={} zero_rwin={} rwin={} sb={}",
                self.bytes_written,
                elapsed,
                kib_s,
                self.pacing.is_paced(),
                self.pacing.pace_interval().as_micros(),
                rexmt,
                self.sb_waits,
                self.zero_rwin_waits,
                rwin,
                sb,
            );
        }
        let _ = self.stream.shutdown(Shutdown::Write);
        Ok(())
    }

    fn wait_unpaced_send_buffer(&mut self, deadline: Instant) -> Result<(), TransportError> {
        let Some(mut info) = read_tcp_telemetry(&self.stream) else {
            return Ok(());
        };
        if self.pacing.observe(info) {
            return Ok(());
        }
        if (info.snd_sbbytes as usize) <= UNPACED_SB_HIGH_WATER {
            return Ok(());
        }
        while (info.snd_sbbytes as usize) > UNPACED_SB_LOW_WATER {
            if Instant::now() >= deadline {
                return Err(TransportError::Timeout(
                    "timed out waiting for raw TCP send buffer to drain".to_string(),
                ));
            }
            self.sb_waits += 1;
            if info.snd_wnd == 0 {
                self.zero_rwin_waits += 1;
            }
            thread::sleep(SB_POLL_INTERVAL);
            let Some(next) = read_tcp_telemetry(&self.stream) else {
                return Ok(());
            };
            info = next;
            if self.pacing.observe(info) {
                return Ok(());
            }
        }
        Ok(())
    }

    fn write_paced_slice(&mut self, mut remaining: &[u8]) -> Result<(), TransportError> {
        while !remaining.is_empty() {
            let info = match read_tcp_telemetry(&self.stream) {
                Some(t) => t,
                None => {
                    self.stream.write_all(remaining)?;
                    self.bytes_written += remaining.len() as u64;
                    return Ok(());
                }
            };
            let mss = PacingController::paced_mss(info);
            let chunk_len = remaining.len().min(mss);
            let chunk = &remaining[..chunk_len];
            let sb_budget = PacingController::paced_sb_budget(mss, chunk_len);
            let deadline = Instant::now() + self.write_timeout;

            let mut saw_rexmt = self.pacing.observe(info);
            let mut cur_sb = info.snd_sbbytes as usize;
            let mut cur_rwin = info.snd_wnd;
            while cur_sb > sb_budget {
                if Instant::now() >= deadline {
                    return Err(TransportError::Timeout(
                        "timed out waiting for paced raw TCP send buffer drain".to_string(),
                    ));
                }
                self.sb_waits += 1;
                if cur_rwin == 0 {
                    self.zero_rwin_waits += 1;
                }
                thread::sleep(SB_POLL_INTERVAL);
                let Some(next) = read_tcp_telemetry(&self.stream) else {
                    break;
                };
                if self.pacing.observe(next) {
                    saw_rexmt = true;
                }
                cur_sb = next.snd_sbbytes as usize;
                cur_rwin = next.snd_wnd;
            }
            self.pacing.mark_backlog_drained();

            if !saw_rexmt {
                self.pacing.record_clean_paced_segment();
            }

            if let Some(last) = self.pacing.last_paced_send {
                let target = last + self.pacing.pace_interval();
                sleep_until_precise(target);
            }

            self.stream.write_all(chunk)?;
            self.bytes_written += chunk.len() as u64;
            self.pacing.last_paced_send = Some(Instant::now());
            remaining = &remaining[chunk_len..];
        }
        Ok(())
    }
}

fn sleep_until_precise(target: Instant) {
    loop {
        let now = Instant::now();
        if now >= target {
            break;
        }
        let rem = target.saturating_duration_since(now);
        if rem > SPIN_TAIL_THRESHOLD {
            thread::sleep(rem - Duration::from_micros(1_000));
        } else {
            thread::yield_now();
        }
    }
}

impl PrinterSession for RawTcpSession {
    fn write_data(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::SessionClosed);
        }
        if data.is_empty() {
            return Ok(());
        }
        if self.pacing.is_paced() {
            return self.write_paced_slice(data);
        }

        let mut offset = 0usize;
        while offset < data.len() {
            let deadline = Instant::now() + self.write_timeout;
            self.wait_unpaced_send_buffer(deadline)?;
            if self.pacing.is_paced() {
                return self.write_paced_slice(&data[offset..]);
            }
            let end = (offset + UNPACED_CHUNK_BYTES).min(data.len());
            self.stream.write_all(&data[offset..end])?;
            self.bytes_written += (end - offset) as u64;
            offset = end;
        }
        Ok(())
    }

    fn read_status(&mut self) -> Result<Vec<u8>, TransportError> {
        // Port 9100 is a unidirectional raw stream; status telemetry is queried out-of-band via BJNP UDP 0x0120.
        Ok(Vec::new())
    }

    fn abort(&mut self) -> Result<(), TransportError> {
        if !self.closed {
            self.closed = true;
            let _ = self.stream.shutdown(Shutdown::Both);
        }
        Ok(())
    }

    fn close(mut self: Box<Self>) -> Result<(), TransportError> {
        self.close_inner()
    }
}

impl Drop for RawTcpSession {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close_inner();
        }
    }
}

#[cfg(target_os = "macos")]
mod platform_tcp_info {
    use super::TcpTelemetry;
    use std::ffi::{c_int, c_void};
    use std::mem::{MaybeUninit, size_of};
    use std::net::TcpStream;
    use std::os::fd::AsRawFd;

    const IPPROTO_TCP: c_int = 6;
    const TCP_CONNECTION_INFO: c_int = 0x106;

    /// Exact ABI layout of Apple `<netinet/tcp.h>` `struct tcp_connection_info`.
    #[repr(C)]
    #[allow(dead_code)]
    pub(crate) struct MacOsTcpConnectionInfo {
        pub tcpi_state: u8,
        pub tcpi_snd_wscale: u8,
        pub tcpi_rcv_wscale: u8,
        pub __pad1: u8,
        pub tcpi_options: u32,
        pub tcpi_flags: u32,
        pub tcpi_rto: u32,
        pub tcpi_maxseg: u32,
        pub tcpi_snd_ssthresh: u32,
        pub tcpi_snd_cwnd: u32,
        pub tcpi_snd_wnd: u32,
        pub tcpi_snd_sbbytes: u32,
        pub tcpi_rcv_wnd: u32,
        pub tcpi_rttcur: u32,
        pub tcpi_srtt: u32,
        pub tcpi_rttvar: u32,
        pub tcpi_tfo_bits_and_pad2: u32,
        pub tcpi_txpackets: u64,
        pub tcpi_txbytes: u64,
        pub tcpi_txretransmitbytes: u64,
        pub tcpi_rxpackets: u64,
        pub tcpi_rxbytes: u64,
        pub tcpi_rxoutoforderbytes: u64,
        pub tcpi_txretransmitpackets: u64,
    }

    unsafe extern "C" {
        fn getsockopt(
            socket: c_int,
            level: c_int,
            option_name: c_int,
            option_value: *mut c_void,
            option_len: *mut u32,
        ) -> c_int;
    }

    pub(crate) fn read_tcp_telemetry(stream: &TcpStream) -> Option<TcpTelemetry> {
        let mut info = MaybeUninit::<MacOsTcpConnectionInfo>::zeroed();
        let mut len = size_of::<MacOsTcpConnectionInfo>() as u32;
        // SAFETY: `stream` owns a valid open TCP file descriptor, `info` is properly aligned
        // for `struct tcp_connection_info`, and `len` matches its exact byte size.
        let rc = unsafe {
            getsockopt(
                stream.as_raw_fd(),
                IPPROTO_TCP,
                TCP_CONNECTION_INFO,
                info.as_mut_ptr().cast::<c_void>(),
                &mut len,
            )
        };
        if rc != 0 || (len as usize) < size_of::<MacOsTcpConnectionInfo>() {
            return None;
        }
        // SAFETY: `getsockopt` returned 0 and populated the full struct.
        let populated = unsafe { info.assume_init() };
        Some(TcpTelemetry {
            maxseg: populated.tcpi_maxseg,
            snd_wnd: populated.tcpi_snd_wnd,
            snd_sbbytes: populated.tcpi_snd_sbbytes,
            tx_retransmit_packets: populated.tcpi_txretransmitpackets,
        })
    }
}

#[cfg(target_os = "macos")]
use platform_tcp_info::read_tcp_telemetry;

#[cfg(not(target_os = "macos"))]
fn read_tcp_telemetry(_stream: &TcpStream) -> Option<TcpTelemetry> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    #[test]
    fn should_stream_full_payload_cleanly_over_raw_tcp_and_reject_writes_after_close() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buf = Vec::new();
            sock.read_to_end(&mut buf).unwrap();
            buf
        });

        let payload: Vec<u8> = (0..50_000).map(|i| (i % 251) as u8).collect();
        let mut session =
            RawTcpSession::connect(Ipv4Addr::LOCALHOST, port, Duration::from_secs(2)).unwrap();
        session.write_data(&payload).unwrap();
        assert!(
            !session.is_pacing_active(),
            "healthy loopback link with zero retransmits should stay unpaced"
        );
        session.close_inner().unwrap();
        assert!(matches!(
            session.write_data(b"late"),
            Err(TransportError::SessionClosed)
        ));
        drop(session);

        let received = server.join().unwrap();
        assert_eq!(received, payload);
    }

    #[test]
    fn should_stay_unpaced_when_zero_retransmits_occur() {
        let mut ctrl = PacingController::new(0);
        for sb in [0, 4096, 16_384, 32_768] {
            assert!(!ctrl.observe(TcpTelemetry {
                maxseg: 1460,
                snd_wnd: 65_535,
                snd_sbbytes: sb,
                tx_retransmit_packets: 0,
            }));
            assert!(!ctrl.is_paced());
        }
    }

    #[test]
    fn should_engage_1mss_pacing_backoff_and_recover_cleanly() {
        let mut ctrl = PacingController::new(0);
        // First retransmit engages paced mode at initial 3.0 ms interval.
        assert!(ctrl.observe(TcpTelemetry {
            maxseg: 1460,
            snd_wnd: 65_535,
            snd_sbbytes: 16_384,
            tx_retransmit_packets: 1,
        }));
        assert!(ctrl.is_paced());
        assert_eq!(ctrl.pace_interval(), INITIAL_PACE_INTERVAL);

        // Retransmits while draining the initial unpaced backlog do NOT prematurely escalate pace.
        assert!(ctrl.observe(TcpTelemetry {
            maxseg: 1460,
            snd_wnd: 65_535,
            snd_sbbytes: 8_760,
            tx_retransmit_packets: 2,
        }));
        assert_eq!(ctrl.pace_interval(), INITIAL_PACE_INTERVAL);
        ctrl.mark_backlog_drained();

        // Further paced retransmits back off up to MAX_PACE_INTERVAL.
        for rexmt in 3..=13 {
            assert!(ctrl.observe(TcpTelemetry {
                maxseg: 1460,
                snd_wnd: 65_535,
                snd_sbbytes: 2920,
                tx_retransmit_packets: rexmt,
            }));
        }
        assert_eq!(ctrl.pace_interval(), MAX_PACE_INTERVAL);

        // Sustained clean paced segments gently recover down to MIN_PACE_INTERVAL.
        for _ in 0..(CLEAN_SEGMENTS_BEFORE_RECOVER * 20) {
            ctrl.record_clean_paced_segment();
        }
        assert_eq!(ctrl.pace_interval(), MIN_PACE_INTERVAL);

        // Budget caps queued bytes at 3 * MSS.
        let mss = PacingController::paced_mss(TcpTelemetry {
            maxseg: 1460,
            snd_wnd: 65_535,
            snd_sbbytes: 0,
            tx_retransmit_packets: 0,
        });
        assert_eq!(mss, 1460);
        assert_eq!(PacingController::paced_sb_budget(mss, 1460), 2920);
        assert_eq!(PacingController::paced_sb_budget(mss, 200), 4180);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn should_match_macos_tcp_connection_info_abi_and_read_live_socket() {
        use std::mem::{offset_of, size_of};
        use platform_tcp_info::MacOsTcpConnectionInfo;

        assert_eq!(size_of::<MacOsTcpConnectionInfo>(), 112);
        assert_eq!(offset_of!(MacOsTcpConnectionInfo, tcpi_maxseg), 16);
        assert_eq!(offset_of!(MacOsTcpConnectionInfo, tcpi_snd_sbbytes), 32);
        assert_eq!(offset_of!(MacOsTcpConnectionInfo, tcpi_txpackets), 56);
        assert_eq!(
            offset_of!(MacOsTcpConnectionInfo, tcpi_txretransmitpackets),
            104
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
        });
        let client = TcpStream::connect(addr).unwrap();
        let info = read_tcp_telemetry(&client).expect("TCP_CONNECTION_INFO must succeed on macOS");
        assert!(info.maxseg >= 536);
        assert_eq!(info.tx_retransmit_packets, 0);
        drop(client);
        server.join().unwrap();
    }
}
