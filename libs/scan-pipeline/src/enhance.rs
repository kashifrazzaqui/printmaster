//! Optional document contrast & paper white-point cleanup for scans and photocopies.

use image::RgbImage;

/// Clean up scanned document contrast by lifting dull paper backgrounds to pure white (`255`)
/// and deepening faded text without crushing midtones.
pub fn enhance_document_contrast(img: &mut RgbImage) {
    let raw = img.as_raw();
    if raw.len() < 3 {
        return;
    }

    // Build luminance histogram (subsampled for speed on 600 dpi pages).
    let mut hist = [0u32; 256];
    let total_px = raw.len() / 3;
    let step = (total_px / 65_536).max(1);
    let mut sampled = 0u64;
    let mut i = 0usize;
    while i < total_px {
        let off = i * 3;
        let y = ((54u32 * raw[off] as u32
            + 183u32 * raw[off + 1] as u32
            + 19u32 * raw[off + 2] as u32
            + 128)
            >> 8) as usize;
        hist[y] += 1;
        sampled += 1;
        i += step;
    }

    if sampled == 0 {
        return;
    }

    let p02 = (sampled * 2) / 100;
    let p88 = (sampled * 88) / 100;
    let mut acc = 0u64;
    let mut black_pt = 0u8;
    let mut white_pt = 255u8;
    let mut found_black = false;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt as u64;
        if !found_black && acc >= p02 {
            black_pt = (val as u8).min(65);
            found_black = true;
        }
        if acc >= p88 {
            // Pull white point slightly below paper luminance so warm/cool tints become crisp white.
            white_pt = (val as u8).saturating_sub(8).clamp(185, 248);
            break;
        }
    }

    if white_pt <= black_pt.saturating_add(40) {
        return;
    }

    // Precompute 256-entry stretch LUT (fast O(N) table lookup).
    let mut lut = [0u8; 256];
    let span = (white_pt - black_pt) as f32;
    for (v, slot) in lut.iter_mut().enumerate() {
        let vf = v as f32;
        if vf <= black_pt as f32 {
            *slot = 0;
        } else if vf >= white_pt as f32 {
            *slot = 255;
        } else {
            let norm = (vf - black_pt as f32) / span;
            // Mild contrast curve (gamma 1.08 deepens faded text while lifting near-white paper).
            let curved = norm.powf(1.08);
            *slot = (curved * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    for byte in img.as_mut() {
        *byte = lut[*byte as usize];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn should_whiten_grayish_paper_background_and_deepen_faded_text() {
        let mut img = RgbImage::from_pixel(64, 64, Rgb([218, 220, 215]));
        for y in 10..20 {
            for x in 10..50 {
                img.put_pixel(x, y, Rgb([55, 55, 58]));
            }
        }
        enhance_document_contrast(&mut img);
        assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255]);
        assert!(img.get_pixel(15, 15).0[0] < 20);
    }
}
