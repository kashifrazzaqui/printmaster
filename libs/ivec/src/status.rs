//! Parser for Canon IVEC `GetStatusResponse` XML.

use crate::bscce::{BscceStatus, MaintenanceSettings, parse_bscce};
use crate::xml::{
    NS_CIJN, NS_IVEC, NS_VCN, ServiceType, child_text, child_text_raw, find_child, find_param_set,
    parse_ivec_contents,
};
use crate::IvecError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Loaded paper registration for one physical input bin (e.g. `inputbin_p1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrayMediaInfo {
    /// Physical bin identifier (`inputbin_p1`, etc.).
    pub input_bin: String,
    /// Registered paper type (`stationery`, `photographic`, etc.).
    pub paper_type: Option<String>,
    /// Registered paper size (`iso_a4_210x297mm`, etc.).
    pub paper_size: Option<String>,
    /// Paper width in hundredths of a millimeter (`21000` = 210.00 mm).
    pub width_hundredths_mm: Option<u32>,
    /// Paper height in hundredths of a millimeter (`29700` = 297.00 mm).
    pub height_hundredths_mm: Option<u32>,
}

/// Structured ink tank marker entry from `<ivec:marker_info><ivec:ink>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InkMarker {
    /// Tank model string (e.g. `PGI-2500<Y>SETUP`).
    pub model: Option<String>,
    /// Color code (`Y`, `BK`, `C`, `M`).
    pub color: String,
    /// UI warning icon (`none`, `low`, `out`, `unknown`).
    pub icon: Option<String>,
    /// Remaining level (`0..=100`), or `None` if non-numeric / unknown.
    pub level: Option<u8>,
    /// Vendor tank auth/condition (`AC`).
    pub tca: Option<String>,
    /// Physical slot display order (`1..=4`).
    pub order: Option<u8>,
}

/// Active job information reported inside `<ivec:jobinfo jobID="...">`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveIvecJob {
    /// Active job ID.
    pub job_id: String,
    /// User name if present.
    pub username: Option<String>,
    /// Computer name if present.
    pub computername: Option<String>,
    /// Job description if present.
    pub job_description: Option<String>,
}

/// Complete parsed IVEC `GetStatusResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterStatus {
    /// IVEC `<ivec:response>` (`"OK"`).
    pub response: String,
    /// Optional `<ivec:response_detail>`.
    pub response_detail: Option<String>,
    /// High-level IVEC `<ivec:status>` (`"idle"`, `"processing"`, etc.).
    pub status: Option<String>,
    /// Optional `<ivec:status_detail>`.
    pub status_detail: Option<String>,
    /// Active support code from `<ivec:current_support_code>` if any.
    pub current_support_code: Option<String>,
    /// Embedded BSCCe telemetry (from `<cijn:IJPrinterStatus><cijn:ReadData>`).
    pub bscce: Option<BscceStatus>,
    /// Registered media per physical input tray.
    pub trays: Vec<TrayMediaInfo>,
    /// Ordered ink tank markers from `<ivec:marker_info>`.
    pub markers: Vec<InkMarker>,
    /// Head region info (`<vcn:hri>`).
    pub hri: Option<String>,
    /// Printer destination region (`<vcn:pdr>`).
    pub pdr: Option<String>,
    /// Maintenance settings merged from BSCCe `MSI` and `<vcn:msi>`.
    pub settings: MaintenanceSettings,
    /// Active print job info if a job is in progress.
    pub active_print_job: Option<ActiveIvecJob>,
    /// Active maintenance job info if maintenance is in progress.
    pub active_maintenance_job: Option<ActiveIvecJob>,
}

