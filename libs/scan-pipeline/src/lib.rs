//! Clean-room scanned document post-processing pipeline for PrintMaster.
//!
//! Takes raw scanned pages from `printmaster-escl` (flatbed or single-pass duplex ADF),
//! optionally drops blank pages, auto-deskews crooked feeds, boosts contrast, runs offline
//! macOS Apple Vision OCR (`VNRecognizeTextRequest`), and builds a single lossless
//! searchable PDF.

pub mod blank;
pub mod deskew;
pub mod enhance;
pub mod error;
pub mod ocr;
pub mod pdf;

pub use blank::{BlankAnalysis, DEFAULT_BLANK_DARK_THRESHOLD, analyze_blank};
pub use deskew::{MIN_DESKEW_ANGLE_DEG, deskew_image, detect_skew_degrees};
pub use enhance::enhance_document_contrast;
pub use error::ScanPipelineError;
pub use ocr::{OcrStatus, OcrWord, run_macos_vision_ocr};
pub use pdf::{JpegMeta, PdfPageInput, build_searchable_pdf, parse_jpeg_meta};

use image::codecs::jpeg::JpegEncoder;
use serde::{Deserialize, Serialize};

/// One raw page returned by the scanner (`image/jpeg` or `application/pdf`).
#[derive(Debug, Clone)]
pub struct RawScanPage {
    pub page_number: u32,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Configuration knobs for [`process_scanned_pages`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanPipelineOptions {
    /// Drop blank back pages automatically (ideal for duplex ADF mixed stacks).
    #[serde(default)]
    pub drop_blank: bool,
    /// Dark-ink pixel threshold for blank-page detection (`0.0020` = 0.20% default).
    #[serde(default = "default_blank_threshold")]
    pub blank_threshold: f32,
    /// Straighten crooked ADF feeds (`[-5°..+5°]`) while leaving straight pages untouched.
    #[serde(default)]
    pub deskew: bool,
    /// Lift dull scanner backgrounds to white and deepen faded ink.
    #[serde(default)]
    pub enhance_contrast: bool,
    /// Run offline macOS Vision OCR and embed invisible searchable text in the merged PDF.
    #[serde(default)]
    pub ocr: bool,
    /// Combine kept pages into a single multi-page PDF.
    #[serde(default)]
    pub merge_pdf: bool,
    /// Scan resolution in DPI (used to compute exact physical PDF page dimensions).
    #[serde(default = "default_dpi")]
    pub dpi: u32,
    /// Re-encoding JPEG quality (`1..=100`, default `92`) used ONLY when pixels are modified by
    /// deskew or contrast cleanup (unmodified scanner JPEGs pass through losslessly).
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
}

fn default_blank_threshold() -> f32 {
    DEFAULT_BLANK_DARK_THRESHOLD
}
fn default_dpi() -> u32 {
    300
}
fn default_jpeg_quality() -> u8 {
    92
}

impl Default for ScanPipelineOptions {
    fn default() -> Self {
        Self {
            drop_blank: false,
            blank_threshold: DEFAULT_BLANK_DARK_THRESHOLD,
            deskew: false,
            enhance_contrast: false,
            ocr: false,
            merge_pdf: false,
            dpi: 300,
            jpeg_quality: 92,
        }
    }
}

/// Diagnostics and metadata collected for a single kept page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageMetrics {
    pub original_page_number: u32,
    pub width: u32,
    pub height: u32,
    pub blank: BlankAnalysis,
    pub skew_deg: f32,
    pub deskewed: bool,
    pub enhanced: bool,
    pub reencoded_jpeg: bool,
}

/// One kept page after pipeline processing.
#[derive(Debug, Clone)]
pub struct ProcessedPage {
    pub page_number: u32,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub metrics: PageMetrics,
    pub ocr_words: Vec<OcrWord>,
    pub ocr_text: String,
}

/// Complete output of [`process_scanned_pages`].
#[derive(Debug, Clone)]
pub struct ScanPipelineResult {
    pub pages: Vec<ProcessedPage>,
    pub dropped_blank_pages: Vec<u32>,
    pub merged_pdf: Option<Vec<u8>>,
    pub ocr_status: OcrStatus,
    pub full_text: String,
}

/// Process a sequence of scanned pages through blank detection, optional deskew & contrast cleanup,
/// optional offline macOS Vision OCR, and optional lossless multi-page PDF assembly.
pub fn process_scanned_pages(
    input: &[RawScanPage],
    opts: &ScanPipelineOptions,
) -> Result<ScanPipelineResult, ScanPipelineError> {
    if input.is_empty() {
        return Err(ScanPipelineError::EmptyInput);
    }

    let mut kept = Vec::with_capacity(input.len());
    let mut dropped = Vec::new();
    let mut overall_ocr = if opts.ocr {
        OcrStatus::Ok
    } else {
        OcrStatus::Skipped
    };

    for raw in input {
        let is_jpeg = raw.content_type.to_ascii_lowercase().contains("jpeg")
            || raw.bytes.starts_with(&[0xFF, 0xD8]);

        if !is_jpeg {
            // Non-JPEG (e.g. raw printer PDF when pipeline flags are off): pass through intact.
            let next_num = (kept.len() + 1) as u32;
            kept.push(ProcessedPage {
                page_number: next_num,
                content_type: raw.content_type.clone(),
                bytes: raw.bytes.clone(),
                metrics: PageMetrics {
                    original_page_number: raw.page_number,
                    width: 0,
                    height: 0,
                    blank: BlankAnalysis {
                        bg_luma: 255,
                        dark_ratio: 1.0,
                        edge_ratio: 1.0,
                        is_blank: false,
                    },
                    skew_deg: 0.0,
                    deskewed: false,
                    enhanced: false,
                    reencoded_jpeg: false,
                },
                ocr_words: Vec::new(),
                ocr_text: String::new(),
            });
            continue;
        }

        let dyn_img = image::load_from_memory(&raw.bytes).map_err(|e| {
            ScanPipelineError::ImageDecode {
                page: raw.page_number,
                message: e.to_string(),
            }
        })?;
        let gray = dyn_img.to_luma8();
        let (orig_w, orig_h) = gray.dimensions();

        let blank_analysis = analyze_blank(&gray, opts.blank_threshold);
        if opts.drop_blank && blank_analysis.is_blank {
            dropped.push(raw.page_number);
            continue;
        }

        let skew_deg = if opts.deskew {
            detect_skew_degrees(&gray)
        } else {
            0.0
        };

        let mut modified_rgb = if opts.deskew {
            deskew_image(&dyn_img, skew_deg)
        } else {
            None
        };
        let deskewed = modified_rgb.is_some();

        if opts.enhance_contrast {
            let mut rgb = modified_rgb.unwrap_or_else(|| dyn_img.to_rgb8());
            enhance_document_contrast(&mut rgb);
            modified_rgb = Some(rgb);
        }

        let (final_bytes, reencoded_jpeg) = if let Some(rgb) = modified_rgb {
            let mut out_buf = Vec::new();
            let quality = opts.jpeg_quality.clamp(50, 100);
            let mut enc = JpegEncoder::new_with_quality(&mut out_buf, quality);
            enc.encode_image(&rgb)
                .map_err(|e| ScanPipelineError::ImageEncode {
                    page: raw.page_number,
                    message: e.to_string(),
                })?;
            (out_buf, true)
        } else {
            // Unmodified pixels -> keep original scanner JPEG verbatim (zero quality loss!).
            (raw.bytes.clone(), false)
        };

        let (ocr_words, page_ocr_status) = if opts.ocr {
            run_macos_vision_ocr(&final_bytes, "jpg")
        } else {
            (Vec::new(), OcrStatus::Skipped)
        };
        if let OcrStatus::Unavailable(ref reason) = page_ocr_status {
            overall_ocr = OcrStatus::Unavailable(reason.clone());
        }
        let ocr_text = ocr_words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let next_num = (kept.len() + 1) as u32;
        kept.push(ProcessedPage {
            page_number: next_num,
            content_type: "image/jpeg".to_string(),
            bytes: final_bytes,
            metrics: PageMetrics {
                original_page_number: raw.page_number,
                width: orig_w,
                height: orig_h,
                blank: blank_analysis,
                skew_deg,
                deskewed,
                enhanced: opts.enhance_contrast,
                reencoded_jpeg,
            },
            ocr_words,
            ocr_text,
        });
    }

    if kept.is_empty() {
        return Err(ScanPipelineError::AllPagesBlank(input.len()));
    }

    let merged_pdf = if opts.merge_pdf
        && kept
            .iter()
            .all(|p| p.content_type.to_ascii_lowercase().contains("jpeg"))
    {
        let pdf_inputs: Vec<PdfPageInput<'_>> = kept
            .iter()
            .map(|p| PdfPageInput {
                jpeg_bytes: &p.bytes,
                dpi: opts.dpi,
                ocr_words: &p.ocr_words,
            })
            .collect();
        Some(build_searchable_pdf(&pdf_inputs)?)
    } else {
        None
    };

    let full_text = kept
        .iter()
        .filter(|p| !p.ocr_text.is_empty())
        .map(|p| p.ocr_text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n--- Page Break ---\n\n");

    Ok(ScanPipelineResult {
        pages: kept,
        dropped_blank_pages: dropped,
        merged_pdf,
        ocr_status: overall_ocr,
        full_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn jpeg_bytes(img: &RgbImage) -> Vec<u8> {
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgb8(img.clone())
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Jpeg)
            .unwrap();
        buf
    }

    #[test]
    fn should_drop_blank_back_preserve_straight_jpeg_losslessly_and_merge_pdf() {
        let mut content_img = RgbImage::from_pixel(400, 560, Rgb([250, 250, 250]));
        for row in 0..10 {
            for x in 40..360 {
                for dy in 0..6 {
                    content_img.put_pixel(x, 60 + row * 40 + dy, Rgb([20, 20, 20]));
                }
            }
        }
        let blank_img = RgbImage::from_pixel(400, 560, Rgb([248, 248, 248]));

        let raw1 = jpeg_bytes(&content_img);
        let raw2 = jpeg_bytes(&blank_img);

        let res = process_scanned_pages(
            &[
                RawScanPage {
                    page_number: 1,
                    content_type: "image/jpeg".to_string(),
                    bytes: raw1.clone(),
                },
                RawScanPage {
                    page_number: 2,
                    content_type: "image/jpeg".to_string(),
                    bytes: raw2,
                },
            ],
            &ScanPipelineOptions {
                drop_blank: true,
                deskew: true,
                enhance_contrast: false,
                ocr: false,
                merge_pdf: true,
                dpi: 300,
                ..ScanPipelineOptions::default()
            },
        )
        .unwrap();

        assert_eq!(res.dropped_blank_pages, vec![2]);
        assert_eq!(res.pages.len(), 1);
        assert!(!res.pages[0].metrics.reencoded_jpeg);
        assert_eq!(res.pages[0].bytes, raw1);
        let pdf = res.merged_pdf.expect("merged PDF must be emitted");
        assert!(pdf.starts_with(b"%PDF-1.4\n"));
        assert!(pdf.windows(raw1.len()).any(|w| w == raw1.as_slice()));
    }
}
