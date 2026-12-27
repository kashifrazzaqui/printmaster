//! Verified Canon MAXIFY MB5150 `BJRaster3` media codes, quality modes, channel bit depths,
//! and 46-byte `ESC ( p` Format 2 page geometry tables.
//!
//! Every hex code and pixel dimension below was extracted directly from `cnb_4700.tbl`,
//! `cnbao467`, and `Raster2CanonIJS`. See `docs/protocols/bjraster3.md`.

use crate::BjRasterError;
use printmaster_pwg_raster::PaperSize;
use serde::{Deserialize, Serialize};

/// Native hardware raster DPI of the MB5150 `BJRaster3` engine (`ESC ( d 02 58 02 58`).
pub const MB5150_BJ_DPI: u16 = 600;

/// All 15 verified Canon MAXIFY MB5150 `BJRaster3` media types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BjMediaType {
    /// Plain Paper (PPD ID `0`). Only media type supporting auto-duplex.
    Plain,
    /// Photo Paper Plus Glossy II (PPD ID `50`).
    #[serde(rename = "photo_plus_glossy_ii")]
    PhotoPlusGlossyII,
    /// Photo Paper Pro Luster (PPD ID `63`).
    PhotoProLuster,
    /// Photo Paper Plus Semi-gloss (PPD ID `42`).
    PhotoPlusSemiGloss,
    /// Glossy Photo Paper (PPD ID `68`).
    GlossyPhoto,
    /// Matte Photo Paper (PPD ID `28`).
    MattePhoto,
    /// High Resolution Paper (PPD ID `16`).
    HighResPaper,
    /// Envelope (PPD ID `8`).
    Envelope,
    /// Ink Jet Hagaki (PPD ID `27`).
    InkJetHagaki,
    /// Hagaki (PPD ID `7`).
    Hagaki,
    /// Hagaki K (PPD ID `54`).
    HagakiK,
    /// Ink Jet Hagaki (Address side) (PPD ID `70`).
    InkJetHagakiA,
    /// Hagaki K (Address side) (PPD ID `71`).
    HagakiKA,
    /// Hagaki (Address side) (PPD ID `72`).
    HagakiA,
    /// Label Paper (PPD ID `80`).
    Label,
}