/// Parse a Canon IVEC `GetStatusResponse` XML document.
pub fn parse_status_response(xml: &str) -> Result<PrinterStatus, IvecError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| IvecError::XmlParse(e.to_string()))?;
    let (contents, operation) = parse_ivec_contents(&doc)?;
    if operation != "GetStatusResponse" {
        return Err(IvecError::XmlParse(format!(
            "expected GetStatusResponse, got {operation:?}"
        )));
    }

    let ps = find_param_set(contents, ServiceType::Print)
        .ok_or(IvecError::MissingElement("ivec:param_set[print]"))?;

    let response =
        child_text(ps, NS_IVEC, "response").ok_or(IvecError::MissingElement("ivec:response"))?;
    let response_detail = child_text(ps, NS_IVEC, "response_detail");
    let status = child_text(ps, NS_IVEC, "status");
    let status_detail = child_text(ps, NS_IVEC, "status_detail");
    let current_support_code = child_text(ps, NS_IVEC, "current_support_code");

    // Parse embedded BSCCe CDATA.
    let bscce = if let Some(ij_status) = find_child(ps, NS_CIJN, "IJPrinterStatus") {
        if let Some(raw_data) = child_text_raw(ij_status, NS_CIJN, "ReadData") {
            Some(parse_bscce(&raw_data)?)
        } else {
            None
        }
    } else {
        None
    };

    // Group tray media elements by physicalinputbin attribute.
    let mut tray_map: BTreeMap<String, TrayMediaInfo> = BTreeMap::new();
    for child in ps.children().filter(|n| n.is_element()) {
        if child.tag_name().namespace() != Some(NS_IVEC) {
            continue;
        }
        let Some(bin) = child.attribute("physicalinputbin") else {
            continue;
        };
        let text = child.text().map(str::trim).filter(|s| !s.is_empty());
        let entry = tray_map
            .entry(bin.to_string())
            .or_insert_with(|| TrayMediaInfo {
                input_bin: bin.to_string(),
                ..TrayMediaInfo::default()
            });
        match child.tag_name().name() {
            "currentpapertype" => entry.paper_type = text.map(str::to_string),
            "currentpapersize" => entry.paper_size = text.map(str::to_string),
            "current_papersize_width" => {
                entry.width_hundredths_mm = text.and_then(|s| s.parse::<u32>().ok());
            }
            "current_papersize_height" => {
                entry.height_hundredths_mm = text.and_then(|s| s.parse::<u32>().ok());
            }
            _ => {}
        }
    }

    // Parse <ivec:marker_info><ivec:ink> entries.
    let mut markers = Vec::new();
    if let Some(marker_info) = find_child(ps, NS_IVEC, "marker_info") {
        for ink in marker_info.children().filter(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some(NS_IVEC)
                && n.tag_name().name() == "ink"
        }) {
            let Some(color) = child_text(ink, NS_IVEC, "color") else {
                continue;
            };
            markers.push(InkMarker {
                model: child_text(ink, NS_IVEC, "model"),
                color,
                icon: child_text(ink, NS_IVEC, "icon"),
                level: child_text(ink, NS_IVEC, "level").and_then(|s| s.parse::<u8>().ok()),
                tca: child_text(ink, NS_VCN, "tca"),
                order: child_text(ink, NS_IVEC, "order").and_then(|s| s.parse::<u8>().ok()),
            });
        }
    }

    let hri = child_text(ps, NS_VCN, "hri");
    let pdr = child_text(ps, NS_VCN, "pdr");

    // Start from BSCCe MSI and overlay any structured <vcn:msi> items.
    let mut settings = bscce
        .as_ref()
        .map(|b| b.msi.clone())
        .unwrap_or_default();
    if let Some(msi_node) = find_child(ps, NS_VCN, "msi") {
        for item in msi_node.children().filter(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some(NS_VCN)
                && n.tag_name().name() == "item"
        }) {
            if let (Some(ty), Some(val)) = (item.attribute("type"), item.text()) {
                let mut chars = ty.chars();
                if let (Some(c), None) = (chars.next(), chars.next()) {
                    settings.apply_item(c, val);
                }
            }
        }
    }

    let active_print_job = parse_job_info(ps);
    let active_maintenance_job =
        find_param_set(contents, ServiceType::Maintenance).and_then(parse_job_info);

    Ok(PrinterStatus {
        response,
        response_detail,
        status,
        status_detail,
        current_support_code,
        bscce,
        trays: tray_map.into_values().collect(),
        markers,
        hri,
        pdr,
        settings,
        active_print_job,
        active_maintenance_job,
    })
}

