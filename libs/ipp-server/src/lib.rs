//! Pure-Rust RFC 8010/8011 IPP 2.0 / IPP Everywhere server engine for the Canon MAXIFY MB5150.

pub mod codec;
pub mod error;
pub mod handler;
pub mod model;

pub use codec::{
    IppAttribute, IppAttributeGroup, IppRequest, IppResponse, IppValue, op, status, tag,
};
pub use error::IppError;
pub use handler::{
    IppPrinterEngine, SUPPORTED_COLOR_MODES, SUPPORTED_DOCUMENT_FORMATS, SUPPORTED_MEDIA,
    SUPPORTED_MEDIA_TYPES, SUPPORTED_QUALITIES, SUPPORTED_SIDES,
};
pub use model::{
    IppJobRecord, IppJobState, IppPrinterState, JobDispatchRequest, JobDispatchResult, JobTicket,
    MarkerSupply, PrintDispatcher, PrinterConfig, PrinterRuntimeState,
};
