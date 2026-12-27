//! Verified Canon MAXIFY MB5150 paper sizes, 600 dpi printable dimensions, and media types.
//!
//! Every printable pixel area, margin (in `0.01 mm`), and IVEC wire token below comes directly
//! from the live MB5150 CHMP `GetCapabilityResponse(servicetype="print")` (firmware `4.011`)
//! and `canonmb5100.ppd`. See `docs/protocols/ivec-pwg-raster.md`.

use crate::PwgError;
use serde::{Deserialize, Serialize};

/// Hardware resolution of the MB5150 PWG Raster engine (600 x 600 dpi).
pub const MB5150_PWG_DPI: u32 = 600;

/// Margins in `0.01 mm` (`top, left, bottom, right`), matching IVEC `<ivec:margin_*>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarginsHundredthsMm {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

impl MarginsHundredthsMm {
    pub const fn new(top: u32, left: u32, bottom: u32, right: u32) -> Self {
        Self {
            top,
            left,
            bottom,
            right,
        }
    }

    /// Convert to PWG `ImagingBoundingBox` `[left, bottom, right, top]` in integer PostScript points.
    pub fn to_imaging_bbox_points(self, page_width_pt: u32, page_height_pt: u32) -> [u32; 4] {
        let to_pt = |h_mm: u32| -> u32 { ((h_mm as f64) * 72.0 / 2540.0).round() as u32 };
        let left = to_pt(self.left).min(page_width_pt);
        let bottom = to_pt(self.bottom).min(page_height_pt);
        let right = page_width_pt.saturating_sub(to_pt(self.right)).max(left);
        let top = page_height_pt.saturating_sub(to_pt(self.top)).max(bottom);
        [left, bottom, right, top]
    }
}

/// Verified Canon MAXIFY MB5150 paper sizes supported over IVEC + PWG Raster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaperSize {
    A4,
    Letter,
    Legal,
    A5,
    A6,
    B5,
    Executive,
    Photo4x6,
    Photo5x7,
    Photo8x10,
    PhotoL,
    Photo2L,
    Hagaki,
    EnvelopeNo10,
    EnvelopeDl,
}