fn parse_job_info(param_set: roxmltree::Node<'_, '_>) -> Option<ActiveIvecJob> {
    let job_node = find_child(param_set, NS_IVEC, "jobinfo")?;
    let job_id = job_node.attribute("jobID")?.trim();
    if job_id.is_empty() {
        return None;
    }
    Some(ActiveIvecJob {
        job_id: job_id.to_string(),
        username: child_text(job_node, NS_IVEC, "username"),
        computername: child_text(job_node, NS_IVEC, "computername"),
        job_description: child_text(job_node, NS_IVEC, "job_description"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bscce::{PaperGapState, PlainPaperFeeder, SilentModeState};

    const LIVE_STATUS_XML: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"
xmlns:cijn="http://www.canon.com/ns/wdp/2008/01/print/"
xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/">
<ivec:contents>
<ivec:operation>GetStatusResponse</ivec:operation>
<ivec:param_set servicetype="print">
<ivec:response>OK</ivec:response>
<ivec:response_detail></ivec:response_detail>
<ivec:status>idle</ivec:status>
<ivec:status_detail/>
<cijn:IJPrinterStatus>
<cijn:Name>BSCCe</cijn:Name>
<cijn:ReadData><![CDATA[BST:00;PID:00,00,00;CHD:CL;LVR:GAL,AT;MID:243F9A;CTK:Y,SET,/,BK,SET,/,C,SET,/,M,SET;CIR:Y=070,BK=030,C=070,M=070;DJS:NO;DBS:NO;DWS:NO;DOC:4,00,NO;DSC:NO;FSI:04;HRI:D;MSI:DAT,E2,HFSF,JOFF,K21000700;PDR:4;HRC:NO;TCA:Y,AC,/,BK,AC,/,C,AC,/,M,AC;DSI:21,000A,/,31,0013,/,22,0000,/,32,0000,/,2F,00E0,/,3F,01BC;TNI:Y,PGI-2500<Y>SETUP,/,BK,PGI-2500<BK>SETUP,/,C,PGI-2500<C>SETUP,/,M,PGI-2500<M>SETUP;]]></cijn:ReadData>
<cijn:NumberOfBytes>391</cijn:NumberOfBytes>
</cijn:IJPrinterStatus>
<ivec:current_support_code/>
<ivec:currentpapertype physicalinputbin="inputbin_p1">stationery</ivec:currentpapertype>
<ivec:currentpapersize physicalinputbin="inputbin_p1">iso_a4_210x297mm</ivec:currentpapersize>
<ivec:current_papersize_width physicalinputbin="inputbin_p1">21000</ivec:current_papersize_width>
<ivec:current_papersize_height physicalinputbin="inputbin_p1">29700</ivec:current_papersize_height>
<ivec:marker_info>
<ivec:ink>
<ivec:model><![CDATA[PGI-2500<Y>SETUP]]></ivec:model>
<ivec:color>Y</ivec:color>
<ivec:icon>none</ivec:icon>
<ivec:level>70</ivec:level>
<vcn:tca>AC</vcn:tca>
<ivec:order>1</ivec:order>
</ivec:ink>
<ivec:ink>
<ivec:model><![CDATA[PGI-2500<BK>SETUP]]></ivec:model>
<ivec:color>BK</ivec:color>
<ivec:icon>none</ivec:icon>
<ivec:level>30</ivec:level>
<vcn:tca>AC</vcn:tca>
<ivec:order>2</ivec:order>
</ivec:ink>
</ivec:marker_info>
<vcn:hri>D</vcn:hri>
<vcn:pdr>4</vcn:pdr>
<vcn:msi>
<vcn:item type="D">auto</vcn:item>
<vcn:item type="E">2</vcn:item>
<vcn:item type="H">fsf</vcn:item>
<vcn:item type="J">OFF</vcn:item>
<vcn:item type="K">21000700</vcn:item>
</vcn:msi>
<ivec:jobinfo/>
</ivec:param_set>
<ivec:param_set servicetype="maintenance">
<ivec:jobinfo/>
</ivec:param_set>
</ivec:contents>
</cmd>"#;

    #[test]
    fn should_parse_live_mb5150_get_status_response() {
        let st = parse_status_response(LIVE_STATUS_XML).unwrap();
        assert_eq!(st.response, "OK");
        assert_eq!(st.status.as_deref(), Some("idle"));
        assert_eq!(st.current_support_code, None);
        assert_eq!(st.hri.as_deref(), Some("D"));
        assert_eq!(st.pdr.as_deref(), Some("4"));

        assert_eq!(st.trays.len(), 1);
        assert_eq!(st.trays[0].input_bin, "inputbin_p1");
        assert_eq!(st.trays[0].paper_type.as_deref(), Some("stationery"));
        assert_eq!(st.trays[0].paper_size.as_deref(), Some("iso_a4_210x297mm"));
        assert_eq!(st.trays[0].width_hundredths_mm, Some(21000));
        assert_eq!(st.trays[0].height_hundredths_mm, Some(29700));

        assert_eq!(st.markers.len(), 2);
        assert_eq!(st.markers[0].model.as_deref(), Some("PGI-2500<Y>SETUP"));
        assert_eq!(st.markers[0].level, Some(70));
        assert_eq!(st.markers[1].color, "BK");
        assert_eq!(st.markers[1].level, Some(30));

        assert_eq!(st.settings.paper_gap, Some(PaperGapState::Auto));
        assert_eq!(st.settings.dry_level, Some(2));
        assert_eq!(st.settings.plain_paper_feeder, Some(PlainPaperFeeder::Fsf));
        assert_eq!(st.settings.silent_mode, Some(SilentModeState::Off));
        assert_eq!(st.settings.silent_start_time.as_deref(), Some("2100"));
        assert_eq!(st.settings.silent_end_time.as_deref(), Some("0700"));

        let bscce = st.bscce.as_ref().expect("BSCCe parsed");
        assert!(bscce.is_idle());
        assert_eq!(bscce.dsi.len(), 6);
        assert_eq!(st.active_print_job, None);
        assert_eq!(st.active_maintenance_job, None);
    }
}
