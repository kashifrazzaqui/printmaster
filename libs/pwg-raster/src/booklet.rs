//! Saddle-stitch folded booklet imposition (2-up duplex page reordering and 90° half-sheet layout).
//!
//! Takes any 1..N page document, pads to a multiple of 4 with blank white pages, pairs spreads
//! (`[N, 1]`, `[2, N-1]`, ...), and composes upright portrait duplex sheets ready for `LongEdge`
//! duplex printing so the output stack folds directly in half into a properly ordered booklet.

use crate::{PwgColorSpace, PwgError, RasterImage, fit_to_canvas, to_srgb};
use serde::{Deserialize, Serialize};

/// One saddle-stitch spread assignment (1-based source page indices; `None` = padded blank).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookletSpread {
    /// 1-based physical sheet number.
    pub sheet: usize,
    /// True for the front side of the sheet, false for the back side.
    pub is_front: bool,
    /// Page rendered on the left half when the folded booklet is held open upright.
    pub left_page: Option<usize>,
    /// Page rendered on the right half when the folded booklet is held open upright.
    pub right_page: Option<usize>,
}

/// Compute exact saddle-stitch spread ordering for `source_pages` pages (padded to multiple of 4).
pub fn plan_booklet_spreads(source_pages: usize) -> Vec<BookletSpread> {
    if source_pages == 0 {
        return Vec::new();
    }
    let padded = source_pages.div_ceil(4) * 4;
    let sheets = padded / 4;
    let page_opt = |p: usize| if p <= source_pages { Some(p) } else { None };

    let mut out = Vec::with_capacity(sheets * 2);
    for s in 0..sheets {
        // Front spread: [padded - 2*s | 2*s + 1]
        out.push(BookletSpread {
            sheet: s + 1,
            is_front: true,
            left_page: page_opt(padded - 2 * s),
            right_page: page_opt(2 * s + 1),
        });
        // Back spread: [2*s + 2 | padded - 2*s - 1]
        out.push(BookletSpread {
            sheet: s + 1,
            is_front: false,
            left_page: page_opt(2 * s + 2),
            right_page: page_opt(padded - 2 * s - 1),
        });
    }
    out
}

/// Rotate an `sRGB` image 90° clockwise (`(x, y) -> (h - 1 - y, x)`).
pub fn rotate_90_cw(img: &RasterImage) -> RasterImage {
    let bpp = img.color_space.bytes_per_pixel();
    let src_w = img.width as usize;
    let src_h = img.height as usize;
    let dst_w = src_h;
    let dst_h = src_w;
    let mut out = vec![0xFFu8; dst_w * dst_h * bpp];

    for y in 0..src_h {
        let dst_x = src_h - 1 - y;
        let src_row = &img.pixels[y * src_w * bpp..(y + 1) * src_w * bpp];
        for x in 0..src_w {
            let dst_y = x;
            let s = x * bpp;
            let d = (dst_y * dst_w + dst_x) * bpp;
            out[d..d + bpp].copy_from_slice(&src_row[s..s + bpp]);
        }
    }

    RasterImage {
        width: dst_w as u32,
        height: dst_h as u32,
        color_space: img.color_space,
        pixels: out,
    }
}

/// Rotate an `sRGB` image 90° counter-clockwise (`(x, y) -> (y, w - 1 - x)`).
pub fn rotate_90_ccw(img: &RasterImage) -> RasterImage {
    let bpp = img.color_space.bytes_per_pixel();
    let src_w = img.width as usize;
    let src_h = img.height as usize;
    let dst_w = src_h;
    let dst_h = src_w;
    let mut out = vec![0xFFu8; dst_w * dst_h * bpp];

    for y in 0..src_h {
        let dst_x = y;
        let src_row = &img.pixels[y * src_w * bpp..(y + 1) * src_w * bpp];
        for x in 0..src_w {
            let dst_y = src_w - 1 - x;
            let s = x * bpp;
            let d = (dst_y * dst_w + dst_x) * bpp;
            out[d..d + bpp].copy_from_slice(&src_row[s..s + bpp]);
        }
    }

    RasterImage {
        width: dst_w as u32,
        height: dst_h as u32,
        color_space: img.color_space,
        pixels: out,
    }
}

