//! Canon IVEC XML request builders and operation response parser.
//!
//! Verified against `Command2CanonIJ` (`IJUtilityJobManager`) and live CHMP probes on the
//! Canon MAXIFY MB5150. See `docs/protocols/ivec-and-status.md`.

use crate::IvecError;
use serde::{Deserialize, Serialize};

/// Standard Canon IVEC command namespace.
pub const NS_IVEC: &str = "http://www.canon.com/ns/cmd/2008/07/common/";
/// Canon vendor extension namespace (`ModeShift`, `msi`, `tca`, `hri`, `pdr`, `cigar_info`).
pub const NS_VCN: &str = "http://www.canon.com/ns/cmd/2008/07/canon/";
/// Canon WDP/print status namespace (`IJPrinterStatus`, `ReadData`).
pub const NS_CIJN: &str = "http://www.canon.com/ns/wdp/2008/01/print/";

/// IVEC `<ivec:param_set servicetype="...">` targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceType {
    /// Print service (`servicetype="print"`).
    Print,
    /// Maintenance service (`servicetype="maintenance"`).
    Maintenance,
    /// Device-wide service (`servicetype="device"`).
    Device,
}

impl ServiceType {
    /// Wire attribute string for `servicetype`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Print => "print",
            Self::Maintenance => "maintenance",
            Self::Device => "device",
        }
    }
}

/// Optional job metadata embedded inside `<ivec:operation>StartJob</ivec:operation>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IvecJobMetadata {
    /// Document/job name.
    pub job_name: String,
    /// User name.
    pub user_name: String,
    /// Originating host name.
    pub computer_name: String,
    /// Free-form job description or UUID.
    pub job_description: String,
}

/// Parsed generic IVEC operation response (`StartJobResponse`, `VendorCmdResponse`, `EndJobResponse`, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationResponse {
    /// Operation name (e.g. `"StartJobResponse"`, `"VendorCmdResponse"`).
    pub operation: String,
    /// Response code (e.g. `"OK"`).
    pub response: String,
    /// Optional detail string on error.
    pub response_detail: Option<String>,
    /// Printer-assigned job ID (returned by `StartJobResponse`).
    pub job_id: Option<String>,
}

impl OperationResponse {
    /// Returns `Ok(())` if `<ivec:response>` is `"OK"`, else `IvecError::CommandRejected`.
    pub fn ensure_ok(&self) -> Result<(), IvecError> {
        if self.response == "OK" {
            Ok(())
        } else {
            Err(IvecError::CommandRejected {
                operation: self.operation.clone(),
                response: self.response.clone(),
                detail: self.response_detail.clone().unwrap_or_default(),
            })
        }
    }
}

/// Escape text safely for XML element content.
pub(crate) fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Wrap text in a CDATA section, safely splitting any embedded `]]>` sequence.
pub(crate) fn wrap_cdata(s: &str) -> String {
    let safe = s.replace("]]>", "]]]]><![CDATA[>");
    format!("<![CDATA[{safe}]]>")
}

/// Build an IVEC `GetStatus` XML request.
pub fn build_get_status(service: ServiceType) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>GetStatus</ivec:operation><ivec:param_set servicetype=\"{}\"></ivec:param_set></ivec:contents></cmd>",
        service.as_str()
    )
}

/// Build an IVEC `GetCapability` XML request.
pub fn build_get_capability(service: ServiceType) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>GetCapability</ivec:operation><ivec:param_set servicetype=\"{}\"></ivec:param_set></ivec:contents></cmd>",
        service.as_str()
    )
}

/// Build an IVEC `PowerOn` XML request (Canon uses `"ModeA"`).
pub fn build_power_on(mode: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>PowerOn</ivec:operation><ivec:param_set servicetype=\"device\"><ivec:poweronmode>{}</ivec:poweronmode></ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(mode)
    )
}