impl BjMediaType {
    /// All 15 MB5150 BJRaster3 media types.
    pub const ALL: &'static [Self] = &[
        Self::Plain,
        Self::PhotoPlusGlossyII,
        Self::PhotoProLuster,
        Self::PhotoPlusSemiGloss,
        Self::GlossyPhoto,
        Self::MattePhoto,
        Self::HighResPaper,
        Self::Envelope,
        Self::InkJetHagaki,
        Self::Hagaki,
        Self::HagakiK,
        Self::InkJetHagakiA,
        Self::HagakiKA,
        Self::HagakiA,
        Self::Label,
    ];

    /// Canon PPD `CNIJMediaType` numeric ID.
    pub const fn ppd_id(self) -> u16 {
        match self {
            Self::Plain => 0,
            Self::PhotoPlusGlossyII => 50,
            Self::PhotoProLuster => 63,
            Self::PhotoPlusSemiGloss => 42,
            Self::GlossyPhoto => 68,
            Self::MattePhoto => 28,
            Self::HighResPaper => 16,
            Self::Envelope => 8,
            Self::InkJetHagaki => 27,
            Self::Hagaki => 7,
            Self::HagakiK => 54,
            Self::InkJetHagakiA => 70,
            Self::HagakiKA => 71,
            Self::HagakiA => 72,
            Self::Label => 80,
        }
    }

    /// `ESC ( c` byte 1 media code (from `cnb_4700.tbl` `(8, 2001)`).
    pub const fn esc_c_code(self) -> u8 {
        match self {
            Self::Plain => 0x00,
            Self::PhotoPlusGlossyII => 0x1d,
            Self::PhotoProLuster => 0x25,
            Self::PhotoPlusSemiGloss => 0x1a,
            Self::GlossyPhoto | Self::HagakiK => 0x05,
            Self::MattePhoto => 0x0a,
            Self::HighResPaper => 0x07,
            Self::Envelope
            | Self::Hagaki
            | Self::InkJetHagakiA
            | Self::HagakiKA
            | Self::HagakiA => 0x08,
            Self::InkJetHagaki => 0x0d,
            Self::Label => 0x27,
        }
    }

    /// `ESC ( l` byte 1 cassette load media code (from `cnb_4700.tbl` `(12, 1028)`).
    pub const fn esc_l_code(self) -> u8 {
        match self {
            Self::Plain => 0x00,
            Self::PhotoPlusGlossyII => 0x23,
            Self::PhotoProLuster => 0x28,
            Self::PhotoPlusSemiGloss => 0x1f,
            Self::GlossyPhoto | Self::HagakiK => 0x05,
            Self::MattePhoto => 0x10,
            Self::HighResPaper => 0x07,
            Self::Envelope => 0x08,
            Self::InkJetHagaki
            | Self::Hagaki
            | Self::InkJetHagakiA
            | Self::HagakiKA
            | Self::HagakiA => 0x09,
            Self::Label => 0x2f,
        }
    }

    /// `ESC ( w` byte 0 extended media code (from `Raster2CanonIJS` `0x10003cb10`).
    pub const fn esc_w_code(self) -> u8 {
        match self {
            Self::Plain => 0x00,
            Self::PhotoPlusGlossyII => 0x03,
            Self::PhotoProLuster => 0x11,
            Self::PhotoPlusSemiGloss => 0x06,
            Self::GlossyPhoto => 0x0e,
            Self::MattePhoto => 0x0f,
            Self::HighResPaper => 0x09,
            Self::Envelope => 0x12,
            Self::InkJetHagaki => 0x0b,
            Self::Hagaki => 0x0c,
            Self::HagakiK => 0x0d,
            Self::InkJetHagakiA => 0x24,
            Self::HagakiKA => 0x26,
            Self::HagakiA => 0x28,
            Self::Label => 0x2b,
        }
    }

    /// Whether auto-duplex is supported on this media type.
    pub const fn supports_duplex(self) -> bool {
        matches!(self, Self::Plain)
    }

    /// Whether `ESC ( c` uses monochrome flag `0x31` when monochrome is requested.
    /// Photo, Matte, HighRes, IJ Hagaki, and Hagaki K stay `0x30` in `cnb_4700.tbl` `(8, 2001)`.
    pub const fn supports_mono_flag_31(self) -> bool {
        matches!(
            self,
            Self::Plain
                | Self::Envelope
                | Self::Hagaki
                | Self::InkJetHagakiA
                | Self::HagakiKA
                | Self::HagakiA
                | Self::Label
        )
    }

    /// Parse a CLI alias or canonical name.
    pub fn from_name(s: &str) -> Result<Self, BjRasterError> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "plain" | "stationery" | "0" => Ok(Self::Plain),
            "glossy-ii" | "glossy2" | "glossygold" | "custom-media-type-canon-3" | "50" => {
                Ok(Self::PhotoPlusGlossyII)
            }
            "luster" | "pro-luster" | "custom-media-type-canon-17" | "63" => {
                Ok(Self::PhotoProLuster)
            }
            "semi-gloss" | "semigloss" | "photographic-semi-gloss" | "custom-media-type-canon-6"
            | "42" => Ok(Self::PhotoPlusSemiGloss),
            "glossy"
            | "glossypaper"
            | "photo"
            | "photographic"
            | "photographic-glossy"
            | "custom-media-type-canon-14"
            | "68" => Ok(Self::GlossyPhoto),
            "matte" | "matte-photo" | "photographic-matte" | "custom-media-type-canon-15"
            | "28" => Ok(Self::MattePhoto),
            "highres" | "high-res" | "custom-media-type-canon-9" | "16" => Ok(Self::HighResPaper),
            "envelope" | "custom-media-type-canon-18" | "8" => Ok(Self::Envelope),
            "ij-hagaki" | "ijpostcard" | "custom-media-type-canon-11" | "27" => {
                Ok(Self::InkJetHagaki)
            }
            "hagaki" | "postcard" | "custom-media-type-canon-12" | "7" => Ok(Self::Hagaki),
            "hagaki-k" | "54" => Ok(Self::HagakiK),
            "ij-hagaki-a" | "70" => Ok(Self::InkJetHagakiA),
            "hagaki-k-a" | "71" => Ok(Self::HagakiKA),
            "hagaki-a" | "72" => Ok(Self::HagakiA),
            "label" | "labels" | "custom-media-type-canon-43" | "80" => Ok(Self::Label),
            _ => Err(BjRasterError::UnknownMedia(s.to_string())),
        }
    }
}

