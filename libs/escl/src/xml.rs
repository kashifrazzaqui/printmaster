//! eSCL v2.5 XML parsers (`ScannerCapabilities`, `ScannerStatus`) and `ScanSettings` builder.

use crate::{
    DiscreteResolution, EsclError, InputSourceCaps, IntRangeSupport, ScanJobInfo, ScanSettings,
    ScannerCapabilities, ScannerStatus,
};
use roxmltree::{Document, Node};

/// Mopria eSCL XML namespace.
pub const NS_SCAN: &str = "http://schemas.hp.com/imaging/escl/2011/05/03";
/// PWG Semantic Model XML namespace.
pub const NS_PWG: &str = "http://www.pwg.org/schemas/2010/12/sm";

/// Parse an eSCL `/eSCL/ScannerCapabilities` XML response.
pub fn parse_scanner_capabilities(xml: &str) -> Result<ScannerCapabilities, EsclError> {
    let doc = Document::parse(xml).map_err(|e| EsclError::XmlParse(e.to_string()))?;
    let root = doc.root_element();
    if root.tag_name().name() != "ScannerCapabilities" {
        return Err(EsclError::MissingElement("scan:ScannerCapabilities"));
    }

    let version = child_text_any_ns(root, "Version")
        .ok_or(EsclError::MissingElement("pwg:Version"))?;
    let make_and_model = child_text_any_ns(root, "MakeAndModel");
    let serial_number = child_text_any_ns(root, "SerialNumber");

    let platen = find_child_any_ns(root, "Platen")
        .and_then(|p| find_child_any_ns(p, "PlatenInputCaps"))
        .map(parse_input_source_caps)
        .transpose()?;

    let adf_node = find_child_any_ns(root, "Adf");
    let adf_simplex = adf_node
        .and_then(|a| find_child_any_ns(a, "AdfSimplexInputCaps"))
        .map(parse_input_source_caps)
        .transpose()?;
    let adf_duplex = adf_node
        .and_then(|a| find_child_any_ns(a, "AdfDuplexInputCaps"))
        .map(parse_input_source_caps)
        .transpose()?;
    let adf_feeder_capacity = adf_node.and_then(|a| child_u32_any_ns(a, "FeederCapacity"));
    let adf_options = adf_node
        .and_then(|a| find_child_any_ns(a, "AdfOptions"))
        .map(|opts| collect_child_texts_any_ns(opts, "AdfOption"))
        .unwrap_or_default();

    let compression_factor = find_child_any_ns(root, "CompressionFactorSupport")
        .and_then(parse_int_range_support);
    let sharpen = find_child_any_ns(root, "SharpenSupport").and_then(parse_int_range_support);
    let supported_media_types = find_child_any_ns(root, "SupportedMediaTypes")
        .map(|m| collect_child_texts_any_ns(m, "MediaType"))
        .unwrap_or_default();

    Ok(ScannerCapabilities {
        version,
        make_and_model,
        serial_number,
        platen,
        adf_simplex,
        adf_duplex,
        adf_feeder_capacity,
        adf_options,
        compression_factor,
        sharpen,
        supported_media_types,
    })
}

