//! PWG Raster v2 (`PWG 5102.4`) 1,796-byte big-endian page header codec.
//!
//! Every field offset below was verified via C `offsetof(cups_page_header2_t, ...)` against
//! macOS SDK `/usr/include/cups/raster.h` and Canon's `tocnpwg/src/main.c`.

use crate::{MB5150_PWG_DPI, MediaType, PaperSize, PwgError, validate_media_combination};
use serde::{Deserialize, Serialize};

/// 4-byte PWG Raster v2 big-endian file sync word (`0x52615332` = `"RaS2"`).
pub const PWG_SYNC_MAGIC: [u8; 4] = *b"RaS2";

/// Fixed size of a PWG Raster v2 page header in bytes (`sizeof(cups_page_header2_t)`).
pub const PWG_HEADER_LEN: usize = 1796;

/// `cupsColorOrder` value for chunky / interleaved pixels (`CUPS_ORDER_CHUNKED`).
pub const CUPS_ORDER_CHUNKED: u32 = 0;

/// Verified byte offsets inside the 1,796-byte `cups_page_header2_t` struct.
pub mod offset {
    pub const MEDIA_CLASS: usize = 0;
    pub const MEDIA_COLOR: usize = 64;
    pub const MEDIA_TYPE: usize = 128;
    pub const OUTPUT_TYPE: usize = 192;
    pub const CUT_MEDIA: usize = 268;
    pub const DUPLEX: usize = 272;
    pub const HW_RESOLUTION: usize = 276;
    pub const IMAGING_BBOX: usize = 284;
    pub const INSERT_SHEET: usize = 300;
    pub const JOG: usize = 304;
    pub const LEADING_EDGE: usize = 308;
    pub const MANUAL_FEED: usize = 320;
    pub const MEDIA_POSITION: usize = 324;
    pub const MEDIA_WEIGHT: usize = 328;
    pub const NUM_COPIES: usize = 340;
    pub const ORIENTATION: usize = 344;
    pub const PAGE_SIZE: usize = 352;
    pub const TUMBLE: usize = 368;
    pub const CUPS_WIDTH: usize = 372;
    pub const CUPS_HEIGHT: usize = 376;
    pub const CUPS_BITS_PER_COLOR: usize = 384;
    pub const CUPS_BITS_PER_PIXEL: usize = 388;
    pub const CUPS_BYTES_PER_LINE: usize = 392;
    pub const CUPS_COLOR_ORDER: usize = 396;
    pub const CUPS_COLOR_SPACE: usize = 400;
    pub const CUPS_NUM_COLORS: usize = 420;
    pub const CUPS_INTEGER: usize = 452;
    pub const CUPS_RENDERING_INTENT: usize = 1668;
    pub const CUPS_PAGE_SIZE_NAME: usize = 1732;
}

/// Supported PWG Raster 8-bit-per-channel color spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PwgColorSpace {
    /// 8-bit sRGB (`CUPS_CSPACE_SRGB = 19`, 3 channels, 24 bits/pixel).
    Srgb,
    /// 8-bit sGray (`CUPS_CSPACE_SW = 18`, 1 channel, 8 bits/pixel).
    Sgray,
}

impl PwgColorSpace {
    /// Wire `cupsColorSpace` integer code.
    pub const fn cups_code(self) -> u32 {
        match self {
            Self::Srgb => 19,
            Self::Sgray => 18,
        }
    }

    /// Decode a `cupsColorSpace` integer code.
    pub fn from_cups_code(code: u32) -> Result<Self, PwgError> {
        match code {
            19 => Ok(Self::Srgb),
            18 => Ok(Self::Sgray),
            other => Err(PwgError::UnsupportedColorSpace(other)),
        }
    }

    /// Number of color channels (`3` for `Srgb`, `1` for `Sgray`).
    pub const fn num_colors(self) -> u32 {
        match self {
            Self::Srgb => 3,
            Self::Sgray => 1,
        }
    }

    /// Bytes per pixel (`3` for `Srgb`, `1` for `Sgray`).
    pub const fn bytes_per_pixel(self) -> usize {
        self.num_colors() as usize
    }

    /// Bits per pixel (`24` for `Srgb`, `8` for `Sgray`).
    pub const fn bits_per_pixel(self) -> u32 {
        self.num_colors() * 8
    }
}

/// PWG 5102.4 `PrintQuality` stored in `cupsInteger[8]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PwgPrintQuality {
    Default = 0,
    Draft = 3,
    Normal = 4,
    High = 5,
}