/// Hardware print quality supported by the MB5150 `cnb_4700.tbl` `(8, 2001)` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BjQuality {
    /// Standard speed/quality (`qual=10`, `ESC(c)` byte 2 = `0x02`).
    Standard,
    /// Fine / high photo & graphic quality (`qual=5`, `ESC(c)` byte 2 = `0x03`).
    Fine,
}

impl BjQuality {
    /// `ESC ( c` byte 2 value.
    pub const fn esc_c_byte(self) -> u8 {
        match self {
            Self::Standard => 0x02,
            Self::Fine => 0x03,
        }
    }
}

/// Channel layout and bit-depth mode emitted in `ESC ( t` and packed into `ESC ( F` bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BjChannelSpec {
    /// 1 channel (`K`), 1 bit/pixel, 2 levels `{0, 1}` — fastest crisp pigment black.
    #[serde(rename = "mono_1bit")]
    Mono1Bit,
    /// 4 channels (`C, M, Y, K`), 2 bits/pixel, 3 levels `{0, 1, 2}`.
    #[serde(rename = "cmyk_2bit")]
    Cmyk2Bit,
    /// 4 channels (`C, M, Y, K`), 4 bits/pixel, 4 levels `{0, 1, 2, 3}`.
    #[serde(rename = "cmyk_4bit")]
    Cmyk4Bit,
}

impl BjChannelSpec {
    /// Number of color planes (`1` for `Mono1Bit`, `4` for CMYK modes).
    pub const fn num_planes(self) -> usize {
        match self {
            Self::Mono1Bit => 1,
            Self::Cmyk2Bit | Self::Cmyk4Bit => 4,
        }
    }

    /// Bits per pixel per plane (`1`, `2`, or `4`).
    pub const fn bits_per_pixel(self) -> u8 {
        match self {
            Self::Mono1Bit => 1,
            Self::Cmyk2Bit => 2,
            Self::Cmyk4Bit => 4,
        }
    }

    /// Number of discrete drop levels per pixel (`2`, `3`, or `4`).
    pub const fn levels(self) -> u8 {
        match self {
            Self::Mono1Bit => 2,
            Self::Cmyk2Bit => 3,
            Self::Cmyk4Bit => 4,
        }
    }

    /// Exact 15-byte `ESC ( t` payload verified from `cnb_4700.tbl` `(8, 2001)`.
    pub const fn esc_t_payload(self) -> [u8; 15] {
        match self {
            Self::Mono1Bit => [
                0x80, 0x00, 0x01, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00,
            ],
            Self::Cmyk2Bit => [
                0x80, 0x80, 0x01, 0x02, 0x00, 0x03, 0x02, 0x00, 0x03, 0x02, 0x00, 0x03, 0x02, 0x00,
                0x03,
            ],
            Self::Cmyk4Bit => [
                0x80, 0x80, 0x01, 0x04, 0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00,
                0x04,
            ],
        }
    }