/// Build an IVEC `PowerOff` XML request (`Command2CanonIJ` `0x10002f0cb`).
pub fn build_power_off() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>PowerOff</ivec:operation><ivec:param_set servicetype=\"device\"></ivec:param_set></ivec:contents></cmd>"
    )
}

/// Build an IVEC `StartJob` XML request.
pub fn build_start_job(job_id: &str, bidi: bool, meta: Option<&IvecJobMetadata>) -> String {
    let bidi_flag = if bidi { "1" } else { "0" };
    let id = escape_xml_text(job_id);
    match meta {
        Some(m) => format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>StartJob</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{id}</ivec:jobID><ivec:bidi>{bidi_flag}</ivec:bidi><ivec:jobname>{}</ivec:jobname><ivec:username>{}</ivec:username><ivec:computername>{}</ivec:computername><ivec:job_description>{}</ivec:job_description></ivec:param_set></ivec:contents></cmd>",
            wrap_cdata(&m.job_name),
            wrap_cdata(&m.user_name),
            wrap_cdata(&m.computer_name),
            wrap_cdata(&m.job_description),
        ),
        None => format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>StartJob</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{id}</ivec:jobID><ivec:bidi>{bidi_flag}</ivec:bidi></ivec:param_set></ivec:contents></cmd>"
        ),
    }
}

/// Build an IVEC `EndJob` XML request.
pub fn build_end_job(job_id: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>EndJob</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{}</ivec:jobID></ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(job_id)
    )
}

/// IVEC `SendData` payload format (`<ivec:format>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendDataFormat {
    /// PWG Raster v2 single-page stream (`PWGRaster`).
    PwgRaster,
    /// Raw JPEG image (`JPEG`).
    Jpeg,
    /// Canon JPEG page stream (`JPEGPAGE`).
    JpegPage,
}

impl SendDataFormat {
    /// Wire `<ivec:format>` token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PwgRaster => "PWGRaster",
            Self::Jpeg => "JPEG",
            Self::JpegPage => "JPEGPAGE",
        }
    }
}

/// IVEC `<ivec:printcolormode>` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrintColorMode {
    Color,
    Monochrome,
}

impl PrintColorMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Monochrome => "monochrome",
        }
    }
}

/// IVEC `<ivec:duplexprint>` + `<ivec:stapleside>` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplexMode {
    Off,
    LongEdge,
    ShortEdge,
}

impl DuplexMode {
    /// Whether duplex printing is enabled.
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Optional `<ivec:stapleside>` token (`None` when simplex).
    pub const fn staple_side(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::LongEdge => Some("longside"),
            Self::ShortEdge => Some("shortside"),
        }
    }
}

/// IVEC `<ivec:printquality>` setting (`auto`, `normal`, `best` on MB5150).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrintQuality {
    Auto,
    Normal,
    Best,
}

impl PrintQuality {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Normal => "normal",
            Self::Best => "best",
        }
    }
}

/// IVEC `SetJobConfiguration` `<ivec:mismatch_mode>` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MismatchMode {
    None,
    Auto,
}

impl MismatchMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Auto => "auto",
        }
    }
}

/// Configuration sent in IVEC `SetConfiguration(servicetype="print")`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintJobConfig {
    /// PWG paper size token (e.g. `"iso_a4_210x297mm"`).
    pub paper_size: String,
    /// IVEC paper type token (e.g. `"stationery"`).
    pub paper_type: String,
    /// Borderless flag (`false` -> `"OFF"`, required on MB5150).
    pub borderless: bool,
    /// Color or monochrome print mode.
    pub color_mode: PrintColorMode,
    /// Simplex or auto-duplex binding edge.
    pub duplex: DuplexMode,
    /// Optional `<ivec:printquality>` token (`auto`, `normal`, `best`).
    pub quality: Option<PrintQuality>,
}

