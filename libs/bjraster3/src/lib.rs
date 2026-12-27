//! Clean-room Canon MAXIFY MB5150 `BJRaster3` host-side print renderer and wire codec.
//!
//! See [`docs/protocols/bjraster3.md`](../../docs/protocols/bjraster3.md) for the verified
//! protocol specification reverse-engineered from `Raster2CanonIJS`, `BJCommand2`, `cnbao467`,
//! and `cnb_4700.tbl`.

pub mod error;
pub mod halftone;
pub mod modes;
pub mod packbits;
pub mod wire;

pub use error::BjRasterError;
pub use halftone::{ColorTuning, HalftoneAlgorithm, QuantizedPlanes, separate_and_halftone};
pub use modes::{BjChannelSpec, BjMediaType, BjPageGeometry, BjPageMode, BjQuality, MB5150_BJ_DPI};
pub use packbits::{BAND_HEIGHT, decode_bj_packbits_line, encode_bj_packbits_line};
pub use wire::{
    BjDuplexMode, BjJobOptions, DecodedBjPage, EncodedBjJob, EncodedBjPageStats, decode_job,
    encode_job, encode_quantized_page,
};
