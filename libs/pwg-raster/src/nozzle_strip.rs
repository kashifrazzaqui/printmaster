//! Minimal-ink 3 mm top-margin CMYK nozzle workout strip renderer for Nozzle Guardian.
//!
//! Designed to keep all four Canon PGI-2500 pigment channels (`C`, `M`, `Y`, `K`) active
//! without running ink-wasting deep cleans, and supports 10 vertical slots (`0..=9`) so a single
//! scrap sheet can be reused up to 10 times.

use crate::{PwgColorSpace, RasterImage};

/// Number of reusable vertical strip slots per sheet (`0..=9`).
pub const NOZZLE_STRIP_SLOTS: u8 = 10;

/// Render a full-canvas 600 dpi `sRGB` page containing ONLY a compact ~3 mm (`72 px` tall)
/// CMYK workout bar placed at vertical `slot` (`0..=9`, stepping 5 mm down per slot).
///
/// The remaining >98% of the page is solid white (`0xFF`), using negligible ink and compressing
/// to only a few kilobytes in PWG PackBits.
pub fn render_nozzle_micro_strip(width: u32, height: u32, slot: u8) -> RasterImage {
    let w = width.max(120) as usize;
    let h = height.max(160) as usize;
    let mut pixels = vec![0xFFu8; w * h * 3];

    let slot_idx = (slot % NOZZLE_STRIP_SLOTS) as usize;
    // At 600 dpi: 1 mm = 23.62 px. Start 2 mm down, step 5 mm (118 px) per slot; strip height = 3 mm (72 px).
    let y_start = (48 + slot_idx * 118).min(h.saturating_sub(80));
    let strip_h = 72usize.min(h.saturating_sub(y_start));

    let margin_x = (w / 12).max(24);
    let usable_w = w.saturating_sub(margin_x * 2);
    let gap = 36usize.min(usable_w / 16);
    let block_w = usable_w.saturating_sub(gap * 3) / 4;

    // 4 pure subtractive channels in sRGB: Cyan, Magenta, Yellow, Black.
    let swatches: [[u8; 3]; 4] = [
        [0, 255, 255],   // Pure Cyan
        [255, 0, 255],   // Pure Magenta
        [255, 255, 0],   // Pure Yellow
        [0, 0, 0],       // Pure Black
    ];

    for (idx, color) in swatches.iter().enumerate() {
        let bx0 = margin_x + idx * (block_w + gap);
        let bx1 = (bx0 + block_w).min(w);

        for dy in 0..strip_h {
            let y = y_start + dy;
            // Draw crisp fine-nozzle bars (24 px solid band + 12 px fine comb + 24 px solid band)
            // so every nozzle row fires cleanly while using minimal ink.
            let is_comb = (28..44).contains(&dy);
            let row_off = y * w * 3;
            for x in bx0..bx1 {
                if is_comb && ((x / 4) % 2 == 1) {
                    continue;
                }
                let off = row_off + x * 3;
                pixels[off] = color[0];
                pixels[off + 1] = color[1];
                pixels[off + 2] = color[2];
            }
        }
    }

    RasterImage {
        width: w as u32,
        height: h as u32,
        color_space: PwgColorSpace::Srgb,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MediaType, PaperSize, PwgPageHeader, PwgPrintQuality, encode_single_page};

    #[test]
    fn should_render_compact_3mm_cmyk_strip_with_reusable_slots() {
        let hdr = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .unwrap();

        let img0 = render_nozzle_micro_strip(hdr.width, hdr.height, 0);
        let img3 = render_nozzle_micro_strip(hdr.width, hdr.height, 3);
        assert_eq!(img0.width, hdr.width);
        assert_eq!(img0.height, hdr.height);
        assert_ne!(img0.pixels, img3.pixels, "different slots must shift vertically");

        // Verify all 4 CMYK colors exist in slot 0 and bottom half is 100% pure white.
        let mut saw = [false; 4];
        for px in img0.pixels[..(200 * hdr.width as usize * 3)].chunks_exact(3) {
            if px == [0, 255, 255] {
                saw[0] = true;
            } else if px == [255, 0, 255] {
                saw[1] = true;
            } else if px == [255, 255, 0] {
                saw[2] = true;
            } else if px == [0, 0, 0] {
                saw[3] = true;
            }
        }
        assert_eq!(saw, [true, true, true, true], "must fire all 4 C/M/Y/K channels");
        let bottom_half = &img0.pixels[(img0.pixels.len() / 2)..];
        assert!(bottom_half.iter().all(|&b| b == 255));

        // Compresses super compactly (< 15 KiB for full 600 dpi A4!).
        let encoded = encode_single_page(&hdr, &img0.pixels).unwrap();
        assert!(
            encoded.len() < 16 * 1024,
            "expected compact micro-strip PWG < 16 KiB, got {} B",
            encoded.len()
        );
    }
}
