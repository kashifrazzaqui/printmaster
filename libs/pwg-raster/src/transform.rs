//! Raster image container and geometric/color transforms for PWG Raster pages.

use crate::{PwgColorSpace, PwgError};
use serde::{Deserialize, Serialize};

/// Policy for rotating pages by 180° during long-edge duplex printing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplexRotationPolicy {
    /// Never rotate any page (simplex or short-edge / tumble duplex).
    None,
    /// Rotate odd pages (`1, 3, 5, ...`) by 180° — matches Canon `tocnpwg` long-edge IVEC duplex.
    CanonIvecOddPages180,
    /// Rotate even pages (`2, 4, 6, ...`) by 180° — matches IPP `pwg-raster-document-sheet-back=rotated`.
    StandardIppEvenPages180,
}

impl DuplexRotationPolicy {
    /// Whether the 1-based page number should be rotated 180°.
    pub const fn should_rotate_page(self, page_number_1based: u32) -> bool {
        match self {
            Self::None => false,
            Self::CanonIvecOddPages180 => page_number_1based % 2 == 1,
            Self::StandardIppEvenPages180 => page_number_1based % 2 == 0,
        }
    }
}

/// In-memory chunky 8-bit raster image (`sRGB` or `sGray`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    pub color_space: PwgColorSpace,
    pub pixels: Vec<u8>,
}

impl RasterImage {
    /// Construct a validated raster image.
    pub fn new(
        width: u32,
        height: u32,
        color_space: PwgColorSpace,
        pixels: Vec<u8>,
    ) -> Result<Self, PwgError> {
        if width == 0 || height == 0 {
            return Err(PwgError::InvalidDimensions { width, height });
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(color_space.bytes_per_pixel()))
            .ok_or(PwgError::InvalidDimensions { width, height })?;
        if pixels.len() != expected {
            return Err(PwgError::BufferLengthMismatch {
                expected,
                actual: pixels.len(),
            });
        }
        Ok(Self {
            width,
            height,
            color_space,
            pixels,
        })
    }

    /// Create a solid white (`0xFF`) canvas.
    pub fn solid_white(
        width: u32,
        height: u32,
        color_space: PwgColorSpace,
    ) -> Result<Self, PwgError> {
        if width == 0 || height == 0 {
            return Err(PwgError::InvalidDimensions { width, height });
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(color_space.bytes_per_pixel()))
            .ok_or(PwgError::InvalidDimensions { width, height })?;
        Ok(Self {
            width,
            height,
            color_space,
            pixels: vec![0xFF; len],
        })
    }

    /// Uncompressed bytes per scanline.
    pub fn stride(&self) -> usize {
        self.width as usize * self.color_space.bytes_per_pixel()
    }
}

