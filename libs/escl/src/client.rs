//! Synchronous eSCL v2.5 HTTP client with bounded waits, bounded page reads, and RAII job cleanup.

use crate::{
    EsclError, ScanSettings, ScannedPage, ScannerCapabilities, ScannerStatus,
    build_scan_settings_xml, parse_scanner_capabilities, parse_scanner_status,
    validate_scan_settings,
};
use std::io::Read;
use std::time::{Duration, Instant};
use ureq::Agent;

/// Default HTTP port for Canon MB5150 eSCL v2.5.
pub const ESCL_DEFAULT_PORT: u16 = 80;
/// Default eSCL URL prefix.
pub const ESCL_DEFAULT_ROOT: &str = "/eSCL";
/// Default safety limit on a single scanned page payload (128 MiB).
pub const DEFAULT_MAX_PAGE_BYTES: usize = 128 * 1024 * 1024;
/// Default safety limit on XML metadata responses (`ScannerCapabilities`, `ScannerStatus`).
const MAX_XML_BYTES: usize = 2 * 1024 * 1024;

/// Synchronous eSCL v2.5 client targeting one network scanner.
#[derive(Debug, Clone)]
pub struct EsclClient {
    host: String,
    port: u16,
    root_path: String,
    control_timeout: Duration,
    page_timeout: Duration,
    poll_interval: Duration,
    max_page_bytes: usize,
}

