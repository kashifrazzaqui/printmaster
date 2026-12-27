//! Parsers for Canon IVEC `GetCapabilityResponse` XML (`print`, `maintenance`, `device`).
//!
//! Verified against live CHMP captures from the Canon MAXIFY MB5150 firmware `4.011`.

use crate::xml::{
    NS_IVEC, NS_VCN, ServiceType, child_text, find_child, find_param_set, parse_ivec_contents,
};
use crate::IvecError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Pixel dimensions `(width, height)` at printer native IVEC resolution (600 dpi on MB5150).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelArea {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Paper margins `(top, left, bottom, right)` in hundredths of a millimeter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarginsHundredthsMm {
    /// Top margin (0.01 mm).
    pub top: u32,
    /// Left margin (0.01 mm).
    pub left: u32,
    /// Bottom margin (0.01 mm).
    pub bottom: u32,
    /// Right margin (0.01 mm).
    pub right: u32,
}

/// Canon engine buffer/memory metadata (`<vcn:cigar_info>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CigarInfo {
    /// Engine memory size in bytes (`18350080` = 17.5 MiB on MB5150).
    pub total_mem_size_bytes: Option<u64>,
    /// Decode buffer count.
    pub deco_buffer_size: Option<u32>,
    /// Maximum printable width in pixels (`4800` at 600 dpi on MB5150).
    pub max_printarea_width: Option<u32>,
}

/// Capabilities for one supported paper size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperSizeCapability {
    /// PWG/Canon paper size name (e.g. `iso_a4_210x297mm`).
    pub name: String,
    /// Printable pixel area in bordered simplex mode.
    pub print_area_border: Option<PixelArea>,
    /// Printable pixel area in duplex mode (if supported for this size).
    pub print_area_duplex: Option<PixelArea>,
    /// Bordered simplex margins.
    pub margin_border: Option<MarginsHundredthsMm>,
    /// Duplex margins.
    pub margin_duplex: Option<MarginsHundredthsMm>,
}

/// Capabilities for one supported paper/media type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperTypeCapability {
    /// Media type token (`stationery`, `photographic`, `custom-media-type-canon-3`, etc.).
    pub name: String,
    /// Whether borderless printing is supported (`ON`/`OFF`).
    pub borderless: bool,
    /// Supported color modes (`["color", "monochrome"]`).
    pub color_modes: Vec<String>,
    /// Whether auto duplex is supported (`ON` present).
    pub duplex: bool,
}

/// Physical input bin advertised by the printer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputBinCapability {
    /// Bin token (`inputbin_p1`).
    pub name: String,
    /// Hardware cassette identifier (`CASSETTE_07`).
    pub hardware_id: Option<String>,
}

/// Parsed `GetCapabilityResponse(servicetype="print")`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintCapability {
    /// Supported wire print formats (`JPEG`, `RAW`, `JPEGPAGE`, `PWGRaster`, `CIGARBAND`, `CCIGAR`).
    pub supported_formats: Vec<String>,
    /// Engine buffer info.
    pub cigar_info: Option<CigarInfo>,
    /// Maximum raster/image pixel dimensions.
    pub max_pixels: Option<PixelArea>,
    /// Minimum raster/image pixel dimensions.
    pub min_pixels: Option<PixelArea>,
    /// Supported paper sizes with pixel areas and margins.
    pub paper_sizes: Vec<PaperSizeCapability>,
    /// Supported paper types with color/duplex/borderless flags.
    pub paper_types: Vec<PaperTypeCapability>,
    /// Supported duplex binding edges (`longside`, `shortside`).
    pub staple_sides: Vec<String>,
    /// Physical input bins.
    pub input_bins: Vec<InputBinCapability>,
    /// Supported IVEC simple print qualities (`auto`, `best`, `normal`).
    pub print_qualities: Vec<String>,
}

/// Native IVEC cleaning capability entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleaningCapability {
    /// Cleaning type (`regular`, `deep`, etc.).
    pub kind: String,
    /// Supported ink groups (`all`, `black`, `color`, etc.).
    pub ink_groups: Vec<String>,
}

