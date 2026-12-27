//! Mopria eSCL v2.5 (AirScan) scanner client for the Canon MAXIFY MB5150.
//!
//! Verified live against `http://10.0.0.208:80/eSCL/ScannerCapabilities` and `/eSCL/ScannerStatus`.
//! See [`docs/protocols/escl.md`](../../docs/protocols/escl.md).

pub mod client;
pub mod error;
pub mod types;
pub mod xml;

pub use client::{ActiveScanJob, DEFAULT_MAX_PAGE_BYTES, ESCL_DEFAULT_PORT, ESCL_DEFAULT_ROOT, EsclClient};
pub use error::EsclError;
pub use types::{
    DiscreteResolution, InputSourceCaps, IntRangeSupport, ScanColorMode, ScanContentType,
    ScanFormat, ScanIntent, ScanJobInfo, ScanRegion, ScanSettings, ScanSource, ScannedPage,
    ScannerCapabilities, ScannerStatus,
};
pub use xml::{
    NS_PWG, NS_SCAN, build_scan_settings_xml, parse_scanner_capabilities, parse_scanner_status,
    validate_scan_settings,
};
