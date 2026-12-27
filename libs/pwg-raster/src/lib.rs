//! Pure-Rust PWG Raster v2 (`PWG 5102.4`) codec, Canon MAXIFY MB5150 media catalog,
//! raster transforms, and synthetic 600 dpi calibration test page renderer.
//!
//! See [`docs/protocols/ivec-pwg-raster.md`](../../docs/protocols/ivec-pwg-raster.md) for the
//! verified wire specification and `cups_page_header2_t` byte layout.

pub mod error;
pub mod header;
pub mod media;
pub mod packbits;
pub mod test_page;
pub mod transform;

pub use error::PwgError;
pub use header::{
    CUPS_ORDER_CHUNKED, PWG_HEADER_LEN, PWG_SYNC_MAGIC, PwgColorSpace, PwgPageHeader,
    PwgPrintQuality, offset,
};
pub use media::{
    MB5150_PWG_DPI, MarginsHundredthsMm, MediaType, PaperSize, validate_media_combination,
};
pub use packbits::{
    PwgPage, decode_document, decode_packbits_plane, encode_document, encode_packbits_plane,
    encode_single_page,
};
pub use test_page::render_test_page;
pub use transform::{
    DuplexRotationPolicy, RasterImage, fit_to_canvas, rotate_180, to_neutral_srgb, to_sgray,
    to_srgb,
};
