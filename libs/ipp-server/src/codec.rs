//! Pure-Rust RFC 8010 IPP 2.0 binary encoder and decoder.
//!
//! Supports all IPP Everywhere / AirPrint attribute types including `1setOf` multi-value
//! attributes, `resolution`, `rangeOfInteger`, and nested `begCollection`/`endCollection`.

use crate::IppError;
use serde::{Deserialize, Serialize};

/// RFC 8010 delimiter tags (`0x00..=0x0F`).
pub mod tag {
    pub const OPERATION_ATTRIBUTES: u8 = 0x01;
    pub const JOB_ATTRIBUTES: u8 = 0x02;
    pub const END_OF_ATTRIBUTES: u8 = 0x03;
    pub const PRINTER_ATTRIBUTES: u8 = 0x04;
    pub const UNSUPPORTED_ATTRIBUTES: u8 = 0x05;

    // Out-of-band value tags
    pub const UNSUPPORTED: u8 = 0x10;
    pub const UNKNOWN: u8 = 0x12;
    pub const NO_VALUE: u8 = 0x13;

    // Integer value tags
    pub const INTEGER: u8 = 0x21;
    pub const BOOLEAN: u8 = 0x22;
    pub const ENUM: u8 = 0x23;

    // Octet-string / structured value tags
    pub const OCTET_STRING: u8 = 0x30;
    pub const DATE_TIME: u8 = 0x31;
    pub const RESOLUTION: u8 = 0x32;
    pub const RANGE_OF_INTEGER: u8 = 0x33;
    pub const BEG_COLLECTION: u8 = 0x34;
    pub const TEXT_WITH_LANGUAGE: u8 = 0x35;
    pub const NAME_WITH_LANGUAGE: u8 = 0x36;
    pub const END_COLLECTION: u8 = 0x37;

    // Character-string value tags
    pub const TEXT_WITHOUT_LANGUAGE: u8 = 0x41;
    pub const NAME_WITHOUT_LANGUAGE: u8 = 0x42;
    pub const KEYWORD: u8 = 0x44;
    pub const URI: u8 = 0x45;
    pub const URI_SCHEME: u8 = 0x46;
    pub const CHARSET: u8 = 0x47;
    pub const NATURAL_LANGUAGE: u8 = 0x48;
    pub const MIME_MEDIA_TYPE: u8 = 0x49;
    pub const MEMBER_ATTR_NAME: u8 = 0x4A;
}

/// Standard RFC 8011 IPP operation IDs.
pub mod op {
    pub const PRINT_JOB: u16 = 0x0002;
    pub const VALIDATE_JOB: u16 = 0x0004;
    pub const CREATE_JOB: u16 = 0x0005;
    pub const SEND_DOCUMENT: u16 = 0x0006;
    pub const CANCEL_JOB: u16 = 0x0008;
    pub const GET_JOB_ATTRIBUTES: u16 = 0x0009;
    pub const GET_JOBS: u16 = 0x000A;
    pub const GET_PRINTER_ATTRIBUTES: u16 = 0x000B;
    pub const CLOSE_JOB: u16 = 0x003B;
    pub const IDENTIFY_PRINTER: u16 = 0x003C;
}

/// Standard RFC 8011 IPP status codes.
pub mod status {
    pub const OK: u16 = 0x0000;
    pub const OK_IGNORED_OR_SUBSTITUTED: u16 = 0x0001;
    pub const CLIENT_BAD_REQUEST: u16 = 0x0400;
    pub const CLIENT_NOT_POSSIBLE: u16 = 0x0404;
    pub const CLIENT_NOT_FOUND: u16 = 0x0406;
    pub const CLIENT_DOCUMENT_FORMAT_NOT_SUPPORTED: u16 = 0x040A;
    pub const CLIENT_ATTRIBUTES_NOT_SUPPORTED: u16 = 0x040B;
    pub const CLIENT_CONFLICTING_ATTRIBUTES: u16 = 0x040E;
    pub const SERVER_INTERNAL_ERROR: u16 = 0x0500;
    pub const SERVER_OPERATION_NOT_SUPPORTED: u16 = 0x0501;
    pub const SERVER_VERSION_NOT_SUPPORTED: u16 = 0x0503;
    pub const SERVER_BUSY: u16 = 0x0507;
}

