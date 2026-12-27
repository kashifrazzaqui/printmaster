//! Canon BJNP/BJNP2/BJNPe, CHMP HTTP, and USB Printer Class transports.
//!
//! See [`docs/protocols/bjnp-and-usb.md`](../../docs/protocols/bjnp-and-usb.md) for the
//! reverse-engineered wire specification verified against the Canon MAXIFY MB5150.

pub mod bjnp;
pub mod chmp;
pub mod device_id;
pub mod error;
pub mod raw_tcp;
pub mod types;
pub mod usb;

pub use bjnp::{BjnpClient, BjnpCommand, BjnpDeviceType, BjnpHeader, BjnpPacket, BjnpSession};
pub use chmp::ChmpClient;
pub use device_id::DeviceId;
pub use error::TransportError;
pub use raw_tcp::{RAW_TCP_PRINT_PORT, RawTcpSession};
pub use types::{
    ActiveJobInfo, BjnpeVersion, DiscoveredPrinter, JobMetadata, PrinterSession, TransportKind,
};
pub use usb::{UsbPrinter, UsbPrinterInfo};
