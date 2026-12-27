//! Coarse-to-fine projection-profile auto-deskew for crooked ADF document feeds.

use image::{DynamicImage, GrayImage, Rgb, RgbImage, imageops::FilterType};

/// Minimum detected skew angle (degrees) before rotating full-resolution pixels.
/// Keeps straight pages completely untouched so original scanner JPEGs pass through losslessly.
pub const MIN_DESKEW_ANGLE_DEG: f32 = 0.35;

/// Detect document skew in `[-5.0° .. +5.0°]` by maximizing horizontal projection-profile variance.
///
/// Returns `0.0` if the page lacks strong horizontal text-line alignment (such as blank pages
/// or full-bleed photos) so straight content is never falsely rotated.
pub fn detect_skew_degrees(gray: &GrayImage) -> f32 {
    let (w, h) = gray.dimensions();
    if w < 64 || h < 64 {
        return 0.0;
    }

    // Downsample to <= 360px wide for fast skew estimation (< 5 ms).
    let target_w = 360u32.min(w);
    let target_h = ((h as f64) * (target_w as f64) / (w as f64))
        .round()
        .max(32.0) as u32;
    let small = image::imageops::resize(gray, target_w, target_h, FilterType::Triangle);

    // Trim 8% outer margin and binarize ink pixels (`luma < 200`).
    let x0 = (target_w / 12) as i32;
    let x1 = (target_w as i32 - x0).max(x0 + 4);
    let y0 = (target_h / 12) as i32;
    let y1 = (target_h as i32 - y0).max(y0 + 4);

    let mut ink_pts: Vec<(f32, f32)> = Vec::new();
    let cx = (target_w as f32) * 0.5;
    let cy = (target_h as f32) * 0.5;
    let raw = small.as_raw();
    let stride = target_w as usize;

    for y in y0..y1 {
        let row = &raw[y as usize * stride..(y as usize + 1) * stride];
        for x in x0..x1 {
            if row[x as usize] < 195 {
                ink_pts.push((x as f32 - cx, y as f32 - cy));
            }
        }
    }

    // Need enough ink pixels to estimate text-line orientation reliably.
    if ink_pts.len() < 80 {
        return 0.0;
    }

    let bins = target_h as usize + 32;
    let mut proj = vec![0u32; bins];

    let mut score_angle = |deg: f32| -> f64 {
        proj.fill(0);
        let rad = deg.to_radians();
        let sin_a = rad.sin();
        let cos_a = rad.cos();
        let half = (bins as f32) * 0.5;

        for &(px, py) in &ink_pts {
            let ry = px * sin_a + py * cos_a + half;
            let idx = ry.round() as isize;
            if idx >= 0 && (idx as usize) < bins {
                proj[idx as usize] += 1;
            }
        }

        // Variance of horizontal projection profile + adjacent-row gradient energy peaks sharply
        // when text lines become perfectly horizontal.
        let mut sum_sq = 0f64;
        for &c in &proj {
            let cf = c as f64;
            sum_sq += cf * cf;
        }
        sum_sq
    };

    let zero_score = score_angle(0.0);
    if zero_score <= 1.0 {
        return 0.0;
    }

    // Stage 1: coarse search -5.0° .. +5.0° step 0.5°.
    let mut best_deg = 0.0f32;
    let mut best_score = zero_score;
    for step in -10..=10 {
        let deg = step as f32 * 0.5;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }

    // Stage 2: fine search around best coarse angle ±0.6° step 0.1°.
    let center = best_deg;
    for step in -6..=6 {
        let deg = (center + step as f32 * 0.1).clamp(-5.0, 5.0);
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }

    // Require clear alignment improvement over 0° so photos/straight scans are untouched.
    if best_deg.abs() < MIN_DESKEW_ANGLE_DEG || best_score < zero_score * 1.04 {
        0.0
    } else {
        best_deg
    }
}