impl PwgPrintQuality {
    pub fn from_u32(v: u32) -> Result<Self, PwgError> {
        match v {
            0 => Ok(Self::Default),
            3 => Ok(Self::Draft),
            4 => Ok(Self::Normal),
            5 => Ok(Self::High),
            other => Err(PwgError::InvalidHeader(format!(
                "invalid PrintQuality value {other} (expected 0, 3, 4, or 5)"
            ))),
        }
    }
}

/// PWG Raster v2 page header (`cups_page_header2_t`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PwgPageHeader {
    /// Always `"PwgRaster"` on the wire.
    pub media_class: String,
    pub media_color: String,
    pub media_type: String,
    pub output_type: String,
    pub cut_media: u32,
    pub duplex: bool,
    pub hw_resolution: [u32; 2],
    pub imaging_bounding_box: [u32; 4],
    pub insert_sheet: u32,
    pub jog: u32,
    pub leading_edge: u32,
    pub manual_feed: u32,
    pub media_position: u32,
    pub media_weight: u32,
    pub num_copies: u32,
    pub orientation: u32,
    pub page_size_points: [u32; 2],
    pub tumble: bool,
    pub width: u32,
    pub height: u32,
    pub color_space: PwgColorSpace,
    pub total_page_count: u32,
    pub cross_feed_transform: i32,
    pub feed_transform: i32,
    pub image_box: [u32; 4],
    pub alternate_primary: u32,
    pub print_quality: PwgPrintQuality,
    pub rendering_intent: String,
    pub page_size_name: String,
}

impl PwgPageHeader {
    /// Build a validated 600 dpi MB5150 PWG Raster page header matching Canon `tocnpwg` conventions.
    pub fn for_mb5150(
        size: PaperSize,
        media: MediaType,
        color_space: PwgColorSpace,
        print_quality: PwgPrintQuality,
        duplex: bool,
        tumble: bool,
    ) -> Result<Self, PwgError> {
        let (width, height) = validate_media_combination(size, media, duplex)?;
        let (w_pt, h_pt) = size.page_size_points();
        let margins = if duplex {
            size.margins_duplex().unwrap_or_else(|| size.margins_simplex())
        } else {
            size.margins_simplex()
        };
        let bbox_pt = margins.to_imaging_bbox_points(w_pt, h_pt);

        Ok(Self {
            media_class: "PwgRaster".to_string(),
            media_color: String::new(),
            media_type: media.pwg_name().to_string(),
            output_type: String::new(),
            cut_media: 0,
            duplex,
            hw_resolution: [MB5150_PWG_DPI, MB5150_PWG_DPI],
            imaging_bounding_box: bbox_pt,
            insert_sheet: 0,
            jog: 0,
            leading_edge: 0,
            manual_feed: 0,
            media_position: 0,
            media_weight: 0,
            num_copies: 1,
            orientation: 0,
            page_size_points: [w_pt, h_pt],
            tumble,
            width,
            height,
            color_space,
            total_page_count: 1,
            cross_feed_transform: 1,
            feed_transform: 1,
            image_box: [0, 0, width, height],
            alternate_primary: 0x00ff_ffff,
            print_quality,
            rendering_intent: "perceptual".to_string(),
            page_size_name: size.pwg_name().to_string(),
        })
    }

