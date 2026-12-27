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
}
