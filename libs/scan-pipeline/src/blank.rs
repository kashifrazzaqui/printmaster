//! Blank-page detection tuned for duplex ADF scans (ignores outer border shadows & soft bleed-through).

use image::GrayImage;
use serde::{Deserialize, Serialize};

/// Default dark-pixel ratio threshold below which a page is considered blank (`0.20%`).
pub const DEFAULT_BLANK_DARK_THRESHOLD: f32 = 0.0020;

/// Quantitative blank-page metrics for one scanned page.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlankAnalysis {
    /// Estimated paper background brightness (`0..=255`, 85th percentile of interior pixels).
    pub bg_luma: u8,
    /// Fraction of interior pixels significantly darker than `bg_luma`.
    pub dark_ratio: f32,
    /// Fraction of interior pixels with sharp local contrast edges (separates text from soft bleed).
    pub edge_ratio: f32,
    /// Whether this page is classified as blank under the active threshold.
    pub is_blank: bool,
}

/// Inspect a grayscale scanned page and decide whether it is blank.
///
/// Trims 5% off every margin to avoid ADF edge shadows or hole punches, estimates adaptive
/// paper background brightness, and requires BOTH low dark-ink ratio AND low sharp-edge density
/// before declaring a page blank.
pub fn analyze_blank(gray: &GrayImage, dark_threshold: f32) -> BlankAnalysis {
    let (w, h) = gray.dimensions();
    if w < 16 || h < 16 {
        return BlankAnalysis {
            bg_luma: 255,
            dark_ratio: 0.0,
            edge_ratio: 0.0,
            is_blank: true,
        };
    }

    let threshold = dark_threshold.clamp(0.0001, 0.25);
    let edge_threshold = threshold * 0.6;

    // 5% border trim on each side.
    let x0 = (w / 20).max(1);
    let x1 = w.saturating_sub(x0).max(x0 + 2);
    let y0 = (h / 20).max(1);
    let y1 = h.saturating_sub(y0).max(y0 + 2);

    // Downsample step so 600 dpi pages (~4960x7016) analyze in < 2 ms without missing thin text.
    let step = ((w.max(h)) / 1000).max(1);

    let mut hist = [0u32; 256];
    let mut sampled = 0u64;
    let raw = gray.as_raw();
    let stride = w as usize;

    let mut y = y0;
    while y < y1 {
        let row = &raw[y as usize * stride..(y as usize + 1) * stride];
        let mut x = x0;
        while x < x1 {
            hist[row[x as usize] as usize] += 1;
            sampled += 1;
            x += step;
        }
        y += step;
    }

    if sampled == 0 {
        return BlankAnalysis {
            bg_luma: 255,
            dark_ratio: 0.0,
            edge_ratio: 0.0,
            is_blank: true,
        };
    }

    // 85th percentile luminance approximates paper background even on slightly off-white stock.
    let target_85 = (sampled * 85) / 100;
    let mut acc = 0u64;
    let mut bg_luma = 245u8;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt as u64;
        if acc >= target_85 {
            bg_luma = (val as u8).clamp(160, 255);
            break;
        }
    }

    let dark_cutoff = bg_luma.saturating_sub(42);
    let mut dark_count = 0u64;
    let mut edge_count = 0u64;
    let mut total = 0u64;

    let mut y = y0;
    while y + step < y1 {
        let row = &raw[y as usize * stride..(y as usize + 1) * stride];
        let next_row = &raw[(y + step) as usize * stride..((y + step) as usize + 1) * stride];
        let mut x = x0;
        while x + step < x1 {
            let p = row[x as usize];
            if p < dark_cutoff {
                dark_count += 1;
            }
            let pr = row[(x + step) as usize];
            let pb = next_row[x as usize];
            let gx = p.abs_diff(pr);
            let gy = p.abs_diff(pb);
            if gx >= 28 || gy >= 28 {
                edge_count += 1;
            }
            total += 1;
            x += step;
        }
        y += step;
    }

    let denom = total.max(1) as f32;
    let dark_ratio = (dark_count as f32) / denom;
    let edge_ratio = (edge_count as f32) / denom;
    let is_blank = dark_ratio < threshold && edge_ratio < edge_threshold;

    BlankAnalysis {
        bg_luma,
        dark_ratio,
        edge_ratio,
        is_blank,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    #[test]
    fn should_detect_blank_page_and_soft_bleed_but_keep_sparse_text_page() {
        // 1. Clean blank white page with slight scanner noise + dark edge border.
        let mut blank = GrayImage::from_pixel(600, 800, Luma([246]));
        for x in 0..600 {
            blank.put_pixel(x, 0, Luma([40]));
            blank.put_pixel(x, 799, Luma([40]));
        }
        for y in 40..760 {
            for x in 40..560 {
                // Soft uniform tint variation (bleed-through < 20 gray levels).
                let v = if (x + y) % 7 == 0 { 234 } else { 244 };
                blank.put_pixel(x, y, Luma([v]));
            }
        }
        let a_blank = analyze_blank(&blank, DEFAULT_BLANK_DARK_THRESHOLD);
        assert!(a_blank.is_blank, "expected blank page, got {a_blank:?}");

        // 2. Sparse real document with a single sharp header line of text blocks.
        let mut sparse = GrayImage::from_pixel(600, 800, Luma([248]));
        for block in 0..24 {
            let bx = 80 + block * 16;
            for dy in 0..14 {
                for dx in 0..9 {
                    if (dx + dy) % 2 == 0 {
                        sparse.put_pixel(bx + dx, 120 + dy, Luma([30]));
                    }
                }
            }
        }
        let a_sparse = analyze_blank(&sparse, DEFAULT_BLANK_DARK_THRESHOLD);
        assert!(
            !a_sparse.is_blank,
            "sparse real header must NOT be dropped as blank: {a_sparse:?}"
        );
    }
}