    /// Expected uncompressed scanline stride (`width * bytes_per_pixel`).
    pub fn bytes_per_line(&self) -> Result<usize, PwgError> {
        if self.width == 0 || self.height == 0 {
            return Err(PwgError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        (self.width as usize)
            .checked_mul(self.color_space.bytes_per_pixel())
            .ok_or(PwgError::InvalidDimensions {
                width: self.width,
                height: self.height,
            })
    }

    /// Expected total uncompressed page pixel buffer size in bytes.
    pub fn expected_pixel_bytes(&self) -> Result<usize, PwgError> {
        let stride = self.bytes_per_line()?;
        stride
            .checked_mul(self.height as usize)
            .ok_or(PwgError::InvalidDimensions {
                width: self.width,
                height: self.height,
            })
    }

    /// Encode this header into the exact 1,796-byte big-endian wire representation.
    pub fn encode(&self) -> Result<[u8; PWG_HEADER_LEN], PwgError> {
        let stride = self.bytes_per_line()?;
        let stride_u32 = u32::try_from(stride).map_err(|_| PwgError::InvalidDimensions {
            width: self.width,
            height: self.height,
        })?;
        if self.hw_resolution[0] == 0 || self.hw_resolution[1] == 0 {
            return Err(PwgError::InvalidHeader(
                "hw_resolution must be non-zero".to_string(),
            ));
        }

        let mut buf = [0u8; PWG_HEADER_LEN];
        write_cstr(&mut buf[offset::MEDIA_CLASS..offset::MEDIA_CLASS + 64], "PwgRaster");
        write_cstr(
            &mut buf[offset::MEDIA_COLOR..offset::MEDIA_COLOR + 64],
            &self.media_color,
        );
        write_cstr(
            &mut buf[offset::MEDIA_TYPE..offset::MEDIA_TYPE + 64],
            &self.media_type,
        );
        write_cstr(
            &mut buf[offset::OUTPUT_TYPE..offset::OUTPUT_TYPE + 64],
            &self.output_type,
        );

        put_u32(&mut buf, offset::CUT_MEDIA, self.cut_media);
        put_u32(&mut buf, offset::DUPLEX, u32::from(self.duplex));
        put_u32(&mut buf, offset::HW_RESOLUTION, self.hw_resolution[0]);
        put_u32(&mut buf, offset::HW_RESOLUTION + 4, self.hw_resolution[1]);
        for (i, &v) in self.imaging_bounding_box.iter().enumerate() {
            put_u32(&mut buf, offset::IMAGING_BBOX + i * 4, v);
        }
        put_u32(&mut buf, offset::INSERT_SHEET, self.insert_sheet);
        put_u32(&mut buf, offset::JOG, self.jog);
        put_u32(&mut buf, offset::LEADING_EDGE, self.leading_edge);
        put_u32(&mut buf, offset::MANUAL_FEED, self.manual_feed);
        put_u32(&mut buf, offset::MEDIA_POSITION, self.media_position);
        put_u32(&mut buf, offset::MEDIA_WEIGHT, self.media_weight);
        put_u32(&mut buf, offset::NUM_COPIES, self.num_copies);
        put_u32(&mut buf, offset::ORIENTATION, self.orientation);
        put_u32(&mut buf, offset::PAGE_SIZE, self.page_size_points[0]);
        put_u32(&mut buf, offset::PAGE_SIZE + 4, self.page_size_points[1]);
        put_u32(&mut buf, offset::TUMBLE, u32::from(self.tumble));

        put_u32(&mut buf, offset::CUPS_WIDTH, self.width);
        put_u32(&mut buf, offset::CUPS_HEIGHT, self.height);
        put_u32(&mut buf, offset::CUPS_BITS_PER_COLOR, 8);
        put_u32(
            &mut buf,
            offset::CUPS_BITS_PER_PIXEL,
            self.color_space.bits_per_pixel(),
        );
        put_u32(&mut buf, offset::CUPS_BYTES_PER_LINE, stride_u32);
        put_u32(&mut buf, offset::CUPS_COLOR_ORDER, CUPS_ORDER_CHUNKED);
        put_u32(
            &mut buf,
            offset::CUPS_COLOR_SPACE,
            self.color_space.cups_code(),
        );
        put_u32(
            &mut buf,
            offset::CUPS_NUM_COLORS,
            self.color_space.num_colors(),
        );

        put_u32(&mut buf, offset::CUPS_INTEGER, self.total_page_count);
        put_u32(
            &mut buf,
            offset::CUPS_INTEGER + 4,
            self.cross_feed_transform as u32,
        );
        put_u32(
            &mut buf,
            offset::CUPS_INTEGER + 8,
            self.feed_transform as u32,
        );
        for (i, &v) in self.image_box.iter().enumerate() {
            put_u32(&mut buf, offset::CUPS_INTEGER + (3 + i) * 4, v);
        }
        put_u32(&mut buf, offset::CUPS_INTEGER + 7 * 4, self.alternate_primary);
        put_u32(
            &mut buf,
            offset::CUPS_INTEGER + 8 * 4,
            self.print_quality as u32,
        );

        write_cstr(
            &mut buf[offset::CUPS_RENDERING_INTENT..offset::CUPS_RENDERING_INTENT + 64],
            &self.rendering_intent,
        );
        write_cstr(
            &mut buf[offset::CUPS_PAGE_SIZE_NAME..offset::CUPS_PAGE_SIZE_NAME + 64],
            &self.page_size_name,
        );

        Ok(buf)
    }

    /// Decode a 1,796-byte big-endian PWG Raster v2 page header.
    pub fn decode(buf: &[u8]) -> Result<Self, PwgError> {
        if buf.len() < PWG_HEADER_LEN {
            return Err(PwgError::TruncatedHeader(buf.len()));
        }

        let media_class = read_cstr(&buf[offset::MEDIA_CLASS..offset::MEDIA_CLASS + 64]);
        if media_class != "PwgRaster" {
            return Err(PwgError::InvalidHeader(format!(
                "expected MediaClass \"PwgRaster\", got {media_class:?}"
            )));
        }

        let color_order = get_u32(buf, offset::CUPS_COLOR_ORDER);
        if color_order != CUPS_ORDER_CHUNKED {
            return Err(PwgError::InvalidHeader(format!(
                "unsupported cupsColorOrder {color_order} (expected 0 = chunked)"
            )));
        }

        let bits_per_color = get_u32(buf, offset::CUPS_BITS_PER_COLOR);
        if bits_per_color != 8 {
            return Err(PwgError::InvalidHeader(format!(
                "unsupported cupsBitsPerColor {bits_per_color} (expected 8)"
            )));
        }

        let color_space = PwgColorSpace::from_cups_code(get_u32(buf, offset::CUPS_COLOR_SPACE))?;
        let bits_per_pixel = get_u32(buf, offset::CUPS_BITS_PER_PIXEL);
        if bits_per_pixel != color_space.bits_per_pixel() {
            return Err(PwgError::InvalidHeader(format!(
                "cupsBitsPerPixel {bits_per_pixel} does not match color space {color_space:?}"
            )));
        }

        let num_colors = get_u32(buf, offset::CUPS_NUM_COLORS);
        if num_colors != color_space.num_colors() {
            return Err(PwgError::InvalidHeader(format!(
                "cupsNumColors {num_colors} does not match color space {color_space:?}"
            )));
        }

        let width = get_u32(buf, offset::CUPS_WIDTH);
        let height = get_u32(buf, offset::CUPS_HEIGHT);
        if width == 0 || height == 0 {
            return Err(PwgError::InvalidDimensions { width, height });
        }

        let expected_stride = (width as usize)
            .checked_mul(color_space.bytes_per_pixel())
            .ok_or(PwgError::InvalidDimensions { width, height })?;
        let wire_stride = get_u32(buf, offset::CUPS_BYTES_PER_LINE) as usize;
        if wire_stride != expected_stride {
            return Err(PwgError::InvalidHeader(format!(
                "cupsBytesPerLine {wire_stride} does not match width*bpp ({expected_stride})"
            )));
        }

        let print_quality = PwgPrintQuality::from_u32(get_u32(buf, offset::CUPS_INTEGER + 8 * 4))?;

        Ok(Self {
            media_class,
            media_color: read_cstr(&buf[offset::MEDIA_COLOR..offset::MEDIA_COLOR + 64]),
            media_type: read_cstr(&buf[offset::MEDIA_TYPE..offset::MEDIA_TYPE + 64]),
            output_type: read_cstr(&buf[offset::OUTPUT_TYPE..offset::OUTPUT_TYPE + 64]),
            cut_media: get_u32(buf, offset::CUT_MEDIA),
            duplex: get_u32(buf, offset::DUPLEX) != 0,
            hw_resolution: [
                get_u32(buf, offset::HW_RESOLUTION),
                get_u32(buf, offset::HW_RESOLUTION + 4),
            ],
            imaging_bounding_box: [
                get_u32(buf, offset::IMAGING_BBOX),
                get_u32(buf, offset::IMAGING_BBOX + 4),
                get_u32(buf, offset::IMAGING_BBOX + 8),
                get_u32(buf, offset::IMAGING_BBOX + 12),
            ],
            insert_sheet: get_u32(buf, offset::INSERT_SHEET),
            jog: get_u32(buf, offset::JOG),
            leading_edge: get_u32(buf, offset::LEADING_EDGE),
            manual_feed: get_u32(buf, offset::MANUAL_FEED),
            media_position: get_u32(buf, offset::MEDIA_POSITION),
            media_weight: get_u32(buf, offset::MEDIA_WEIGHT),
            num_copies: get_u32(buf, offset::NUM_COPIES),
            orientation: get_u32(buf, offset::ORIENTATION),
            page_size_points: [
                get_u32(buf, offset::PAGE_SIZE),
                get_u32(buf, offset::PAGE_SIZE + 4),
            ],
            tumble: get_u32(buf, offset::TUMBLE) != 0,
            width,
            height,
            color_space,
            total_page_count: get_u32(buf, offset::CUPS_INTEGER),
            cross_feed_transform: get_u32(buf, offset::CUPS_INTEGER + 4) as i32,
            feed_transform: get_u32(buf, offset::CUPS_INTEGER + 8) as i32,
            image_box: [
                get_u32(buf, offset::CUPS_INTEGER + 3 * 4),
                get_u32(buf, offset::CUPS_INTEGER + 4 * 4),
                get_u32(buf, offset::CUPS_INTEGER + 5 * 4),
                get_u32(buf, offset::CUPS_INTEGER + 6 * 4),
            ],
            alternate_primary: get_u32(buf, offset::CUPS_INTEGER + 7 * 4),
            print_quality,
            rendering_intent: read_cstr(
                &buf[offset::CUPS_RENDERING_INTENT..offset::CUPS_RENDERING_INTENT + 64],
            ),
            page_size_name: read_cstr(
                &buf[offset::CUPS_PAGE_SIZE_NAME..offset::CUPS_PAGE_SIZE_NAME + 64],
            ),
        })
    }
}

fn write_cstr(dst: &mut [u8], s: &str) {
    let bytes = s.as_bytes();
    let max = dst.len().saturating_sub(1);
    let n = bytes.len().min(max);
    dst[..n].copy_from_slice(&bytes[..n]);
}

fn read_cstr(src: &[u8]) -> String {
    let end = src.iter().position(|&b| b == 0).unwrap_or(src.len());
    String::from_utf8_lossy(&src[..end]).into_owned()
}

fn put_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_be_bytes());
}