impl EsclClient {
    /// Create a client targeting `http://<host>:80/eSCL`.
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: ESCL_DEFAULT_PORT,
            root_path: ESCL_DEFAULT_ROOT.to_string(),
            control_timeout: Duration::from_secs(5),
            page_timeout: Duration::from_secs(90),
            poll_interval: Duration::from_millis(250),
            max_page_bytes: DEFAULT_MAX_PAGE_BYTES,
        }
    }

    /// Override the HTTP port (default `80`).
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Override the root path (default `"/eSCL"`).
    pub fn with_root_path(mut self, root: impl Into<String>) -> Self {
        let r = root.into();
        self.root_path = if r.starts_with('/') {
            r.trim_end_matches('/').to_string()
        } else {
            format!("/{}", r.trim_end_matches('/'))
        };
        self
    }

    /// Override timeout for metadata / job creation / cancellation HTTP calls.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.control_timeout = timeout.max(Duration::from_millis(100));
        self
    }

    /// Override maximum total time spent waiting for a single scanned page (`NextDocument`).
    pub fn with_page_timeout(mut self, timeout: Duration) -> Self {
        self.page_timeout = timeout.max(Duration::from_millis(200));
        self
    }

    /// Override initial polling delay after `503 Service Unavailable` warm-up/feed responses.
    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval.max(Duration::from_millis(5));
        self
    }

    /// Override safety limit on bytes buffered for a single scanned page.
    pub fn with_max_page_bytes(mut self, bytes: usize) -> Self {
        self.max_page_bytes = bytes.max(1024);
        self
    }

    fn origin(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("http://[{}]:{}", self.host, self.port)
        } else {
            format!("http://{}:{}", self.host, self.port)
        }
    }

    fn endpoint_url(&self, leaf: &str) -> String {
        format!("{}{}/{}", self.origin(), self.root_path, leaf.trim_start_matches('/'))
    }

    fn make_agent(timeout: Duration) -> Agent {
        Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build()
            .into()
    }

    /// Fetch raw `/eSCL/ScannerCapabilities` XML text.
    pub fn get_capabilities_raw(&self) -> Result<String, EsclError> {
        let agent = Self::make_agent(self.control_timeout);
        let url = self.endpoint_url("ScannerCapabilities");
        let resp = agent.get(&url).call().map_err(map_ureq_err)?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(EsclError::UnexpectedStatus {
                status,
                message: format!("GET {url} failed"),
            });
        }
        let bytes = read_bounded_body(resp.into_body().into_reader(), MAX_XML_BYTES)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Fetch and parse `/eSCL/ScannerCapabilities`.
    pub fn get_capabilities(&self) -> Result<ScannerCapabilities, EsclError> {
        let xml = self.get_capabilities_raw()?;
        parse_scanner_capabilities(&xml)
    }

    /// Fetch raw `/eSCL/ScannerStatus` XML text.
    pub fn get_status_raw(&self) -> Result<String, EsclError> {
        let agent = Self::make_agent(self.control_timeout);
        let url = self.endpoint_url("ScannerStatus");
        let resp = agent.get(&url).call().map_err(map_ureq_err)?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(EsclError::UnexpectedStatus {
                status,
                message: format!("GET {url} failed"),
            });
        }
        let bytes = read_bounded_body(resp.into_body().into_reader(), MAX_XML_BYTES)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Fetch and parse `/eSCL/ScannerStatus`.
    pub fn get_status(&self) -> Result<ScannerStatus, EsclError> {
        let xml = self.get_status_raw()?;
        parse_scanner_status(&xml)
    }

    /// Submit `<scan:ScanSettings>` to `POST /eSCL/ScanJobs` and return an RAII `ActiveScanJob`.
    ///
    /// Dropping the returned `ActiveScanJob` before `next_document()` observes `404 Not Found`
    /// automatically sends a best-effort `DELETE <Location>` so the scanner does not stay busy.
    pub fn start_job(&self, settings: &ScanSettings) -> Result<ActiveScanJob, EsclError> {
        let body = build_scan_settings_xml(settings)?;
        let agent = Self::make_agent(self.control_timeout);
        let url = self.endpoint_url("ScanJobs");
        let resp = agent
            .post(&url)
            .header("Content-Type", "text/xml")
            .send(body.as_bytes())
            .map_err(map_ureq_err)?;

        let status = resp.status().as_u16();
        match status {
            201 => {
                let loc = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or(EsclError::MissingLocation)?;
                let job_url = resolve_job_url(&self.origin(), &self.root_path, loc)?;
                Ok(ActiveScanJob {
                    job_url,
                    page_timeout: self.page_timeout,
                    control_timeout: self.control_timeout,
                    poll_interval: self.poll_interval,
                    max_page_bytes: self.max_page_bytes,
                    pages_fetched: 0,
                    completed: false,
                })
            }
            409 => Err(EsclError::ScannerBusy(
                "409 Conflict (settings conflict with hardware or ADF empty)".to_string(),
            )),
            503 => Err(EsclError::ScannerBusy(
                "503 Service Unavailable (scanner busy or warming up)".to_string(),
            )),
            other => Err(EsclError::UnexpectedStatus {
                status: other,
                message: format!("POST {url} failed"),
            }),
        }
    }

    /// Run a complete scan job (optional capabilities + status preflight, job creation, and
    /// draining every available page until `404 Not Found`).
    pub fn scan_all(
        &self,
        settings: &ScanSettings,
        preflight: bool,
    ) -> Result<Vec<ScannedPage>, EsclError> {
        if preflight {
            let caps = self.get_capabilities()?;
            validate_scan_settings(settings, Some(&caps))?;
            let status = self.get_status()?;
            if !status.is_idle() {
                return Err(EsclError::ScannerBusy(format!(
                    "scanner state is {} (expected Idle)",
                    status.state
                )));
            }
            if settings.source.is_adf() && status.is_adf_empty() {
                return Err(EsclError::AdfEmpty(
                    status
                        .adf_state
                        .unwrap_or_else(|| "ScannerAdfEmpty".to_string()),
                ));
            }
        }

        let mut job = self.start_job(settings)?;
        let mut pages = Vec::new();
        while let Some(page) = job.next_document()? {
            pages.push(page);
        }
        if pages.is_empty() && settings.source.is_adf() {
            return Err(EsclError::AdfEmpty(
                "ADF job completed with 0 pages".to_string(),
            ));
        }
        Ok(pages)
    }
}

/// Handle to a live eSCL scan job created by `POST /eSCL/ScanJobs`.
///
/// Implements RAII cleanup: if dropped before reaching natural completion (`404 Not Found`) or
/// explicit [`ActiveScanJob::cancel`], sends a best-effort `DELETE` to the job URI.
#[derive(Debug)]
pub struct ActiveScanJob {
    job_url: String,
    page_timeout: Duration,
    control_timeout: Duration,
    poll_interval: Duration,
    max_page_bytes: usize,
    pages_fetched: u32,
    completed: bool,
}

impl ActiveScanJob {
    /// Resolved absolute job URL returned in the scanner's `Location` header.
    pub fn job_url(&self) -> &str {
        &self.job_url
    }

