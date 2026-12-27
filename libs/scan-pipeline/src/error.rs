//! Error types for `printmaster-scan-pipeline`.

use thiserror::Error;

/// Errors returned while analyzing, transforming, OCR-ing, or assembling scanned pages.
#[derive(Debug, Error)]
pub enum ScanPipelineError {
    #[error("scan pipeline received no pages")]
    EmptyInput,

    #[error("all {0} scanned page(s) were detected as blank")]
    AllPagesBlank(usize),

    #[error("failed to decode scanned image on page {page}: {message}")]
    ImageDecode { page: u32, message: String },

    #[error("failed to encode processed JPEG on page {page}: {message}")]
    ImageEncode { page: u32, message: String },

    #[error("invalid JPEG payload for PDF embedding: {0}")]
    InvalidJpeg(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