/// Maximum collection nesting depth accepted by the decoder.
const MAX_COLLECTION_DEPTH: usize = 8;

/// One typed IPP attribute value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum IppValue {
    Unsupported,
    Unknown,
    NoValue,
    Integer(i32),
    Boolean(bool),
    Enum(i32),
    OctetString(Vec<u8>),
    DateTime([u8; 11]),
    Resolution { x: i32, y: i32, units: u8 },
    RangeOfInteger { lower: i32, upper: i32 },
    Collection(Vec<IppAttribute>),
    Text(String),
    Name(String),
    Keyword(String),
    Uri(String),
    UriScheme(String),
    Charset(String),
    NaturalLanguage(String),
    MimeMediaType(String),
    Other { tag: u8, bytes: Vec<u8> },
}

impl IppValue {
    /// Extract string value from string-like IPP tags (`Text`, `Name`, `Keyword`, `Uri`, `Charset`, `NaturalLanguage`, `MimeMediaType`).
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s)
            | Self::Name(s)
            | Self::Keyword(s)
            | Self::Uri(s)
            | Self::UriScheme(s)
            | Self::Charset(s)
            | Self::NaturalLanguage(s)
            | Self::MimeMediaType(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Extract integer/enum value.
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Integer(v) | Self::Enum(v) => Some(*v),
            _ => None,
        }
    }

    /// Extract boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(b) => Some(*b),
            _ => None,
        }
    }

    /// Resolution helper in dots per inch (`units = 3`).
    pub const fn dpi(x: i32, y: i32) -> Self {
        Self::Resolution { x, y, units: 3 }
    }
}

/// Named IPP attribute holding one or more values (`1setOf`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IppAttribute {
    pub name: String,
    pub values: Vec<IppValue>,
}

impl IppAttribute {
    /// Single-value attribute helper.
    pub fn new(name: impl Into<String>, value: IppValue) -> Self {
        Self {
            name: name.into(),
            values: vec![value],
        }
    }

    /// Multi-value (`1setOf`) attribute helper.
    pub fn multi(name: impl Into<String>, values: Vec<IppValue>) -> Self {
        Self {
            name: name.into(),
            values,
        }
    }

    /// First value of the attribute, if present.
    pub fn first(&self) -> Option<&IppValue> {
        self.values.first()
    }
}

/// One IPP attribute group (`OPERATION_ATTRIBUTES`, `JOB_ATTRIBUTES`, `PRINTER_ATTRIBUTES`, `UNSUPPORTED_ATTRIBUTES`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IppAttributeGroup {
    pub tag: u8,
    pub attributes: Vec<IppAttribute>,
}

impl IppAttributeGroup {
    pub fn new(group_tag: u8) -> Self {
        Self {
            tag: group_tag,
            attributes: Vec::new(),
        }
    }

    pub fn push(&mut self, attr: IppAttribute) {
        self.attributes.push(attr);
    }

    pub fn get(&self, name: &str) -> Option<&IppAttribute> {
        self.attributes.iter().find(|a| a.name == name)
    }

    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name)?.first()?.as_str()
    }

    pub fn get_i32(&self, name: &str) -> Option<i32> {
        self.get(name)?.first()?.as_i32()
    }

    pub fn get_bool(&self, name: &str) -> Option<bool> {
        self.get(name)?.first()?.as_bool()
    }
}

/// Decoded binary IPP request message plus trailing document bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IppRequest {
    pub version_major: u8,
    pub version_minor: u8,
    pub operation_id: u16,
    pub request_id: u32,
    pub groups: Vec<IppAttributeGroup>,
    pub document_data: Vec<u8>,
}