/// Build an IVEC `SetJobConfiguration` XML request (`CLSS_MakeCommand_SetJobConfiguration`).
///
/// If `datetime_yyyymmddhhmmss` is supplied, it must be 14 ASCII digits (`YYYYMMDDHHMMSS`).
pub fn build_set_job_configuration(
    job_id: &str,
    mismatch_mode: MismatchMode,
    datetime_yyyymmddhhmmss: Option<&str>,
) -> Result<String, IvecError> {
    if job_id.trim().is_empty() {
        return Err(IvecError::InvalidParameter(
            "job_id must not be empty".to_string(),
        ));
    }
    let dt_tag = match datetime_yyyymmddhhmmss {
        Some(dt) => {
            if dt.len() != 14 || !dt.bytes().all(|b| b.is_ascii_digit()) {
                return Err(IvecError::InvalidParameter(format!(
                    "datetime must be 14 ASCII digits (YYYYMMDDHHMMSS), got {dt:?}"
                )));
            }
            format!("<ivec:datetime>{dt}</ivec:datetime>")
        }
        None => String::new(),
    };
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>SetJobConfiguration</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{}</ivec:jobID><ivec:mismatch_mode>{}</ivec:mismatch_mode>{dt_tag}</ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(job_id),
        mismatch_mode.as_str(),
    ))
}

/// Build an IVEC `SetConfiguration(servicetype="print")` XML request (`CLSS_MakeCommand_SetConfigurationNS`).
pub fn build_set_configuration(job_id: &str, cfg: &PrintJobConfig) -> Result<String, IvecError> {
    if job_id.trim().is_empty() {
        return Err(IvecError::InvalidParameter(
            "job_id must not be empty".to_string(),
        ));
    }
    if cfg.paper_size.trim().is_empty() {
        return Err(IvecError::InvalidParameter(
            "paper_size must not be empty".to_string(),
        ));
    }
    if cfg.paper_type.trim().is_empty() {
        return Err(IvecError::InvalidParameter(
            "paper_type must not be empty".to_string(),
        ));
    }

    let borderless = if cfg.borderless { "ON" } else { "OFF" };
    let duplex_flag = if cfg.duplex.is_enabled() { "ON" } else { "OFF" };
    let staple_tag = match cfg.duplex.staple_side() {
        Some(side) => format!("<ivec:stapleside>{side}</ivec:stapleside>"),
        None => String::new(),
    };
    let quality_tag = match cfg.quality {
        Some(q) => format!("<ivec:printquality>{}</ivec:printquality>", q.as_str()),
        None => String::new(),
    };

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>SetConfiguration</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{}</ivec:jobID><ivec:papersize>{}</ivec:papersize><ivec:papertype>{}</ivec:papertype><ivec:borderlessprint>{borderless}</ivec:borderlessprint><ivec:printcolormode>{}</ivec:printcolormode><ivec:duplexprint>{duplex_flag}</ivec:duplexprint>{staple_tag}{quality_tag}</ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(job_id),
        escape_xml_text(&cfg.paper_size),
        escape_xml_text(&cfg.paper_type),
        cfg.color_mode.as_str(),
    ))
}

/// Build an IVEC `VendorCmd` `SetPageConfiguration` request (`CLSS_MakeCommand_SetPageConfiguration2`).
pub fn build_set_page_configuration(job_id: &str, has_next_page: bool) -> String {
    let next = if has_next_page { "ON" } else { "OFF" };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\" xmlns:vcn=\"{NS_VCN}\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{}</ivec:jobID><vcn:ijoperation>SetPageConfiguration</vcn:ijoperation><vcn:nextpage>{next}</vcn:nextpage></ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(job_id),
    )
}

/// Build an IVEC `SendData` request (`CLSS_MakeCommand_SendDataPWGRaster` / `sub_cc30`).
pub fn build_send_data(
    job_id: &str,
    format: SendDataFormat,
    data_size: usize,
) -> Result<String, IvecError> {
    if job_id.trim().is_empty() {
        return Err(IvecError::InvalidParameter(
            "job_id must not be empty".to_string(),
        ));
    }
    if data_size == 0 {
        return Err(IvecError::InvalidParameter(
            "SendData datasize must be greater than zero".to_string(),
        ));
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>SendData</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{}</ivec:jobID><ivec:format>{}</ivec:format><ivec:datasize>{data_size}</ivec:datasize></ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(job_id),
        format.as_str(),
    ))
}

