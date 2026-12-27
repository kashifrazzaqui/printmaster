//! Pure-Rust synthetic 600 dpi calibration test page renderer.
//!
//! Renders an outer printable-margin frame, top-left orientation marker, 1 inch / 10 mm rulers,
//! CMYK + RGB stepped color bars, 16-step grayscale ramp, resolution hairlines, and crisp
//! 5x7 bitmap headings without any external font or image dependencies.

use crate::{MB5150_PWG_DPI, PwgColorSpace, RasterImage, to_sgray};

/// Render a 600 dpi calibration test page of dimensions `width x height`.
pub fn render_test_page(
    width: u32,
    height: u32,
    color_space: PwgColorSpace,
    page_number: u32,
    total_pages: u32,
) -> RasterImage {
    let mut canvas = Canvas::new(width.max(64), height.max(64));

    let w = canvas.w as i32;
    let h = canvas.h as i32;
    let black = [0, 0, 0];
    let dark_gray = [70, 70, 70];
    let light_gray = [220, 220, 220];

    // 1. Outer printable-area frame (4 px thick) + corner alignment crosshairs.
    let border = (w.min(h) / 1000).clamp(2, 6);
    canvas.stroke_rect(0, 0, w, h, border, black);

    // Top-left solid triangle so duplex 180-degree orientation is unmistakable on paper.
    let tri = (w.min(h) / 28).clamp(20, 160);
    for dy in 0..tri {
        canvas.fill_rect(border + 6, border + 6 + dy, tri - dy, 1, [20, 90, 200]);
    }

    // 2. Title banner.
    let scale = (w / 420).clamp(1, 10);
    let pad = (w / 24).clamp(16, 220);
    let mut y = pad;
    canvas.draw_text(
        pad + tri / 2,
        y,
        scale,
        "PRINTMASTER MB5150 600 DPI TEST PAGE",
        black,
    );
    y += 9 * scale;
    let subtitle = format!(
        "PAGE {} OF {}   {}X{} PX   {}",
        page_number,
        total_pages,
        width,
        height,
        match color_space {
            PwgColorSpace::Srgb => "SRGB 24BPP",
            PwgColorSpace::Sgray => "SGRAY 8BPP",
        }
    );
    canvas.draw_text(pad + tri / 2, y, (scale * 2 / 3).max(1), &subtitle, dark_gray);
    y += 10 * scale;

    // 3. Calibration rulers (1 inch = 600 px, 10 mm = 236.22 px at 600 dpi).
    let ruler_w = (w - 2 * pad).max(32);
    let ruler_h = (h / 32).clamp(20, 180);
    canvas.draw_text(
        pad,
        y,
        (scale * 2 / 3).max(1),
        "RULER: TOP = 1 INCH (600 PX)   BOTTOM = 10 MM (236 PX)",
        black,
    );
    y += 7 * scale;
    canvas.stroke_rect(pad, y, ruler_w, ruler_h, 2, black);
    // Inch ticks from top edge.
    let inch_px = MB5150_PWG_DPI as i32;
    let mut x = pad;
    while x <= pad + ruler_w {
        canvas.fill_rect(x, y, 3, ruler_h / 2, black);
        let half = x + inch_px / 2;
        if half <= pad + ruler_w {
            canvas.fill_rect(half, y, 2, ruler_h / 3, dark_gray);
        }
        x += inch_px;
    }
    // 10 mm ticks from bottom edge.
    let mm10 = 600.0 * 10.0 / 25.4;
    let mut n = 0;
    loop {
        let tx = pad + (n as f64 * mm10).round() as i32;
        if tx > pad + ruler_w {
            break;
        }
        canvas.fill_rect(tx, y + ruler_h / 2, 2, ruler_h / 2, [0, 120, 180]);
        n += 1;
    }
    y += ruler_h + pad / 2;

    // 4. CMYK + RGB stepped color bars (100%, 75%, 50%, 25%).
    canvas.draw_text(
        pad,
        y,
        (scale * 2 / 3).max(1),
        "CMYK + RGB COLOR BARS (100 / 75 / 50 / 25 PCT)",
        black,
    );
    y += 7 * scale;
    let swatches: [(&str, [u8; 3]); 7] = [
        ("C", [0, 255, 255]),
        ("M", [255, 0, 255]),
        ("Y", [255, 255, 0]),
        ("K", [0, 0, 0]),
        ("R", [255, 0, 0]),
        ("G", [0, 255, 0]),
        ("B", [0, 0, 255]),
    ];
    let bar_h = (h / 38).clamp(16, 150);
    let label_w = 10 * scale;
    let steps_w = (ruler_w - label_w).max(16);
    let step_w = steps_w / 4;
    for (label, base) in swatches {
        canvas.draw_text(pad, y + bar_h / 4, (scale * 2 / 3).max(1), label, black);
        for (si, &pct) in [100u32, 75, 50, 25].iter().enumerate() {
            let tint = [
                (255 - ((255 - base[0] as u32) * pct / 100)) as u8,
                (255 - ((255 - base[1] as u32) * pct / 100)) as u8,
                (255 - ((255 - base[2] as u32) * pct / 100)) as u8,
            ];
            let sx = pad + label_w + (si as i32) * step_w;
            canvas.fill_rect(sx, y, step_w - 4, bar_h, tint);
            canvas.stroke_rect(sx, y, step_w - 4, bar_h, 1, light_gray);
        }
        y += bar_h + (bar_h / 4).max(4);
    }
    y += pad / 3;

    // 5. 16-step grayscale ramp.
    canvas.draw_text(
        pad,
        y,
        (scale * 2 / 3).max(1),
        "16-STEP GRAYSCALE RAMP (0..255)",
        black,
    );
    y += 7 * scale;
    let ramp_h = (h / 24).clamp(24, 240);
    let cell_w = (ruler_w / 16).max(2);
    for i in 0..16 {
        let v = (i * 255 / 15) as u8;
        let gx = pad + i * cell_w;
        canvas.fill_rect(gx, y, cell_w, ramp_h, [v, v, v]);
        canvas.stroke_rect(gx, y, cell_w, ramp_h, 1, dark_gray);
    }
    y += ramp_h + pad / 2;

    // 6. Resolution hairlines band (row-repeatable so PackBits stays tiny) + compact diagonal box.
    let rem_h = (h - y - pad).clamp(32, h / 3);
    if rem_h >= 60 {
        canvas.draw_text(
            pad,
            y,
            (scale * 2 / 3).max(1),
            "RESOLUTION HAIRLINES (1PX / 2PX / 4PX)",
            black,
        );
        y += 7 * scale;
        let stripe_h = (rem_h / 2).clamp(32, 420);
        let block_w = (ruler_w / 3).max(16);

        // Block 1: 1px on / 1px off vertical stripes (300 lpi @ 600 dpi).
        canvas.stroke_rect(pad, y, block_w - 20, stripe_h, 2, black);
        let mut bx = pad + 4;
        while bx < pad + block_w - 24 {
            canvas.fill_rect(bx, y + 4, 1, stripe_h - 8, black);
            bx += 2;
        }

        // Block 2: 2px on / 2px off vertical stripes (150 lpi @ 600 dpi).
        let x2 = pad + block_w;
        canvas.stroke_rect(x2, y, block_w - 20, stripe_h, 2, black);
        let mut bx = x2 + 4;
        while bx < x2 + block_w - 24 {
            canvas.fill_rect(bx, y + 4, 2, stripe_h - 8, black);
            bx += 4;
        }

        // Block 3: 4px on / 4px off vertical stripes (75 lpi @ 600 dpi).
        let x3 = pad + 2 * block_w;
        canvas.stroke_rect(x3, y, block_w - 20, stripe_h, 2, black);
        let mut bx = x3 + 4;
        while bx < x3 + block_w - 24 {
            canvas.fill_rect(bx, y + 4, 4, stripe_h - 8, black);
            bx += 8;
        }

        y += stripe_h + pad / 2;

        // Compact alignment band below (horizontal stripes + diagonal crosshair square).
        let align_h = (h - y - pad).clamp(32, 420);
        if align_h >= 40 {
            let box_w = align_h.min(ruler_w / 2 - 20);
            // Left: 2px horizontal stripes.
            let horiz_w = ruler_w - box_w - 40;
            if horiz_w > 40 {
                canvas.stroke_rect(pad, y, horiz_w, align_h, 2, black);
                let mut by = y + 4;
                while by < y + align_h - 6 {
                    canvas.fill_rect(pad + 4, by, horiz_w - 8, 2, black);
                    by += 4;
                }
            }
            // Right: square diagonal alignment X + red center crosshair.
            let x4 = pad + ruler_w - box_w;
            canvas.stroke_rect(x4, y, box_w, align_h, 2, black);
            canvas.draw_line(x4, y, x4 + box_w - 1, y + align_h - 1, black);
            canvas.draw_line(x4 + box_w - 1, y, x4, y + align_h - 1, black);
            canvas.fill_rect(x4, y + align_h / 2, box_w, 2, [200, 0, 0]);
            canvas.fill_rect(x4 + box_w / 2, y, 2, align_h, [200, 0, 0]);
        }
    }

    let img = RasterImage {
        width: canvas.w,
        height: canvas.h,
        color_space: PwgColorSpace::Srgb,
        pixels: canvas.pixels,
    };

    match color_space {
        PwgColorSpace::Srgb => img,
        PwgColorSpace::Sgray => to_sgray(&img),
    }
}