    /// Decode a 15-byte `ESC ( t` payload back to `BjChannelSpec`.
    pub fn from_esc_t_payload(payload: &[u8]) -> Result<Self, BjRasterError> {
        if payload == Self::Mono1Bit.esc_t_payload() {
            Ok(Self::Mono1Bit)
        } else if payload == Self::Cmyk2Bit.esc_t_payload() {
            Ok(Self::Cmyk2Bit)
        } else if payload == Self::Cmyk4Bit.esc_t_payload() {
            Ok(Self::Cmyk4Bit)
        } else {
            Err(BjRasterError::InvalidWireCommand {
                offset: 0,
                detail: format!("unsupported ESC ( t payload: {payload:02x?}"),
            })
        }
    }

    /// Packed bytes per scanline for a given pixel width.
    pub const fn packed_row_bytes(self, width: u32) -> usize {
        let px_per_byte = 8usize / (self.bits_per_pixel() as usize);
        (width as usize).div_ceil(px_per_byte)
    }
}

/// Verified 46-byte `ESC ( p` Format 2 page geometry (from `cnb_4700.tbl` `(12, 1007 / 1033)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BjPageGeometry {
    pub page_length_60dpi: u16,
    pub top_margin_60dpi: u16,
    pub page_width_60dpi: u16,
    pub left_margin_60dpi: u16,
    pub extended_flags: u32,
    pub area_unit_dpi: u16,
    pub area_left_px: u32,
    pub area_top_px: u32,
    pub area_width_px: u32,
    pub area_height_px: u32,
    pub reserved_right: u32,
    pub reserved_bottom: u32,
    pub paper_width_px: u32,
    pub paper_height_px: u32,
}