/// Build an IVEC `CancelJob` XML request (`CLSS_MakeCommand_CancelJob`).
pub fn build_cancel_job(service: ServiceType, job_id: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>CancelJob</ivec:operation><ivec:param_set servicetype=\"{}\"><ivec:jobID>{}</ivec:jobID></ivec:param_set></ivec:contents></cmd>",
        service.as_str(),
        escape_xml_text(job_id),
    )
}

/// Build an IVEC `VendorCmd` `ModeShift` (`ijmode="1"`) request to enter BJL/BJRaster3 mode.
pub fn build_mode_shift_enter(job_id: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\" xmlns:vcn=\"{NS_VCN}\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>{}</ivec:jobID><vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>1</vcn:ijmode></ivec:param_set></ivec:contents></cmd>",
        escape_xml_text(job_id)
    )
}

/// Build an IVEC `VendorCmd` `ModeShift` (`ijmode="2"`) request for out-of-job control/SSR commands.
pub fn build_mode_shift_control() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\" xmlns:vcn=\"{NS_VCN}\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>2</vcn:ijmode></ivec:param_set></ivec:contents></cmd>"
    )
}

/// Helper to locate a direct child element matching `(namespace, local_name)`.
pub(crate) fn find_child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    ns: &str,
    local: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == local && n.tag_name().namespace() == Some(ns))
}

/// Helper to read trimmed text of a direct child element (returns `None` if absent or empty).
pub(crate) fn child_text(node: roxmltree::Node<'_, '_>, ns: &str, local: &str) -> Option<String> {
    let child = find_child(node, ns, local)?;
    let text: String = child
        .children()
        .filter_map(|c| c.text())
        .collect::<String>();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Helper to read raw (untrimmed) text/CDATA of a direct child element.
pub(crate) fn child_text_raw(node: roxmltree::Node<'_, '_>, ns: &str, local: &str) -> Option<String> {
    let child = find_child(node, ns, local)?;
    let text: String = child
        .children()
        .filter_map(|c| c.text())
        .collect::<String>();
    if text.is_empty() { None } else { Some(text) }
}

/// Parse `<ivec:contents>` and `<ivec:operation>` from any IVEC response XML.
pub(crate) fn parse_ivec_contents<'a>(
    doc: &'a roxmltree::Document<'a>,
) -> Result<(roxmltree::Node<'a, 'a>, String), IvecError> {
    let root = doc.root_element();
    let contents = find_child(root, NS_IVEC, "contents")
        .ok_or(IvecError::MissingElement("ivec:contents"))?;
    let operation = child_text(contents, NS_IVEC, "operation")
        .ok_or(IvecError::MissingElement("ivec:operation"))?;
    Ok((contents, operation))
}

/// Locate `<ivec:param_set servicetype="...">` under `<ivec:contents>`.
pub(crate) fn find_param_set<'a>(
    contents: roxmltree::Node<'a, 'a>,
    service: ServiceType,
) -> Option<roxmltree::Node<'a, 'a>> {
    contents.children().find(|n| {
        n.is_element()
            && n.tag_name().name() == "param_set"
            && n.tag_name().namespace() == Some(NS_IVEC)
            && n.attribute("servicetype") == Some(service.as_str())
    })
}