struct Canvas {
    w: u32,
    h: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            pixels: vec![0xFF; (w as usize) * (h as usize) * 3],
        }
    }

    #[inline]
    fn set_px(&mut self, x: i32, y: i32, rgb: [u8; 3]) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let off = ((y as usize) * (self.w as usize) + (x as usize)) * 3;
        self.pixels[off..off + 3].copy_from_slice(&rgb);
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: [u8; 3]) {
        let x0 = x.max(0).min(self.w as i32) as usize;
        let y0 = y.max(0).min(self.h as i32) as usize;
        let x1 = (x + w).max(0).min(self.w as i32) as usize;
        let y1 = (y + h).max(0).min(self.h as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = (self.w as usize) * 3;
        for row_y in y0..y1 {
            let row = &mut self.pixels[row_y * stride..(row_y + 1) * stride];
            for col_x in x0..x1 {
                let off = col_x * 3;
                row[off] = rgb[0];
                row[off + 1] = rgb[1];
                row[off + 2] = rgb[2];
            }
        }
    }

    fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, t: i32, rgb: [u8; 3]) {
        self.fill_rect(x, y, w, t, rgb);
        self.fill_rect(x, y + h - t, w, t, rgb);
        self.fill_rect(x, y, t, h, rgb);
        self.fill_rect(x + w - t, y, t, h, rgb);
    }

    fn draw_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, rgb: [u8; 3]) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.set_px(x0, y0, rgb);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    fn draw_text(&mut self, x: i32, y: i32, scale: i32, text: &str, rgb: [u8; 3]) {
        let mut cx = x;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch.to_ascii_uppercase());
            for (row, &bits) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if (bits & (1 << (4 - col))) != 0 {
                        self.fill_rect(
                            cx + col * scale,
                            y + (row as i32) * scale,
                            scale,
                            scale,
                            rgb,
                        );
                    }
                }
            }
            cx += 6 * scale;
        }
    }
}

/// Minimal 5x7 uppercase + digit + punctuation bitmap glyphs.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        _ => [0x00; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MediaType, PaperSize, PwgPageHeader, PwgPrintQuality, decode_document, encode_single_page};

    #[test]
    fn should_render_and_round_trip_full_a4_600dpi_test_page_compactly() {
        let header = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .unwrap();
        let img = render_test_page(header.width, header.height, PwgColorSpace::Srgb, 1, 1);
        assert_eq!(img.width, 4800);
        assert_eq!(img.height, 6826);
        assert_eq!(img.pixels.len(), 4800 * 6826 * 3);

        let encoded = encode_single_page(&header, &img.pixels).unwrap();
        // Raw is ~98.3 MB; PackBits must compress a clean test page to well under 2 MB.
        assert!(
            encoded.len() < 2 * 1024 * 1024,
            "expected compact PackBits output, got {} bytes",
            encoded.len()
        );

        let decoded = decode_document(&encoded).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].header, header);
        assert_eq!(decoded[0].pixels, img.pixels);
    }
}