    /// Number of pages already transferred from this job.
    pub fn pages_fetched(&self) -> u32 {
        self.pages_fetched
    }

    /// Fetch the next page from `GET <job_url>/NextDocument`.
    ///
    /// - Returns `Ok(Some(ScannedPage))` on `200 OK`.
    /// - Returns `Ok(None)` and marks the job complete on `404 Not Found`.
    /// - Retries `503 Service Unavailable` with bounded backoff until `page_timeout`.
    pub fn next_document(&mut self) -> Result<Option<ScannedPage>, EsclError> {
        if self.completed {
            return Ok(None);
        }

        let next_url = format!("{}/NextDocument", self.job_url.trim_end_matches('/'));
        let deadline = Instant::now() + self.page_timeout;
        let mut backoff = self.poll_interval;

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(EsclError::Timeout(format!(
                    "timed out waiting for {next_url} after {:?}",
                    self.page_timeout
                )));
            }

            let agent = EsclClient::make_agent(remaining);
            let resp = agent.get(&next_url).call().map_err(map_ureq_err)?;
            let status = resp.status().as_u16();
            match status {
                200 => {
                    let content_type = resp
                        .headers()
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("application/octet-stream")
                        .to_string();
                    let bytes =
                        read_bounded_body(resp.into_body().into_reader(), self.max_page_bytes)?;
                    if bytes.is_empty() {
                        return Err(EsclError::ScannerBusy(
                            "scanner returned 0 bytes on NextDocument (job canceled at device or no document detected)"
                                .to_string(),
                        ));
                    }
                    self.pages_fetched += 1;
                    return Ok(Some(ScannedPage {
                        page_number: self.pages_fetched,
                        content_type,
                        bytes,
                    }));
                }
                404 => {
                    self.completed = true;
                    return Ok(None);
                }
                503 => {
                    let sleep_for = backoff.min(deadline.saturating_duration_since(Instant::now()));
                    if sleep_for.is_zero() {
                        return Err(EsclError::Timeout(format!(
                            "scanner stayed 503 Service Unavailable at {next_url}"
                        )));
                    }
                    std::thread::sleep(sleep_for);
                    backoff = (backoff * 2).min(Duration::from_secs(1));
                }
                other => {
                    return Err(EsclError::UnexpectedStatus {
                        status: other,
                        message: format!("GET {next_url} failed"),
                    });
                }
            }
        }
    }

    /// Explicitly cancel the scan job via `DELETE <job_url>`.
    pub fn cancel(mut self) -> Result<(), EsclError> {
        let res = self.send_delete();
        self.completed = true;
        res
    }

    fn send_delete(&self) -> Result<(), EsclError> {
        let agent = EsclClient::make_agent(self.control_timeout);
        let resp = agent.delete(&self.job_url).call().map_err(map_ureq_err)?;
        let status = resp.status().as_u16();
        if matches!(status, 200 | 202 | 204 | 404) {
            Ok(())
        } else {
            Err(EsclError::UnexpectedStatus {
                status,
                message: format!("DELETE {} failed", self.job_url),
            })
        }
    }
}

impl Drop for ActiveScanJob {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.send_delete();
            self.completed = true;
        }
    }
}

/// Normalize an eSCL `Location` header into a full HTTP URL.
fn resolve_job_url(origin: &str, root_path: &str, location: &str) -> Result<String, EsclError> {
    let trimmed = location.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(EsclError::MissingLocation);
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Ok(trimmed.to_string())
    } else if trimmed.starts_with('/') {
        Ok(format!("{origin}{trimmed}"))
    } else {
        Ok(format!("{origin}{root_path}/ScanJobs/{trimmed}"))
    }
}

/// Read up to `limit` bytes from `reader`; fails with `ResponseTooLarge` if even 1 extra byte exists.
fn read_bounded_body<R: Read>(reader: R, limit: usize) -> Result<Vec<u8>, EsclError> {
    let mut buf = Vec::new();
    let mut limited = reader.take((limit as u64).saturating_add(1));
    limited.read_to_end(&mut buf)?;
    if buf.len() > limit {
        return Err(EsclError::ResponseTooLarge { limit });
    }
    Ok(buf)
}

