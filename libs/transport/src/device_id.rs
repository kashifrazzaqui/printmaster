//! IEEE 1284 Device ID parser (shared by BJNP `0x0130` and USB `GET_DEVICE_ID`).

use crate::TransportError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Parsed IEEE 1284 Device ID string (e.g., `MFG:Canon;MDL:MB5100 series;...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceId {
    /// Raw ASCII Device ID string (without the 2-byte big-endian length prefix).
    pub raw: String,
    /// Parsed `KEY:VALUE` entries in sorted key order.
    pub fields: BTreeMap<String, String>,
}

impl DeviceId {
    /// Parse a raw IEEE 1284 Device ID string without length prefix.
    pub fn parse_str(raw: &str) -> Result<Self, TransportError> {
        let trimmed = raw.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
        if trimmed.is_empty() {
            return Err(TransportError::InvalidPacket(
                "empty IEEE 1284 Device ID".to_string(),
            ));
        }

        let mut fields = BTreeMap::new();
        for segment in trimmed.split(';') {
            let segment = segment.trim();
            if segment.is_empty() {
                continue;
            }
            if let Some((key, value)) = segment.split_once(':') {
                let k = key.trim().to_ascii_uppercase();
                let v = value.trim().to_string();
                if !k.is_empty() {
                    fields.insert(k, v);
                }
            }
        }

        if fields.is_empty() {
            return Err(TransportError::InvalidPacket(format!(
                "IEEE 1284 Device ID contains no KEY:VALUE pairs: {trimmed:?}"
            )));
        }

        Ok(Self {
            raw: trimmed.to_string(),
            fields,
        })
    }

    /// Parse an IEEE 1284 Device ID buffer prefixed with a 2-byte big-endian total length
    /// (the format returned by BJNP `0x8130` and USB `GET_DEVICE_ID`).
    pub fn parse_length_prefixed(bytes: &[u8]) -> Result<Self, TransportError> {
        if bytes.len() < 2 {
            return Err(TransportError::InvalidPacket(format!(
                "length-prefixed Device ID too short ({} bytes)",
                bytes.len()
            )));
        }

        let declared_len = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
        let body = if declared_len >= 2 && declared_len <= bytes.len() {
            &bytes[2..declared_len]
        } else {
            // Some firmwares return a payload shorter or longer than declared; fall back safely
            // to the bytes after the 2-byte length prefix.
            &bytes[2..]
        };

        let text = String::from_utf8_lossy(body);
        Self::parse_str(&text)
    }

    /// Lookup a field value by case-insensitive key (e.g. `"MDL"`, `"CMD"`, `"STA"`).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields
            .get(&key.to_ascii_uppercase())
            .map(String::as_str)
    }

    /// Manufacturer (`MFG` or `MANUFACTURER`).
    pub fn manufacturer(&self) -> Option<&str> {
        self.get("MFG").or_else(|| self.get("MANUFACTURER"))
    }

    /// Model (`MDL` or `MODEL`).
    pub fn model(&self) -> Option<&str> {
        self.get("MDL").or_else(|| self.get("MODEL"))
    }

    /// Description (`DES` or `DESCRIPTION`).
    pub fn description(&self) -> Option<&str> {
        self.get("DES").or_else(|| self.get("DESCRIPTION"))
    }

    /// Firmware version (`VER`).
    pub fn firmware_version(&self) -> Option<&str> {
        self.get("VER")
    }

    /// Product serial number (`PSE`).
    pub fn product_serial(&self) -> Option<&str> {
        self.get("PSE")
    }

    /// Command sets listed under `CMD` (e.g., `["BJL", "BJRaster3", "BSCCe", "IVEC"]`).
    pub fn command_sets(&self) -> Vec<&str> {
        self.csv_field("CMD")
    }

    /// Canon `SOJ` network protocols (e.g., `["BJNP2", "BJNPe", "CHMP"]`).
    pub fn soj_protocols(&self) -> Vec<&str> {
        self.csv_field("SOJ")
    }

    /// Whether the printer advertises Canon `IVEC` command support.
    pub fn supports_ivec(&self) -> bool {
        self.command_sets()
            .iter()
            .any(|s| s.eq_ignore_ascii_case("IVEC"))
    }

    /// Whether the printer advertises `BJNPe` high-throughput transport support.
    pub fn supports_bjnpe(&self) -> bool {
        self.soj_protocols()
            .iter()
            .any(|s| s.eq_ignore_ascii_case("BJNPe"))
    }

    /// Whether the printer advertises `CHMP` HTTP command support.
    pub fn supports_chmp(&self) -> bool {
        self.soj_protocols()
            .iter()
            .any(|s| s.eq_ignore_ascii_case("CHMP"))
    }

    /// Decoded `STA` hex byte (`hi = sta >> 4`, `lo = sta & 0x0F`).
    pub fn sta_byte(&self) -> Option<u8> {
        let s = self.get("STA")?;
        u8::from_str_radix(s.trim(), 16).ok()
    }

    /// True when `STA` high nibble is `0x02` (`TBJStatusHandler::PrinterIsSleeped`).
    pub fn is_sleeping(&self) -> bool {
        self.sta_byte().is_some_and(|b| (b >> 4) == 0x02)
    }

    /// True when `STA` low nibble bit 0 is set (`TBJStatusHandler::PrinterIsUsed`).
    pub fn is_in_use(&self) -> bool {
        self.sta_byte().is_some_and(|b| (b & 0x01) != 0)
    }

    fn csv_field(&self, key: &str) -> Vec<&str> {
        self.get(key)
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB5150_DEVICE_ID: &str = "MFG:Canon;CMD:BJL,BJRaster3,BSCCe,NCCe,IVEC,IVECPLI;SOJ:BJNP2,BJNPe,CHMP;MDL:MB5100 series;CLS:PRINTER;DES:Canon MB5100 series;VER:4.011;STA:10;FSI:04;HRI:D;MSI:DAT,E2,HFSF,JOFF,K21000700;PDR:4;PSE:AHLL23003;CID:CA_IVEC1TYPE4_IJP;";

    #[test]
    fn should_parse_live_mb5150_length_prefixed_device_id() {
        let mut buf = Vec::new();
        let total = (MB5150_DEVICE_ID.len() + 2) as u16;
        buf.extend_from_slice(&total.to_be_bytes());
        buf.extend_from_slice(MB5150_DEVICE_ID.as_bytes());

        let id = DeviceId::parse_length_prefixed(&buf).expect("valid device id");
        assert_eq!(id.manufacturer(), Some("Canon"));
        assert_eq!(id.model(), Some("MB5100 series"));
        assert_eq!(id.firmware_version(), Some("4.011"));
        assert_eq!(id.product_serial(), Some("AHLL23003"));
        assert!(id.supports_ivec());
        assert!(id.supports_bjnpe());
        assert!(id.supports_chmp());
        assert_eq!(id.sta_byte(), Some(0x10));
        assert!(!id.is_sleeping());
        assert!(!id.is_in_use());
    }

    #[test]
    fn should_decode_sleep_and_in_use_flags_from_sta() {
        let sleep = DeviceId::parse_str("MFG:Canon;STA:20;").unwrap();
        assert!(sleep.is_sleeping());
        assert!(!sleep.is_in_use());

        let busy = DeviceId::parse_str("MFG:Canon;STA:11;").unwrap();
        assert!(!busy.is_sleeping());
        assert!(busy.is_in_use());
    }

    #[test]
    fn should_reject_empty_or_malformed_device_id() {
        assert!(DeviceId::parse_length_prefixed(&[]).is_err());
        assert!(DeviceId::parse_length_prefixed(&[0x00, 0x02]).is_err());
        assert!(DeviceId::parse_str("not-key-value").is_err());
    }
}
