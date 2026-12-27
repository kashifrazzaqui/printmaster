//! Error types for `printmaster-bjraster3`.

use thiserror::Error;

/// Errors returned by BJRaster3 mode resolution, halftoning, band encoding, or wire decoding.
#[derive(Debug, Error)]
pub enum BjRasterError {
    /// Invalid or overflowing raster dimensions.
    #[error("invalid raster dimensions {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },

    /// Pixel or plane buffer length does not match expected geometry.
    #[error("buffer length mismatch: expected {expected} bytes, got {actual}")]
    BufferLengthMismatch { expected: usize, actual: usize },

    /// Requested media/size/duplex combination is not supported by the MB5150 BJRaster3 engine.
    #[error("unsupported MB5150 BJRaster3 media combination: {0}")]
    UnsupportedMediaCombination(String),

    /// Unknown Canon media name.
    #[error("unknown Canon media type: {0:?}")]
    UnknownMedia(String),

    /// Empty job or more pages than allowed.
    #[error("invalid page count: {0}")]
    InvalidPageCount(String),

    /// Encoded `ESC ( F` block exceeded `u16::MAX` bytes.
    #[error("ESC ( F raster block length {0} exceeds 65535-byte wire limit")]
    BlockTooLarge(usize),

    /// Malformed or unrecognized BJRaster3 wire command during decoding.
    #[error("invalid BJRaster3 wire command at offset 0x{offset:x}: {detail}")]
    InvalidWireCommand { offset: usize, detail: String },

    /// Unexpected end of BJRaster3 stream during decoding.
    #[error("unexpected end of BJRaster3 stream: {0}")]
    UnexpectedEof(&'static str),

    /// PackBits scanline overflow or missing `0x80` terminator.
    #[error("invalid BJRaster3 PackBits stream: {0}")]
    InvalidPackBits(String),

    /// Propagated error from `printmaster-pwg-raster` image transforms.
    #[error("raster transform error: {0}")]
    Transform(#[from] printmaster_pwg_raster::PwgError),
}