/// Native IVEC test print capability entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestPrintCapability {
    /// Test print type (`nozzle_check`, `auto_registration`, etc.).
    pub kind: String,
    /// Input bins supported.
    pub input_bins: Vec<String>,
    /// Paper sizes supported.
    pub paper_sizes: Vec<String>,
    /// Paper types supported.
    pub paper_types: Vec<String>,
}

/// Parsed `GetCapabilityResponse(servicetype="maintenance")`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceCapability {
    /// Mismatch handling modes (`auto`, `none`).
    pub mismatch_modes: Vec<String>,
    /// Supported native IVEC cleaning operations.
    pub cleaning: Vec<CleaningCapability>,
    /// Supported native IVEC test prints.
    pub test_prints: Vec<TestPrintCapability>,
}

/// Parsed `GetCapabilityResponse(servicetype="device")`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCapability {
    /// Manufacturer (`CANON`).
    pub manufacturer: Option<String>,
    /// Model name (`MB5100 series`).
    pub model: Option<String>,
    /// Engine serial (`243F9A`).
    pub serial_number: Option<String>,
    /// Product serial (`AHLL23003`).
    pub product_serial_number: Option<String>,
    /// Firmware version (`4.011`).
    pub firmware_version: Option<String>,
    /// Supported IVEC services (`print`, `maintenance`, `pli`, `remotesetup`).
    pub services: Vec<String>,
    /// Printer destination region (`vcn:pdr`).
    pub pdr: Option<String>,
    /// Head region (`vcn:hri`).
    pub hri: Option<String>,
    /// Whether cassette bin paper info is remotely settable (`vcn:bininfo_settable`).
    pub bin_info_settable: bool,
}

