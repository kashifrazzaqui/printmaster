//! Canon USB Printer Class (`0x07/0x01`) transport via `nusb`.
//!
//! Verified against `CIJUSBClassDriver2` and `CIJUSBClassDriver3` (32 KiB read buffer,
//! bidirectional alt setting `bInterfaceProtocol = 0x02`, standard USB Printer Class requests).

use crate::{DeviceId, DiscoveredPrinter, PrinterSession, TransportError, TransportKind};
use nusb::transfer::{
    Buffer, Bulk, ControlIn, ControlOut, ControlType, Direction, EndpointType, In, Out, Recipient,
    TransferError,
};
use nusb::{Device, Endpoint, Interface, MaybeFuture};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Canon USB Vendor ID.
pub const CANON_VENDOR_ID: u16 = 0x04A9;
/// USB Printer Class code.
pub const USB_CLASS_PRINTER: u8 = 0x07;
/// USB Printer SubClass code.
pub const USB_SUBCLASS_PRINTER: u8 = 0x01;
/// USB Printer Protocol: Unidirectional.
pub const USB_PROTO_UNIDIR: u8 = 0x01;
/// USB Printer Protocol: Bidirectional (preferred by Canon IVEC/BSCCe).
pub const USB_PROTO_BIDIR: u8 = 0x02;
/// Bulk IN read buffer size matching `CIJUSBClassDriver3` (`0x8000`).
pub const USB_READ_BUF_SIZE: usize = 32 * 1024;

/// Metadata for a discovered USB Canon Printer Class device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbPrinterInfo {
    /// USB Vendor ID (`0x04A9` for Canon).
    pub vendor_id: u16,
    /// USB Product ID.
    pub product_id: u16,
    /// Cached manufacturer string descriptor if available.
    pub manufacturer: Option<String>,
    /// Cached product string descriptor if available.
    pub product: Option<String>,
    /// Cached serial number string descriptor if available.
    pub serial_number: Option<String>,
    /// Host controller bus identifier.
    pub bus_id: String,
    /// Device address on the bus.
    pub device_address: u8,
    /// Printer Class interface number.
    pub interface_number: u8,
}

impl UsbPrinterInfo {
    /// Convert into a unified [`DiscoveredPrinter`] entry.
    pub fn into_discovered(self, device_id: Option<DeviceId>) -> DiscoveredPrinter {
        DiscoveredPrinter {
            transport: TransportKind::Usb,
            ip: None,
            port: None,
            mac_address: None,
            usb_vendor_id: Some(self.vendor_id),
            usb_product_id: Some(self.product_id),
            usb_serial: self.serial_number,
            device_id,
            bjnpe_version: None,
            max_chunk_size: None,
        }
    }
}

/// Enumerate connected Canon (`VID 0x04A9`) USB Printer Class (`0x07/0x01`) devices.
pub fn discover_canon_printers() -> Result<Vec<UsbPrinterInfo>, TransportError> {
    let devices = nusb::list_devices()
        .wait()
        .map_err(|e| TransportError::Usb(format!("failed to enumerate USB devices: {e}")))?;

    let mut out = Vec::new();
    for dev in devices {
        if dev.vendor_id() != CANON_VENDOR_ID {
            continue;
        }
        let printer_iface = dev
            .interfaces()
            .find(|i| i.class() == USB_CLASS_PRINTER && i.subclass() == USB_SUBCLASS_PRINTER);
        let Some(iface) = printer_iface else {
            continue;
        };

        out.push(UsbPrinterInfo {
            vendor_id: dev.vendor_id(),
            product_id: dev.product_id(),
            manufacturer: dev.manufacturer_string().map(str::to_string),
            product: dev.product_string().map(str::to_string),
            serial_number: dev.serial_number().map(str::to_string),
            bus_id: dev.bus_id().to_string(),
            device_address: dev.device_address(),
            interface_number: iface.interface_number(),
        });
    }
    Ok(out)
}

/// Open handle to a Canon USB Printer Class interface.
pub struct UsbPrinter {
    _device: Device,
    interface: Interface,
    config_index: u8,
    alt_setting: u8,
    ep_out: Endpoint<Bulk, Out>,
    ep_in: Option<Endpoint<Bulk, In>>,
    timeout: Duration,
    closed: bool,
}

