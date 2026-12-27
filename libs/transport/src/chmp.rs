//! Canon HTTP Management Protocol (CHMP) client.
//!
//! Verified live against the Canon MAXIFY MB5150 (`/canon/ij/command2/port1`, `X-CHMP-Version: 1.0.0`).
//! Uses a single HTTP/1.1 Keep-Alive connection: `POST` writes the IVEC XML command
//! (`Content-Type: application/octet-stream`), and the immediate `GET` reads the chunked XML reply.

use crate::TransportError;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;

/// Default HTTP port for Canon CHMP.
pub const CHMP_DEFAULT_PORT: u16 = 80;
/// Default print/maintenance/device IVEC endpoint path on MAXIFY/PIXMA printers.
pub const CHMP_PRINT_PATH: &str = "/canon/ij/command2/port1";
/// Required CHMP protocol version header value.
pub const CHMP_VERSION: &str = "1.0.0";
/// Safety cap on HTTP header size (16 KiB).
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Safety cap on CHMP XML response body size (4 MiB).
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Client for exchanging IVEC XML requests over Canon CHMP HTTP.
#[derive(Debug, Clone)]
pub struct ChmpClient {
    addr: IpAddr,
    port: u16,
    path: String,
    timeout: Duration,
}

impl ChmpClient {
    /// Create a CHMP client targeting `addr:80/canon/ij/command2/port1`.
    pub fn new(addr: IpAddr) -> Self {
        Self {
            addr,
            port: CHMP_DEFAULT_PORT,
            path: CHMP_PRINT_PATH.to_string(),
            timeout: Duration::from_secs(5),
        }
    }

    /// Override the HTTP port.
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Override the CHMP endpoint path.
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }

    /// Override the connect/read/write timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.max(Duration::from_millis(100));
        self
    }

    /// Execute one IVEC XML request (`POST` + `GET`) and return the raw XML response bytes.
    pub fn exchange(&self, ivec_xml: &[u8]) -> Result<Vec<u8>, TransportError> {
        if ivec_xml.is_empty() {
            return Err(TransportError::InvalidArgument(
                "CHMP request body cannot be empty".to_string(),
            ));
        }

        let target = SocketAddr::new(self.addr, self.port);
        let stream = TcpStream::connect_timeout(&target, self.timeout).map_err(|e| {
            if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
                TransportError::Timeout(format!("CHMP connect to {target} timed out"))
            } else {
                TransportError::Io(e)
            }
        })?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;

        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);

        // Step 1: POST IVEC XML command.
        let post_hdr = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/octet-stream\r\nX-CHMP-Version: {}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            self.path,
            self.addr,
            CHMP_VERSION,
            ivec_xml.len()
        );
        writer.write_all(post_hdr.as_bytes())?;
        writer.write_all(ivec_xml)?;
        writer.flush()?;

        let post_resp = read_http_headers(&mut reader)?;
        if post_resp.status != 200 {
            return Err(TransportError::HttpStatus {
                status: post_resp.status,
                message: post_resp.reason,
            });
        }
        // Drain any explicit POST response body if the server sent one (MB5150 sends empty body).
        if let Some(len) = post_resp.content_length {
            if len > 0 {
                let mut discard = vec![0u8; len.min(MAX_BODY_BYTES)];
                reader.read_exact(&mut discard)?;
            }
        }

        // Step 2: GET IVEC XML response on the same keep-alive connection.
        let get_hdr = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nX-CHMP-Version: {}\r\nConnection: close\r\n\r\n",
            self.path, self.addr, CHMP_VERSION
        );
        writer.write_all(get_hdr.as_bytes())?;
        writer.flush()?;

        let get_resp = read_http_headers(&mut reader)?;
        if get_resp.status != 200 {
            return Err(TransportError::HttpStatus {
                status: get_resp.status,
                message: get_resp.reason,
            });
        }

        if get_resp.chunked {
            read_chunked_body(&mut reader)
        } else if let Some(len) = get_resp.content_length {
            if len > MAX_BODY_BYTES {
                return Err(TransportError::InvalidPacket(format!(
                    "CHMP Content-Length {len} exceeds safety cap {MAX_BODY_BYTES}"
                )));
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body)?;
            Ok(body)
        } else {
            let mut body = Vec::new();
            let mut limited = reader.take((MAX_BODY_BYTES + 1) as u64);
            limited.read_to_end(&mut body)?;
            if body.len() > MAX_BODY_BYTES {
                return Err(TransportError::InvalidPacket(format!(
                    "CHMP response exceeded safety cap {MAX_BODY_BYTES}"
                )));
            }
            Ok(body)
        }
    }
}

struct HttpResponseHead {
    status: u16,
    reason: String,
    chunked: bool,
    content_length: Option<usize>,
}