impl IppRequest {
    /// Decode an RFC 8010 binary IPP request and split any trailing document bytes.
    pub fn decode(input: &[u8]) -> Result<Self, IppError> {
        let (version_major, version_minor, operation_id, request_id, groups, rest) =
            decode_message(input)?;
        Ok(Self {
            version_major,
            version_minor,
            operation_id,
            request_id,
            groups,
            document_data: rest.to_vec(),
        })
    }

    /// Encode this request into RFC 8010 binary format (useful in client tests).
    pub fn encode(&self) -> Result<Vec<u8>, IppError> {
        let mut out = encode_message(
            self.version_major,
            self.version_minor,
            self.operation_id,
            self.request_id,
            &self.groups,
        )?;
        out.extend_from_slice(&self.document_data);
        Ok(out)
    }

    /// Return the first attribute group matching `group_tag`.
    pub fn group(&self, group_tag: u8) -> Option<&IppAttributeGroup> {
        self.groups.iter().find(|g| g.tag == group_tag)
    }

    /// Convenience accessor for Operation Attributes (`0x01`).
    pub fn operation_attributes(&self) -> Option<&IppAttributeGroup> {
        self.group(tag::OPERATION_ATTRIBUTES)
    }

    /// Convenience accessor for Job Attributes (`0x02`).
    pub fn job_attributes(&self) -> Option<&IppAttributeGroup> {
        self.group(tag::JOB_ATTRIBUTES)
    }
}

/// Binary IPP response message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IppResponse {
    pub version_major: u8,
    pub version_minor: u8,
    pub status_code: u16,
    pub request_id: u32,
    pub groups: Vec<IppAttributeGroup>,
}

impl IppResponse {
    /// Construct a standard IPP response pre-populated with required Operation Attributes
    /// (`attributes-charset`, `attributes-natural-language`, and optional `status-message`).
    pub fn new(
        version_major: u8,
        version_minor: u8,
        status_code: u16,
        request_id: u32,
        status_message: Option<&str>,
    ) -> Self {
        let mut op_group = IppAttributeGroup::new(tag::OPERATION_ATTRIBUTES);
        op_group.push(IppAttribute::new(
            "attributes-charset",
            IppValue::Charset("utf-8".to_string()),
        ));
        op_group.push(IppAttribute::new(
            "attributes-natural-language",
            IppValue::NaturalLanguage("en".to_string()),
        ));
        if let Some(msg) = status_message {
            op_group.push(IppAttribute::new(
                "status-message",
                IppValue::Text(msg.to_string()),
            ));
        }
        Self {
            version_major,
            version_minor,
            status_code,
            request_id,
            groups: vec![op_group],
        }
    }

    /// Encode this response into RFC 8010 binary format.
    pub fn encode(&self) -> Result<Vec<u8>, IppError> {
        encode_message(
            self.version_major,
            self.version_minor,
            self.status_code,
            self.request_id,
            &self.groups,
        )
    }

    /// Decode an RFC 8010 binary IPP response.
    pub fn decode(input: &[u8]) -> Result<Self, IppError> {
        let (version_major, version_minor, status_code, request_id, groups, _rest) =
            decode_message(input)?;
        Ok(Self {
            version_major,
            version_minor,
            status_code,
            request_id,
            groups,
        })
    }

