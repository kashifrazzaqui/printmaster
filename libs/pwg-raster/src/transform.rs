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
    if src.width >= dst_w && src.height >= dst_h {
        if let Some(cropped) = try_crop_white_margins(src, dst_w, dst_h) {
            return Ok(cropped);
        }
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

    let num_threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(8);

    let scaled_h_usize = scaled_h as usize;
    let scaled_w_usize = scaled_w as usize;
    let ofs_x_bytes = (ofs_x as usize) * bpp;
    let ofs_y_usize = ofs_y as usize;
    let x_map_ref = x_map.as_slice();
    let src_pixels = src.pixels.as_slice();

    let render_strip = |dy_start: usize, strip_out: &mut [u8]| {
        let strip_rows = strip_out.len() / dst_stride;
        for local_y in 0..strip_rows {
            let dy = dy_start + local_y;
            let sy_f = (dy as f64) * y_scale;
            let y0 = (sy_f.floor() as usize).min(src_h - 1);
            let y1 = (y0 + 1).min(src_h - 1);
            let fy = ((sy_f - y0 as f64) * 256.0).round() as u32;
            let wy1 = fy.min(256);
            let wy0 = 256 - wy1;

            let row0 = &src_pixels[y0 * src_stride..(y0 + 1) * src_stride];
            let row1 = &src_pixels[y1 * src_stride..(y1 + 1) * src_stride];
            let dst_row_start = local_y * dst_stride + ofs_x_bytes;
            let dst_row = &mut strip_out[dst_row_start..dst_row_start + scaled_w_usize * bpp];

            for (dx, &(x0_off, x1_off, wx0, wx1)) in x_map_ref.iter().enumerate() {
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
    };

    let active_start = ofs_y_usize * dst_stride;
    let active_end = (ofs_y_usize + scaled_h_usize) * dst_stride;
    let active_slice = &mut dst.pixels[active_start..active_end];

    if num_threads > 1 && scaled_h_usize >= 256 {
        let rows_per_thread = scaled_h_usize.div_ceil(num_threads);
        let bytes_per_chunk = rows_per_thread * dst_stride;
        std::thread::scope(|scope| {
            for (idx, chunk) in active_slice.chunks_mut(bytes_per_chunk).enumerate() {
                let dy_start = idx * rows_per_thread;
                scope.spawn(move || render_strip(dy_start, chunk));
            }
        });
    } else {
        render_strip(0, active_slice);
    }

    Ok(dst)
}

/// Losslessly crop `src` down to `(dst_w, dst_h)` at 1:1 native pixel fidelity when every
/// trimmed border pixel is pure white (`0xFF`). Avoids bilinear blurring and preserves PackBits
/// runs when macOS CUPS submits a full-sheet page (e.g. `4960x7015`) with white hardware margins
/// targeting a printable canvas (e.g. `4800x6826` or `4800x6779`).
fn try_crop_white_margins(src: &RasterImage, dst_w: u32, dst_h: u32) -> Option<RasterImage> {
    let bpp = src.color_space.bytes_per_pixel();
    let src_w = src.width as usize;
    let src_h = src.height as usize;
    let dst_w_u = dst_w as usize;
    let dst_h_u = dst_h as usize;
    let excess_w = src_w.checked_sub(dst_w_u)?;
    let excess_h = src_h.checked_sub(dst_h_u)?;
    let src_stride = src.stride();

    let is_row_white = |y: usize| -> bool {
        let row = &src.pixels[y * src_stride..(y + 1) * src_stride];
        row.iter().all(|&b| b == 0xFF)
    };

    let mut white_top = 0usize;
    while white_top < excess_h && is_row_white(white_top) {
        white_top += 1;
    }
    let mut white_bottom = 0usize;
    while white_bottom < excess_h && is_row_white(src_h - 1 - white_bottom) {
        white_bottom += 1;
    }
    if white_top + white_bottom < excess_h {
        return None;
    }
    let min_crop_y = excess_h.saturating_sub(white_bottom);
    let crop_y = (excess_h / 2).clamp(min_crop_y, white_top);

    let mut max_left = excess_w;
    let mut max_right = excess_w;
    if excess_w > 0 {
        for y in crop_y..(crop_y + dst_h_u) {
            let row = &src.pixels[y * src_stride..(y + 1) * src_stride];
            if max_left > 0 {
                if let Some(first_non_white) = row[..max_left * bpp].iter().position(|&b| b != 0xFF)
                {
                    max_left = first_non_white / bpp;
                }
            }
            if max_right > 0 {
                let right_start = (src_w - max_right) * bpp;
                if let Some(last_non_white) = row[right_start..].iter().rposition(|&b| b != 0xFF) {
                    let non_white_px_from_right_start = last_non_white / bpp;
                    max_right = max_right.saturating_sub(non_white_px_from_right_start + 1);
                }
            }
            if max_left + max_right < excess_w {
                return None;
            }
        }
    }
    let min_crop_x = excess_w.saturating_sub(max_right);
    let crop_x = (excess_w / 2).clamp(min_crop_x, max_left);

    let dst_stride = dst_w_u * bpp;
    let mut pixels = Vec::with_capacity(dst_h_u * dst_stride);
    let x_byte_start = crop_x * bpp;
    let x_byte_end = x_byte_start + dst_stride;
    for y in crop_y..(crop_y + dst_h_u) {
        let row = &src.pixels[y * src_stride..(y + 1) * src_stride];
        pixels.extend_from_slice(&row[x_byte_start..x_byte_end]);
    }
    Some(RasterImage {
        width: dst_w,
        height: dst_h,
        color_space: src.color_space,
        pixels,
    })
}

/// Owned zero-clone version of [`fit_to_canvas`]: returns `src` untouched when dimensions already match.
pub fn into_fitted(src: RasterImage, dst_w: u32, dst_h: u32) -> Result<RasterImage, PwgError> {
    if dst_w == 0 || dst_h == 0 {
        return Err(PwgError::InvalidDimensions {
            width: dst_w,
            height: dst_h,
        });
    }
    if src.width == dst_w && src.height == dst_h {
        return Ok(src);
    }
    fit_to_canvas(&src, dst_w, dst_h)
}

/// Rotate an image by 180 degrees in place without allocating a second full-page pixel buffer.
pub fn into_rotated_180(mut img: RasterImage) -> RasterImage {
    match img.color_space {
        PwgColorSpace::Sgray => {
            img.pixels.reverse();
        }
        PwgColorSpace::Srgb => {
            let total_px = img.pixels.len() / 3;
            for i in 0..(total_px / 2) {
                let a = i * 3;
                let b = (total_px - 1 - i) * 3;
                img.pixels.swap(a, b);
                img.pixels.swap(a + 1, b + 1);
                img.pixels.swap(a + 2, b + 2);
            }
        }
    }
    img
}

/// Owned zero-clone conversion to `sGray` (returns `img` untouched if already `sGray`).
pub fn into_sgray(img: RasterImage) -> RasterImage {
    if img.color_space == PwgColorSpace::Sgray {
        return img;
    }
    to_sgray(&img)
}

/// Owned in-place conversion to neutral grayscale `sRGB` (`R == G == B`), avoiding a second
/// full-page allocation when `img` is already `sRGB`.
pub fn into_neutral_srgb(mut img: RasterImage) -> RasterImage {
    match img.color_space {
        PwgColorSpace::Srgb => {
            for px in img.pixels.chunks_exact_mut(3) {
                let y = rgb_to_luma_bt709(px[0], px[1], px[2]);
                px[0] = y;
                px[1] = y;
                px[2] = y;
            }
            img
        }
        PwgColorSpace::Sgray => to_neutral_srgb(&img),
    }
}

/// Owned zero-clone conversion to `sRGB` (returns `img` untouched if already `sRGB`).
pub fn into_srgb(img: RasterImage) -> RasterImage {
    if img.color_space == PwgColorSpace::Srgb {
        return img;
    }
    to_neutral_srgb(&img)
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

    #[test]
    fn should_match_borrowed_transforms_exactly_with_zero_clone_owned_transforms() {
        let rgb = RasterImage::new(
            32,
            280,
            PwgColorSpace::Srgb,
            (0..(32 * 280 * 3)).map(|i| ((i * 37) % 256) as u8).collect(),
        )
        .unwrap();
        let orig_ptr = rgb.pixels.as_ptr();

        // Zero-clone passthrough preserves exact pointer when already matching.
        let same_fit = into_fitted(rgb.clone(), 32, 280).unwrap();
        assert_eq!(same_fit, fit_to_canvas(&rgb, 32, 280).unwrap());

        let same_srgb = into_srgb(rgb.clone());
        assert_eq!(same_srgb, to_srgb(&rgb));
        assert_ne!(orig_ptr, same_srgb.pixels.as_ptr()); // clone above had distinct buffer

        // Prove zero allocation on real owned move:
        let owned = RasterImage::new(32, 280, PwgColorSpace::Srgb, rgb.pixels.clone()).unwrap();
        let owned_ptr = owned.pixels.as_ptr();
        let moved = into_srgb(into_fitted(owned, 32, 280).unwrap());
        assert_eq!(moved.pixels.as_ptr(), owned_ptr);

        // In-place neutral sRGB & 180-deg rotation match borrowed versions identically and keep buffer!
        let moved_ptr = moved.pixels.as_ptr();
        let neutral = into_neutral_srgb(moved);
        assert_eq!(neutral.pixels.as_ptr(), moved_ptr);
        assert_eq!(neutral, to_neutral_srgb(&rgb));

        let rotated = into_rotated_180(neutral);
        assert_eq!(rotated.pixels.as_ptr(), moved_ptr);
        assert_eq!(rotated, rotate_180(&to_neutral_srgb(&rgb)));

        // Parallel scaling path (>= 256 rows) produces deterministic output matching dimensions.
        let scaled = into_fitted(rgb.clone(), 64, 300).unwrap();
        assert_eq!(scaled.width, 64);
        assert_eq!(scaled.height, 300);
        assert_eq!(scaled, fit_to_canvas(&rgb, 64, 300).unwrap());

        // sGray in-place rotate_180 matches borrowed rotate_180.
        let gray = into_sgray(rgb.clone());
        assert_eq!(gray, to_sgray(&rgb));
        let gray_ptr = gray.pixels.as_ptr();
        let gray_rot = into_rotated_180(into_sgray(gray));
        assert_eq!(gray_rot.pixels.as_ptr(), gray_ptr);
        assert_eq!(gray_rot, rotate_180(&to_sgray(&rgb)));
    }

    #[test]
    fn should_crop_white_margins_losslessly_at_1to1_without_blurring() {
        // 10x10 white canvas with a sharp 4x4 black block shifted asymmetrically:
        // left=2, right=4 (excess_w=4 -> dst_w=6), top=1, bottom=5 (excess_h=4 -> dst_h=6).
        let mut img = RasterImage::solid_white(10, 10, PwgColorSpace::Srgb).unwrap();
        for y in 1..5 {
            for x in 2..6 {
                let off = (y * 10 + x) * 3;
                img.pixels[off..off + 3].copy_from_slice(&[12, 34, 56]);
            }
        }
        let fitted = fit_to_canvas(&img, 6, 6).unwrap();
        assert_eq!((fitted.width, fitted.height), (6, 6));
        // Every non-white pixel must remain exact [12, 34, 56] (zero bilinear blending!)
        // and the exact 4x4=16 pixels must all survive unclipped.
        let mut exact_hits = 0usize;
        for px in fitted.pixels.chunks_exact(3) {
            if px == [12, 34, 56] {
                exact_hits += 1;
            } else {
                assert_eq!(px, [255, 255, 255], "unexpected blended pixel {px:?}");
            }
        }
        assert_eq!(exact_hits, 16);
    }

    #[test]
    fn should_fall_back_to_bilinear_scaling_when_content_touches_edges() {
        // 8x8 full-bleed non-white image resized to 4x4 must scale (not clip content).
        let mut img = RasterImage::solid_white(8, 8, PwgColorSpace::Sgray).unwrap();
        img.pixels[0] = 0; // top-left corner pixel
        img.pixels[8 * 8 - 1] = 0; // bottom-right corner pixel
        let fitted = fit_to_canvas(&img, 4, 4).unwrap();
        assert_eq!((fitted.width, fitted.height), (4, 4));
        assert!(fitted.pixels[0] < 255, "top-left corner must survive via scaling");
        assert!(
            fitted.pixels[4 * 4 - 1] < 255,
            "bottom-right corner must survive via scaling"
        );
    }
}
