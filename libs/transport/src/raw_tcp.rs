//! Raw TCP (AppSocket / JetDirect port `9100`) print transport.
//!
//! Verified live against the Canon MAXIFY MB5150 (`10.0.0.208:9100`): accepts full
//! IVEC + PWG Raster and IVEC + BJRaster3 print streams over plain TCP with kernel
//! flow control, avoiding BJNP's 64 KiB chunk deadlock and 160 KiB FIFO pacing.

use crate::{PrinterSession, TransportError};
use std::io::Write;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream};
use std::time::Duration;

/// Standard Raw TCP / AppSocket (JetDirect) print port on Canon MAXIFY network printers.
pub const RAW_TCP_PRINT_PORT: u16 = 9100;

/// Default write timeout for streaming multi-page print data over TCP 9100.
pub const DEFAULT_RAW_TCP_WRITE_TIMEOUT: Duration = Duration::from_secs(120);

/// Chunk size used when writing to the TCP socket so large writes remain responsive.
const STREAM_CHUNK_BYTES: usize = 16 * 1024;

/// Active Raw TCP (`9100`) print session implementing [`PrinterSession`].
#[derive(Debug)]
pub struct RawTcpSession {
    stream: TcpStream,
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
        Ok(Self {
            stream,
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
    pub fn with_write_timeout(self, timeout: Duration) -> Result<Self, TransportError> {
        self.stream
            .set_write_timeout(Some(timeout.max(Duration::from_millis(50))))?;
        Ok(self)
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
        let _ = self.stream.shutdown(Shutdown::Write);
        Ok(())
    }
}

impl PrinterSession for RawTcpSession {
    fn write_data(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::SessionClosed);
        }
        for chunk in data.chunks(STREAM_CHUNK_BYTES) {
            self.stream.write_all(chunk)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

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
        session.close_inner().unwrap();
        assert!(matches!(
            session.write_data(b"late"),
            Err(TransportError::SessionClosed)
        ));
        drop(session);

        let received = server.join().unwrap();
        assert_eq!(received, payload);
    }
}