fn parse_input_source_caps(node: Node<'_, '_>) -> Result<InputSourceCaps, EsclError> {
    let min_width = child_u32_any_ns(node, "MinWidth")
        .ok_or(EsclError::MissingElement("scan:MinWidth"))?;
    let max_width = child_u32_any_ns(node, "MaxWidth")
        .ok_or(EsclError::MissingElement("scan:MaxWidth"))?;
    let min_height = child_u32_any_ns(node, "MinHeight")
        .ok_or(EsclError::MissingElement("scan:MinHeight"))?;
    let max_height = child_u32_any_ns(node, "MaxHeight")
        .ok_or(EsclError::MissingElement("scan:MaxHeight"))?;
    let max_scan_regions = child_u32_any_ns(node, "MaxScanRegions");

    let mut color_modes = Vec::new();
    let mut default_color_mode = None;
    let mut content_types = Vec::new();
    let mut document_formats = Vec::new();
    let mut document_formats_ext = Vec::new();
    let mut default_document_format = None;
    let mut discrete_resolutions = Vec::new();

    if let Some(profiles) = find_child_any_ns(node, "SettingProfiles") {
        for profile in profiles
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "SettingProfile")
        {
            if let Some(cms) = find_child_any_ns(profile, "ColorModes") {
                for cm in cms
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "ColorMode")
                {
                    if let Some(txt) = trimmed_text(cm) {
                        if has_default_true(cm) && default_color_mode.is_none() {
                            default_color_mode = Some(txt.clone());
                        }
                        if !color_modes.contains(&txt) {
                            color_modes.push(txt);
                        }
                    }
                }
            }
            if let Some(cts) = find_child_any_ns(profile, "ContentTypes") {
                for txt in collect_child_texts_any_ns(cts, "ContentType") {
                    if !content_types.contains(&txt) {
                        content_types.push(txt);
                    }
                }
            }
            if let Some(dfs) = find_child_any_ns(profile, "DocumentFormats") {
                for df in dfs.children().filter(|n| n.is_element()) {
                    let name = df.tag_name().name();
                    let Some(txt) = trimmed_text(df) else {
                        continue;
                    };
                    if has_default_true(df) && default_document_format.is_none() {
                        default_document_format = Some(txt.clone());
                    }
                    if name == "DocumentFormat" && !document_formats.contains(&txt) {
                        document_formats.push(txt);
                    } else if name == "DocumentFormatExt" && !document_formats_ext.contains(&txt) {
                        document_formats_ext.push(txt);
                    }
                }
            }
            if let Some(res_root) = find_child_any_ns(profile, "SupportedResolutions") {
                if let Some(disc) = find_child_any_ns(res_root, "DiscreteResolutions") {
                    for dr in disc
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "DiscreteResolution")
                    {
                        let x_node = find_child_any_ns(dr, "XResolution");
                        let y_node = find_child_any_ns(dr, "YResolution");
                        if let (Some(xn), Some(yn)) = (x_node, y_node) {
                            let x_val = trimmed_text(xn).and_then(|s| s.parse::<u32>().ok());
                            let y_val = trimmed_text(yn).and_then(|s| s.parse::<u32>().ok());
                            if let (Some(x_resolution), Some(y_resolution)) = (x_val, y_val) {
                                let is_default = has_default_true(xn) || has_default_true(yn);
                                let entry = DiscreteResolution {
                                    x_resolution,
                                    y_resolution,
                                    is_default,
                                };
                                if !discrete_resolutions.iter().any(|r: &DiscreteResolution| {
                                    r.x_resolution == x_resolution && r.y_resolution == y_resolution
                                }) {
                                    discrete_resolutions.push(entry);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let intents = find_child_any_ns(node, "SupportedIntents")
        .map(|i| collect_child_texts_any_ns(i, "Intent"))
        .unwrap_or_default();
    let max_optical_x_resolution = child_u32_any_ns(node, "MaxOpticalXResolution");
    let max_optical_y_resolution = child_u32_any_ns(node, "MaxOpticalYResolution");

    Ok(InputSourceCaps {
        min_width,
        max_width,
        min_height,
        max_height,
        max_scan_regions,
        color_modes,
        default_color_mode,
        content_types,
        document_formats,
        document_formats_ext,
        default_document_format,
        discrete_resolutions,
        intents,
        max_optical_x_resolution,
        max_optical_y_resolution,
    })
}

fn parse_int_range_support(node: Node<'_, '_>) -> Option<IntRangeSupport> {
    let min = child_u32_any_ns(node, "Min")?;
    let max = child_u32_any_ns(node, "Max")?;
    let normal = child_u32_any_ns(node, "Normal");
    let step = child_u32_any_ns(node, "Step");
    Some(IntRangeSupport {
        min,
        max,
        normal,
        step,
    })
}

/// Parse an eSCL `/eSCL/ScannerStatus` XML response.
pub fn parse_scanner_status(xml: &str) -> Result<ScannerStatus, EsclError> {
    let doc = Document::parse(xml).map_err(|e| EsclError::XmlParse(e.to_string()))?;
    let root = doc.root_element();
    if root.tag_name().name() != "ScannerStatus" {
        return Err(EsclError::MissingElement("scan:ScannerStatus"));
    }

    let version = child_text_any_ns(root, "Version")
        .ok_or(EsclError::MissingElement("pwg:Version"))?;
    let state =
        child_text_any_ns(root, "State").ok_or(EsclError::MissingElement("pwg:State"))?;
    let adf_state = child_text_any_ns(root, "AdfState");

    let mut jobs = Vec::new();
    if let Some(jobs_node) = find_child_any_ns(root, "Jobs") {
        for j in jobs_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "JobInfo")
        {
            let job_state_reasons = find_child_any_ns(j, "JobStateReasons")
                .map(|r| collect_child_texts_any_ns(r, "JobStateReason"))
                .unwrap_or_default();
            jobs.push(ScanJobInfo {
                job_uri: child_text_any_ns(j, "JobUri"),
                job_uuid: child_text_any_ns(j, "JobUuid"),
                age_seconds: child_u32_any_ns(j, "Age"),
                images_completed: child_u32_any_ns(j, "ImagesCompleted"),
                images_to_transfer: child_u32_any_ns(j, "ImagesToTransfer"),
                job_state: child_text_any_ns(j, "JobState"),
                job_state_reasons,
            });
        }
    }

    Ok(ScannerStatus {
        version,
        state,
        adf_state,
        jobs,
    })
}

/// Validate `ScanSettings` against basic eSCL invariants and (when available) live `ScannerCapabilities`.
pub fn validate_scan_settings(
    settings: &ScanSettings,
    caps: Option<&ScannerCapabilities>,
) -> Result<(), EsclError> {
    if settings.version.trim().is_empty() {
        return Err(EsclError::InvalidSetting(
            "eSCL version must not be empty".to_string(),
        ));
    }
    if settings.dpi == 0 {
        return Err(EsclError::InvalidSetting(
            "scan DPI must be greater than zero".to_string(),
        ));
    }
    if settings.region.width == 0 || settings.region.height == 0 {
        return Err(EsclError::InvalidSetting(
            "scan region width and height must be greater than zero".to_string(),
        ));
    }

    let Some(caps) = caps else {
        return Ok(());
    };

    let src_caps = caps.caps_for_source(settings.source).ok_or_else(|| {
        EsclError::InvalidSetting(format!(
            "scanner does not advertise capabilities for {:?}",
            settings.source
        ))
    })?;

    if !src_caps.supports_dpi(settings.dpi) {
        return Err(EsclError::InvalidSetting(format!(
            "DPI {} is not supported for {:?} (supported: {:?})",
            settings.dpi,
            settings.source,
            src_caps.symmetric_dpis()
        )));
    }

    let color_wire = settings.color_mode.as_wire();
    if !src_caps.color_modes.is_empty()
        && !src_caps
            .color_modes
            .iter()
            .any(|m| m.eq_ignore_ascii_case(color_wire))
    {
        return Err(EsclError::InvalidSetting(format!(
            "color mode {color_wire} is not supported (supported: {:?})",
            src_caps.color_modes
        )));
    }

    let mime = settings.format.mime();
    let format_ok = src_caps
        .document_formats
        .iter()
        .chain(src_caps.document_formats_ext.iter())
        .any(|f| f.eq_ignore_ascii_case(mime));
    if (!src_caps.document_formats.is_empty() || !src_caps.document_formats_ext.is_empty())
        && !format_ok
    {
        return Err(EsclError::InvalidSetting(format!(
            "document format {mime} is not supported (supported: {:?})",
            src_caps.document_formats
        )));
    }

    let r = settings.region;
    let x_end = r
        .x_offset
        .checked_add(r.width)
        .ok_or_else(|| EsclError::InvalidSetting("scan region x_offset + width overflowed".to_string()))?;
    let y_end = r
        .y_offset
        .checked_add(r.height)
        .ok_or_else(|| EsclError::InvalidSetting("scan region y_offset + height overflowed".to_string()))?;
    if r.width < src_caps.min_width || x_end > src_caps.max_width {
        return Err(EsclError::InvalidSetting(format!(
            "scan width/x_offset ({}+{}={}) out of {:?} bounds ({}..={})",
            r.x_offset, r.width, x_end, settings.source, src_caps.min_width, src_caps.max_width
        )));
    }
    if r.height < src_caps.min_height || y_end > src_caps.max_height {
        return Err(EsclError::InvalidSetting(format!(
            "scan height/y_offset ({}+{}={}) out of {:?} bounds ({}..={})",
            r.y_offset, r.height, y_end, settings.source, src_caps.min_height, src_caps.max_height
        )));
    }

    if let (Some(cf), Some(range)) = (settings.compression_factor, caps.compression_factor) {
        if cf < range.min || cf > range.max {
            return Err(EsclError::InvalidSetting(format!(
                "compression_factor {cf} out of supported range {}..={}",
                range.min, range.max
            )));
        }
    }

    if let (Some(sh), Some(range)) = (settings.sharpen, caps.sharpen) {
        if sh < range.min || sh > range.max {
            return Err(EsclError::InvalidSetting(format!(
                "sharpen {sh} out of supported range {}..={}",
                range.min, range.max
            )));
        }
    }

    if settings.background_reduction
        && !caps.supported_media_types.is_empty()
        && !caps
            .supported_media_types
            .iter()
            .any(|m| m.eq_ignore_ascii_case("BackgroundReduction"))
    {
        return Err(EsclError::InvalidSetting(
            "scanner does not advertise BackgroundReduction media type".to_string(),
        ));
    }

    Ok(())
}

/// Build an eSCL v2.5 `<scan:ScanSettings>` XML request body for `POST /eSCL/ScanJobs`.
pub fn build_scan_settings_xml(settings: &ScanSettings) -> Result<String, EsclError> {
    validate_scan_settings(settings, None)?;

    let mut xml = String::with_capacity(640);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    xml.push_str(&format!(
        "<scan:ScanSettings xmlns:scan=\"{NS_SCAN}\" xmlns:pwg=\"{NS_PWG}\">"
    ));
    xml.push_str(&format!(
        "<pwg:Version>{}</pwg:Version>",
        escape_xml(&settings.version)
    ));
    if let Some(intent) = settings.intent {
        xml.push_str(&format!("<scan:Intent>{}</scan:Intent>", intent.as_wire()));
    }
    xml.push_str("<pwg:ScanRegions><pwg:ScanRegion>");
    xml.push_str(&format!("<pwg:Height>{}</pwg:Height>", settings.region.height));
    xml.push_str("<pwg:ContentRegionUnits>escl:ThreeHundredthsOfInches</pwg:ContentRegionUnits>");
    xml.push_str(&format!("<pwg:Width>{}</pwg:Width>", settings.region.width));
    xml.push_str(&format!("<pwg:XOffset>{}</pwg:XOffset>", settings.region.x_offset));
    xml.push_str(&format!("<pwg:YOffset>{}</pwg:YOffset>", settings.region.y_offset));
    xml.push_str("</pwg:ScanRegion></pwg:ScanRegions>");
    xml.push_str(&format!(
        "<pwg:InputSource>{}</pwg:InputSource>",
        settings.source.input_source_wire()
    ));
    if let Some(duplex) = settings.source.duplex_flag() {
        xml.push_str(&format!(
            "<scan:Duplex>{}</scan:Duplex>",
            if duplex { "true" } else { "false" }
        ));
    }
    xml.push_str(&format!(
        "<scan:ColorMode>{}</scan:ColorMode>",
        settings.color_mode.as_wire()
    ));
    xml.push_str(&format!(
        "<scan:XResolution>{}</scan:XResolution>",
        settings.dpi
    ));
    xml.push_str(&format!(
        "<scan:YResolution>{}</scan:YResolution>",
        settings.dpi
    ));
    xml.push_str(&format!(
        "<pwg:DocumentFormat>{}</pwg:DocumentFormat>",
        settings.format.mime()
    ));
    if settings.include_document_format_ext {
        xml.push_str(&format!(
            "<scan:DocumentFormatExt>{}</scan:DocumentFormatExt>",
            settings.format.mime()
        ));
    }
    if let Some(cf) = settings.compression_factor {
        xml.push_str(&format!(
            "<scan:CompressionFactor>{cf}</scan:CompressionFactor>"
        ));
    }
    if let Some(sh) = settings.sharpen {
        xml.push_str(&format!("<scan:Sharpen>{sh}</scan:Sharpen>"));
    }
    if let Some(ct) = settings.content_type {
        xml.push_str(&format!(
            "<pwg:ContentType>{}</pwg:ContentType>",
            ct.as_wire()
        ));
    }
    if settings.background_reduction {
        xml.push_str("<scan:MediaType>BackgroundReduction</scan:MediaType>");
    }
    xml.push_str("</scan:ScanSettings>");
    Ok(xml)
}

fn find_child_any_ns<'a, 'input>(
    node: Node<'a, 'input>,
    local_name: &str,
) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == local_name)
}

fn trimmed_text(node: Node<'_, '_>) -> Option<String> {
    let text: String = node.children().filter_map(|c| c.text()).collect();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn child_text_any_ns(node: Node<'_, '_>, local_name: &str) -> Option<String> {
    find_child_any_ns(node, local_name).and_then(trimmed_text)
}

fn child_u32_any_ns(node: Node<'_, '_>, local_name: &str) -> Option<u32> {
    child_text_any_ns(node, local_name)?.parse::<u32>().ok()
}

fn collect_child_texts_any_ns(node: Node<'_, '_>, local_name: &str) -> Vec<String> {
    node.children()
        .filter(|n| n.is_element() && n.tag_name().name() == local_name)
        .filter_map(trimmed_text)
        .collect()
}

fn has_default_true(node: Node<'_, '_>) -> bool {
    node.attributes()
        .any(|a| a.name() == "default" && a.value().eq_ignore_ascii_case("true"))
}

fn escape_xml(s: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScanColorMode, ScanFormat, ScanIntent, ScanRegion, ScanSource};

    const MB5150_CAPS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?><scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm"><pwg:Version>2.5</pwg:Version><pwg:MakeAndModel>MB5100 series</pwg:MakeAndModel><pwg:SerialNumber>000000000000</pwg:SerialNumber><scan:Platen><scan:PlatenInputCaps><scan:MinWidth>1</scan:MinWidth><scan:MaxWidth>2550</scan:MaxWidth><scan:MinHeight>1</scan:MinHeight><scan:MaxHeight>3508</scan:MaxHeight><scan:MaxScanRegions>1</scan:MaxScanRegions><scan:SettingProfiles><scan:SettingProfile><scan:ColorModes><scan:ColorMode>Grayscale8</scan:ColorMode><scan:ColorMode scan:default="true">RGB24</scan:ColorMode></scan:ColorModes><scan:ContentTypes><pwg:ContentType>Photo</pwg:ContentType><pwg:ContentType>Text</pwg:ContentType></scan:ContentTypes><scan:DocumentFormats><pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat><pwg:DocumentFormat>application/pdf</pwg:DocumentFormat><scan:DocumentFormatExt scan:default="true">image/jpeg</scan:DocumentFormatExt><scan:DocumentFormatExt>application/pdf</scan:DocumentFormatExt></scan:DocumentFormats><scan:SupportedResolutions><scan:DiscreteResolutions><scan:DiscreteResolution><scan:XResolution>75</scan:XResolution><scan:YResolution>75</scan:YResolution></scan:DiscreteResolution><scan:DiscreteResolution><scan:XResolution scan:default="true">300</scan:XResolution><scan:YResolution scan:default="true">300</scan:YResolution></scan:DiscreteResolution><scan:DiscreteResolution><scan:XResolution>600</scan:XResolution><scan:YResolution>600</scan:YResolution></scan:DiscreteResolution><scan:DiscreteResolution><scan:XResolution>1200</scan:XResolution><scan:YResolution>1200</scan:YResolution></scan:DiscreteResolution></scan:DiscreteResolutions></scan:SupportedResolutions></scan:SettingProfile></scan:SettingProfiles><scan:SupportedIntents><scan:Intent>Document</scan:Intent><scan:Intent>Photo</scan:Intent></scan:SupportedIntents><scan:MaxOpticalXResolution>1200</scan:MaxOpticalXResolution><scan:MaxOpticalYResolution>1200</scan:MaxOpticalYResolution></scan:PlatenInputCaps></scan:Platen><scan:Adf><scan:AdfSimplexInputCaps><scan:MinWidth>1</scan:MinWidth><scan:MaxWidth>2550</scan:MaxWidth><scan:MinHeight>1</scan:MinHeight><scan:MaxHeight>4200</scan:MaxHeight><scan:SettingProfiles><scan:SettingProfile><scan:ColorModes><scan:ColorMode>Grayscale8</scan:ColorMode><scan:ColorMode scan:default="true">RGB24</scan:ColorMode></scan:ColorModes><scan:DocumentFormats><pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat><pwg:DocumentFormat>application/pdf</pwg:DocumentFormat></scan:DocumentFormats><scan:SupportedResolutions><scan:DiscreteResolutions><scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution><scan:DiscreteResolution><scan:XResolution>600</scan:XResolution><scan:YResolution>600</scan:YResolution></scan:DiscreteResolution></scan:DiscreteResolutions></scan:SupportedResolutions></scan:SettingProfile></scan:SettingProfiles><scan:MaxOpticalXResolution>600</scan:MaxOpticalXResolution><scan:MaxOpticalYResolution>600</scan:MaxOpticalYResolution></scan:AdfSimplexInputCaps><scan:AdfDuplexInputCaps><scan:MinWidth>1</scan:MinWidth><scan:MaxWidth>2550</scan:MaxWidth><scan:MinHeight>1</scan:MinHeight><scan:MaxHeight>4200</scan:MaxHeight><scan:SettingProfiles><scan:SettingProfile><scan:ColorModes><scan:ColorMode>Grayscale8</scan:ColorMode><scan:ColorMode scan:default="true">RGB24</scan:ColorMode></scan:ColorModes><scan:DocumentFormats><pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat><pwg:DocumentFormat>application/pdf</pwg:DocumentFormat></scan:DocumentFormats><scan:SupportedResolutions><scan:DiscreteResolutions><scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution><scan:DiscreteResolution><scan:XResolution>600</scan:XResolution><scan:YResolution>600</scan:YResolution></scan:DiscreteResolution></scan:DiscreteResolutions></scan:SupportedResolutions></scan:SettingProfile></scan:SettingProfiles><scan:MaxOpticalXResolution>600</scan:MaxOpticalXResolution><scan:MaxOpticalYResolution>600</scan:MaxOpticalYResolution></scan:AdfDuplexInputCaps><scan:FeederCapacity>35</scan:FeederCapacity><scan:AdfOptions><scan:AdfOption>DetectPaperLoaded</scan:AdfOption><scan:AdfOption>Duplex</scan:AdfOption></scan:AdfOptions></scan:Adf><scan:CompressionFactorSupport><scan:Min>0</scan:Min><scan:Max>2</scan:Max><scan:Normal>1</scan:Normal><scan:Step>1</scan:Step></scan:CompressionFactorSupport><scan:SupportedMediaTypes><scan:MediaType>BackgroundReduction</scan:MediaType></scan:SupportedMediaTypes><scan:SharpenSupport><scan:Min>0</scan:Min><scan:Max>1</scan:Max><scan:Normal>0</scan:Normal><scan:Step>1</scan:Step></scan:SharpenSupport></scan:ScannerCapabilities>"#;

    #[test]
    fn should_parse_mb5150_scanner_capabilities_and_validate_constraints() {
        let caps = parse_scanner_capabilities(MB5150_CAPS_XML).unwrap();
        assert_eq!(caps.version, "2.5");
        assert_eq!(caps.make_and_model.as_deref(), Some("MB5100 series"));
        assert_eq!(caps.adf_feeder_capacity, Some(35));
        assert_eq!(caps.adf_options, vec!["DetectPaperLoaded", "Duplex"]);
        assert_eq!(caps.compression_factor.unwrap().max, 2);
        assert_eq!(caps.sharpen.unwrap().max, 1);

        let platen = caps.platen.as_ref().unwrap();
        assert_eq!(platen.max_width, 2550);
        assert_eq!(platen.max_height, 3508);
        assert_eq!(platen.default_color_mode.as_deref(), Some("RGB24"));
        assert_eq!(platen.default_document_format.as_deref(), Some("image/jpeg"));
        assert_eq!(platen.symmetric_dpis(), vec![75, 300, 600, 1200]);

        // Valid 1200 dpi platen scan passes.
        let mut s = ScanSettings::default_for_source(ScanSource::Platen);
        s.dpi = 1200;
        validate_scan_settings(&s, Some(&caps)).unwrap();

        // 1200 dpi on ADF must fail (ADF max is 600 dpi).
        let mut adf_bad_dpi = ScanSettings::default_for_source(ScanSource::AdfDuplex);
        adf_bad_dpi.dpi = 1200;
        assert!(validate_scan_settings(&adf_bad_dpi, Some(&caps)).is_err());

        // Legal height (4200) on Platen must fail (max 3508), but passes on ADF.
        let mut legal_platen = ScanSettings::default_for_source(ScanSource::Platen);
        legal_platen.region = ScanRegion::legal();
        assert!(validate_scan_settings(&legal_platen, Some(&caps)).is_err());

        let mut legal_adf = ScanSettings::default_for_source(ScanSource::AdfSimplex);
        legal_adf.region = ScanRegion::legal();
        validate_scan_settings(&legal_adf, Some(&caps)).unwrap();

        // BlackAndWhite1 is not advertised by MB5150 -> must fail.
        let mut bad_cm = ScanSettings::default_for_source(ScanSource::Platen);
        bad_cm.color_mode = ScanColorMode::BlackAndWhite1;
        assert!(validate_scan_settings(&bad_cm, Some(&caps)).is_err());

        // Out-of-range compression factor -> must fail.
        let mut bad_cf = ScanSettings::default_for_source(ScanSource::Platen);
        bad_cf.compression_factor = Some(3);
        assert!(validate_scan_settings(&bad_cf, Some(&caps)).is_err());
    }

    #[test]
    fn should_parse_scanner_status_with_and_without_active_jobs() {
        let idle_xml = r#"<?xml version="1.0" encoding="UTF-8"?><scan:ScannerStatus xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm"><pwg:Version>2.5</pwg:Version><pwg:State>Idle</pwg:State><scan:AdfState>ScannerAdfEmpty</scan:AdfState></scan:ScannerStatus>"#;
        let idle = parse_scanner_status(idle_xml).unwrap();
        assert!(idle.is_idle());
        assert!(idle.is_adf_empty());
        assert!(!idle.is_adf_loaded());
        assert!(idle.jobs.is_empty());

        let busy_xml = r#"<?xml version="1.0" encoding="UTF-8"?><scan:ScannerStatus xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm"><pwg:Version>2.5</pwg:Version><pwg:State>Processing</pwg:State><scan:AdfState>ScannerAdfLoaded</scan:AdfState><scan:Jobs><scan:JobInfo><pwg:JobUri>/eSCL/ScanJobs/7</pwg:JobUri><pwg:JobUuid>uuid-7</pwg:JobUuid><scan:Age>12</scan:Age><pwg:ImagesCompleted>2</pwg:ImagesCompleted><pwg:ImagesToTransfer>1</pwg:ImagesToTransfer><pwg:JobState>Processing</pwg:JobState><pwg:JobStateReasons><pwg:JobStateReason>JobScanning</pwg:JobStateReason></pwg:JobStateReasons></scan:JobInfo></scan:Jobs></scan:ScannerStatus>"#;
        let busy = parse_scanner_status(busy_xml).unwrap();
        assert!(!busy.is_idle());
        assert!(busy.is_adf_loaded());
        assert_eq!(busy.jobs.len(), 1);
        assert_eq!(busy.jobs[0].job_uri.as_deref(), Some("/eSCL/ScanJobs/7"));
        assert_eq!(busy.jobs[0].images_completed, Some(2));
        assert_eq!(busy.jobs[0].job_state_reasons, vec!["JobScanning"]);
    }

    #[test]
    fn should_build_well_formed_scan_settings_xml_for_platen_and_adf_duplex() {
        let platen = ScanSettings::default_for_source(ScanSource::Platen);
        let platen_xml = build_scan_settings_xml(&platen).unwrap();
        Document::parse(&platen_xml).expect("platen ScanSettings XML must be well-formed");
        assert!(platen_xml.contains("<pwg:InputSource>Platen</pwg:InputSource>"));
        assert!(!platen_xml.contains("<scan:Duplex>"));
        assert!(platen_xml.contains("<pwg:ContentRegionUnits>escl:ThreeHundredthsOfInches</pwg:ContentRegionUnits>"));

        let mut duplex = ScanSettings::default_for_source(ScanSource::AdfDuplex);
        duplex.format = ScanFormat::Pdf;
        duplex.color_mode = ScanColorMode::Grayscale8;
        duplex.intent = Some(ScanIntent::TextAndGraphic);
        let duplex_xml = build_scan_settings_xml(&duplex).unwrap();
        Document::parse(&duplex_xml).expect("ADF duplex ScanSettings XML must be well-formed");
        assert!(duplex_xml.contains("<pwg:InputSource>Feeder</pwg:InputSource>"));
        assert!(duplex_xml.contains("<scan:Duplex>true</scan:Duplex>"));
        assert!(duplex_xml.contains("<scan:ColorMode>Grayscale8</scan:ColorMode>"));
        assert!(duplex_xml.contains("<pwg:DocumentFormat>application/pdf</pwg:DocumentFormat>"));
        assert!(duplex_xml.contains("<scan:DocumentFormatExt>application/pdf</scan:DocumentFormatExt>"));
    }
}