impl PaperSize {
    /// All built-in paper sizes.
    pub const ALL: &'static [Self] = &[
        Self::A4,
        Self::Letter,
        Self::Legal,
        Self::A5,
        Self::A6,
        Self::B5,
        Self::Executive,
        Self::Photo4x6,
        Self::Photo5x7,
        Self::Photo8x10,
        Self::PhotoL,
        Self::Photo2L,
        Self::Hagaki,
        Self::EnvelopeNo10,
        Self::EnvelopeDl,
    ];

    /// PWG / IVEC `<ivec:papersize>` wire token.
    pub const fn pwg_name(self) -> &'static str {
        match self {
            Self::A4 => "iso_a4_210x297mm",
            Self::Letter => "na_letter_8.5x11in",
            Self::Legal => "na_legal_8.5x14in",
            Self::A5 => "iso_a5_148x210mm",
            Self::A6 => "iso_a6_105x148mm",
            Self::B5 => "jis_b5_182x257mm",
            Self::Executive => "na_executive_7.25x10.5in",
            Self::Photo4x6 => "na_index-4x6_4x6in",
            Self::Photo5x7 => "na_5x7_5x7in",
            Self::Photo8x10 => "custom_canon_203x254mm",
            Self::PhotoL => "custom_canon_89x127mm",
            Self::Photo2L => "custom_canon_127x178mm",
            Self::Hagaki => "jpn_hagaki_100x148mm",
            Self::EnvelopeNo10 => "na_number-10_4.125x9.5in",
            Self::EnvelopeDl => "iso_dl_110x220mm",
        }
    }

    /// Physical sheet size in PostScript points (`1/72 inch`): `(width_pt, height_pt)`.
    pub const fn page_size_points(self) -> (u32, u32) {
        match self {
            Self::A4 => (595, 842),
            Self::Letter => (612, 792),
            Self::Legal => (612, 1008),
            Self::A5 => (420, 595),
            Self::A6 => (298, 420),
            Self::B5 => (516, 729),
            Self::Executive => (522, 756),
            Self::Photo4x6 => (288, 432),
            Self::Photo5x7 => (360, 504),
            Self::Photo8x10 => (576, 720),
            Self::PhotoL => (252, 360),
            Self::Photo2L => (360, 505),
            Self::Hagaki => (283, 420),
            Self::EnvelopeNo10 => (297, 684),
            Self::EnvelopeDl => (312, 624),
        }
    }

    /// Verified MB5150 600 dpi simplex printable pixel area `(width, height)`.
    pub const fn printable_pixels_simplex(self) -> (u32, u32) {
        match self {
            Self::A4 => (4800, 6826),
            Self::Letter => (4800, 6411),
            Self::Legal => (4800, 8211),
            Self::A5 => (3335, 4771),
            Self::A6 => (2319, 3307),
            Self::B5 => (4138, 5881),
            Self::Executive => (4190, 6111),
            Self::Photo4x6 => (2239, 3411),
            Self::Photo5x7 => (2839, 4011),
            Self::Photo8x10 => (4639, 5811),
            Self::PhotoL => (1941, 2811),
            Self::Photo2L => (2839, 4015),
            Self::Hagaki => (2201, 3307),
            Self::EnvelopeNo10 => (2210, 5100),
            Self::EnvelopeDl => (2333, 4596),
        }
    }

    /// Verified MB5150 600 dpi auto-duplex printable pixel area (`Some` only for A4 & Letter).
    pub const fn printable_pixels_duplex(self) -> Option<(u32, u32)> {
        match self {
            Self::A4 => Some((4800, 6779)),
            Self::Letter => Some((4800, 6363)),
            _ => None,
        }
    }

    /// Verified MB5150 simplex margins in `0.01 mm` (`top, left, bottom, right`).
    pub const fn margins_simplex(self) -> MarginsHundredthsMm {
        match self {
            Self::Letter | Self::Legal => MarginsHundredthsMm::new(300, 640, 500, 630),
            Self::EnvelopeNo10 | Self::EnvelopeDl => MarginsHundredthsMm::new(1270, 560, 1270, 560),
            _ => MarginsHundredthsMm::new(300, 340, 500, 340),
        }
    }

    /// Verified MB5150 auto-duplex margins in `0.01 mm` (`Some` only for A4 & Letter).
    pub const fn margins_duplex(self) -> Option<MarginsHundredthsMm> {
        match self {
            Self::A4 => Some(MarginsHundredthsMm::new(500, 340, 500, 340)),
            Self::Letter => Some(MarginsHundredthsMm::new(500, 640, 500, 630)),
            _ => None,
        }
    }

    /// Parse a CLI alias (e.g. `"a4"`, `"letter"`, `"4x6"`, `"dl"`) or exact PWG wire name.
    pub fn from_name(s: &str) -> Result<Self, PwgError> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "a4" | "iso_a4_210x297mm" => Ok(Self::A4),
            "letter" | "na_letter_8.5x11in" => Ok(Self::Letter),
            "legal" | "na_legal_8.5x14in" => Ok(Self::Legal),
            "a5" | "iso_a5_148x210mm" => Ok(Self::A5),
            "a6" | "iso_a6_105x148mm" => Ok(Self::A6),
            "b5" | "jis_b5_182x257mm" => Ok(Self::B5),
            "executive" | "na_executive_7.25x10.5in" => Ok(Self::Executive),
            "4x6" | "photo4x6" | "kg" | "na_index-4x6_4x6in" => Ok(Self::Photo4x6),
            "5x7" | "photo5x7" | "na_5x7_5x7in" => Ok(Self::Photo5x7),
            "8x10" | "photo8x10" | "custom_canon_203x254mm" | "na_govt-letter_8x10in" => {
                Ok(Self::Photo8x10)
            }
            "l" | "photol" | "89x127" | "custom_canon_89x127mm" | "oe_photo-l_3.5x5in" => {
                Ok(Self::PhotoL)
            }
            "2l" | "photo2l" | "127x178" | "custom_canon_127x178mm" | "na_index-5x8_5x8in" => {
                Ok(Self::Photo2L)
            }
            "hagaki" | "postcard" | "jpn_hagaki_100x148mm" => Ok(Self::Hagaki),
            "env10" | "no10" | "com10" | "na_number-10_4.125x9.5in" => Ok(Self::EnvelopeNo10),
            "dl" | "envdl" | "iso_dl_110x220mm" => Ok(Self::EnvelopeDl),
            _ => Err(PwgError::UnknownPaperSize(s.to_string())),
        }
    }
}