/// Aspect-preserving fit onto a white `(dst_w, dst_h)` canvas using bilinear resampling.
pub fn fit_to_canvas(src: &RasterImage, dst_w: u32, dst_h: u32) -> Result<RasterImage, PwgError> {
    if dst_w == 0 || dst_h == 0 {
        return Err(PwgError::InvalidDimensions {
            width: dst_w,
            height: dst_h,
        });
    }
    if src.width == dst_w && src.height == dst_h {
        return Ok(src.clone());
    }

    let coef_w = (dst_w as f64) / (src.width as f64);
    let coef_h = (dst_h as f64) / (src.height as f64);

    let (scaled_w, scaled_h, ofs_x, ofs_y) = if coef_w < coef_h {
        let sh = ((src.height as f64) * coef_w).round().max(1.0) as u32;
        let sh = sh.min(dst_h);
        (dst_w, sh, 0u32, (dst_h - sh) / 2)
    } else {
        let sw = ((src.width as f64) * coef_h).round().max(1.0) as u32;
        let sw = sw.min(dst_w);
        (sw, dst_h, (dst_w - sw) / 2, 0u32)
    };

    let mut dst = RasterImage::solid_white(dst_w, dst_h, src.color_space)?;
    let bpp = src.color_space.bytes_per_pixel();
    let src_stride = src.stride();
    let dst_stride = dst.stride();
    let src_w = src.width as usize;
    let src_h = src.height as usize;

    // Precompute horizontal bilinear weights once (O(scaled_w) instead of O(scaled_w * scaled_h)).
    let x_scale = if scaled_w > 1 {
        ((src_w - 1) as f64) / ((scaled_w - 1) as f64)
    } else {
        0.0
    };
    let y_scale = if scaled_h > 1 {
        ((src_h - 1) as f64) / ((scaled_h - 1) as f64)
    } else {
        0.0
    };

    let mut x_map: Vec<(usize, usize, u32, u32)> = Vec::with_capacity(scaled_w as usize);
    for dx in 0..scaled_w as usize {
        let sx_f = (dx as f64) * x_scale;
        let x0 = (sx_f.floor() as usize).min(src_w - 1);
        let x1 = (x0 + 1).min(src_w - 1);
        let fx = ((sx_f - x0 as f64) * 256.0).round() as u32;
        let wx1 = fx.min(256);
        let wx0 = 256 - wx1;
        x_map.push((x0 * bpp, x1 * bpp, wx0, wx1));
    }

    for dy in 0..scaled_h as usize {
        let sy_f = (dy as f64) * y_scale;
        let y0 = (sy_f.floor() as usize).min(src_h - 1);
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = ((sy_f - y0 as f64) * 256.0).round() as u32;
        let wy1 = fy.min(256);
        let wy0 = 256 - wy1;

        let row0 = &src.pixels[y0 * src_stride..(y0 + 1) * src_stride];
        let row1 = &src.pixels[y1 * src_stride..(y1 + 1) * src_stride];
        let dst_row_start = (ofs_y as usize + dy) * dst_stride + (ofs_x as usize) * bpp;
        let dst_row = &mut dst.pixels[dst_row_start..dst_row_start + (scaled_w as usize) * bpp];

        for (dx, &(x0_off, x1_off, wx0, wx1)) in x_map.iter().enumerate() {
            let out_off = dx * bpp;
            for c in 0..bpp {
                let p00 = row0[x0_off + c] as u32;
                let p10 = row0[x1_off + c] as u32;
                let p01 = row1[x0_off + c] as u32;
                let p11 = row1[x1_off + c] as u32;

                let top = p00 * wx0 + p10 * wx1;
                let bot = p01 * wx0 + p11 * wx1;
                let val = (top * wy0 + bot * wy1 + 32768) >> 16;
                dst_row[out_off + c] = val.min(255) as u8;
            }
        }
    }

    Ok(dst)
}

/// Rotate an image by 180 degrees (reverses scanlines and reverses pixel order within each line).
pub fn rotate_180(img: &RasterImage) -> RasterImage {
    let bpp = img.color_space.bytes_per_pixel();
    let stride = img.stride();
    let w = img.width as usize;
    let h = img.height as usize;
    let mut out = vec![0u8; img.pixels.len()];

    for y in 0..h {
        let src_row = &img.pixels[(h - 1 - y) * stride..(h - y) * stride];
        let dst_row = &mut out[y * stride..(y + 1) * stride];
        for x in 0..w {
            let s = (w - 1 - x) * bpp;
            let d = x * bpp;
            dst_row[d..d + bpp].copy_from_slice(&src_row[s..s + bpp]);
        }
    }

    RasterImage {
        width: img.width,
        height: img.height,
        color_space: img.color_space,
        pixels: out,
    }
}

/// Convert `sRGB` (or pass through `sGray`) to 1-channel `sGray` using BT.709 luminance.
pub fn to_sgray(img: &RasterImage) -> RasterImage {
    if img.color_space == PwgColorSpace::Sgray {
        return img.clone();
    }
    let count = (img.width as usize) * (img.height as usize);
    let mut out = Vec::with_capacity(count);
    for px in img.pixels.chunks_exact(3) {
        out.push(rgb_to_luma_bt709(px[0], px[1], px[2]));
    }
    RasterImage {
        width: img.width,
        height: img.height,
        color_space: PwgColorSpace::Sgray,
        pixels: out,
    }
}

