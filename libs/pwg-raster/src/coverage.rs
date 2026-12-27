//! Fast CMYK ink coverage and estimated per-job print cost analyzer.

use crate::{PwgColorSpace, RasterImage};
use serde::{Deserialize, Serialize};

/// Per-channel ink coverage percentages (`0.0..=100.0`) and estimated ink cost for one page or job.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct InkCoverageEstimate {
    pub cyan_pct: f32,
    pub magenta_pct: f32,
    pub yellow_pct: f32,
    pub black_pct: f32,
    pub total_pct: f32,
    /// Rough ink cost estimate in USD based on Canon PGI-2500XL ISO 5%-coverage yields.
    pub estimated_cost_usd: f32,
}

/// Estimate CMYK ink coverage (`0..100%` per channel) for one raster page using fast subsampling.
///
/// Uses GCR separation (neutral grays map to pigment Black `K`, matching Canon MAXIFY pigment
/// ink behavior) and Canon PGI-2500XL rated yields (~2,500 pages @ 5% BK ~$38; ~1,500 pages @ 5%
/// per C/M/Y ~$28) to produce a practical cost-per-page estimate.
pub fn estimate_page_ink_coverage(img: &RasterImage, force_mono: bool) -> InkCoverageEstimate {
    let w = img.width as usize;
    let h = img.height as usize;
    if w == 0 || h == 0 {
        return InkCoverageEstimate::default();
    }

    let step = (w.max(h) / 400).max(1);
    let bpp = img.color_space.bytes_per_pixel();
    let stride = w * bpp;

    let mut sum_c = 0.0f64;
    let mut sum_m = 0.0f64;
    let mut sum_y = 0.0f64;
    let mut sum_k = 0.0f64;
    let mut samples = 0u64;

    let mut y = 0usize;
    while y < h {
        let row = &img.pixels[y * stride..(y + 1) * stride];
        let mut x = 0usize;
        while x < w {
            match img.color_space {
                PwgColorSpace::Sgray => {
                    sum_k += (255 - row[x]) as f64 / 255.0;
                }
                PwgColorSpace::Srgb => {
                    let r = row[x * 3];
                    let g = row[x * 3 + 1];
                    let b = row[x * 3 + 2];
                    if r == 255 && g == 255 && b == 255 {
                        // White paper -> 0 ink.
                    } else if force_mono || (r == g && g == b) {
                        let luma = (54u32 * r as u32 + 183u32 * g as u32 + 19u32 * b as u32 + 128) >> 8;
                        sum_k += (255 - luma) as f64 / 255.0;
                    } else {
                        let c0 = (255 - r) as f64 / 255.0;
                        let m0 = (255 - g) as f64 / 255.0;
                        let y0 = (255 - b) as f64 / 255.0;
                        let k = c0.min(m0).min(y0) * 0.85;
                        sum_c += (c0 - k).max(0.0);
                        sum_m += (m0 - k).max(0.0);
                        sum_y += (y0 - k).max(0.0);
                        sum_k += k;
                    }
                }
            }
            samples += 1;
            x += step;
        }
        y += step;
    }

    let denom = samples.max(1) as f64;
    let cyan_pct = ((sum_c / denom) * 100.0) as f32;
    let magenta_pct = ((sum_m / denom) * 100.0) as f32;
    let yellow_pct = ((sum_y / denom) * 100.0) as f32;
    let black_pct = ((sum_k / denom) * 100.0) as f32;
    let total_pct = cyan_pct + magenta_pct + yellow_pct + black_pct;

    // PGI-2500XL reference cost per 5% ISO page: BK ~$0.015, each CMY color ~$0.019.
    let cost = (black_pct / 5.0) * 0.015 + ((cyan_pct + magenta_pct + yellow_pct) / 5.0) * 0.019;

    InkCoverageEstimate {
        cyan_pct: (cyan_pct * 10.0).round() / 10.0,
        magenta_pct: (magenta_pct * 10.0).round() / 10.0,
        yellow_pct: (yellow_pct * 10.0).round() / 10.0,
        black_pct: (black_pct * 10.0).round() / 10.0,
        total_pct: (total_pct * 10.0).round() / 10.0,
        estimated_cost_usd: (cost * 1000.0).round() / 1000.0,
    }
}

/// Aggregate per-page estimates into a total job estimate (averaged percentages, summed cost).
pub fn aggregate_job_coverage(pages: &[InkCoverageEstimate]) -> InkCoverageEstimate {
    if pages.is_empty() {
        return InkCoverageEstimate::default();
    }
    let n = pages.len() as f32;
    let c: f32 = pages.iter().map(|p| p.cyan_pct).sum::<f32>() / n;
    let m: f32 = pages.iter().map(|p| p.magenta_pct).sum::<f32>() / n;
    let y: f32 = pages.iter().map(|p| p.yellow_pct).sum::<f32>() / n;
    let k: f32 = pages.iter().map(|p| p.black_pct).sum::<f32>() / n;
    let cost: f32 = pages.iter().map(|p| p.estimated_cost_usd).sum();
    InkCoverageEstimate {
        cyan_pct: (c * 10.0).round() / 10.0,
        magenta_pct: (m * 10.0).round() / 10.0,
        yellow_pct: (y * 10.0).round() / 10.0,
        black_pct: (k * 10.0).round() / 10.0,
        total_pct: ((c + m + y + k) * 10.0).round() / 10.0,
        estimated_cost_usd: (cost * 1000.0).round() / 1000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_estimate_zero_for_white_and_pure_channel_coverage_for_solid_swatches() {
        let white = RasterImage::solid_white(64, 64, PwgColorSpace::Srgb).unwrap();
        let est_w = estimate_page_ink_coverage(&white, false);
        assert_eq!(est_w.total_pct, 0.0);
        assert_eq!(est_w.estimated_cost_usd, 0.0);

        let cyan_px = [0u8, 255, 255].repeat(64 * 64);
        let cyan = RasterImage::new(64, 64, PwgColorSpace::Srgb, cyan_px).unwrap();
        let est_c = estimate_page_ink_coverage(&cyan, false);
        assert!((est_c.cyan_pct - 100.0).abs() < 0.2);
        assert_eq!(est_c.black_pct, 0.0);
        assert!(est_c.estimated_cost_usd > 0.3);

        // Forced mono moves color ink into K only.
        let est_mono = estimate_page_ink_coverage(&cyan, true);
        assert_eq!(est_mono.cyan_pct, 0.0);
        assert!(est_mono.black_pct > 15.0);
    }
}