/// Rotate an image by `angle_deg` degrees around its center using bilinear interpolation and
/// white (`255`) border fill. Returns `None` if `|angle_deg| < MIN_DESKEW_ANGLE_DEG`.
pub fn deskew_image(img: &DynamicImage, angle_deg: f32) -> Option<RgbImage> {
    if angle_deg.abs() < MIN_DESKEW_ANGLE_DEG {
        return None;
    }
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let mut out = RgbImage::from_pixel(w, h, Rgb([255, 255, 255]));
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    // Note: detect_skew_degrees maximizes y' = x*sin(a) + y*cos(a), so the inverse source lookup
    // rotates by -a: sx = dx*cos(a) + dy*sin(a), sy = -dx*sin(a) + dy*cos(a).
    let rad = angle_deg.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let src_raw = rgb.as_raw();
    let out_raw = out.as_mut();
    let w_usize = w as usize;
    let h_usize = h as usize;
    let stride = w_usize * 3;
    let max_x = (w_usize - 1) as f32;
    let max_y = (h_usize - 1) as f32;

    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(8);

    let render_rows = |y_start: usize, chunk: &mut [u8]| {
        let rows = chunk.len() / stride;
        for ly in 0..rows {
            let y = y_start + ly;
            let dy = y as f32 - cy;
            let row_out = &mut chunk[ly * stride..(ly + 1) * stride];
            for x in 0..w_usize {
                let dx = x as f32 - cx;
                let sx = dx * cos_a + dy * sin_a + cx;
                let sy = -dx * sin_a + dy * cos_a + cy;
                if sx < 0.0 || sy < 0.0 || sx >= max_x || sy >= max_y {
                    continue;
                }
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let fx = sx - x0 as f32;
                let fy = sy - y0 as f32;
                let wx0 = 1.0 - fx;
                let wy0 = 1.0 - fy;

                let o00 = y0 * stride + x0 * 3;
                let o10 = o00 + 3;
                let o01 = (y0 + 1) * stride + x0 * 3;
                let o11 = o01 + 3;
                let dst = x * 3;

                for c in 0..3 {
                    let top = src_raw[o00 + c] as f32 * wx0 + src_raw[o10 + c] as f32 * fx;
                    let bot = src_raw[o01 + c] as f32 * wx0 + src_raw[o11 + c] as f32 * fx;
                    row_out[dst + c] = (top * wy0 + bot * fy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    };

    if threads > 1 && h_usize >= 256 {
        let rows_per_t = h_usize.div_ceil(threads);
        let bytes_per_t = rows_per_t * stride;
        std::thread::scope(|scope| {
            for (idx, chunk) in out_raw.chunks_mut(bytes_per_t).enumerate() {
                let y0 = idx * rows_per_t;
                scope.spawn(move || render_rows(y0, chunk));
            }
        });
    } else {
        render_rows(0, out_raw);
    }

    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    #[test]
    fn should_recover_synthetic_3_degree_skew_and_leave_straight_page_alone() {
        // Straight horizontal text lines -> detected skew ~ 0.0°.
        let mut straight = GrayImage::from_pixel(400, 560, Luma([255]));
        for line in 0..14 {
            let y = 70 + line * 30;
            for x in 50..350 {
                for dy in 0..5 {
                    straight.put_pixel(x, y + dy, Luma([20]));
                }
            }
        }
        assert_eq!(detect_skew_degrees(&straight), 0.0);

        // Rotate synthetic lines by +3.0° and verify detect_skew_degrees recovers ~ -3.0° (or +3.0° correction).
        let skewed_rgb = deskew_image(&DynamicImage::ImageLuma8(straight), 3.0).unwrap();
        let skewed_gray = DynamicImage::ImageRgb8(skewed_rgb).to_luma8();
        let correction = detect_skew_degrees(&skewed_gray);
        assert!(
            (correction + 3.0).abs() < 0.6,
            "expected correction near -3.0 deg for +3.0 deg tilted page, got {correction:.2}"
        );
    }
}