    /// Return all attribute groups matching `group_tag`.
    pub fn groups_by_tag(&self, group_tag: u8) -> Vec<&IppAttributeGroup> {
        self.groups.iter().filter(|g| g.tag == group_tag).collect()
    }
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_u8(&mut self, what: &'static str) -> Result<u8, IppError> {
        if self.pos >= self.buf.len() {
            return Err(IppError::UnexpectedEof(what));
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_u16(&mut self, what: &'static str) -> Result<u16, IppError> {
        let slice = self.read_bytes(2, what)?;
        Ok(u16::from_be_bytes([slice[0], slice[1]]))
    }

    fn read_u32(&mut self, what: &'static str) -> Result<u32, IppError> {
        let slice = self.read_bytes(4, what)?;
        Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn read_bytes(&mut self, len: usize, what: &'static str) -> Result<&'a [u8], IppError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(IppError::UnexpectedEof(what))?;
        if end > self.buf.len() {
            return Err(IppError::UnexpectedEof(what));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn remaining(&self) -> &'a [u8] {
        &self.buf[self.pos..]
    }
}

#[allow(clippy::type_complexity)]
fn decode_message(
    input: &[u8],
) -> Result<(u8, u8, u16, u32, Vec<IppAttributeGroup>, &[u8]), IppError> {
    let mut cur = Cursor::new(input);
    let major = cur.read_u8("version-major")?;
    let minor = cur.read_u8("version-minor")?;
    let code = cur.read_u16("operation-or-status-code")?;
    let request_id = cur.read_u32("request-id")?;

    let mut groups: Vec<IppAttributeGroup> = Vec::new();
    let mut current_group: Option<IppAttributeGroup> = None;

    loop {
        let t = cur.read_u8("attribute-or-delimiter-tag")?;
        if t == tag::END_OF_ATTRIBUTES {
            if let Some(g) = current_group.take() {
                groups.push(g);
            }
            break;
        }
        if t <= 0x0F {
            if let Some(g) = current_group.take() {
                groups.push(g);
            }
            current_group = Some(IppAttributeGroup::new(t));
            continue;
        }

        let group = current_group.as_mut().ok_or_else(|| {
            IppError::Malformed(format!(
                "attribute tag 0x{t:02x} appeared before any group delimiter"
            ))
        })?;

        let name_len = cur.read_u16("attribute-name-length")? as usize;
        let name_bytes = cur.read_bytes(name_len, "attribute-name")?;
        let val_len = cur.read_u16("attribute-value-length")? as usize;
        let val_bytes = cur.read_bytes(val_len, "attribute-value")?;

        let value = decode_value(&mut cur, t, val_bytes, 0)?;

        if name_len > 0 {
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            group.attributes.push(IppAttribute {
                name,
                values: vec![value],
            });
        } else {
            let prev = group.attributes.last_mut().ok_or_else(|| {
                IppError::Malformed(
                    "additional value (name-length=0) had no preceding attribute".to_string(),
                )
            })?;
            prev.values.push(value);
        }
    }

    Ok((major, minor, code, request_id, groups, cur.remaining()))
}

fn decode_value(
    cur: &mut Cursor<'_>,
    value_tag: u8,
    bytes: &[u8],
    depth: usize,
) -> Result<IppValue, IppError> {
    match value_tag {
        tag::UNSUPPORTED => Ok(IppValue::Unsupported),
        tag::UNKNOWN => Ok(IppValue::Unknown),
        tag::NO_VALUE => Ok(IppValue::NoValue),
        tag::INTEGER => {
            if bytes.len() != 4 {
                return Err(IppError::Malformed(format!(
                    "integer value must be 4 bytes, got {}",
                    bytes.len()
                )));
            }
            Ok(IppValue::Integer(i32::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3],
            ])))
        }
        tag::BOOLEAN => {
            if bytes.len() != 1 {
                return Err(IppError::Malformed(format!(
                    "boolean value must be 1 byte, got {}",
                    bytes.len()
                )));
            }
            Ok(IppValue::Boolean(bytes[0] != 0))
        }
        tag::ENUM => {
            if bytes.len() != 4 {
                return Err(IppError::Malformed(format!(
                    "enum value must be 4 bytes, got {}",
                    bytes.len()
                )));
            }
            Ok(IppValue::Enum(i32::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3],
            ])))
        }
        tag::OCTET_STRING => Ok(IppValue::OctetString(bytes.to_vec())),
        tag::DATE_TIME => {
            if bytes.len() != 11 {
                return Err(IppError::Malformed(format!(
                    "dateTime value must be 11 bytes, got {}",
                    bytes.len()
                )));
            }
            let mut arr = [0u8; 11];
            arr.copy_from_slice(bytes);
            Ok(IppValue::DateTime(arr))
        }
        tag::RESOLUTION => {
            if bytes.len() != 9 {
                return Err(IppError::Malformed(format!(
                    "resolution value must be 9 bytes, got {}",
                    bytes.len()
                )));
            }
            let x = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let y = i32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            Ok(IppValue::Resolution {
                x,
                y,
                units: bytes[8],
            })
        }
        tag::RANGE_OF_INTEGER => {
            if bytes.len() != 8 {
                return Err(IppError::Malformed(format!(
                    "rangeOfInteger value must be 8 bytes, got {}",
                    bytes.len()
                )));
            }
            let lower = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let upper = i32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            Ok(IppValue::RangeOfInteger { lower, upper })
        }
        tag::BEG_COLLECTION => {
            if depth >= MAX_COLLECTION_DEPTH {
                return Err(IppError::NestingTooDeep);
            }
            let members = decode_collection(cur, depth + 1)?;
            Ok(IppValue::Collection(members))
        }
        tag::TEXT_WITH_LANGUAGE | tag::NAME_WITH_LANGUAGE => {
            // Length-prefixed natural language followed by length-prefixed text/name.
            let mut sub = Cursor::new(bytes);
            let lang_len = sub.read_u16("with-language-lang-len")? as usize;
            let _lang = sub.read_bytes(lang_len, "with-language-lang")?;
            let str_len = sub.read_u16("with-language-str-len")? as usize;
            let s = String::from_utf8_lossy(sub.read_bytes(str_len, "with-language-str")?)
                .into_owned();
            if value_tag == tag::TEXT_WITH_LANGUAGE {
                Ok(IppValue::Text(s))
            } else {
                Ok(IppValue::Name(s))
            }
        }
        tag::TEXT_WITHOUT_LANGUAGE => {
            Ok(IppValue::Text(String::from_utf8_lossy(bytes).into_owned()))
        }
        tag::NAME_WITHOUT_LANGUAGE => {
            Ok(IppValue::Name(String::from_utf8_lossy(bytes).into_owned()))
        }
        tag::KEYWORD => Ok(IppValue::Keyword(
            String::from_utf8_lossy(bytes).into_owned(),
        )),
        tag::URI => Ok(IppValue::Uri(String::from_utf8_lossy(bytes).into_owned())),
        tag::URI_SCHEME => Ok(IppValue::UriScheme(
            String::from_utf8_lossy(bytes).into_owned(),
        )),
        tag::CHARSET => Ok(IppValue::Charset(
            String::from_utf8_lossy(bytes).into_owned(),
        )),
        tag::NATURAL_LANGUAGE => Ok(IppValue::NaturalLanguage(
            String::from_utf8_lossy(bytes).into_owned(),
        )),
        tag::MIME_MEDIA_TYPE => Ok(IppValue::MimeMediaType(
            String::from_utf8_lossy(bytes).into_owned(),
        )),
        other => Ok(IppValue::Other {
            tag: other,
            bytes: bytes.to_vec(),
        }),
    }
}