fn split_csv(s: Option<String>) -> Vec<String> {
    s.map(|v| {
        v.split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

fn parse_pixel_area(s: &str) -> Option<PixelArea> {
    let (w, h) = s.trim().split_once(',')?;
    Some(PixelArea {
        width: w.trim().parse().ok()?,
        height: h.trim().parse().ok()?,
    })
}

fn parse_margins(s: &str) -> Option<MarginsHundredthsMm> {
    let mut parts = s.trim().split(',');
    Some(MarginsHundredthsMm {
        top: parts.next()?.trim().parse().ok()?,
        left: parts.next()?.trim().parse().ok()?,
        bottom: parts.next()?.trim().parse().ok()?,
        right: parts.next()?.trim().parse().ok()?,
    })
}

/// Parse `GetCapabilityResponse` for `servicetype="print"`.
pub fn parse_print_capability(xml: &str) -> Result<PrintCapability, IvecError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| IvecError::XmlParse(e.to_string()))?;
    let (contents, operation) = parse_ivec_contents(&doc)?;
    if operation != "GetCapabilityResponse" {
        return Err(IvecError::XmlParse(format!(
            "expected GetCapabilityResponse, got {operation:?}"
        )));
    }
    let ps = find_param_set(contents, ServiceType::Print)
        .ok_or(IvecError::MissingElement("ivec:param_set[print]"))?;

    let supported_formats = split_csv(child_text(ps, NS_IVEC, "support_data_format"));
    let max_pixels = child_text(ps, NS_IVEC, "max_pixels").and_then(|s| parse_pixel_area(&s));
    let min_pixels = child_text(ps, NS_IVEC, "min_pixels").and_then(|s| parse_pixel_area(&s));

    let cigar_info = find_child(ps, NS_VCN, "cigar_info").map(|ci| CigarInfo {
        total_mem_size_bytes: child_text(ci, NS_VCN, "total_mem_size_bytes")
            .and_then(|s| s.parse().ok()),
        deco_buffer_size: child_text(ci, NS_VCN, "deco_buffer_size").and_then(|s| s.parse().ok()),
        max_printarea_width: child_text(ci, NS_VCN, "max_printarea_width")
            .and_then(|s| s.parse().ok()),
    });

    // Paper sizes + per-size geometry
    let size_names = split_csv(child_text(ps, NS_IVEC, "papersize"));
    let mut size_map: BTreeMap<String, PaperSizeCapability> = BTreeMap::new();
    for name in &size_names {
        size_map.insert(
            name.clone(),
            PaperSizeCapability {
                name: name.clone(),
                print_area_border: None,
                print_area_duplex: None,
                margin_border: None,
                margin_duplex: None,
            },
        );
    }

    // Paper types + per-type flags
    let type_names = split_csv(child_text(ps, NS_IVEC, "papertype"));
    let mut type_map: BTreeMap<String, PaperTypeCapability> = BTreeMap::new();
    for name in &type_names {
        type_map.insert(
            name.clone(),
            PaperTypeCapability {
                name: name.clone(),
                borderless: false,
                color_modes: Vec::new(),
                duplex: false,
            },
        );
    }

    // Input bins
    let bin_names = split_csv(child_text(ps, NS_IVEC, "physicalinputbin"));
    let mut bin_hw: BTreeMap<String, String> = BTreeMap::new();

    for child in ps.children().filter(|n| n.is_element()) {
        if child.tag_name().namespace() != Some(NS_IVEC) {
            continue;
        }
        let text = child.text().unwrap_or("").trim();
        match child.tag_name().name() {
            "printarea_border" => {
                if let Some(sz) = child.attribute("papersize") {
                    if let Some(entry) = size_map.get_mut(sz) {
                        entry.print_area_border = parse_pixel_area(text);
                    }
                }
            }
            "printarea_duplex" => {
                if let Some(sz) = child.attribute("papersize") {
                    if let Some(entry) = size_map.get_mut(sz) {
                        entry.print_area_duplex = parse_pixel_area(text);
                    }
                }
            }
            "margin_border" => {
                if let Some(sz) = child.attribute("papersize") {
                    if let Some(entry) = size_map.get_mut(sz) {
                        entry.margin_border = parse_margins(text);
                    }
                }
            }
            "margin_duplex" => {
                if let Some(sz) = child.attribute("papersize") {
                    if let Some(entry) = size_map.get_mut(sz) {
                        entry.margin_duplex = parse_margins(text);
                    }
                }
            }
            "borderlessprint" => {
                if let Some(pt) = child.attribute("papertype") {
                    if let Some(entry) = type_map.get_mut(pt) {
                        entry.borderless = text.split(',').any(|t| t.trim() == "ON");
                    }
                }
            }
            "printcolormode" => {
                if let Some(pt) = child.attribute("papertype") {
                    if let Some(entry) = type_map.get_mut(pt) {
                        entry.color_modes = split_csv(Some(text.to_string()));
                    }
                }
            }
            "duplexprint" => {
                if let Some(pt) = child.attribute("papertype") {
                    if let Some(entry) = type_map.get_mut(pt) {
                        entry.duplex = text.split(',').any(|t| t.trim() == "ON");
                    }
                }
            }
            "physicalinputbinid" => {
                if let Some(bin) = child.attribute("physicalinputbin") {
                    if !text.is_empty() {
                        bin_hw.insert(bin.to_string(), text.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let paper_sizes = size_names
        .into_iter()
        .filter_map(|n| size_map.remove(&n))
        .collect();
    let paper_types = type_names
        .into_iter()
        .filter_map(|n| type_map.remove(&n))
        .collect();
    let input_bins = bin_names
        .into_iter()
        .map(|name| InputBinCapability {
            hardware_id: bin_hw.remove(&name),
            name,
        })
        .collect();
    let staple_sides = split_csv(child_text(ps, NS_IVEC, "stapleside"));
    let print_qualities = split_csv(child_text(ps, NS_IVEC, "printquality"));

    Ok(PrintCapability {
        supported_formats,
        cigar_info,
        max_pixels,
        min_pixels,
        paper_sizes,
        paper_types,
        staple_sides,
        input_bins,
        print_qualities,
    })
}

/// Parse `GetCapabilityResponse` for `servicetype="maintenance"`.
pub fn parse_maintenance_capability(xml: &str) -> Result<MaintenanceCapability, IvecError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| IvecError::XmlParse(e.to_string()))?;
    let (contents, operation) = parse_ivec_contents(&doc)?;
    if operation != "GetCapabilityResponse" {
        return Err(IvecError::XmlParse(format!(
            "expected GetCapabilityResponse, got {operation:?}"
        )));
    }
    let ps = find_param_set(contents, ServiceType::Maintenance)
        .ok_or(IvecError::MissingElement("ivec:param_set[maintenance]"))?;

    let mismatch_modes = split_csv(child_text(ps, NS_IVEC, "mismatch_mode"));

    let mut cleaning = Vec::new();
    if let Some(clean_node) = find_child(ps, NS_IVEC, "Cleaning") {
        for ty in clean_node.children().filter(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some(NS_IVEC)
                && n.tag_name().name() == "type"
        }) {
            if let Some(kind) = ty.attribute("value") {
                cleaning.push(CleaningCapability {
                    kind: kind.to_string(),
                    ink_groups: split_csv(child_text(ty, NS_IVEC, "inkgroup")),
                });
            }
        }
    }

    let mut test_prints = Vec::new();
    if let Some(tp_node) = find_child(ps, NS_IVEC, "TestPrint") {
        for ty in tp_node.children().filter(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some(NS_IVEC)
                && n.tag_name().name() == "type"
        }) {
            if let Some(kind) = ty.attribute("value") {
                test_prints.push(TestPrintCapability {
                    kind: kind.to_string(),
                    input_bins: split_csv(child_text(ty, NS_IVEC, "inputbin")),
                    paper_sizes: split_csv(child_text(ty, NS_IVEC, "papersize")),
                    paper_types: split_csv(child_text(ty, NS_IVEC, "papertype")),
                });
            }
        }
    }

    Ok(MaintenanceCapability {
        mismatch_modes,
        cleaning,
        test_prints,
    })
}

/// Parse `GetCapabilityResponse` for `servicetype="device"`.
pub fn parse_device_capability(xml: &str) -> Result<DeviceCapability, IvecError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| IvecError::XmlParse(e.to_string()))?;
    let (contents, operation) = parse_ivec_contents(&doc)?;
    if operation != "GetCapabilityResponse" {
        return Err(IvecError::XmlParse(format!(
            "expected GetCapabilityResponse, got {operation:?}"
        )));
    }
    let ps = find_param_set(contents, ServiceType::Device)
        .ok_or(IvecError::MissingElement("ivec:param_set[device]"))?;

    let bin_info_settable = find_child(ps, NS_IVEC, "function_info")
        .and_then(|fi| find_child(fi, NS_VCN, "bininfo_settable"))
        .is_some();

    Ok(DeviceCapability {
        manufacturer: child_text(ps, NS_IVEC, "manufacturer"),
        model: child_text(ps, NS_IVEC, "model"),
        serial_number: child_text(ps, NS_IVEC, "serialnumber"),
        product_serial_number: child_text(ps, NS_IVEC, "product_serialnumber"),
        firmware_version: child_text(ps, NS_IVEC, "firmver"),
        services: split_csv(child_text(ps, NS_IVEC, "service")),
        pdr: child_text(ps, NS_VCN, "pdr"),
        hri: child_text(ps, NS_VCN, "hri"),
        bin_info_settable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_parse_mb5150_device_and_maintenance_capabilities() {
        let dev_xml = r#"<?xml version="1.0" encoding="utf-8" ?>
<cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/" xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/">
<ivec:contents>
<ivec:operation>GetCapabilityResponse</ivec:operation>
<ivec:param_set servicetype="device">
<ivec:response>OK</ivec:response>
<ivec:manufacturer>CANON</ivec:manufacturer>
<ivec:model>MB5100 series</ivec:model>
<ivec:serialnumber>243F9A</ivec:serialnumber>
<ivec:service>print,maintenance,pli,remotesetup</ivec:service>
<ivec:product_serialnumber>AHLL23003</ivec:product_serialnumber>
<ivec:firmver>4.011</ivec:firmver>
<vcn:pdr>4</vcn:pdr>
<vcn:hri>D</vcn:hri>
<ivec:function_info><vcn:bininfo_settable/></ivec:function_info>
</ivec:param_set>
</ivec:contents>
</cmd>"#;

        let dev = parse_device_capability(dev_xml).unwrap();
        assert_eq!(dev.model.as_deref(), Some("MB5100 series"));
        assert_eq!(dev.firmware_version.as_deref(), Some("4.011"));
        assert_eq!(dev.services, vec!["print", "maintenance", "pli", "remotesetup"]);
        assert!(dev.bin_info_settable);

        let maint_xml = r#"<?xml version="1.0" encoding="utf-8" ?>
<cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/">
<ivec:contents>
<ivec:operation>GetCapabilityResponse</ivec:operation>
<ivec:param_set servicetype="maintenance">
<ivec:response>OK</ivec:response>
<ivec:mismatch_mode>auto,none</ivec:mismatch_mode>
<ivec:Cleaning><ivec:type value="regular"><ivec:inkgroup>all</ivec:inkgroup></ivec:type></ivec:Cleaning>
<ivec:TestPrint><ivec:type value="nozzle_check"><ivec:inputbin>inputbin_p1</ivec:inputbin><ivec:papersize>iso_a4_210x297mm,na_letter_8.5x11in</ivec:papersize><ivec:papertype>stationery</ivec:papertype></ivec:type></ivec:TestPrint>
</ivec:param_set>
</ivec:contents>
</cmd>"#;

        let maint = parse_maintenance_capability(maint_xml).unwrap();
        assert_eq!(maint.cleaning.len(), 1);
        assert_eq!(maint.cleaning[0].kind, "regular");
        assert_eq!(maint.test_prints.len(), 1);
        assert_eq!(maint.test_prints[0].kind, "nozzle_check");
        assert_eq!(maint.test_prints[0].paper_sizes.len(), 2);
    }

    #[test]
    fn should_parse_mb5150_print_capabilities() {
        let print_xml = r#"<?xml version="1.0" encoding="utf-8" ?>
<cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/" xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/">
<ivec:contents>
<ivec:operation>GetCapabilityResponse</ivec:operation>
<ivec:param_set servicetype="print">
<ivec:response>OK</ivec:response>
<ivec:support_data_format>JPEG,RAW,PWGRaster</ivec:support_data_format>
<vcn:cigar_info>
<vcn:max_printarea_width>4800</vcn:max_printarea_width>
<vcn:total_mem_size_bytes>18350080</vcn:total_mem_size_bytes>
<vcn:deco_buffer_size>4</vcn:deco_buffer_size>
</vcn:cigar_info>
<ivec:max_pixels>9600,19200</ivec:max_pixels>
<ivec:min_pixels>16,16</ivec:min_pixels>
<ivec:papersize>iso_a4_210x297mm</ivec:papersize>
<ivec:printarea_border papersize="iso_a4_210x297mm">4800,6826</ivec:printarea_border>
<ivec:printarea_duplex papersize="iso_a4_210x297mm">4800,6779</ivec:printarea_duplex>
<ivec:margin_border papersize="iso_a4_210x297mm">300,340,500,340</ivec:margin_border>
<ivec:margin_duplex papersize="iso_a4_210x297mm">500,340,500,340</ivec:margin_duplex>
<ivec:papertype>stationery,photographic</ivec:papertype>
<ivec:borderlessprint papertype="stationery">OFF</ivec:borderlessprint>
<ivec:printcolormode papertype="stationery">color,monochrome</ivec:printcolormode>
<ivec:duplexprint papertype="stationery">ON,OFF</ivec:duplexprint>
<ivec:duplexprint papertype="photographic">OFF</ivec:duplexprint>
<ivec:stapleside>longside,shortside</ivec:stapleside>
<ivec:physicalinputbin>inputbin_p1</ivec:physicalinputbin>
<ivec:physicalinputbinid physicalinputbin="inputbin_p1">CASSETTE_07</ivec:physicalinputbinid>
<ivec:printquality type="simple">auto,best,normal</ivec:printquality>
</ivec:param_set>
</ivec:contents>
</cmd>"#;

        let cap = parse_print_capability(print_xml).unwrap();
        assert_eq!(cap.supported_formats, vec!["JPEG", "RAW", "PWGRaster"]);
        assert_eq!(cap.cigar_info.as_ref().unwrap().total_mem_size_bytes, Some(18_350_080));
        assert_eq!(cap.paper_sizes.len(), 1);
        assert_eq!(
            cap.paper_sizes[0].print_area_border,
            Some(PixelArea {
                width: 4800,
                height: 6826
            })
        );
        assert_eq!(cap.paper_types.len(), 2);
        assert!(cap.paper_types[0].duplex);
        assert!(!cap.paper_types[1].duplex);
        assert_eq!(cap.input_bins[0].hardware_id.as_deref(), Some("CASSETTE_07"));
        assert_eq!(cap.print_qualities, vec!["auto", "best", "normal"]);
    }
}