fn map_ureq_err(err: ureq::Error) -> EsclError {
    match err {
        ureq::Error::Timeout(kind) => EsclError::Timeout(format!("{kind:?}")),
        other => EsclError::Http(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScanSource;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::thread;

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String, Vec<u8>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        reader.read_line(&mut req_line).unwrap();
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();

        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        let mut body = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        (method, path, body)
    }

    #[test]
    fn should_scan_multipage_adf_with_503_warmup_retry_and_chunked_transfer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let saw_delete = Arc::new(AtomicBool::new(false));
        let saw_delete_srv = Arc::clone(&saw_delete);

        let srv = thread::spawn(move || {
            let mut next_doc_calls = 0usize;
            // Expect: POST /eSCL/ScanJobs + 4 GET /eSCL/ScanJobs/42/NextDocument (503, 200, 200, 404).
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let (method, path, body) = read_http_request(&mut stream);
                match (method.as_str(), path.as_str()) {
                    ("POST", "/eSCL/ScanJobs") => {
                        let xml = String::from_utf8(body).unwrap();
                        assert!(xml.contains("<pwg:InputSource>Feeder</pwg:InputSource>"));
                        assert!(xml.contains("<scan:Duplex>true</scan:Duplex>"));
                        stream
                            .write_all(
                                b"HTTP/1.1 201 Created\r\nLocation: /eSCL/ScanJobs/42\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .unwrap();
                    }
                    ("GET", "/eSCL/ScanJobs/42/NextDocument") => {
                        next_doc_calls += 1;
                        match next_doc_calls {
                            1 => {
                                stream
                                    .write_all(
                                        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                    )
                                    .unwrap();
                            }
                            2 => {
                                // Chunked JPEG page 1.
                                stream
                                    .write_all(
                                        b"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nPAGE1\r\n4\r\nDATA\r\n0\r\n\r\n",
                                    )
                                    .unwrap();
                            }
                            3 => {
                                // Content-Length JPEG page 2.
                                stream
                                    .write_all(
                                        b"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: 9\r\nConnection: close\r\n\r\nPAGE2DATA",
                                    )
                                    .unwrap();
                            }
                            _ => {
                                stream
                                    .write_all(
                                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                    )
                                    .unwrap();
                            }
                        }
                    }
                    ("DELETE", _) => {
                        saw_delete_srv.store(true, Ordering::SeqCst);
                        stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .unwrap();
                    }
                    other => panic!("unexpected HTTP request: {other:?}"),
                }
            }
        });

        let client = EsclClient::new("127.0.0.1")
            .with_port(port)
            .with_poll_interval(Duration::from_millis(10))
            .with_page_timeout(Duration::from_secs(5));
        let settings = ScanSettings::default_for_source(ScanSource::AdfDuplex);
        let pages = client.scan_all(&settings, false).unwrap();

        srv.join().unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].page_number, 1);
        assert_eq!(pages[0].content_type, "image/jpeg");
        assert_eq!(pages[0].bytes, b"PAGE1DATA");
        assert_eq!(pages[1].page_number, 2);
        assert_eq!(pages[1].bytes, b"PAGE2DATA");
        assert!(
            !saw_delete.load(Ordering::SeqCst),
            "clean 404 completion must not send redundant DELETE"
        );
    }

    #[test]
    fn should_send_delete_automatically_when_active_job_is_dropped_early() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let deleted = Arc::new(AtomicBool::new(false));
        let deleted_srv = Arc::clone(&deleted);

        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let (method, path, _) = read_http_request(&mut stream);
                match (method.as_str(), path.as_str()) {
                    ("POST", "/eSCL/ScanJobs") => {
                        let loc = format!("http://127.0.0.1:{port}/eSCL/ScanJobs/99/");
                        let resp = format!(
                            "HTTP/1.1 201 Created\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        stream.write_all(resp.as_bytes()).unwrap();
                    }
                    ("DELETE", "/eSCL/ScanJobs/99") => {
                        deleted_srv.store(true, Ordering::SeqCst);
                        stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .unwrap();
                    }
                    other => panic!("unexpected HTTP request: {other:?}"),
                }
            }
        });

        let client = EsclClient::new("127.0.0.1").with_port(port);
        {
            let job = client
                .start_job(&ScanSettings::default_for_source(ScanSource::Platen))
                .unwrap();
            assert_eq!(job.job_url(), format!("http://127.0.0.1:{port}/eSCL/ScanJobs/99"));
            // Drop job here without fetching NextDocument -> Drop must issue DELETE!
        }

        srv.join().unwrap();
        assert!(deleted.load(Ordering::SeqCst));
    }

    #[test]
    fn should_reject_adf_scan_when_preflight_reports_empty_feeder() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let post_count = Arc::new(AtomicUsize::new(0));
        let post_count_srv = Arc::clone(&post_count);

        let srv = thread::spawn(move || {
            let caps_xml = r#"<?xml version="1.0" encoding="UTF-8"?><scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm"><pwg:Version>2.5</pwg:Version><scan:Adf><scan:AdfSimplexInputCaps><scan:MinWidth>1</scan:MinWidth><scan:MaxWidth>2550</scan:MaxWidth><scan:MinHeight>1</scan:MinHeight><scan:MaxHeight>4200</scan:MaxHeight><scan:SettingProfiles><scan:SettingProfile><scan:ColorModes><scan:ColorMode>RGB24</scan:ColorMode></scan:ColorModes><scan:DocumentFormats><pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat></scan:DocumentFormats><scan:SupportedResolutions><scan:DiscreteResolutions><scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution></scan:DiscreteResolutions></scan:SupportedResolutions></scan:SettingProfile></scan:SettingProfiles></scan:AdfSimplexInputCaps></scan:Adf></scan:ScannerCapabilities>"#;
            let status_xml = r#"<?xml version="1.0" encoding="UTF-8"?><scan:ScannerStatus xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm"><pwg:Version>2.5</pwg:Version><pwg:State>Idle</pwg:State><scan:AdfState>ScannerAdfEmpty</scan:AdfState></scan:ScannerStatus>"#;

            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let (method, path, _) = read_http_request(&mut stream);
                match (method.as_str(), path.as_str()) {
                    ("GET", "/eSCL/ScannerCapabilities") => {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{caps_xml}",
                            caps_xml.len()
                        );
                        stream.write_all(resp.as_bytes()).unwrap();
                    }
                    ("GET", "/eSCL/ScannerStatus") => {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{status_xml}",
                            status_xml.len()
                        );
                        stream.write_all(resp.as_bytes()).unwrap();
                    }
                    ("POST", _) => {
                        post_count_srv.fetch_add(1, Ordering::SeqCst);
                    }
                    other => panic!("unexpected request: {other:?}"),
                }
            }
        });

        let client = EsclClient::new("127.0.0.1").with_port(port);
        let settings = ScanSettings::default_for_source(ScanSource::AdfSimplex);
        let err = client.scan_all(&settings, true).unwrap_err();
        srv.join().unwrap();

        assert!(matches!(err, EsclError::AdfEmpty(_)));
        assert_eq!(post_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn should_enforce_max_page_bytes_without_silent_truncation() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = thread::spawn(move || {
            // POST -> 201, GET NextDocument -> 2048 bytes (exceeds 1024 cap), DELETE on Drop.
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let (method, path, _) = read_http_request(&mut stream);
                match (method.as_str(), path.as_str()) {
                    ("POST", "/eSCL/ScanJobs") => {
                        stream
                            .write_all(
                                b"HTTP/1.1 201 Created\r\nLocation: /eSCL/ScanJobs/5\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .unwrap();
                    }
                    ("GET", "/eSCL/ScanJobs/5/NextDocument") => {
                        let body = vec![0xABu8; 2048];
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        stream.write_all(hdr.as_bytes()).unwrap();
                        stream.write_all(&body).unwrap();
                    }
                    ("DELETE", "/eSCL/ScanJobs/5") => {
                        stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .unwrap();
                    }
                    other => panic!("unexpected request: {other:?}"),
                }
            }
        });

        let client = EsclClient::new("127.0.0.1")
            .with_port(port)
            .with_max_page_bytes(1024);
        let err = client
            .scan_all(&ScanSettings::default_for_source(ScanSource::Platen), false)
            .unwrap_err();
        srv.join().unwrap();

        assert!(matches!(err, EsclError::ResponseTooLarge { limit: 1024 }));
    }
}