/// All 12 verified Canon MAXIFY MB5150 IVEC media types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    /// Plain Paper (`stationery`) — only media type supporting auto duplex.
    Plain,
    /// Photo Paper (`photographic`).
    PhotoPaper,
    /// Photo Paper Plus Glossy II (`custom-media-type-canon-3`).
    PhotoPlusGlossyII,
    /// Photo Paper Plus Semi-gloss (`custom-media-type-canon-6`).
    PhotoPlusSemiGloss,
    /// High Resolution Paper (`custom-media-type-canon-9`).
    HighResPaper,
    /// Ink Jet Hagaki (`custom-media-type-canon-11`).
    InkJetHagaki,
    /// Hagaki (`custom-media-type-canon-12`).
    Hagaki,
    /// Glossy Photo Paper (`custom-media-type-canon-14`).
    GlossyPhoto,
    /// Matte Photo Paper (`custom-media-type-canon-15`).
    MattePhoto,
    /// Photo Paper Pro Luster (`custom-media-type-canon-17`).
    PhotoProLuster,
    /// Envelope (`custom-media-type-canon-18`).
    Envelope,
    /// Label Paper (`custom-media-type-canon-43`).
    Label,
}

impl MediaType {
    /// All 12 MB5150 IVEC media types.
    pub const ALL: &'static [Self] = &[
        Self::Plain,
        Self::PhotoPaper,
        Self::PhotoPlusGlossyII,
        Self::PhotoPlusSemiGloss,
        Self::HighResPaper,
        Self::InkJetHagaki,
        Self::Hagaki,
        Self::GlossyPhoto,
        Self::MattePhoto,
        Self::PhotoProLuster,
        Self::Envelope,
        Self::Label,
    ];

    /// PWG / IVEC `<ivec:papertype>` wire token.
    pub const fn pwg_name(self) -> &'static str {
        match self {
            Self::Plain => "stationery",
            Self::PhotoPaper => "photographic",
            Self::PhotoPlusGlossyII => "custom-media-type-canon-3",
            Self::PhotoPlusSemiGloss => "custom-media-type-canon-6",
            Self::HighResPaper => "custom-media-type-canon-9",
            Self::InkJetHagaki => "custom-media-type-canon-11",
            Self::Hagaki => "custom-media-type-canon-12",
            Self::GlossyPhoto => "custom-media-type-canon-14",
            Self::MattePhoto => "custom-media-type-canon-15",
            Self::PhotoProLuster => "custom-media-type-canon-17",
            Self::Envelope => "custom-media-type-canon-18",
            Self::Label => "custom-media-type-canon-43",
        }
    }

    /// Human-readable media label.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Plain => "Plain Paper",
            Self::PhotoPaper => "Photo Paper",
            Self::PhotoPlusGlossyII => "Photo Paper Plus Glossy II",
            Self::PhotoPlusSemiGloss => "Photo Paper Plus Semi-gloss",
            Self::HighResPaper => "High Resolution Paper",
            Self::InkJetHagaki => "Ink Jet Hagaki",
            Self::Hagaki => "Hagaki",
            Self::GlossyPhoto => "Glossy Photo Paper",
            Self::MattePhoto => "Matte Photo Paper",
            Self::PhotoProLuster => "Photo Paper Pro Luster",
            Self::Envelope => "Envelope",
            Self::Label => "Label Paper",
        }
    }

    /// Whether the MB5150 supports auto-duplex printing on this media type.
    pub const fn supports_duplex(self) -> bool {
        matches!(self, Self::Plain)
    }

    /// Parse a CLI alias or exact IVEC/PWG wire name.
    pub fn from_name(s: &str) -> Result<Self, PwgError> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "plain" | "stationery" => Ok(Self::Plain),
            "photo" | "photopaper" | "photographic" => Ok(Self::PhotoPaper),
            "glossy-ii" | "glossy2" | "glossygold" | "custom-media-type-canon-3" => {
                Ok(Self::PhotoPlusGlossyII)
            }
            "semi-gloss" | "semigloss" | "photographic-semi-gloss" | "custom-media-type-canon-6" => {
                Ok(Self::PhotoPlusSemiGloss)
            }
            "highres" | "high-res" | "custom-media-type-canon-9" => Ok(Self::HighResPaper),
            "ij-hagaki" | "ijpostcard" | "custom-media-type-canon-11" => Ok(Self::InkJetHagaki),
            "hagaki" | "postcard" | "custom-media-type-canon-12" => Ok(Self::Hagaki),
            "glossy" | "glossypaper" | "photographic-glossy" | "custom-media-type-canon-14" => {
                Ok(Self::GlossyPhoto)
            }
            "matte" | "matte-photo" | "photographic-matte" | "custom-media-type-canon-15" => {
                Ok(Self::MattePhoto)
            }
            "luster" | "pro-luster" | "custom-media-type-canon-17" => Ok(Self::PhotoProLuster),
            "envelope" | "custom-media-type-canon-18" => Ok(Self::Envelope),
            "label" | "labels" | "custom-media-type-canon-43" => Ok(Self::Label),
            _ => Err(PwgError::UnknownMediaType(s.to_string())),
        }
    }
}

