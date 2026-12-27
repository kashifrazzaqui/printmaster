//! Error types for `printmaster-transport`.

use std::io;
use thiserror::Error;

/// Errors returned by network (BJNP/CHMP) and USB printer transports.
#[derive(Debug, Error)]
pub enum TransportError {
    /// Underlying operating system or socket I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    /// Operation exceeded its configured deadline.
    #[error("operation timed out: {0}")]
    Timeout(String),

    /// Wire packet or HTTP response failed structural validation.
    #[error("invalid protocol packet: {0}")]
    InvalidPacket(String),

    /// Printer returned a non-zero BJNP status code.
    #[error("printer returned BJNP status 0x{status:04x} for command 0x{command:02x}")]
    ProtocolStatus {
        /// Raw 16-bit BJNP status field.
        status: u16,
        /// Command code that triggered the error.
        command: u8,
    },

    /// Printer reported busy (`0x8502` or `0x8300`) past the retry deadline.
    #[error("printer is busy (last status 0x{0:04x})")]
    PrinterBusy(u16),

    /// Attempted to use a transport session that has already been closed.
    #[error("printer session is already closed")]
    SessionClosed,

    /// CHMP HTTP endpoint returned a non-200 status.
    #[error("CHMP HTTP error {status}: {message}")]
    HttpStatus {
        /// HTTP status code (e.g. 406, 409, 503).
        status: u16,
        /// HTTP reason phrase or diagnostic message.
        message: String,
    },

    /// USB enumeration, claim, control, or bulk transfer error.
    #[error("USB error: {0}")]
    Usb(String),

    /// Caller provided an invalid argument (e.g. empty buffer or bad port).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}
