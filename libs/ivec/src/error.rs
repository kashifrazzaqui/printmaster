//! Error types for `printmaster-ivec`.

use thiserror::Error;

/// Errors returned by IVEC XML, BSCCe, and BJL codecs.
#[derive(Debug, Error)]
pub enum IvecError {
    /// XML document could not be parsed.
    #[error("XML parse error: {0}")]
    XmlParse(String),

    /// Expected XML element or attribute was missing.
    #[error("missing expected XML element: {0}")]
    MissingElement(&'static str),

    /// BSCCe telemetry string was empty or structurally invalid.
    #[error("invalid BSCCe telemetry: {0}")]
    InvalidBscce(String),

    /// Caller supplied an out-of-range or unsafe parameter (e.g. control chars in BJL).
    #[error("invalid parameter: {0}")]
    InvalidParameter(String),

    /// Printer returned a non-OK IVEC `<ivec:response>`.
    #[error("IVEC operation {operation} rejected: {response} ({detail})")]
    CommandRejected {
        /// Response operation name (e.g. `StartJobResponse`).
        operation: String,
        /// Response status string (e.g. `NG`, `Busy`).
        response: String,
        /// Optional `<ivec:response_detail>` text.
        detail: String,
    },
}