/// Impose `pages` into portrait `(sheet_w, sheet_h)` 2-up booklet sides ready for `LongEdge` duplex printing.
///
/// Layout on a portrait sheet (`sheet_w < sheet_h`, folded horizontally across the center):
/// - **Front side (`is_front = true`):** Top half = `left_page` rotated 90° CW; Bottom half = `right_page` rotated 90° CW.
/// - **Back side (`is_front = false`):** Top half = `right_page` rotated 90° CCW; Bottom half = `left_page` rotated 90° CCW.
///
/// When printed with standard `LongEdge` duplex (which mirrors X across the vertical axis on the
/// back side), folding the printed stack along the horizontal midline produces a correctly ordered
/// upright booklet with Page 1 on the front cover.
pub fn impose_booklet(
    pages: &[RasterImage],
    sheet_w: u32,
    sheet_h: u32,
) -> Result<Vec<RasterImage>, PwgError> {
    if pages.is_empty() {
        return Err(PwgError::InvalidHeader(
            "booklet imposition requires at least one page".to_string(),
        ));
    }
    if sheet_w < 16 || sheet_h < 16 {
        return Err(PwgError::InvalidDimensions {
            width: sheet_w,
            height: sheet_h,
        });
    }

    let spreads = plan_booklet_spreads(pages.len());
    let slot_w = sheet_w;
    let slot_h = sheet_h / 2;
    let bottom_y = sheet_h - slot_h;
    // Small inner gutter margin (0.5% of height) so pages sit cleanly away from the center fold.
    let pad = (slot_h / 60).min(24);
    let inner_w = slot_w.saturating_sub(pad * 2).max(1);
    let inner_h = slot_h.saturating_sub(pad * 2).max(1);

    let mut out_sheets = Vec::with_capacity(spreads.len());

    for sp in spreads {
        let mut canvas = RasterImage::solid_white(sheet_w, sheet_h, PwgColorSpace::Srgb)?;

        let (top_page, bottom_page, cw) = if sp.is_front {
            (sp.left_page, sp.right_page, true)
        } else {
            (sp.right_page, sp.left_page, false)
        };

        if let Some(p1) = top_page {
            let src_rgb = to_srgb(&pages[p1 - 1]);
            let rot = if cw {
                rotate_90_cw(&src_rgb)
            } else {
                rotate_90_ccw(&src_rgb)
            };
            let fitted = fit_to_canvas(&rot, inner_w, inner_h)?;
            blit_rgb(&mut canvas, &fitted, pad as usize, pad as usize);
        }

        if let Some(p2) = bottom_page {
            let src_rgb = to_srgb(&pages[p2 - 1]);
            let rot = if cw {
                rotate_90_cw(&src_rgb)
            } else {
                rotate_90_ccw(&src_rgb)
            };
            let fitted = fit_to_canvas(&rot, inner_w, inner_h)?;
            blit_rgb(&mut canvas, &fitted, pad as usize, (bottom_y + pad) as usize);
        }

        out_sheets.push(canvas);
    }

    Ok(out_sheets)
}

fn blit_rgb(dst: &mut RasterImage, src: &RasterImage, dst_x: usize, dst_y: usize) {
    let dst_stride = dst.stride();
    let src_stride = src.stride();
    let copy_rows = (src.height as usize).min((dst.height as usize).saturating_sub(dst_y));
    let copy_bytes =
        (src.width as usize).min((dst.width as usize).saturating_sub(dst_x)) * 3;
    for y in 0..copy_rows {
        let s_off = y * src_stride;
        let d_off = (dst_y + y) * dst_stride + dst_x * 3;
        dst.pixels[d_off..d_off + copy_bytes]
            .copy_from_slice(&src.pixels[s_off..s_off + copy_bytes]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_plan_exact_saddle_stitch_spreads_for_1_2_4_5_and_8_pages() {
        // 4 pages -> 1 sheet: Front [4|1], Back [2|3]
        let s4 = plan_booklet_spreads(4);
        assert_eq!(s4.len(), 2);
        assert_eq!((s4[0].left_page, s4[0].right_page), (Some(4), Some(1)));
        assert_eq!((s4[1].left_page, s4[1].right_page), (Some(2), Some(3)));

        // 5 pages -> padded to 8 (2 sheets):
        // Sheet 1: Front [blank|1], Back [2|blank]
        // Sheet 2: Front [blank|3], Back [4|5]
        let s5 = plan_booklet_spreads(5);
        assert_eq!(s5.len(), 4);
        assert_eq!((s5[0].left_page, s5[0].right_page), (None, Some(1)));
        assert_eq!((s5[1].left_page, s5[1].right_page), (Some(2), None));
        assert_eq!((s5[2].left_page, s5[2].right_page), (None, Some(3)));
        assert_eq!((s5[3].left_page, s5[3].right_page), (Some(4), Some(5)));

        // 8 pages -> 2 sheets: [8|1], [2|7], [6|3], [4|5]
        let s8 = plan_booklet_spreads(8);
        assert_eq!(s8.len(), 4);
        assert_eq!((s8[0].left_page, s8[0].right_page), (Some(8), Some(1)));
        assert_eq!((s8[1].left_page, s8[1].right_page), (Some(2), Some(7)));
        assert_eq!((s8[2].left_page, s8[2].right_page), (Some(6), Some(3)));
        assert_eq!((s8[3].left_page, s8[3].right_page), (Some(4), Some(5)));
    }

    #[test]
    fn should_impose_distinct_colored_pages_into_correct_front_and_back_halves() {
        // 4 distinct solid-color pages: 1=Red, 2=Green, 3=Blue, 4=Yellow
        let make_solid = |rgb: [u8; 3]| {
            let mut px = Vec::with_capacity(40 * 60 * 3);
            for _ in 0..(40 * 60) {
                px.extend_from_slice(&rgb);
            }
            RasterImage::new(40, 60, PwgColorSpace::Srgb, px).unwrap()
        };
        let pages = vec![
            make_solid([255, 0, 0]),   // Page 1
            make_solid([0, 255, 0]),   // Page 2
            make_solid([0, 0, 255]),   // Page 3
            make_solid([255, 255, 0]), // Page 4
        ];
        let sheets = impose_booklet(&pages, 120, 160).unwrap();
        assert_eq!(sheets.len(), 2);

        let sample = |img: &RasterImage, x: usize, y: usize| -> [u8; 3] {
            let off = (y * img.width as usize + x) * 3;
            [img.pixels[off], img.pixels[off + 1], img.pixels[off + 2]]
        };
        // Front sheet: Top half = Page 4 (Yellow), Bottom half = Page 1 (Red).
        assert_eq!(sample(&sheets[0], 60, 40), [255, 255, 0]);
        assert_eq!(sample(&sheets[0], 60, 120), [255, 0, 0]);
        // Back sheet: Top half = Page 3 (Blue), Bottom half = Page 2 (Green).
        assert_eq!(sample(&sheets[1], 60, 40), [0, 0, 255]);
        assert_eq!(sample(&sheets[1], 60, 120), [0, 255, 0]);
    }
}
