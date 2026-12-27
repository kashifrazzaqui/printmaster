//! Error types for `printmaster-pwg-raster`.

use thiserror::Error;

/// Errors produced by PWG Raster encoding, decoding, media validation, or image transforms.
#[derive(Debug, Error)]
pub enum PwgError {
    /// Stream does not begin with the `RaS2` sync word (`0x52615332`).
    #[error("invalid PWG Raster sync magic (expected b\"RaS2\")")]
    InvalidMagic,

    /// Page header is shorter than the fixed 1,796-byte PWG Raster v2 header.
    #[error("truncated PWG Raster page header (got {0} bytes, need 1796)")]
    TruncatedHeader(usize),

    /// A header field violates PWG 5102.4 invariants.
    #[error("invalid PWG Raster header: {0}")]
    InvalidHeader(String),

    /// Image dimensions are zero or overflow byte-size arithmetic.
    #[error("invalid raster dimensions {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },

    /// Pixel buffer length does not match `width * height * bpp`.
    #[error("pixel buffer length mismatch: expected {expected} bytes, got {actual}")]
    BufferLengthMismatch { expected: usize, actual: usize },

    /// Unsupported `cupsColorSpace` or pixel format.
    #[error("unsupported PWG color space: {0}")]
    UnsupportedColorSpace(u32),

    /// Compressed stream ended before all expected scanlines/pixels were decoded.
    #[error("unexpected end of PWG Raster stream: {0}")]
    UnexpectedEof(&'static str),

    /// PackBits control token overflowed the current scanline or page height.
    #[error("invalid PackBits stream: {0}")]
    InvalidPackBits(String),

    /// Requested paper size, media type, and duplex combination is not supported by the MB5150.
    #[error("unsupported MB5150 media combination: {0}")]
    UnsupportedMediaCombination(String),

    /// Unrecognized paper size name.
    #[error("unknown paper size: {0:?}")]
    UnknownPaperSize(String),

    /// Unrecognized media type name.
    #[error("unknown media type: {0:?}")]
    UnknownMediaType(String),
}