impl BjPageGeometry {
    /// Lookup exact MB5150 `ESC ( p` geometry for `(PaperSize, duplex)`.
    pub fn for_mb5150(size: PaperSize, duplex: bool) -> Result<Self, BjRasterError> {
        if duplex {
            return match size {
                PaperSize::A4 => Ok(Self {
                    page_length_60dpi: 678,
                    top_margin_60dpi: 0,
                    page_width_60dpi: 480,
                    left_margin_60dpi: 0,
                    extended_flags: 0,
                    area_unit_dpi: 600,
                    area_left_px: 80,
                    area_top_px: 118,
                    area_width_px: 4800,
                    area_height_px: 6780,
                    reserved_right: 0,
                    reserved_bottom: 0,
                    paper_width_px: 4961,
                    paper_height_px: 7016,
                }),
                PaperSize::Letter => Ok(Self {
                    page_length_60dpi: 637,
                    top_margin_60dpi: 0,
                    page_width_60dpi: 480,
                    left_margin_60dpi: 7,
                    extended_flags: 0,
                    area_unit_dpi: 600,
                    area_left_px: 151,
                    area_top_px: 118,
                    area_width_px: 4800,
                    area_height_px: 6364,
                    reserved_right: 0,
                    reserved_bottom: 0,
                    paper_width_px: 5100,
                    paper_height_px: 6600,
                }),
                other => Err(BjRasterError::UnsupportedMediaCombination(format!(
                    "auto-duplex is only supported on A4 and Letter, not {}",
                    other.pwg_name()
                ))),
            };
        }

        let g = match size {
            PaperSize::A4 => Self {
                page_length_60dpi: 683,
                top_margin_60dpi: 0,
                page_width_60dpi: 480,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 4800,
                area_height_px: 6827,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 4961,
                paper_height_px: 7016,
            },
            PaperSize::Letter => Self {
                page_length_60dpi: 642,
                top_margin_60dpi: 0,
                page_width_60dpi: 480,
                left_margin_60dpi: 7,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 151,
                area_top_px: 70,
                area_width_px: 4800,
                area_height_px: 6412,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 5100,
                paper_height_px: 6600,
            },
            PaperSize::Legal => Self {
                page_length_60dpi: 822,
                top_margin_60dpi: 0,
                page_width_60dpi: 480,
                left_margin_60dpi: 7,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 151,
                area_top_px: 70,
                area_width_px: 4800,
                area_height_px: 8212,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 5100,
                paper_height_px: 8400,
            },
            PaperSize::A5 => Self {
                page_length_60dpi: 478,
                top_margin_60dpi: 0,
                page_width_60dpi: 334,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 3336,
                area_height_px: 4772,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 3497,
                paper_height_px: 4961,
            },
            PaperSize::A6 => Self {
                page_length_60dpi: 331,
                top_margin_60dpi: 0,
                page_width_60dpi: 232,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 2320,
                area_height_px: 3308,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 2481,
                paper_height_px: 3497,
            },
            PaperSize::B5 => Self {
                page_length_60dpi: 589,
                top_margin_60dpi: 0,
                page_width_60dpi: 414,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 4139,
                area_height_px: 5882,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 4300,
                paper_height_px: 6071,
            },
            PaperSize::Executive => Self {
                page_length_60dpi: 612,
                top_margin_60dpi: 0,
                page_width_60dpi: 420,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 4191,
                area_height_px: 6112,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 4352,
                paper_height_px: 6300,
            },
            PaperSize::Photo4x6 => Self {
                page_length_60dpi: 342,
                top_margin_60dpi: 0,
                page_width_60dpi: 224,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 2240,
                area_height_px: 3412,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 2400,
                paper_height_px: 3600,
            },
            PaperSize::Photo5x7 => Self {
                page_length_60dpi: 402,
                top_margin_60dpi: 0,
                page_width_60dpi: 284,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 2840,
                area_height_px: 4012,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 3000,
                paper_height_px: 4200,
            },
            PaperSize::Photo8x10 => Self {
                page_length_60dpi: 582,
                top_margin_60dpi: 0,
                page_width_60dpi: 464,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 4640,
                area_height_px: 5812,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 4800,
                paper_height_px: 6000,
            },
            PaperSize::PhotoL => Self {
                page_length_60dpi: 282,
                top_margin_60dpi: 0,
                page_width_60dpi: 195,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 1942,
                area_height_px: 2812,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 2103,
                paper_height_px: 3000,
            },
            PaperSize::Photo2L => Self {
                page_length_60dpi: 402,
                top_margin_60dpi: 0,
                page_width_60dpi: 284,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 2840,
                area_height_px: 4016,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 3000,
                paper_height_px: 4205,
            },
            PaperSize::Hagaki => Self {
                page_length_60dpi: 331,
                top_margin_60dpi: 0,
                page_width_60dpi: 221,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 80,
                area_top_px: 70,
                area_width_px: 2202,
                area_height_px: 3308,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 2363,
                paper_height_px: 3497,
            },
            PaperSize::EnvelopeNo10 => Self {
                page_length_60dpi: 510,
                top_margin_60dpi: 0,
                page_width_60dpi: 222,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 132,
                area_top_px: 300,
                area_width_px: 2211,
                area_height_px: 5100,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 2475,
                paper_height_px: 5700,
            },
            PaperSize::EnvelopeDl => Self {
                page_length_60dpi: 460,
                top_margin_60dpi: 0,
                page_width_60dpi: 234,
                left_margin_60dpi: 0,
                extended_flags: 0,
                area_unit_dpi: 600,
                area_left_px: 132,
                area_top_px: 300,
                area_width_px: 2334,
                area_height_px: 4597,
                reserved_right: 0,
                reserved_bottom: 0,
                paper_width_px: 2599,
                paper_height_px: 5197,
            },
        };
        Ok(g)
    }

    /// Encode into the exact 46-byte big-endian `ESC ( p` Format 2 payload.
    pub fn encode_esc_p_payload(&self) -> [u8; 46] {
        let mut b = [0u8; 46];
        b[0..2].copy_from_slice(&self.page_length_60dpi.to_be_bytes());
        b[2..4].copy_from_slice(&self.top_margin_60dpi.to_be_bytes());
        b[4..6].copy_from_slice(&self.page_width_60dpi.to_be_bytes());
        b[6..8].copy_from_slice(&self.left_margin_60dpi.to_be_bytes());
        b[8..12].copy_from_slice(&self.extended_flags.to_be_bytes());
        b[12..14].copy_from_slice(&self.area_unit_dpi.to_be_bytes());
        b[14..18].copy_from_slice(&self.area_left_px.to_be_bytes());
        b[18..22].copy_from_slice(&self.area_top_px.to_be_bytes());
        b[22..26].copy_from_slice(&self.area_width_px.to_be_bytes());
        b[26..30].copy_from_slice(&self.area_height_px.to_be_bytes());
        b[30..34].copy_from_slice(&self.reserved_right.to_be_bytes());
        b[34..38].copy_from_slice(&self.reserved_bottom.to_be_bytes());
        b[38..42].copy_from_slice(&self.paper_width_px.to_be_bytes());
        b[42..46].copy_from_slice(&self.paper_height_px.to_be_bytes());
        b
    }