/// Validate a `(PaperSize, MediaType, duplex)` combination against verified MB5150 hardware rules
/// and return the exact 600 dpi `(printable_width, printable_height)`.
pub fn validate_media_combination(
    size: PaperSize,
    media: MediaType,
    duplex: bool,
) -> Result<(u32, u32), PwgError> {
    if duplex {
        if !media.supports_duplex() {
            return Err(PwgError::UnsupportedMediaCombination(format!(
                "auto-duplex is only supported on Plain Paper (stationery), not {} ({})",
                media.display_name(),
                media.pwg_name()
            )));
        }
        size.printable_pixels_duplex().ok_or_else(|| {
            PwgError::UnsupportedMediaCombination(format!(
                "auto-duplex is only supported on A4 and Letter, not {}",
                size.pwg_name()
            ))
        })
    } else {
        Ok(size.printable_pixels_simplex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_validate_mb5150_duplex_constraints() {
        assert_eq!(
            validate_media_combination(PaperSize::A4, MediaType::Plain, false).unwrap(),
            (4800, 6826)
        );
        assert_eq!(
            validate_media_combination(PaperSize::A4, MediaType::Plain, true).unwrap(),
            (4800, 6779)
        );
        assert_eq!(
            validate_media_combination(PaperSize::Letter, MediaType::Plain, true).unwrap(),
            (4800, 6363)
        );
        assert!(validate_media_combination(PaperSize::A4, MediaType::GlossyPhoto, true).is_err());
        assert!(validate_media_combination(PaperSize::Legal, MediaType::Plain, true).is_err());
    }

    #[test]
    fn should_round_trip_all_paper_sizes_and_media_types_by_wire_name() {
        assert!(!PaperSize::ALL.is_empty());
        for &sz in PaperSize::ALL {
            assert_eq!(PaperSize::from_name(sz.pwg_name()).unwrap(), sz);
        }
        assert_eq!(MediaType::ALL.len(), 12);
        for &mt in MediaType::ALL {
            assert_eq!(MediaType::from_name(mt.pwg_name()).unwrap(), mt);
        }
    }

    #[test]
    fn should_compute_a4_imaging_bbox_matching_canon_ppd() {
        let (w_pt, h_pt) = PaperSize::A4.page_size_points();
        let bbox = PaperSize::A4.margins_simplex().to_imaging_bbox_points(w_pt, h_pt);
        assert_eq!(bbox, [10, 14, 585, 833]);
    }
}