fn decode_collection(cur: &mut Cursor<'_>, depth: usize) -> Result<Vec<IppAttribute>, IppError> {
    let mut members: Vec<IppAttribute> = Vec::new();
    let mut active_name: Option<String> = None;

    loop {
        let t = cur.read_u8("collection-member-tag")?;
        let name_len = cur.read_u16("collection-attr-name-len")? as usize;
        let _name = cur.read_bytes(name_len, "collection-attr-name")?;
        let val_len = cur.read_u16("collection-val-len")? as usize;
        let val_bytes = cur.read_bytes(val_len, "collection-val")?;

        if t == tag::END_COLLECTION {
            break;
        }
        if t == tag::MEMBER_ATTR_NAME {
            let member_name = String::from_utf8_lossy(val_bytes).into_owned();
            active_name = Some(member_name);
            continue;
        }

        let val = decode_value(cur, t, val_bytes, depth)?;
        if let Some(mname) = active_name.take() {
            members.push(IppAttribute {
                name: mname,
                values: vec![val],
            });
        } else {
            let prev = members.last_mut().ok_or_else(|| {
                IppError::Malformed(
                    "collection member value appeared without preceding memberAttrName".to_string(),
                )
            })?;
            prev.values.push(val);
        }
    }

    Ok(members)
}