impl UsbPrinter {
    /// Open a discovered Canon USB printer, claim its Printer Class interface, and select
    /// the bidirectional (`protocol = 0x02`) alternate setting when available.
    pub fn open(info: &UsbPrinterInfo, timeout: Duration) -> Result<Self, TransportError> {
        let dev_info = nusb::list_devices()
            .wait()
            .map_err(|e| TransportError::Usb(format!("USB list_devices failed: {e}")))?
            .find(|d| {
                d.vendor_id() == info.vendor_id
                    && d.product_id() == info.product_id
                    && d.bus_id() == info.bus_id
                    && d.device_address() == info.device_address
            })
            .ok_or_else(|| {
                TransportError::Usb(format!(
                    "USB printer {:04x}:{:04x} at bus {} addr {} not found",
                    info.vendor_id, info.product_id, info.bus_id, info.device_address
                ))
            })?;

        let device = dev_info
            .open()
            .wait()
            .map_err(|e| TransportError::Usb(format!("failed to open USB device: {e}")))?;

        let config = match device.active_configuration() {
            Ok(c) => c,
            Err(_) => {
                device
                    .set_configuration(1)
                    .wait()
                    .map_err(|e| TransportError::Usb(format!("set_configuration(1) failed: {e}")))?;
                device
                    .active_configuration()
                    .map_err(|e| TransportError::Usb(format!("no active configuration: {e}")))?
            }
        };

        // Pick the best alternate setting for the Printer Class interface (prefer bidir 0x02).
        let mut best_alt: Option<(u8, u8, Option<u8>, Option<u8>)> = None;
        for alt in config.interface_alt_settings() {
            if alt.interface_number() != info.interface_number
                || alt.class() != USB_CLASS_PRINTER
                || alt.subclass() != USB_SUBCLASS_PRINTER
            {
                continue;
            }
            let proto = alt.protocol();
            if proto != USB_PROTO_BIDIR && proto != USB_PROTO_UNIDIR {
                continue;
            }
            let mut out_addr = None;
            let mut in_addr = None;
            for ep in alt.endpoints() {
                if ep.transfer_type() == Bulk::TYPE {
                    match ep.direction() {
                        Direction::Out if out_addr.is_none() => out_addr = Some(ep.address()),
                        Direction::In if in_addr.is_none() => in_addr = Some(ep.address()),
                        _ => {}
                    }
                }
            }
            let is_better = match best_alt {
                None => true,
                Some((_, prev_proto, _, _)) => {
                    proto == USB_PROTO_BIDIR && prev_proto != USB_PROTO_BIDIR
                }
            };
            if is_better {
                best_alt = Some((alt.alternate_setting(), proto, out_addr, in_addr));
            }
        }

        let (alt_setting, _proto, out_addr, in_addr) = best_alt.ok_or_else(|| {
            TransportError::Usb(format!(
                "no USB Printer Class alternate setting found on interface {}",
                info.interface_number
            ))
        })?;

        let out_addr = out_addr.ok_or_else(|| {
            TransportError::Usb("USB Printer Class interface lacks Bulk OUT endpoint".to_string())
        })?;

        // Config index for GET_DEVICE_ID is 0-based (bConfigurationValue - 1).
        let config_index = config.configuration_value().saturating_sub(1);

        let interface = device
            .detach_and_claim_interface(info.interface_number)
            .wait()
            .map_err(|e| {
                TransportError::Usb(format!(
                    "failed to claim USB interface {}: {e}",
                    info.interface_number
                ))
            })?;

        interface.set_alt_setting(alt_setting).wait().map_err(|e| {
            TransportError::Usb(format!("failed to select alt setting {alt_setting}: {e}"))
        })?;

        let ep_out = interface
            .endpoint::<Bulk, Out>(out_addr)
            .map_err(|e| TransportError::Usb(format!("failed to open Bulk OUT 0x{out_addr:02x}: {e}")))?;
        let ep_in = match in_addr {
            Some(addr) => Some(interface.endpoint::<Bulk, In>(addr).map_err(|e| {
                TransportError::Usb(format!("failed to open Bulk IN 0x{addr:02x}: {e}"))
            })?),
            None => None,
        };

        Ok(Self {
            _device: device,
            interface,
            config_index,
            alt_setting,
            ep_out,
            ep_in,
            timeout: timeout.max(Duration::from_millis(100)),
            closed: false,
        })
    }