fn read_http_headers<R: BufRead>(reader: &mut R) -> Result<HttpResponseHead, TransportError> {
    let mut total_read = 0usize;
    let mut status_line = String::new();
    let n = reader.read_line(&mut status_line).map_err(map_timeout)?;
    if n == 0 {
        return Err(TransportError::InvalidPacket(
            "unexpected EOF reading HTTP status line".to_string(),
        ));
    }
    total_read += n;

    let mut parts = status_line.trim_end_matches(['\r', '\n']).splitn(3, ' ');
    let _version = parts.next().ok_or_else(|| {
        TransportError::InvalidPacket(format!("malformed HTTP status line: {status_line:?}"))
    })?;
    let status_str = parts.next().ok_or_else(|| {
        TransportError::InvalidPacket(format!("missing HTTP status code: {status_line:?}"))
    })?;
    let status: u16 = status_str.parse().map_err(|_| {
        TransportError::InvalidPacket(format!("invalid HTTP status code: {status_str:?}"))
    })?;
    let reason = parts.next().unwrap_or("").to_string();

    let mut chunked = false;
    let mut content_length = None;

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(map_timeout)?;
        if n == 0 {
            return Err(TransportError::InvalidPacket(
                "unexpected EOF inside HTTP headers".to_string(),
            ));
        }
        total_read += n;
        if total_read > MAX_HEADER_BYTES {
            return Err(TransportError::InvalidPacket(
                "HTTP response headers exceeded 16 KiB limit".to_string(),
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            let val = val.trim();
            if name.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                if let Ok(len) = val.parse::<usize>() {
                    content_length = Some(len);
                }
            }
        }
    }

    Ok(HttpResponseHead {
        status,
        reason,
        chunked,
        content_length,
    })
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, TransportError> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        let n = reader.read_line(&mut size_line).map_err(map_timeout)?;
        if n == 0 {
            return Err(TransportError::InvalidPacket(
                "unexpected EOF in chunked body".to_string(),
            ));
        }
        let hex = size_line
            .trim_end_matches(['\r', '\n'])
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_len = usize::from_str_radix(hex, 16).map_err(|_| {
            TransportError::InvalidPacket(format!("invalid HTTP chunk size {hex:?}"))
        })?;
        if chunk_len == 0 {
            // Consume trailing CRLF/trailers until blank line.
            loop {
                let mut trailer = String::new();
                let tn = reader.read_line(&mut trailer).map_err(map_timeout)?;
                if tn == 0 || trailer.trim_end_matches(['\r', '\n']).is_empty() {
                    break;
                }
            }
            break;
        }
        if out.len() + chunk_len > MAX_BODY_BYTES {
            return Err(TransportError::InvalidPacket(format!(
                "chunked body exceeds safety cap {MAX_BODY_BYTES}"
            )));
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        reader.read_exact(&mut out[start..]).map_err(map_timeout)?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).map_err(map_timeout)?;
    }
    Ok(out)
}

fn map_timeout(e: io::Error) -> TransportError {
    if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
        TransportError::Timeout(format!("CHMP I/O timed out: {e}"))
    } else {
        TransportError::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;

    #[test]
    fn should_exchange_post_and_chunked_get_over_single_chmp_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());

            // Read POST headers + body
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            assert!(req_line.starts_with("POST /canon/ij/command2/port1 HTTP/1.1"));

            let mut content_len = 0usize;
            let mut saw_chmp = false;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("content-length:") {
                    content_len = line.split_once(':').unwrap().1.trim().parse().unwrap();
                }
                if line.to_ascii_lowercase().starts_with("x-chmp-version:") {
                    saw_chmp = true;
                }
            }
            assert!(saw_chmp);
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(body, b"<cmd>GetCapability</cmd>");

            // Reply 200 OK with no Content-Length (matching live KS_HTTP/1.0 behavior)
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nServer: KS_HTTP/1.0\r\nConnection: Keep-Alive\r\nX-CHMP-Version: 1.0.0\r\n\r\n",
                )
                .unwrap();

            // Read GET headers on same socket
            let mut get_line = String::new();
            reader.read_line(&mut get_line).unwrap();
            assert!(get_line.starts_with("GET /canon/ij/command2/port1 HTTP/1.1"));
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }

            // Reply with 2 chunks
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX-CHMP-Version: 1.0.0\r\n\r\n5\r\n<cmd>\r\n6\r\n</cmd>\r\n0\r\n\r\n",
                )
                .unwrap();
        });

        let client = ChmpClient::new(IpAddr::V4(Ipv4Addr::LOCALHOST))
            .with_port(port)
            .with_timeout(Duration::from_secs(3));
        let resp = client.exchange(b"<cmd>GetCapability</cmd>").unwrap();
        assert_eq!(resp, b"<cmd></cmd>");
        srv.join().unwrap();
    }

    #[test]
    fn should_return_http_status_error_on_406() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            stream
                .write_all(b"HTTP/1.1 406 Not Acceptable\r\nConnection: close\r\n\r\n")
                .unwrap();
        });

        let client = ChmpClient::new(IpAddr::V4(Ipv4Addr::LOCALHOST))
            .with_port(port)
            .with_timeout(Duration::from_secs(2));
        let err = client.exchange(b"<cmd/>").unwrap_err();
        assert!(matches!(err, TransportError::HttpStatus { status: 406, .. }));
        srv.join().unwrap();
    }
}