/// Convert an image to 3-channel neutral grayscale `sRGB` (`R == G == B`), matching Canon
/// `tocnpwg`'s monochrome convention (where `cupsColorSpace = 19` and IVEC `printcolormode=monochrome`).
pub fn to_neutral_srgb(img: &RasterImage) -> RasterImage {
    let count = (img.width as usize) * (img.height as usize);
    let mut out = Vec::with_capacity(count * 3);
    match img.color_space {
        PwgColorSpace::Srgb => {
            for px in img.pixels.chunks_exact(3) {
                let y = rgb_to_luma_bt709(px[0], px[1], px[2]);
                out.extend_from_slice(&[y, y, y]);
            }
        }
        PwgColorSpace::Sgray => {
            for &y in &img.pixels {
                out.extend_from_slice(&[y, y, y]);
            }
        }
    }
    RasterImage {
        width: img.width,
        height: img.height,
        color_space: PwgColorSpace::Srgb,
        pixels: out,
    }
}

/// Expand `sGray` to `sRGB` (or clone `sRGB` unchanged).
pub fn to_srgb(img: &RasterImage) -> RasterImage {
    if img.color_space == PwgColorSpace::Srgb {
        return img.clone();
    }
    to_neutral_srgb(img)
}

#[inline]
fn rgb_to_luma_bt709(r: u8, g: u8, b: u8) -> u8 {
    // 54 + 183 + 19 == 256 (0.2109 R + 0.7148 G + 0.0742 B), exact 0->0 and 255->255.
    (((54u32 * r as u32) + (183u32 * g as u32) + (19u32 * b as u32) + 128) >> 8) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_invert_rotate_180_and_swap_corners_exactly() {
        let src = RasterImage::new(
            3,
            2,
            PwgColorSpace::Srgb,
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, // row 0
                10, 11, 12, 13, 14, 15, 16, 17, 18, // row 1
            ],
        )
        .unwrap();
        let rot = rotate_180(&src);
        assert_eq!(
            rot.pixels,
            vec![
                16, 17, 18, 13, 14, 15, 10, 11, 12, // reversed row 1
                7, 8, 9, 4, 5, 6, 1, 2, 3, // reversed row 0
            ]
        );
        assert_eq!(rotate_180(&rot), src);
    }

    #[test]
    fn should_fit_aspect_ratio_centered_on_white_canvas() {
        // 2x1 black strip fitted onto a 4x4 canvas -> centered 4x2 black band at y=1..3.
        let src = RasterImage::new(2, 1, PwgColorSpace::Sgray, vec![0, 0]).unwrap();
        let fitted = fit_to_canvas(&src, 4, 4).unwrap();
        assert_eq!(fitted.width, 4);
        assert_eq!(fitted.height, 4);
        assert_eq!(&fitted.pixels[0..4], &[255, 255, 255, 255]); // top white letterbox
        assert_eq!(&fitted.pixels[4..8], &[0, 0, 0, 0]);
        assert_eq!(&fitted.pixels[8..12], &[0, 0, 0, 0]);
        assert_eq!(&fitted.pixels[12..16], &[255, 255, 255, 255]); // bottom white letterbox
    }

    #[test]
    fn should_preserve_exact_black_and_white_in_bt709_grayscale() {
        let src = RasterImage::new(
            3,
            1,
            PwgColorSpace::Srgb,
            vec![0, 0, 0, 255, 255, 255, 255, 0, 0],
        )
        .unwrap();
        let gray = to_sgray(&src);
        assert_eq!(gray.pixels[0], 0);
        assert_eq!(gray.pixels[1], 255);
        assert_eq!(gray.pixels[2], 54);
        let neutral = to_neutral_srgb(&src);
        assert_eq!(neutral.pixels, vec![0, 0, 0, 255, 255, 255, 54, 54, 54]);
    }

    #[test]
    fn should_apply_duplex_rotation_policies_correctly() {
        assert!(!DuplexRotationPolicy::None.should_rotate_page(1));
        assert!(!DuplexRotationPolicy::None.should_rotate_page(2));
        assert!(DuplexRotationPolicy::CanonIvecOddPages180.should_rotate_page(1));
        assert!(!DuplexRotationPolicy::CanonIvecOddPages180.should_rotate_page(2));
        assert!(!DuplexRotationPolicy::StandardIppEvenPages180.should_rotate_page(1));
        assert!(DuplexRotationPolicy::StandardIppEvenPages180.should_rotate_page(2));
    }
}