    /// Decode a 46-byte `ESC ( p` Format 2 payload.
    pub fn decode_esc_p_payload(b: &[u8]) -> Result<Self, BjRasterError> {
        if b.len() != 46 {
            return Err(BjRasterError::InvalidWireCommand {
                offset: 0,
                detail: format!("expected 46-byte ESC ( p payload, got {}", b.len()),
            });
        }
        let u16_be = |off: usize| u16::from_be_bytes([b[off], b[off + 1]]);
        let u32_be = |off: usize| u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        Ok(Self {
            page_length_60dpi: u16_be(0),
            top_margin_60dpi: u16_be(2),
            page_width_60dpi: u16_be(4),
            left_margin_60dpi: u16_be(6),
            extended_flags: u32_be(8),
            area_unit_dpi: u16_be(12),
            area_left_px: u32_be(14),
            area_top_px: u32_be(18),
            area_width_px: u32_be(22),
            area_height_px: u32_be(26),
            reserved_right: u32_be(30),
            reserved_bottom: u32_be(34),
            paper_width_px: u32_be(38),
            paper_height_px: u32_be(42),
        })
    }
}

/// Fully resolved MB5150 hardware mode for a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BjPageMode {
    pub paper_size: PaperSize,
    pub media: BjMediaType,
    pub quality: BjQuality,
    pub mono: bool,
    pub duplex: bool,
    pub channel_spec: BjChannelSpec,
    pub esc_c_payload: [u8; 3],
    pub esc_l_payload: [u8; 3],
    pub esc_w_byte: u8,
    pub geometry: BjPageGeometry,
}

