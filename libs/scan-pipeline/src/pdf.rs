//! Pure-Rust lossless PDF 1.4 multi-page assembly with direct `/DCTDecode` JPEG passthrough
//! and optional invisible selectable OCR text layer (`3 Tr`).

use crate::{OcrWord, ScanPipelineError};
use std::fmt::Write as _;

/// One JPEG page + optional OCR word boxes to embed in a multi-page PDF.
#[derive(Debug, Clone)]
pub struct PdfPageInput<'a> {
    pub jpeg_bytes: &'a [u8],
    pub dpi: u32,
    pub ocr_words: &'a [OcrWord],
}

/// Basic header metadata parsed directly from a JPEG stream without pixel decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegMeta {
    pub width: u32,
    pub height: u32,
    pub components: u8,
}

/// Parse pixel dimensions and channel count (`1` = Gray, `3` = RGB) directly from a JPEG header.
pub fn parse_jpeg_meta(data: &[u8]) -> Result<JpegMeta, ScanPipelineError> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(ScanPipelineError::InvalidJpeg(
            "missing JPEG SOI marker (0xFF 0xD8)".to_string(),
        ));
    }
    let mut pos = 2usize;
    while pos + 1 < data.len() {
        if data[pos] != 0xFF {
            return Err(ScanPipelineError::InvalidJpeg(format!(
                "expected marker byte 0xFF at offset {pos}"
            )));
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if pos + 2 > data.len() {
            return Err(ScanPipelineError::InvalidJpeg("truncated marker length".to_string()));
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            return Err(ScanPipelineError::InvalidJpeg("invalid marker length".to_string()));
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15 all carry precision + H + W + comps.
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 8 {
                return Err(ScanPipelineError::InvalidJpeg("truncated SOF segment".to_string()));
            }
            let height = u16::from_be_bytes([data[pos + 3], data[pos + 4]]) as u32;
            let width = u16::from_be_bytes([data[pos + 5], data[pos + 6]]) as u32;
            let components = data[pos + 7];
            if width == 0 || height == 0 || !matches!(components, 1 | 3 | 4) {
                return Err(ScanPipelineError::InvalidJpeg(format!(
                    "unsupported JPEG dimensions/components: {width}x{height} ({components} ch)"
                )));
            }
            return Ok(JpegMeta {
                width,
                height,
                components,
            });
        }
        pos += seg_len;
    }
    Err(ScanPipelineError::InvalidJpeg(
        "no SOF dimension marker found in JPEG".to_string(),
    ))
}