    /// Issue USB Printer Class `GET_DEVICE_ID` (`bmRequestType = 0xA1`, `bRequest = 0x00`).
    pub fn get_device_id(&self) -> Result<DeviceId, TransportError> {
        let index = ((self.interface.interface_number() as u16) << 8) | (self.alt_setting as u16);
        let data = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: 0x00,
                    value: self.config_index as u16,
                    index,
                    length: 1024,
                },
                self.timeout,
            )
            .wait()
            .map_err(map_transfer_err)?;

        if data.len() >= 2 {
            let total_len = u16::from_be_bytes([data[0], data[1]]) as usize;
            if total_len > data.len() && total_len <= 4096 {
                let full = self
                    .interface
                    .control_in(
                        ControlIn {
                            control_type: ControlType::Class,
                            recipient: Recipient::Interface,
                            request: 0x00,
                            value: self.config_index as u16,
                            index,
                            length: total_len as u16,
                        },
                        self.timeout,
                    )
                    .wait()
                    .map_err(map_transfer_err)?;
                return DeviceId::parse_length_prefixed(&full);
            }
        }
        DeviceId::parse_length_prefixed(&data)
    }

    /// Issue USB Printer Class `GET_PORT_STATUS` (`bmRequestType = 0xA1`, `bRequest = 0x01`).
    pub fn get_port_status(&self) -> Result<u8, TransportError> {
        let data = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: 0x01,
                    value: 0,
                    index: self.interface.interface_number() as u16,
                    length: 1,
                },
                self.timeout,
            )
            .wait()
            .map_err(map_transfer_err)?;
        data.first().copied().ok_or_else(|| {
            TransportError::InvalidPacket("empty USB GET_PORT_STATUS response".to_string())
        })
    }

    /// Issue USB Printer Class `SOFT_RESET` (`bmRequestType = 0x21`, `bRequest = 0x02`).
    pub fn soft_reset(&self) -> Result<(), TransportError> {
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: 0x02,
                    value: 0,
                    index: self.interface.interface_number() as u16,
                    data: &[],
                },
                self.timeout,
            )
            .wait()
            .map_err(map_transfer_err)
    }

    /// Write raw bytes over the Bulk OUT endpoint with single stall recovery.
    pub fn write_bulk(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::SessionClosed);
        }
        if data.is_empty() {
            return Ok(());
        }

        for chunk in data.chunks(USB_READ_BUF_SIZE) {
            let completion = self
                .ep_out
                .transfer_blocking(Buffer::from(chunk.to_vec()), self.timeout);
            match completion.status {
                Ok(()) => {}
                Err(TransferError::Stall) => {
                    self.ep_out
                        .clear_halt()
                        .wait()
                        .map_err(|e| TransportError::Usb(format!("Bulk OUT clear_halt failed: {e}")))?;
                    let retry = self
                        .ep_out
                        .transfer_blocking(Buffer::from(chunk.to_vec()), self.timeout);
                    retry.status.map_err(map_transfer_err)?;
                }
                Err(e) => return Err(map_transfer_err(e)),
            }
        }
        Ok(())
    }

    /// Read up to 32 KiB (aligned to `max_packet_size`) from the Bulk IN endpoint.
    pub fn read_bulk(&mut self) -> Result<Vec<u8>, TransportError> {
        if self.closed {
            return Err(TransportError::SessionClosed);
        }
        let Some(ep_in) = self.ep_in.as_mut() else {
            return Err(TransportError::Usb(
                "printer USB interface has no Bulk IN endpoint".to_string(),
            ));
        };

        let mps = ep_in.max_packet_size().max(64);
        let req_len = (USB_READ_BUF_SIZE / mps).max(1) * mps;

        let completion = ep_in.transfer_blocking(Buffer::new(req_len), self.timeout);
        match completion.status {
            Ok(()) => Ok(completion.buffer.into_vec()),
            Err(TransferError::Stall) => {
                ep_in
                    .clear_halt()
                    .wait()
                    .map_err(|e| TransportError::Usb(format!("Bulk IN clear_halt failed: {e}")))?;
                let retry = ep_in.transfer_blocking(Buffer::new(req_len), self.timeout);
                retry.status.map_err(map_transfer_err)?;
                Ok(retry.buffer.into_vec())
            }
            Err(e) => Err(map_transfer_err(e)),
        }
    }
}

impl PrinterSession for UsbPrinter {
    fn write_data(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.write_bulk(data)
    }

    fn read_status(&mut self) -> Result<Vec<u8>, TransportError> {
        self.read_bulk()
    }

    fn abort(&mut self) -> Result<(), TransportError> {
        self.soft_reset()
    }

    fn close(mut self: Box<Self>) -> Result<(), TransportError> {
        self.closed = true;
        Ok(())
    }
}

fn map_transfer_err(e: TransferError) -> TransportError {
    match e {
        TransferError::Cancelled => {
            TransportError::Timeout("USB transfer timed out/cancelled".to_string())
        }
        other => TransportError::Usb(format!("USB transfer error: {other}")),
    }
}