impl BjPageMode {
    /// Resolve and validate exact MB5150 wire parameters from `(PaperSize, BjMediaType, BjQuality, mono, duplex)`.
    pub fn resolve(
        paper_size: PaperSize,
        media: BjMediaType,
        quality: BjQuality,
        mono: bool,
        duplex: bool,
    ) -> Result<Self, BjRasterError> {
        if duplex && !media.supports_duplex() {
            return Err(BjRasterError::UnsupportedMediaCombination(format!(
                "auto-duplex is only supported on Plain Paper, not {media:?}"
            )));
        }
        let geometry = BjPageGeometry::for_mb5150(paper_size, duplex)?;

        // Verified against cnb_4700.tbl (8, 2001) and cnbao467 0xc068.
        let channel_spec = match (media, quality, mono) {
            (BjMediaType::Plain | BjMediaType::Label, BjQuality::Standard, true) => {
                BjChannelSpec::Mono1Bit
            }
            (BjMediaType::Plain | BjMediaType::Label, BjQuality::Standard, false) => {
                BjChannelSpec::Cmyk2Bit
            }
            (
                BjMediaType::Envelope
                | BjMediaType::Hagaki
                | BjMediaType::InkJetHagakiA
                | BjMediaType::HagakiKA
                | BjMediaType::HagakiA,
                _,
                _,
            ) => BjChannelSpec::Cmyk2Bit,
            _ => BjChannelSpec::Cmyk4Bit,
        };

        let color_flag = if mono && media.supports_mono_flag_31() {
            0x31
        } else {
            0x30
        };
        let esc_c_payload = [color_flag, media.esc_c_code(), quality.esc_c_byte()];
        let esc_l_payload = [0x38, media.esc_l_code(), 0x00];
        let esc_w_byte = media.esc_w_code();

        Ok(Self {
            paper_size,
            media,
            quality,
            mono,
            duplex,
            channel_spec,
            esc_c_payload,
            esc_l_payload,
            esc_w_byte,
            geometry,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_match_cnb4700_native_codes_for_key_modes() {
        // Plain Std Color: ESC(c 30 00 02, ESC(t 2-bit/3-lvl, ESC(l 38 00 00, ESC(w 00.
        let plain_std =
            BjPageMode::resolve(PaperSize::A4, BjMediaType::Plain, BjQuality::Standard, false, false)
                .unwrap();
        assert_eq!(plain_std.channel_spec, BjChannelSpec::Cmyk2Bit);
        assert_eq!(plain_std.esc_c_payload, [0x30, 0x00, 0x02]);
        assert_eq!(plain_std.esc_l_payload, [0x38, 0x00, 0x00]);
        assert_eq!(plain_std.esc_w_byte, 0x00);
        assert_eq!(plain_std.geometry.area_width_px, 4800);
        assert_eq!(plain_std.geometry.area_height_px, 6827);

        // Plain Std Mono: 1-bit K, ESC(c 31 00 02.
        let plain_mono =
            BjPageMode::resolve(PaperSize::A4, BjMediaType::Plain, BjQuality::Standard, true, true)
                .unwrap();
        assert_eq!(plain_mono.channel_spec, BjChannelSpec::Mono1Bit);
        assert_eq!(plain_mono.esc_c_payload, [0x31, 0x00, 0x02]);
        assert_eq!(plain_mono.geometry.area_height_px, 6780);

        // Photo Paper Plus Glossy II Fine: 4-bit/4-lvl, ESC(c 30 1d 03, ESC(l 38 23 00, ESC(w 03.
        let glossy = BjPageMode::resolve(
            PaperSize::Photo4x6,
            BjMediaType::PhotoPlusGlossyII,
            BjQuality::Fine,
            false,
            false,
        )
        .unwrap();
        assert_eq!(glossy.channel_spec, BjChannelSpec::Cmyk4Bit);
        assert_eq!(glossy.esc_c_payload, [0x30, 0x1d, 0x03]);
        assert_eq!(glossy.esc_l_payload, [0x38, 0x23, 0x00]);
        assert_eq!(glossy.esc_w_byte, 0x03);
        assert_eq!(glossy.geometry.area_width_px, 2240);
        assert_eq!(glossy.geometry.area_height_px, 3412);

        // Reject duplex on Glossy II or Legal.
        assert!(
            BjPageMode::resolve(
                PaperSize::A4,
                BjMediaType::PhotoPlusGlossyII,
                BjQuality::Standard,
                false,
                true
            )
            .is_err()
        );
        assert!(
            BjPageMode::resolve(
                PaperSize::Legal,
                BjMediaType::Plain,
                BjQuality::Standard,
                false,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn should_round_trip_46_byte_esc_p_geometry_for_all_paper_sizes() {
        assert!(!PaperSize::ALL.is_empty());
        for &sz in PaperSize::ALL {
            let g = BjPageGeometry::for_mb5150(sz, false).unwrap();
            let raw = g.encode_esc_p_payload();
            assert_eq!(raw.len(), 46);
            assert_eq!(BjPageGeometry::decode_esc_p_payload(&raw).unwrap(), g);
        }
    }

    #[test]
    fn should_round_trip_all_15_media_types_and_esc_t_payloads() {
        assert_eq!(BjMediaType::ALL.len(), 15);
        for &m in BjMediaType::ALL {
            let id_str = m.ppd_id().to_string();
            assert_eq!(BjMediaType::from_name(&id_str).unwrap(), m);
        }
        for spec in [
            BjChannelSpec::Mono1Bit,
            BjChannelSpec::Cmyk2Bit,
            BjChannelSpec::Cmyk4Bit,
        ] {
            let raw = spec.esc_t_payload();
            assert_eq!(BjChannelSpec::from_esc_t_payload(&raw).unwrap(), spec);
        }
    }
}