/// Build a valid PDF 1.4 document embedding all supplied JPEG pages losslessly (zero recompression)
/// with an optional invisible searchable OCR text overlay per page.
pub fn build_searchable_pdf(pages: &[PdfPageInput<'_>]) -> Result<Vec<u8>, ScanPipelineError> {
    if pages.is_empty() {
        return Err(ScanPipelineError::EmptyInput);
    }

    // Object numbering:
    // 1: Catalog
    // 2: Pages
    // 3: Helvetica Type1 Font (for invisible OCR overlay)
    // For each page i (0..N):
    //   img_id     = 4 + i * 3
    //   content_id = 5 + i * 3
    //   page_id    = 6 + i * 3
    let total_objs = 3 + pages.len() * 3;
    let mut out = Vec::with_capacity(
        4096 + pages.iter().map(|p| p.jpeg_bytes.len() + 512).sum::<usize>(),
    );
    let mut offsets = vec![0usize; total_objs + 1];

    // PDF 1.4 header + binary hint comment.
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    // 1: Catalog
    offsets[1] = out.len();
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2: Pages
    offsets[2] = out.len();
    let mut kids = String::new();
    for i in 0..pages.len() {
        let page_id = 6 + i * 3;
        let _ = write!(kids, "{page_id} 0 R ");
    }
    let pages_obj = format!(
        "2 0 obj\n<< /Type /Pages /Kids [ {}] /Count {} >>\nendobj\n",
        kids,
        pages.len()
    );
    out.extend_from_slice(pages_obj.as_bytes());

    // 3: Standard Type1 Helvetica font (WinAnsiEncoding) for searchable text layer
    offsets[3] = out.len();
    out.extend_from_slice(
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n",
    );

    for (i, page) in pages.iter().enumerate() {
        let meta = parse_jpeg_meta(page.jpeg_bytes)?;
        let dpi = page.dpi.max(72) as f64;
        let w_pt = (meta.width as f64) * 72.0 / dpi;
        let h_pt = (meta.height as f64) * 72.0 / dpi;

        let img_id = 4 + i * 3;
        let content_id = 5 + i * 3;
        let page_id = 6 + i * 3;

        let color_space = match meta.components {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            4 => "/DeviceCMYK",
            _ => "/DeviceRGB",
        };

        // Image XObject (lossless direct JPEG /DCTDecode stream).
        offsets[img_id] = out.len();
        let img_hdr = format!(
            "{img_id} 0 obj\n<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color_space} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            meta.width,
            meta.height,
            page.jpeg_bytes.len()
        );
        out.extend_from_slice(img_hdr.as_bytes());
        out.extend_from_slice(page.jpeg_bytes);
        out.extend_from_slice(b"\nendstream\nendobj\n");

        // Content stream: draw scanned JPEG + invisible searchable OCR text layer (`3 Tr`).
        let mut content = String::with_capacity(128 + page.ocr_words.len() * 64);
        let _ = writeln!(content, "q {w_pt:.2} 0 0 {h_pt:.2} 0 0 cm /Im0 Do Q");
        if !page.ocr_words.is_empty() {
            content.push_str("BT\n3 Tr\n");
            for word in page.ocr_words {
                let cleaned = encode_pdf_winansi_literal(&word.text);
                if cleaned.is_empty() {
                    continue;
                }
                let x_pt = (word.x as f64).clamp(0.0, 1.0) * w_pt;
                let y_pt = (word.y as f64).clamp(0.0, 1.0) * h_pt;
                let box_w = (word.w as f64).clamp(0.005, 1.0) * w_pt;
                let font_pt = ((word.h as f64) * h_pt).clamp(4.0, 96.0);
                // Approximate Helvetica average glyph width ~0.52 * font_pt; apply horizontal scale `Tz`
                // so PDF text selection highlights match the scanned image line width.
                let char_count = word.text.chars().count().max(1) as f64;
                let est_w = (char_count * font_pt * 0.52).max(1.0);
                let tz = ((box_w / est_w) * 100.0).clamp(35.0, 300.0);
                let _ = writeln!(
                    content,
                    "/F1 {font_pt:.2} Tf {tz:.1} Tz 1 0 0 1 {x_pt:.2} {y_pt:.2} Tm ({cleaned}) Tj"
                );
            }
            content.push_str("ET\n");
        }

        offsets[content_id] = out.len();
        let content_bytes = content.as_bytes();
        let content_hdr = format!(
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n",
            content_bytes.len()
        );
        out.extend_from_slice(content_hdr.as_bytes());
        out.extend_from_slice(content_bytes);
        out.extend_from_slice(b"endstream\nendobj\n");

        // Page dictionary
        offsets[page_id] = out.len();
        let page_obj = format!(
            "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w_pt:.2} {h_pt:.2}] /Resources << /XObject << /Im0 {img_id} 0 R >> /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
        );
        out.extend_from_slice(page_obj.as_bytes());
    }

    // Xref table + trailer
    let xref_offset = out.len();
    let xref_hdr = format!("xref\n0 {}\n0000000000 65535 f \n", total_objs + 1);
    out.extend_from_slice(xref_hdr.as_bytes());
    for &off in &offsets[1..] {
        let line = format!("{off:010} 00000 n \n");
        out.extend_from_slice(line.as_bytes());
    }
    let trailer = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
        total_objs + 1
    );
    out.extend_from_slice(trailer.as_bytes());
    Ok(out)
}

/// Escape text into a PDF literal string safe for standard `/WinAnsiEncoding`.
fn encode_pdf_winansi_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{00A0}' => ' ',
            other => other,
        };
        match mapped {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\r' | '\n' | '\t' => out.push(' '),
            c if (0x20..=0x7E).contains(&(c as u32)) => out.push(c),
            c if (0xA0..=0xFF).contains(&(c as u32)) => {
                // Octal escape for Latin-1 / WinAnsi byte.
                let _ = write!(out, "\\{:03o}", c as u8);
            }
            _ => out.push(' '),
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([240, 245, 250]));
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Jpeg)
            .unwrap();
        buf
    }

    #[test]
    fn should_assemble_multipage_lossless_searchable_pdf_with_valid_xref() {
        let jpg1 = make_test_jpeg(600, 840);
        let jpg2 = make_test_jpeg(600, 840);
        let words = vec![OcrWord {
            text: "Invoice #42 (Paid)".to_string(),
            x: 0.1,
            y: 0.85,
            w: 0.35,
            h: 0.03,
            confidence: 0.99,
        }];

        let pdf = build_searchable_pdf(&[
            PdfPageInput {
                jpeg_bytes: &jpg1,
                dpi: 300,
                ocr_words: &words,
            },
            PdfPageInput {
                jpeg_bytes: &jpg2,
                dpi: 300,
                ocr_words: &[],
            },
        ])
        .unwrap();

        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4\n"));
        assert!(text.contains("/Count 2"));
        assert!(text.contains("/Filter /DCTDecode"));
        assert!(text.contains("3 Tr"));
        assert!(text.contains("(Invoice #42 \\(Paid\\)) Tj"));
        assert!(text.contains("%%EOF"));

        // Verify raw JPEG bytes were embedded verbatim (zero recompression!).
        assert!(pdf.windows(jpg1.len()).any(|w| w == jpg1.as_slice()));
        assert!(pdf.windows(jpg2.len()).any(|w| w == jpg2.as_slice()));
    }
}