/// Parse a generic IVEC response (`StartJobResponse`, `EndJobResponse`, `VendorCmdResponse`, `PowerOnResponse`, `PowerOffResponse`).
pub fn parse_operation_response(xml: &str) -> Result<OperationResponse, IvecError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| IvecError::XmlParse(e.to_string()))?;
    let (contents, operation) = parse_ivec_contents(&doc)?;

    let param_set = find_param_set(contents, ServiceType::Print)
        .or_else(|| find_param_set(contents, ServiceType::Device))
        .or_else(|| find_param_set(contents, ServiceType::Maintenance))
        .ok_or(IvecError::MissingElement("ivec:param_set"))?;

    let response =
        child_text(param_set, NS_IVEC, "response").ok_or(IvecError::MissingElement("ivec:response"))?;
    let response_detail = child_text(param_set, NS_IVEC, "response_detail");
    let job_id = child_text(param_set, NS_IVEC, "jobID");

    Ok(OperationResponse {
        operation,
        response,
        response_detail,
        job_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_match_canon_command2canonij_ivec_templates() {
        assert_eq!(
            build_power_off(),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>PowerOff</ivec:operation><ivec:param_set servicetype=\"device\"></ivec:param_set></ivec:contents></cmd>"
        );
        assert_eq!(
            build_power_on("ModeA"),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>PowerOn</ivec:operation><ivec:param_set servicetype=\"device\"><ivec:poweronmode>ModeA</ivec:poweronmode></ivec:param_set></ivec:contents></cmd>"
        );
        assert_eq!(
            build_mode_shift_enter("00000042"),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\" xmlns:vcn=\"http://www.canon.com/ns/cmd/2008/07/canon/\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000042</ivec:jobID><vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>1</vcn:ijmode></ivec:param_set></ivec:contents></cmd>"
        );
        assert_eq!(
            build_mode_shift_control(),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\" xmlns:vcn=\"http://www.canon.com/ns/cmd/2008/07/canon/\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>2</vcn:ijmode></ivec:param_set></ivec:contents></cmd>"
        );
    }

    #[test]
    fn should_escape_cdata_terminator_in_start_job_metadata() {
        let meta = IvecJobMetadata {
            job_name: "a]]>b".to_string(),
            user_name: "u".to_string(),
            computer_name: "h".to_string(),
            job_description: "d".to_string(),
        };
        let xml = build_start_job("00000001", true, Some(&meta));
        let doc = roxmltree::Document::parse(&xml).expect("must be well-formed XML");
        let (contents, op) = parse_ivec_contents(&doc).unwrap();
        assert_eq!(op, "StartJob");
        let ps = find_param_set(contents, ServiceType::Print).unwrap();
        assert_eq!(child_text(ps, NS_IVEC, "jobname").as_deref(), Some("a]]>b"));
    }

    #[test]
    fn should_parse_start_job_response_and_detect_rejection() {
        let ok_xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>StartJobResponse</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:response>OK</ivec:response><ivec:jobID>00000007</ivec:jobID></ivec:param_set></ivec:contents></cmd>"
        );
        let parsed = parse_operation_response(&ok_xml).unwrap();
        assert_eq!(parsed.job_id.as_deref(), Some("00000007"));
        assert!(parsed.ensure_ok().is_ok());

        let ng_xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents><ivec:operation>StartJobResponse</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:response>NG</ivec:response><ivec:response_detail>Busy</ivec:response_detail></ivec:param_set></ivec:contents></cmd>"
        );
        let parsed_ng = parse_operation_response(&ng_xml).unwrap();
        assert!(matches!(
            parsed_ng.ensure_ok(),
            Err(IvecError::CommandRejected { .. })
        ));
    }

    #[test]
    fn should_match_canon_cnijfilter2_print_job_xml_templates() {
        let sjc = build_set_job_configuration("00000002", MismatchMode::None, None).unwrap();
        assert_eq!(
            sjc,
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>SetJobConfiguration</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000002</ivec:jobID><ivec:mismatch_mode>none</ivec:mismatch_mode></ivec:param_set></ivec:contents></cmd>"
        );

        let sjc_dt =
            build_set_job_configuration("00000002", MismatchMode::None, Some("20261227143000"))
                .unwrap();
        assert!(sjc_dt.contains("<ivec:datetime>20261227143000</ivec:datetime>"));
        assert!(
            build_set_job_configuration("00000002", MismatchMode::None, Some("2026-12-27"))
                .is_err()
        );

        // Simplex SetConfiguration (no stapleside).
        let simplex_cfg = PrintJobConfig {
            paper_size: "iso_a4_210x297mm".to_string(),
            paper_type: "stationery".to_string(),
            borderless: false,
            color_mode: PrintColorMode::Color,
            duplex: DuplexMode::Off,
            quality: None,
        };
        assert_eq!(
            build_set_configuration("00000001", &simplex_cfg).unwrap(),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>SetConfiguration</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000001</ivec:jobID><ivec:papersize>iso_a4_210x297mm</ivec:papersize><ivec:papertype>stationery</ivec:papertype><ivec:borderlessprint>OFF</ivec:borderlessprint><ivec:printcolormode>color</ivec:printcolormode><ivec:duplexprint>OFF</ivec:duplexprint></ivec:param_set></ivec:contents></cmd>"
        );

        // Duplex long-edge SetConfiguration with printquality=best.
        let duplex_cfg = PrintJobConfig {
            paper_size: "iso_a4_210x297mm".to_string(),
            paper_type: "stationery".to_string(),
            borderless: false,
            color_mode: PrintColorMode::Monochrome,
            duplex: DuplexMode::LongEdge,
            quality: Some(PrintQuality::Best),
        };
        assert_eq!(
            build_set_configuration("00000001", &duplex_cfg).unwrap(),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>SetConfiguration</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000001</ivec:jobID><ivec:papersize>iso_a4_210x297mm</ivec:papersize><ivec:papertype>stationery</ivec:papertype><ivec:borderlessprint>OFF</ivec:borderlessprint><ivec:printcolormode>monochrome</ivec:printcolormode><ivec:duplexprint>ON</ivec:duplexprint><ivec:stapleside>longside</ivec:stapleside><ivec:printquality>best</ivec:printquality></ivec:param_set></ivec:contents></cmd>"
        );

        // SetPageConfiguration ON / OFF.
        assert_eq!(
            build_set_page_configuration("00000001", true),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\" xmlns:vcn=\"http://www.canon.com/ns/cmd/2008/07/canon/\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000001</ivec:jobID><vcn:ijoperation>SetPageConfiguration</vcn:ijoperation><vcn:nextpage>ON</vcn:nextpage></ivec:param_set></ivec:contents></cmd>"
        );
        assert_eq!(
            build_set_page_configuration("00000001", false),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\" xmlns:vcn=\"http://www.canon.com/ns/cmd/2008/07/canon/\"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000001</ivec:jobID><vcn:ijoperation>SetPageConfiguration</vcn:ijoperation><vcn:nextpage>OFF</vcn:nextpage></ivec:param_set></ivec:contents></cmd>"
        );

        // SendData PWGRaster + zero-size rejection.
        assert_eq!(
            build_send_data("00000001", SendDataFormat::PwgRaster, 123456).unwrap(),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>SendData</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000001</ivec:jobID><ivec:format>PWGRaster</ivec:format><ivec:datasize>123456</ivec:datasize></ivec:param_set></ivec:contents></cmd>"
        );
        assert!(build_send_data("00000001", SendDataFormat::PwgRaster, 0).is_err());

        // CancelJob.
        assert_eq!(
            build_cancel_job(ServiceType::Print, "00000001"),
            "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"http://www.canon.com/ns/cmd/2008/07/common/\"><ivec:contents><ivec:operation>CancelJob</ivec:operation><ivec:param_set servicetype=\"print\"><ivec:jobID>00000001</ivec:jobID></ivec:param_set></ivec:contents></cmd>"
        );

        // Verify all generated XML documents parse cleanly with roxmltree.
        for doc in [
            sjc,
            sjc_dt,
            build_set_configuration("00000001", &duplex_cfg).unwrap(),
            build_set_page_configuration("00000001", true),
            build_send_data("00000001", SendDataFormat::PwgRaster, 64).unwrap(),
            build_cancel_job(ServiceType::Print, "00000001"),
        ] {
            roxmltree::Document::parse(&doc).expect("generated IVEC XML must be well-formed");
        }
    }
}
