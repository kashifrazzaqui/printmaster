//! Error types for `printmaster-ipp-server`.

use thiserror::Error;

/// Errors produced while decoding or encoding RFC 8010 IPP binary frames.
#[derive(Debug, Error)]
pub enum IppError {
    /// Input buffer ended before a complete IPP header or attribute was read.
    #[error("unexpected end of IPP message while reading {0}")]
    UnexpectedEof(&'static str),

    /// Malformed or unsupported binary framing.
    #[error("malformed IPP frame: {0}")]
    Malformed(String),

    /// Attribute name or value exceeded RFC 8010 `u16` length limits.
    #[error("IPP attribute exceeds 65535-byte RFC 8010 limit: {0}")]
    ValueTooLarge(String),

    /// Collection nesting exceeded safety limit (prevents stack exhaustion from hostile inputs).
    #[error("IPP collection nesting exceeded maximum depth")]
    NestingTooDeep,
}
