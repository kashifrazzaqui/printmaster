//! Error types for `printmaster-escl`.

use thiserror::Error;

/// Errors returned by the eSCL v2.5 XML codec and HTTP client.
#[derive(Debug, Error)]
pub enum EsclError {
    /// HTTP transport failure.
    #[error("eSCL HTTP error: {0}")]
    Http(String),

    /// Underlying I/O error while reading or writing HTTP bodies.
    #[error("eSCL I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Malformed XML response from scanner.
    #[error("eSCL XML parse error: {0}")]
    XmlParse(String),

    /// Expected XML element missing from scanner response.
    #[error("missing required eSCL XML element: {0}")]
    MissingElement(&'static str),

    /// Invalid or unsupported scan setting.
    #[error("invalid eSCL scan setting: {0}")]
    InvalidSetting(String),

    /// Unexpected HTTP status code returned by the scanner.
    #[error("unexpected eSCL HTTP status {status}: {message}")]
    UnexpectedStatus { status: u16, message: String },

    /// `POST /eSCL/ScanJobs` succeeded without a usable `Location` header.
    #[error("scanner returned 201 Created without a valid Location header")]
    MissingLocation,

    /// Scanner reported busy / non-idle state (`Processing`, `503`, `409`).
    #[error("scanner is busy: {0}")]
    ScannerBusy(String),

    /// ADF scan requested while no paper is loaded in the feeder.
    #[error("ADF feeder is empty or unavailable: {0}")]
    AdfEmpty(String),

    /// Timed out waiting for scanner warm-up or next page.
    #[error("eSCL operation timed out: {0}")]
    Timeout(String),

    /// Scanned page exceeded configured `max_page_bytes` safety limit.
    #[error("scanned document exceeded safety limit of {limit} bytes")]
    ResponseTooLarge { limit: usize },
}