fn get_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_place_fields_at_verified_cups_page_header2_offsets() {
        let hdr = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            true,
            false,
        )
        .unwrap();

        let raw = hdr.encode().unwrap();
        assert_eq!(raw.len(), 1796);
        assert_eq!(&raw[0..10], b"PwgRaster\0");
        assert_eq!(&raw[128..139], b"stationery\0");
        assert_eq!(get_u32(&raw, 272), 1); // Duplex
        assert_eq!(get_u32(&raw, 276), 600); // HWResolution[0]
        assert_eq!(get_u32(&raw, 280), 600); // HWResolution[1]
        assert_eq!(get_u32(&raw, 340), 1); // NumCopies
        assert_eq!(get_u32(&raw, 352), 595); // PageSize[0]
        assert_eq!(get_u32(&raw, 356), 842); // PageSize[1]
        assert_eq!(get_u32(&raw, 368), 0); // Tumble
        assert_eq!(get_u32(&raw, 372), 4800); // cupsWidth (A4 duplex)
        assert_eq!(get_u32(&raw, 376), 6779); // cupsHeight (A4 duplex)
        assert_eq!(get_u32(&raw, 384), 8); // cupsBitsPerColor
        assert_eq!(get_u32(&raw, 388), 24); // cupsBitsPerPixel
        assert_eq!(get_u32(&raw, 392), 4800 * 3); // cupsBytesPerLine
        assert_eq!(get_u32(&raw, 396), 0); // cupsColorOrder
        assert_eq!(get_u32(&raw, 400), 19); // cupsColorSpace (sRGB)
        assert_eq!(get_u32(&raw, 420), 3); // cupsNumColors
        assert_eq!(get_u32(&raw, 452), 1); // cupsInteger[0] = TotalPageCount
        assert_eq!(get_u32(&raw, 456), 1); // cupsInteger[1] = CrossFeedTransform
        assert_eq!(get_u32(&raw, 460), 1); // cupsInteger[2] = FeedTransform
        assert_eq!(get_u32(&raw, 472), 4800); // cupsInteger[5] = ImageBoxRight
        assert_eq!(get_u32(&raw, 476), 6779); // cupsInteger[6] = ImageBoxBottom
        assert_eq!(get_u32(&raw, 480), 0x00ff_ffff); // cupsInteger[7] = AlternatePrimary
        assert_eq!(get_u32(&raw, 484), 4); // cupsInteger[8] = PrintQuality::Normal
        assert_eq!(&raw[1668..1679], b"perceptual\0");
        assert_eq!(&raw[1732..1749], b"iso_a4_210x297mm\0");

        let decoded = PwgPageHeader::decode(&raw).unwrap();
        assert_eq!(decoded, hdr);
    }

    #[test]
    fn should_reject_truncated_or_mismatched_header() {
        assert!(matches!(
            PwgPageHeader::decode(&[0u8; 100]),
            Err(PwgError::TruncatedHeader(100))
        ));

        let hdr = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Sgray,
            PwgPrintQuality::High,
            false,
            false,
        )
        .unwrap();
        let mut raw = hdr.encode().unwrap();
        // Corrupt cupsBytesPerLine so it mismatches width * 1.
        put_u32(&mut raw, offset::CUPS_BYTES_PER_LINE, 9999);
        assert!(matches!(
            PwgPageHeader::decode(&raw),
            Err(PwgError::InvalidHeader(_))
        ));
    }
}