fn encode_message(
    major: u8,
    minor: u8,
    code: u16,
    request_id: u32,
    groups: &[IppAttributeGroup],
) -> Result<Vec<u8>, IppError> {
    let mut out = Vec::with_capacity(512);
    out.push(major);
    out.push(minor);
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(&request_id.to_be_bytes());

    for group in groups {
        out.push(group.tag);
        for attr in &group.attributes {
            if attr.values.is_empty() {
                continue;
            }
            for (idx, val) in attr.values.iter().enumerate() {
                let name = if idx == 0 { attr.name.as_str() } else { "" };
                encode_attribute_value(&mut out, name, val)?;
            }
        }
    }

    out.push(tag::END_OF_ATTRIBUTES);
    Ok(out)
}

fn encode_attribute_value(out: &mut Vec<u8>, name: &str, val: &IppValue) -> Result<(), IppError> {
    let name_bytes = name.as_bytes();
    let name_len = u16::try_from(name_bytes.len())
        .map_err(|_| IppError::ValueTooLarge(format!("attribute name {name:?}")))?;

    if let IppValue::Collection(members) = val {
        out.push(tag::BEG_COLLECTION);
        out.extend_from_slice(&name_len.to_be_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&0u16.to_be_bytes());

        for member in members {
            if member.values.is_empty() {
                continue;
            }
            let mbytes = member.name.as_bytes();
            let mlen = u16::try_from(mbytes.len()).map_err(|_| {
                IppError::ValueTooLarge(format!("member name {:?}", member.name))
            })?;
            // Emit memberAttrName (0x4A), attr_name = "", value = member.name
            out.push(tag::MEMBER_ATTR_NAME);
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&mlen.to_be_bytes());
            out.extend_from_slice(mbytes);

            for mv in &member.values {
                encode_attribute_value(out, "", mv)?;
            }
        }

        // Emit endCollection (0x37), attr_name = "", value = ""
        out.push(tag::END_COLLECTION);
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        return Ok(());
    }

    let (vtag, vbytes): (u8, Vec<u8>) = match val {
        IppValue::Unsupported => (tag::UNSUPPORTED, vec![]),
        IppValue::Unknown => (tag::UNKNOWN, vec![]),
        IppValue::NoValue => (tag::NO_VALUE, vec![]),
        IppValue::Integer(v) => (tag::INTEGER, v.to_be_bytes().to_vec()),
        IppValue::Boolean(b) => (tag::BOOLEAN, vec![u8::from(*b)]),
        IppValue::Enum(v) => (tag::ENUM, v.to_be_bytes().to_vec()),
        IppValue::OctetString(b) => (tag::OCTET_STRING, b.clone()),
        IppValue::DateTime(b) => (tag::DATE_TIME, b.to_vec()),
        IppValue::Resolution { x, y, units } => {
            let mut b = Vec::with_capacity(9);
            b.extend_from_slice(&x.to_be_bytes());
            b.extend_from_slice(&y.to_be_bytes());
            b.push(*units);
            (tag::RESOLUTION, b)
        }
        IppValue::RangeOfInteger { lower, upper } => {
            let mut b = Vec::with_capacity(8);
            b.extend_from_slice(&lower.to_be_bytes());
            b.extend_from_slice(&upper.to_be_bytes());
            (tag::RANGE_OF_INTEGER, b)
        }
        IppValue::Text(s) => (tag::TEXT_WITHOUT_LANGUAGE, s.as_bytes().to_vec()),
        IppValue::Name(s) => (tag::NAME_WITHOUT_LANGUAGE, s.as_bytes().to_vec()),
        IppValue::Keyword(s) => (tag::KEYWORD, s.as_bytes().to_vec()),
        IppValue::Uri(s) => (tag::URI, s.as_bytes().to_vec()),
        IppValue::UriScheme(s) => (tag::URI_SCHEME, s.as_bytes().to_vec()),
        IppValue::Charset(s) => (tag::CHARSET, s.as_bytes().to_vec()),
        IppValue::NaturalLanguage(s) => (tag::NATURAL_LANGUAGE, s.as_bytes().to_vec()),
        IppValue::MimeMediaType(s) => (tag::MIME_MEDIA_TYPE, s.as_bytes().to_vec()),
        IppValue::Other { tag, bytes } => (*tag, bytes.clone()),
        IppValue::Collection(_) => unreachable!(),
    };

    let val_len = u16::try_from(vbytes.len())
        .map_err(|_| IppError::ValueTooLarge(format!("attribute value for {name:?}")))?;
    out.push(vtag);
    out.extend_from_slice(&name_len.to_be_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(&val_len.to_be_bytes());
    out.extend_from_slice(&vbytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_round_trip_nested_collections_1setof_resolutions_and_document_data() {
        let mut op_group = IppAttributeGroup::new(tag::OPERATION_ATTRIBUTES);
        op_group.push(IppAttribute::new(
            "attributes-charset",
            IppValue::Charset("utf-8".to_string()),
        ));
        op_group.push(IppAttribute::new(
            "attributes-natural-language",
            IppValue::NaturalLanguage("en".to_string()),
        ));
        op_group.push(IppAttribute::new(
            "printer-uri",
            IppValue::Uri("ipp://localhost:6310/ipp/print".to_string()),
        ));

        let mut job_group = IppAttributeGroup::new(tag::JOB_ATTRIBUTES);
        job_group.push(IppAttribute::multi(
            "printer-resolution-supported",
            vec![IppValue::dpi(300, 300), IppValue::dpi(600, 600)],
        ));
        job_group.push(IppAttribute::new(
            "copies-supported",
            IppValue::RangeOfInteger {
                lower: 1,
                upper: 99,
            },
        ));
        job_group.push(IppAttribute::new(
            "media-col",
            IppValue::Collection(vec![
                IppAttribute::new(
                    "media-size",
                    IppValue::Collection(vec![
                        IppAttribute::new("x-dimension", IppValue::Integer(21000)),
                        IppAttribute::new("y-dimension", IppValue::Integer(29700)),
                    ]),
                ),
                IppAttribute::new(
                    "media-type",
                    IppValue::Keyword("stationery".to_string()),
                ),
            ]),
        ));

        let req = IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::PRINT_JOB,
            request_id: 42,
            groups: vec![op_group, job_group],
            document_data: b"RaS2PAYLOAD".to_vec(),
        };

        let encoded = req.encode().unwrap();
        let decoded = IppRequest::decode(&encoded).unwrap();
        assert_eq!(decoded, req);
    }

    #[test]
    fn should_reject_truncated_and_excessively_nested_frames() {
        assert!(matches!(
            IppRequest::decode(&[2, 0, 0, 11]),
            Err(IppError::UnexpectedEof(_))
        ));

        // 10-deep nested begCollection must trigger NestingTooDeep.
        let mut hostile = vec![2, 0, 0, 11, 0, 0, 0, 1, tag::OPERATION_ATTRIBUTES];
        hostile.push(tag::BEG_COLLECTION);
        hostile.extend_from_slice(&1u16.to_be_bytes());
        hostile.push(b'a');
        hostile.extend_from_slice(&0u16.to_be_bytes());
        for _ in 0..10 {
            hostile.push(tag::MEMBER_ATTR_NAME);
            hostile.extend_from_slice(&0u16.to_be_bytes());
            hostile.extend_from_slice(&1u16.to_be_bytes());
            hostile.push(b'm');
            hostile.push(tag::BEG_COLLECTION);
            hostile.extend_from_slice(&0u16.to_be_bytes());
            hostile.extend_from_slice(&0u16.to_be_bytes());
        }
        hostile.push(tag::END_OF_ATTRIBUTES);
        assert!(matches!(
            IppRequest::decode(&hostile),
            Err(IppError::NestingTooDeep)
        ));
    }
}
